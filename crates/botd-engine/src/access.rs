//! Who may reach whom: the bot files read as a tree, and the rules of the
//! steps between bots.
//!
//! A bot's `[access]` table names the bot it reports to and the bots it may
//! message and hand tasks to, by name or by group. A [`Directory`] is made
//! when the server hands the engine the bots, and again when their files
//! change, so an edit to a file applies to the bot's next request. It is the
//! one place that answers which bots a list names, who is whose manager,
//! what a bot may do with another, which steps wait for the person, and
//! whether a new bot would outrank its maker. Nothing here changes anything
//! and nothing here reads the store: the tools tell it what they know.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use botd_config::bots::Tree;
use botd_config::schema::Access;
use botd_config::value::{
    AskStep, ConfigureTarget, CreateBots, Name, Oversee, ReportsTo, Sessions, SoulPolicy, Target,
};
use botd_domain::{BotId, BotStream, Hops, ModelSelection, PermissionMode, ProfileId, ThreadId};

use crate::bots::{BotDecl, BotsConfig};
use crate::configure::Subject;
use crate::{ActivityViewer, Engine};

/// The declared bots, as a tree of reporting lines, with the server's limits
/// on what they do together.
pub(crate) struct Directory {
    bots: Vec<BotDecl>,
    broken: Vec<botd_domain::BotName>,
    tree: Tree,
    max_hops: Hops,
    held: Vec<AskStep>,
    permission_mode: PermissionMode,
    default_model: Option<(ProfileId, ModelSelection)>,
    config_dir: Option<PathBuf>,
}

/// How a bot may message another on its own: when its file says, only
/// about a task they share, or only as an answer.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Messaging {
    /// Only as an answer, or about a task handed between them.
    No,
    /// Also about a task they share: the bot's manager and the bots it
    /// oversees.
    AboutSharedTask,
    /// Whenever it likes: the other is named in its `talk_to`.
    Always,
}

/// What a bot may do with another, from the `[access]` table of the first.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reach {
    pub message: Messaging,
    pub hand_off: bool,
    pub escalate: bool,
    pub oversee: bool,
}

impl Reach {
    /// Whether it may do anything at all with the other bot.
    pub(crate) fn any(self) -> bool {
        self.message > Messaging::No || self.hand_off || self.escalate || self.oversee
    }
}

/// What a call to message a bot knows beyond the files: which of the ways to
/// message a bot that is not in `talk_to` it has.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Context {
    /// The bot that sent the message the caller is answering.
    pub replying_to: Option<BotId>,
    /// A task is named, and it was handed between the two bots.
    pub handed: bool,
    /// A task is named, and one of the two bots has it open.
    pub shares_task: bool,
}

impl Directory {
    /// The bots the files declare, and the ones whose files cannot be read
    /// now, as they were before `previous`: they keep their persona and
    /// their place in the tree, and none of the reach a file that is gone
    /// cannot say it still allows.
    pub(crate) fn new(config: &BotsConfig, previous: Option<&Self>) -> Self {
        let kept = previous
            .into_iter()
            .flat_map(|p| p.bots.iter())
            .filter(|d| {
                config.broken.contains(&d.name) && !config.declared.iter().any(|b| b.id == d.id)
            });
        let mut bots: Vec<BotDecl> = config
            .declared
            .iter()
            .cloned()
            .chain(kept.map(BotDecl::narrowed))
            .collect();
        // A file that cannot be read cannot say a loop it is in is cut, so
        // its old line is the one cut.
        let tree = tree_of(&bots);
        for bot in &mut bots {
            if tree.loop_of(bot.name.as_str()).is_some() && config.broken.contains(&bot.name) {
                bot.access.reports_to = ReportsTo::Person;
            }
        }
        Self {
            broken: config.broken.clone(),
            tree: tree_of(&bots),
            bots,
            max_hops: config.max_hops,
            held: config.held.clone(),
            permission_mode: config.permission_mode.unwrap_or(PermissionMode::FullAccess),
            default_model: config.default_model.clone(),
            config_dir: config.config_dir.clone(),
        }
    }

    /// No bots, and no step allowed.
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self::new(&BotsConfig::default(), None)
    }

    pub(crate) fn decl(&self, bot: BotId) -> Option<&BotDecl> {
        self.bots.iter().find(|b| b.id == bot)
    }

    pub(crate) fn named(&self, name: &str) -> Option<&BotDecl> {
        self.bots.iter().find(|b| b.name.as_str() == name)
    }

    pub(crate) fn all(&self) -> &[BotDecl] {
        &self.bots
    }

    /// How many steps between bots one action may cause.
    pub(crate) const fn max_hops(&self) -> Hops {
        self.max_hops
    }

    /// The mode a bot or preset with none of its own runs in.
    pub(crate) const fn default_permission_mode(&self) -> PermissionMode {
        self.permission_mode
    }

    /// The profile and model a thread with none of its own runs on, from
    /// `[threads] default_model`, when the server says.
    pub(crate) fn default_model(&self) -> Option<&(ProfileId, ModelSelection)> {
        self.default_model.as_ref()
    }

    /// The folder of the settings, when this server can write them.
    pub(crate) fn config_dir(&self) -> Option<&Path> {
        self.config_dir.as_deref()
    }

    /// Where the bot files are, when this server can write one.
    pub(crate) fn bots_dir(&self) -> Option<PathBuf> {
        self.config_dir().map(|dir| dir.join("bots"))
    }

    /// The folder of the settings with the souls of the declared bots, which
    /// a change is planned against, when this server can write them.
    pub(crate) fn folder(&self) -> Option<crate::configure::Folder> {
        let dir = self.config_dir()?;
        Some(crate::configure::Folder::new(
            dir,
            self.bots.iter().map(|b| {
                (
                    b.name.as_str().to_owned(),
                    b.soul.path().map(Path::to_owned),
                )
            }),
        ))
    }

    /// The bot `bot` reports to, when it reports to a declared one.
    pub(crate) fn manager_of(&self, bot: &BotDecl) -> Option<&BotDecl> {
        self.tree
            .manager_of(bot.name.as_str())
            .and_then(|name| self.named(name))
    }

    fn reports_of<'a>(&'a self, bot: &'a BotDecl) -> impl Iterator<Item = &'a BotDecl> {
        self.tree
            .reports_of(bot.name.as_str())
            .filter_map(|name| self.named(name))
    }

    /// Every bot below `bot`, at any depth.
    fn below(&self, bot: &BotDecl) -> BTreeSet<BotId> {
        self.tree
            .below(bot.name.as_str())
            .into_iter()
            .filter_map(|name| self.named(name))
            .map(|b| b.id)
            .collect()
    }

    /// The bots a list of names and groups means for `of`, never `of`
    /// itself. A name that is no bot means nobody.
    pub(crate) fn resolve(&self, of: &BotDecl, targets: &[Target]) -> BTreeSet<BotId> {
        let name = of.name.as_str();
        let mut found = BTreeSet::new();
        for target in targets {
            match target {
                Target::Group(group) => {
                    use botd_config::value::Group;
                    match group {
                        Group::Manager => found.extend(self.manager_of(of).map(|m| m.id)),
                        Group::Reports => found.extend(self.reports_of(of).map(|b| b.id)),
                        Group::Team => found.extend(self.below(of)),
                        Group::Peers => found.extend(
                            self.tree
                                .peers_of(name)
                                .filter_map(|peer| self.named(peer))
                                .map(|b| b.id),
                        ),
                        Group::All => found.extend(self.bots.iter().map(|b| b.id)),
                    }
                }
                Target::Bot(bot) => found.extend(self.named(bot.as_str()).map(|b| b.id)),
            }
        }
        found.remove(&of.id);
        found
    }

    /// The bots whose steps `of` may read, from its `oversee` key.
    pub(crate) fn overseen(&self, of: &BotDecl) -> BTreeSet<BotId> {
        match of.access.oversee {
            Oversee::None => BTreeSet::new(),
            Oversee::Reports => self.reports_of(of).map(|b| b.id).collect(),
            Oversee::Team => self.below(of),
        }
    }

    /// Resolve both halves of an identity. Duplicate IDs or names cannot
    /// authorize an internal delivery, even across a broken file reload.
    pub(crate) fn unique(&self, id: BotId) -> Option<&BotDecl> {
        let bot = self.decl(id)?;
        (self
            .bots
            .iter()
            .filter(|b| b.id == id || b.name == bot.name)
            .count()
            == 1)
            .then_some(bot)
    }

    /// Resolve only a healthy, live identity. Implicit bot IDs are derived
    /// from the file name (UUID version 5) and may be reused by its next occupant.
    pub(crate) fn stable_target(&self, id: BotId) -> Option<&BotDecl> {
        let uuid = id.as_uuid();
        let bot = self.unique(id)?;
        (uuid.get_variant() == uuid::Variant::RFC4122
            && matches!(uuid.get_version_num(), 4 | 7)
            && !self.broken.contains(&bot.name))
        .then_some(bot)
    }

    pub(crate) fn memory_agent(
        &self,
        id: BotId,
        name: &botd_domain::BotName,
    ) -> Option<botd_domain::BotName> {
        if &self.stable_target(id)?.name != name {
            return None;
        }
        let uuid = id.as_uuid();
        botd_domain::BotName::new(&format!("bot-{uuid}")).ok()
    }

    /// A fallback declaration from a broken file is not a live peer grant.
    pub(crate) fn peer_target(&self, id: BotId, name: &str) -> bool {
        self.unique(id).is_some_and(|bot| {
            !bot.internal() && bot.name.as_str() == name && !self.broken.contains(&bot.name)
        })
    }

    pub(crate) fn human_target(&self, id: BotId) -> bool {
        self.unique(id).is_some_and(|b| !b.internal())
    }

    /// The receiving file admits a specific local identity. The sender's
    /// own file must independently name this destination without expansion.
    fn individual(&self, from: BotId, to: &BotDecl) -> bool {
        from != to.id
            && to.internal_senders.contains(&from)
            && self.unique(from).is_some_and(|sender| {
                sender
                    .access
                    .talk_to
                    .iter()
                    .any(|t| matches!(t, Target::Bot(name) if name.as_str() == to.name.as_str()))
            })
    }

    pub(crate) fn admits(&self, from: BotId, to: BotId) -> bool {
        self.unique(to)
            .is_some_and(|target| !target.internal() || self.individual(from, target))
    }

    pub(crate) fn authenticated_sender(
        &self,
        from: BotId,
        identity: &botd_domain::Identity,
        origin: &botd_domain::Origin,
    ) -> bool {
        matches!(origin.via(), botd_domain::Via::Tool)
            && self
                .unique(from)
                .is_some_and(|sender| identity.bot(&sender.name).as_ref() == Ok(origin.author()))
    }

    /// What `of` may do with `other`, from the `[access]` table of `of`.
    pub(crate) fn reach(&self, of: &BotDecl, other: &BotDecl) -> Reach {
        if other.internal() && !self.admits(of.id, other.id) {
            return Reach {
                message: Messaging::No,
                hand_off: false,
                escalate: false,
                oversee: false,
            };
        }
        let manager = self.manager_of(of).is_some_and(|m| m.id == other.id);
        let oversee = self.overseen(of).contains(&other.id);
        let message = if self.resolve(of, &of.access.talk_to).contains(&other.id) {
            Messaging::Always
        } else if (manager && of.access.escalate) || oversee {
            Messaging::AboutSharedTask
        } else {
            Messaging::No
        };
        Reach {
            message,
            hand_off: self.resolve(of, &of.access.delegate_to).contains(&other.id),
            escalate: manager && of.access.escalate,
            oversee,
        }
    }

    /// Whether `from` may message `to`: when its file lets it, as an answer
    /// to a message from `to`, about a task handed between them, or about a
    /// task they share when `to` is its manager or a bot it oversees.
    pub(crate) fn may_message(&self, from: &BotDecl, to: &BotDecl, context: Context) -> bool {
        if to.internal() {
            return self.admits(from.id, to.id);
        }
        let message = self.reach(from, to).message;
        message == Messaging::Always
            || context.replying_to == Some(to.id)
            || context.handed
            || (message == Messaging::AboutSharedTask && context.shares_task)
    }

    /// Whether the steps of `bot` wait for the person at `step`: its own
    /// `ask_before`, what `[threads]` holds for every bot, and the file of a
    /// new bot when `create_bots` is `ask`.
    pub(crate) fn holds(&self, bot: &BotDecl, step: AskStep) -> bool {
        bot.access.ask_before.contains(&step)
            || self.held.contains(&step)
            || (step == AskStep::CreateBot && bot.access.create_bots == CreateBots::Ask)
    }
}

impl Directory {
    /// Why `of` may not configure `subject`, naming the key that would allow
    /// it, or `Ok`. A bot reaches its own files with `self`, the files of
    /// other bots by their names or by groups, and the settings with
    /// `settings`. Nothing is reached by default. A bot the caller does not
    /// reach is told the same whether it exists or not.
    pub(crate) fn configure_reach(&self, of: &BotDecl, subject: Subject<'_>) -> Result<(), String> {
        let listed = &of.access.configure;
        match subject {
            Subject::Settings => listed
                .contains(&ConfigureTarget::Settings)
                .then_some(())
                .ok_or_else(|| {
                    "Your `configure` does not include `settings`. Ask the person to add it to \
                 `configure` in your `[access]` table."
                        .to_owned()
                }),
            Subject::Bot(name) if name == of.name.as_str() => listed
                .contains(&ConfigureTarget::Own)
                .then_some(())
                .ok_or_else(|| {
                    "Your `configure` does not include `self`. Ask the person to add it to \
                     `configure` in your `[access]` table."
                        .to_owned()
                }),
            Subject::Bot(name) => {
                let named: Vec<Target> = listed
                    .iter()
                    .filter_map(|entry| match entry {
                        ConfigureTarget::Group(group) => Some(Target::Group(*group)),
                        ConfigureTarget::Bot(name) => Some(Target::Bot(name.clone())),
                        ConfigureTarget::Own | ConfigureTarget::Settings => None,
                    })
                    .collect();
                let reached = self
                    .named(name)
                    .is_some_and(|bot| self.resolve(of, &named).contains(&bot.id));
                reached.then_some(()).ok_or_else(|| {
                    format!(
                        "Your `configure` does not reach `{name}`. Ask the person to add `{name}`, \
                         or a group that holds it, to `configure` in your `[access]` table."
                    )
                })
            }
        }
    }

    /// Why `maker` may not give a bot the `[access]` table `new` where it had
    /// `old`, or `Ok`. `old` is `None` for a bot that is being made, which has
    /// nothing yet. A bot never gives any bot, itself included, more access
    /// than it has: a key the change widens must be within the maker's own,
    /// and a key the change leaves as it was is not looked at. A group would
    /// mean other bots for the target than for its maker, so only names are
    /// taken. `target` is the bot whose table it is, when it exists: its
    /// `reports_to` may not make a loop.
    ///
    /// Every key of the table is read below, by name, so a key added to it
    /// does not compile until it is decided here.
    pub(crate) fn check_access(
        &self,
        maker: &BotDecl,
        target: Option<&BotDecl>,
        old: Option<&Access>,
        new: &Access,
    ) -> Result<(), String> {
        let Access {
            reports_to,
            talk_to,
            delegate_to,
            escalate,
            oversee,
            sessions,
            create_bots,
            configure,
            soul,
            ask_before,
        } = new;
        if old.is_none_or(|old| old.reports_to != *reports_to) {
            self.moved_up(maker, target, reports_to)?;
        }
        self.added_names(maker, old, talk_to, delegate_to)?;
        if *escalate && !old.is_some_and(|o| o.escalate) && !maker.access.escalate {
            return Err("`escalate` would be on, and yours is off".to_owned());
        }
        let wider = |key: &str, widened: bool, within: bool| {
            (widened && !within).then(|| format!("`{key}` would be wider than yours"))
        };
        if let Some(why) = wider(
            "oversee",
            *oversee > old.map_or(Oversee::None, |o| o.oversee),
            *oversee <= maker.access.oversee,
        )
        .or_else(|| {
            wider(
                "sessions",
                *sessions > old.map_or(Sessions::None, |o| o.sessions),
                *sessions <= maker.access.sessions,
            )
        })
        .or_else(|| {
            wider(
                "create_bots",
                *create_bots > old.map_or(CreateBots::No, |o| o.create_bots),
                *create_bots <= maker.access.create_bots,
            )
        })
        .or_else(|| {
            wider(
                "soul",
                *soul > old.map_or(SoulPolicy::Locked, |o| o.soul),
                *soul <= maker.access.soul,
            )
        }) {
            return Err(why);
        }
        for added in configure
            .iter()
            .filter(|c| !old.is_some_and(|o| o.configure.contains(c)))
        {
            if !self.configure_covers(maker, added) {
                return Err(format!(
                    "`configure` gains `{}`, which yours does not reach",
                    added.as_str()
                ));
            }
        }
        if let Some(dropped) = maker.access.ask_before.iter().find(|step| {
            old.is_none_or(|o| o.ask_before.contains(step)) && !ask_before.contains(step)
        }) {
            return Err(format!(
                "`ask_before` would drop `{}`, which yours holds for approval",
                dropped.as_str()
            ));
        }
        Ok(())
    }

    /// Why `talk_to` or `delegate_to` gains a name or a group its maker does
    /// not reach that way, or `Ok`.
    fn added_names(
        &self,
        maker: &BotDecl,
        old: Option<&Access>,
        talk_to: &[Target],
        delegate_to: &[Target],
    ) -> Result<(), String> {
        for (key, now, was, mine) in [
            (
                "talk_to",
                talk_to,
                old.map(|o| &o.talk_to),
                self.resolve(maker, &maker.access.talk_to),
            ),
            (
                "delegate_to",
                delegate_to,
                old.map(|o| &o.delegate_to),
                self.resolve(maker, &maker.access.delegate_to),
            ),
        ] {
            for added in now.iter().filter(|t| !was.is_some_and(|w| w.contains(t))) {
                match added {
                    Target::Group(group) => {
                        return Err(format!(
                            "`{key}` gains the group `{}`: name the bots, because a group would \
                             mean other bots than the ones you reach",
                            group.as_str()
                        ));
                    }
                    Target::Bot(bot) => {
                        if !self
                            .named(bot.as_str())
                            .is_some_and(|b| mine.contains(&b.id))
                        {
                            return Err(format!(
                                "`{key}` gains `{}`, which you do not reach that way",
                                bot.as_str()
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Why `target` has more reach than `maker`, or `None` when its access
    /// and its permission mode are both within the maker's. What `maker`
    /// writes into the file of such a bot, its instructions or its model,
    /// steers more than `maker` may do itself, so it waits for the person.
    pub(crate) fn outranks(&self, maker: &BotDecl, target: &BotDecl) -> Option<String> {
        if let Err(why) = self.check_access(maker, Some(target), None, &target.access) {
            return Some(format!(
                "`{}` has more access than you do: {why}",
                target.name.as_str()
            ));
        }
        (target.permission_mode > maker.permission_mode).then(|| {
            format!(
                "`{}` runs in {} mode, which is wider than your {}",
                target.name.as_str(),
                target.permission_mode,
                maker.permission_mode
            )
        })
    }

    /// Why a `reports_to` of `manager` would put the bot somewhere `maker`
    /// may not: at the top, outside the maker's own tree, or in a loop.
    fn moved_up(
        &self,
        maker: &BotDecl,
        target: Option<&BotDecl>,
        manager: &ReportsTo,
    ) -> Result<(), String> {
        let ReportsTo::Bot(manager) = manager else {
            return Err(
                "`reports_to` would be empty, which puts the bot at the top: only the person \
                 does that"
                    .to_owned(),
            );
        };
        if !self.is_below_or_is(maker, manager.as_str()) {
            return Err(format!(
                "`reports_to` names `{}`, which is neither you nor a bot below you",
                manager.as_str()
            ));
        }
        if let Some(target) = target
            && self.reports_loop(target, manager.as_str())
        {
            return Err(format!(
                "`reports_to` would make a loop: `{}` is below `{}`",
                manager.as_str(),
                target.name.as_str()
            ));
        }
        Ok(())
    }

    /// Whether `name` is `maker` or a bot below it.
    pub(crate) fn is_below_or_is(&self, maker: &BotDecl, name: &str) -> bool {
        name == maker.name.as_str()
            || self
                .named(name)
                .is_some_and(|bot| self.below(maker).contains(&bot.id))
    }

    /// Whether the files `maker` may configure include what `entry` says a
    /// bot may configure. A group is never granted, since it would mean other
    /// bots for the target than for its maker.
    fn configure_covers(&self, maker: &BotDecl, entry: &ConfigureTarget) -> bool {
        match entry {
            ConfigureTarget::Settings => maker.access.configure.contains(entry),
            // The target's own files: the maker is changing them already.
            ConfigureTarget::Own => true,
            ConfigureTarget::Group(_) => false,
            ConfigureTarget::Bot(name) => self
                .configure_reach(maker, Subject::Bot(name.as_str()))
                .is_ok(),
        }
    }

    /// Whether `target` reporting to `manager` would make a loop.
    fn reports_loop(&self, target: &BotDecl, manager: &str) -> bool {
        let changed = Tree::new(self.bots.iter().map(|b| {
            let manager_of = if b.id == target.id {
                Some(manager)
            } else {
                b.access.reports_to.bot().map(Name::as_str)
            };
            (b.name.as_str(), manager_of)
        }));
        changed.loop_of(target.name.as_str()).is_some()
    }
}

/// Each bot and the bot above it, by name.
fn tree_of(bots: &[BotDecl]) -> Tree {
    Tree::new(
        bots.iter()
            .map(|b| (b.name.as_str(), b.access.reports_to.bot().map(Name::as_str))),
    )
}

impl Engine {
    /// Who the agent of `thread` reads the activity log as. The standing
    /// thread of a bot whose `oversee` names bots reads as the bot: its own
    /// steps and the steps of the bots it oversees. Every other thread reads
    /// its own session, and so does a thread the engine cannot place, which
    /// is the narrower of the two.
    pub async fn activity_viewer(&self, thread: ThreadId) -> ActivityViewer {
        let own = ActivityViewer::Session(thread);
        let found = self
            .read(move |r| {
                let Some(bot) = r.thread(thread)?.and_then(|view| view.bot) else {
                    return Ok(None);
                };
                let state: BotStream = r.load(bot)?;
                let standing = state.bot().and_then(|b| b.standing()).map(|s| s.thread);
                Ok((standing == Some(thread)).then_some(bot))
            })
            .await;
        let Ok(Some(bot)) = found else {
            return own;
        };
        let directory = self.directory();
        let Some(decl) = directory.decl(bot) else {
            return own;
        };
        let oversees: Vec<String> = directory
            .overseen(decl)
            .iter()
            .map(ToString::to_string)
            .collect();
        if oversees.is_empty() {
            return own;
        }
        ActivityViewer::Bot {
            bot: bot.to_string(),
            oversees,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use botd_config::BotDocument;

    use super::*;

    fn access(table: &str) -> Access {
        BotDocument::parse(
            Path::new("x.toml"),
            &format!("instructions = \"x\"\n{table}"),
        )
        .unwrap_or_else(|e| panic!("{table}: {e:?}"))
        .access
    }

    fn bot(name: &str, table: &str) -> BotDecl {
        let mut bot = BotDecl::for_tests(name);
        bot.access = access(table);
        bot
    }

    fn directory(bots: &[&BotDecl]) -> Directory {
        let config = BotsConfig {
            declared: bots.iter().map(|b| (*b).clone()).collect(),
            ..BotsConfig::default()
        };
        Directory::new(&config, None)
    }

    #[test]
    fn internal_grants_require_a_unique_local_tool_identity() {
        use botd_domain::{DaemonName, Identity};
        let alice = bot("alice", "[access]\ntalk_to=['bob']");
        let mut bob = bot("bob", "");
        bob.contact = botd_config::value::ContactMode::Internal;
        bob.internal_senders = vec![alice.id];
        let local = Identity::new(DaemonName::new("home").unwrap(), "owner");
        let away = Identity::new(DaemonName::new("office").unwrap(), "owner");
        let tool = |server: &Identity| server.tool_origin(server.bot(&alice.name).unwrap(), &[]);
        let d = directory(&[&alice, &bob]);
        assert!(d.authenticated_sender(alice.id, &local, &tool(&local)));
        assert!(!d.authenticated_sender(alice.id, &local, &tool(&away)));
        assert!(!d.authenticated_sender(alice.id, &local, &local.local_origin()));
        assert!(!d.authenticated_sender(bob.id, &local, &tool(&local)));
        assert!(!d.admits(BotId::from_u128(999), bob.id));
        let mut replacement = alice.clone();
        replacement.id = BotId::from_u128(888);
        assert!(!directory(&[&replacement, &bob]).admits(replacement.id, bob.id));
        assert!(!directory(&[&replacement, &alice, &bob]).admits(alice.id, bob.id));
        let mut other = bot("other", "");
        other.id = alice.id;
        assert!(!directory(&[&other, &alice, &bob]).admits(alice.id, bob.id));
    }

    /// `boss` reports to the person, `mid` to boss, `low` to mid.
    fn tree() -> (Directory, BotDecl, BotDecl, BotDecl) {
        let boss = bot(
            "boss",
            "[access]\ntalk_to = [\"mid\", \"low\"]\nescalate = false\noversee = \"team\"\nask_before = [\"configure\"]\nconfigure = [\"self\", \"mid\", \"low\"]\nsoul = \"ask\"\n",
        );
        let mid = bot("mid", "[access]\nreports_to = \"boss\"\n");
        let low = bot("low", "[access]\nreports_to = \"mid\"\n");
        (directory(&[&boss, &mid, &low]), boss, mid, low)
    }

    fn check(old: Option<&str>, new: &str, target: Option<&str>) -> Result<(), String> {
        let (directory, boss, ..) = tree();
        let target = target.and_then(|name| directory.named(name));
        directory.check_access(&boss, target, old.map(access).as_ref(), &access(new))
    }

    #[test]
    fn a_bot_may_move_another_only_under_itself_or_a_bot_below_it() {
        let to = |manager: &str| format!("[access]\nreports_to = \"{manager}\"\n");
        // Under the maker, or under a bot below it, from anywhere.
        let old = Some("[access]\nreports_to = \"mid\"\n");
        assert_eq!(check(old, &to("boss"), Some("low")), Ok(()));
        // Not to the top, and not outside the maker's tree.
        let up = check(old, "", Some("low")).unwrap_err();
        assert!(up.contains("at the top"), "{up}");
        let out = check(old, &to("stranger"), Some("low")).unwrap_err();
        assert!(out.contains("neither you nor a bot below you"), "{out}");
        // Not into a loop: `boss` reporting to `low` is below `boss`.
        let (directory, boss, _, _) = tree();
        let mut mid = directory.named("mid").unwrap().clone();
        mid.access = access("[access]\nreports_to = \"boss\"\n");
        let looped = directory
            .check_access(
                &boss,
                Some(&mid),
                Some(&mid.access),
                &access("[access]\nreports_to = \"low\"\n"),
            )
            .unwrap_err();
        assert!(looped.contains("loop"), "{looped}");
    }

    #[test]
    fn a_group_is_never_added_and_a_name_only_when_the_maker_reaches_it() {
        let old = Some("[access]\n");
        let group = check(old, "[access]\ntalk_to = [\"team\"]\n", None).unwrap_err();
        assert!(group.contains("name the bots"), "{group}");
        assert_eq!(check(old, "[access]\ntalk_to = [\"mid\"]\n", None), Ok(()));
        let far = check(old, "[access]\ndelegate_to = [\"mid\"]\n", None).unwrap_err();
        assert!(far.contains("do not reach"), "{far}");
        // What was already there is not looked at.
        let kept = Some("[access]\ntalk_to = [\"team\"]\n");
        assert_eq!(
            check(kept, "[access]\ntalk_to = [\"team\"]\n", None),
            Ok(())
        );
    }

    #[test]
    fn a_key_wider_than_the_makers_is_refused_and_a_narrower_one_is_not() {
        let old = Some("[access]\nescalate = false\n");
        assert!(
            check(old, "[access]\nescalate = true\n", None)
                .unwrap_err()
                .contains("escalate")
        );
        assert_eq!(
            check(
                old,
                "[access]\nescalate = false\noversee = \"team\"\n",
                None
            ),
            Ok(())
        );
        let narrow = Some("[access]\noversee = \"team\"\ncreate_bots = \"yes\"\n");
        assert_eq!(
            check(narrow, "[access]\noversee = \"reports\"\n", None),
            Ok(())
        );
        assert!(
            check(
                Some("[access]\n"),
                "[access]\ncreate_bots = \"ask\"\n",
                None
            )
            .unwrap_err()
            .contains("create_bots")
        );
        assert!(
            check(
                Some("[access]\nsoul = \"ask\"\n"),
                "[access]\nsoul = \"tell\"\n",
                None
            )
            .unwrap_err()
            .contains("soul")
        );
    }

    #[test]
    fn a_gate_the_maker_holds_is_never_dropped() {
        let held = "[access]\nask_before = [\"configure\"]\n";
        let dropped = check(Some(held), "[access]\n", None).unwrap_err();
        assert!(dropped.contains("ask_before"), "{dropped}");
        assert_eq!(check(Some(held), held, None), Ok(()));
        // A gate the file never held is not one it drops.
        assert_eq!(check(Some("[access]\n"), "[access]\n", None), Ok(()));
    }

    #[test]
    fn configure_is_passed_on_only_as_far_as_the_maker_reaches() {
        let old = Some("[access]\n");
        assert_eq!(
            check(old, "[access]\nconfigure = [\"self\"]\n", None),
            Ok(())
        );
        assert_eq!(
            check(old, "[access]\nconfigure = [\"mid\"]\n", None),
            Ok(())
        );
        for table in [
            "[access]\nconfigure = [\"settings\"]\n",
            "[access]\nconfigure = [\"team\"]\n",
            "[access]\nconfigure = [\"stranger\"]\n",
        ] {
            assert!(check(old, table, None).is_err(), "{table}");
        }
    }

    #[test]
    fn a_new_bot_is_held_to_the_same_rules_with_nothing_before_it() {
        let (directory, boss, ..) = tree();
        let made = |table: &str| directory.check_access(&boss, None, None, &access(table));
        assert_eq!(
            made(
                "[access]\nreports_to = \"boss\"\nask_before = [\"configure\"]\nescalate = false\n"
            ),
            Ok(())
        );
        assert!(
            made("[access]\nreports_to = \"boss\"\nescalate = false\n")
                .unwrap_err()
                .contains("ask_before")
        );
        assert!(
            made("[access]\nask_before = [\"configure\"]\n")
                .unwrap_err()
                .contains("at the top")
        );
        assert!(
            made(
                "[access]\nreports_to = \"boss\"\nask_before = [\"configure\"]\nescalate = true\n"
            )
            .unwrap_err()
            .contains("escalate")
        );
    }

    #[test]
    fn configure_reaches_the_files_the_list_names_and_tells_no_more_about_the_rest() {
        let (directory, boss, ..) = tree();
        assert!(
            directory
                .configure_reach(&boss, Subject::Bot("boss"))
                .is_ok()
        );
        assert!(
            directory
                .configure_reach(&boss, Subject::Bot("mid"))
                .is_ok()
        );
        assert!(directory.configure_reach(&boss, Subject::Settings).is_err());
        let unreached = directory
            .configure_reach(&boss, Subject::Bot("ghost"))
            .unwrap_err();
        let no_one = directory
            .configure_reach(&bot("x", "[access]\n"), Subject::Bot("mid"))
            .unwrap_err();
        assert!(unreached.contains("does not reach `ghost`"), "{unreached}");
        assert!(no_one.contains("does not reach `mid`"), "{no_one}");
    }
}

#[cfg(test)]
mod memory_tests;
