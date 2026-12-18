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
use botd_config::value::{AskStep, CreateBots, Name, Oversee, ReportsTo, Target};
use botd_domain::{BotId, BotStream, Hops, ThreadId};

use crate::bots::{BotDecl, BotsConfig};
use crate::{ActivityViewer, Engine};

/// The declared bots, as a tree of reporting lines, with the server's limits
/// on what they do together.
pub(crate) struct Directory {
    bots: Vec<BotDecl>,
    tree: Tree,
    max_hops: Hops,
    held: Vec<AskStep>,
    dir: Option<PathBuf>,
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
            tree: tree_of(&bots),
            bots,
            max_hops: config.max_hops,
            held: config.held.clone(),
            dir: config.dir.clone(),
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

    /// Where the bot files are, when this server can write one.
    pub(crate) fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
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

    /// What `of` may do with `other`, from the `[access]` table of `of`.
    pub(crate) fn reach(&self, of: &BotDecl, other: &BotDecl) -> Reach {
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

    /// Why a bot with the access `made` may not be written by `maker`, or
    /// `Ok`. A new bot never outranks its maker: it reports to the maker or
    /// to a bot below it, reaches by name only the bots its maker reaches
    /// the same way, and has no key set wider than the maker's. A group
    /// would mean other bots for the new bot than for its maker, so only
    /// names are taken. Both are read as the files declare them, which is
    /// what the new file is compared with.
    pub(crate) fn within(&self, maker: &BotDecl, made: &Access) -> Result<(), String> {
        if let ReportsTo::Bot(manager) = &made.reports_to
            && manager.as_str() != maker.name.as_str()
            && !self
                .named(manager.as_str())
                .is_some_and(|m| self.below(maker).contains(&m.id))
        {
            return Err(format!(
                "`reports_to` names `{manager}`, which is neither you nor a bot below you",
                manager = manager.as_str()
            ));
        }
        for (key, asked, mine) in [
            (
                "talk_to",
                &made.talk_to,
                self.resolve(maker, &maker.access.talk_to),
            ),
            (
                "delegate_to",
                &made.delegate_to,
                self.resolve(maker, &maker.access.delegate_to),
            ),
        ] {
            for target in asked {
                match target {
                    Target::Group(group) => {
                        return Err(format!(
                            "`{key}` names the group `{}`: name the bots, because a group would mean other bots for the new one",
                            group.as_str()
                        ));
                    }
                    Target::Bot(bot) => {
                        if !self
                            .named(bot.as_str())
                            .is_some_and(|b| mine.contains(&b.id))
                        {
                            return Err(format!(
                                "`{key}` names `{}`, which you do not reach that way",
                                bot.as_str()
                            ));
                        }
                    }
                }
            }
        }
        if made.escalate && !maker.access.escalate {
            return Err("`escalate` is on, and yours is off".to_owned());
        }
        if made.oversee > maker.access.oversee {
            return Err("`oversee` is wider than yours".to_owned());
        }
        if made.create_bots > maker.access.create_bots {
            return Err("`create_bots` is wider than yours".to_owned());
        }
        if let Some(dropped) = maker
            .access
            .ask_before
            .iter()
            .find(|step| !made.ask_before.contains(step))
        {
            return Err(format!(
                "`ask_before` leaves out `{}`, which yours holds for approval",
                dropped.as_str()
            ));
        }
        Ok(())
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
