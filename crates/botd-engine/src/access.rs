//! Who may reach whom: the bot files read as a tree.
//!
//! A bot's `[access]` table names the bot it reports to and the bots it may
//! message and hand tasks to, by name or by group. A [`Directory`] is made
//! from the declared bots at the moment a request arrives, so an edit to a
//! file applies to the bot's next request, and answers the questions the
//! tools ask: which bots does this list name, who is its manager, whom does
//! it oversee. Nothing here changes anything.

use std::collections::BTreeSet;

use botd_config::schema::Access;
use botd_config::value::{CreateBots, Oversee, Target};
use botd_domain::{BotId, BotStream, ThreadId};

use crate::bots::BotDecl;
use crate::{ActivityViewer, Engine};

/// The declared bots, as a tree of reporting lines.
pub(crate) struct Directory {
    bots: Vec<BotDecl>,
}

impl Directory {
    pub(crate) fn new(bots: Vec<BotDecl>) -> Self {
        Self { bots }
    }

    pub(crate) fn named(&self, name: &str) -> Option<&BotDecl> {
        self.bots.iter().find(|b| b.name.as_str() == name)
    }

    /// The bot `bot` reports to, when it reports to a declared one.
    pub(crate) fn manager_of(&self, bot: &BotDecl) -> Option<&BotDecl> {
        let name = bot.access.reports_to.as_str();
        (!name.is_empty()).then(|| self.named(name)).flatten()
    }

    fn reports_of<'a>(&'a self, bot: &'a BotDecl) -> impl Iterator<Item = &'a BotDecl> {
        self.bots
            .iter()
            .filter(|b| b.access.reports_to.as_str() == bot.name.as_str())
    }

    /// Every bot below `bot`, at any depth. A reporting loop is cut where it
    /// returns, so a bad file never makes this run for ever.
    pub(crate) fn below(&self, bot: &BotDecl) -> BTreeSet<BotId> {
        let mut found = BTreeSet::new();
        let mut frontier = vec![bot];
        while let Some(at) = frontier.pop() {
            for report in self.reports_of(at) {
                if report.id != bot.id && found.insert(report.id) {
                    frontier.push(report);
                }
            }
        }
        found
    }

    /// The bots a list of names and groups means for `of`, never `of`
    /// itself. A name that is no bot means nobody.
    pub(crate) fn resolve(&self, of: &BotDecl, targets: &[Target]) -> BTreeSet<BotId> {
        let mut found = BTreeSet::new();
        for target in targets {
            match target.as_str() {
                "manager" => found.extend(self.manager_of(of).map(|m| m.id)),
                "reports" => found.extend(self.reports_of(of).map(|b| b.id)),
                "team" => found.extend(self.below(of)),
                "peers" => found.extend(
                    self.bots
                        .iter()
                        .filter(|b| b.access.reports_to == of.access.reports_to)
                        .map(|b| b.id),
                ),
                "all" => found.extend(self.bots.iter().map(|b| b.id)),
                name => found.extend(self.named(name).map(|b| b.id)),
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

    /// The bots `of` may message on its own.
    pub(crate) fn talks_to(&self, of: &BotDecl) -> BTreeSet<BotId> {
        self.resolve(of, &of.access.talk_to)
    }

    /// The bots `of` may hand a task to.
    pub(crate) fn delegates_to(&self, of: &BotDecl) -> BTreeSet<BotId> {
        self.resolve(of, &of.access.delegate_to)
    }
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
        let Some(decl) = self.shared.bots.decl(bot) else {
            return own;
        };
        let oversees: Vec<String> = Directory::new(self.shared.bots.all())
            .overseen(&decl)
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

/// Why a bot with the access `made` may not be written by `maker`, or
/// `Ok`. A new bot never outranks its maker: it reports to the maker or to a
/// bot below it, reaches by name only the bots its maker reaches the same
/// way, and has no key set wider than the maker's. A group would mean other
/// bots for the new bot than for its maker, so only names are taken.
pub(crate) fn within(directory: &Directory, maker: &BotDecl, made: &Access) -> Result<(), String> {
    let manager = made.reports_to.as_str();
    if !manager.is_empty() && manager != maker.name.as_str() {
        let below = directory.below(maker);
        if !directory
            .named(manager)
            .is_some_and(|m| below.contains(&m.id))
        {
            return Err(format!(
                "`reports_to` names `{manager}`, which is neither you nor a bot below you"
            ));
        }
    }
    for (key, asked, mine) in [
        ("talk_to", &made.talk_to, directory.talks_to(maker)),
        (
            "delegate_to",
            &made.delegate_to,
            directory.delegates_to(maker),
        ),
    ] {
        for target in asked {
            if botd_config::bots::GROUPS.contains(&target.as_str()) {
                return Err(format!(
                    "`{key}` names the group `{}`: name the bots, because a group would mean other bots for the new one",
                    target.as_str()
                ));
            }
            if !directory
                .named(target.as_str())
                .is_some_and(|b| mine.contains(&b.id))
            {
                return Err(format!(
                    "`{key}` names `{}`, which you do not reach that way",
                    target.as_str()
                ));
            }
        }
    }
    if made.escalate && !maker.access.escalate {
        return Err("`escalate` is on, and yours is off".to_owned());
    }
    if rank_oversee(made.oversee) > rank_oversee(maker.access.oversee) {
        return Err("`oversee` is wider than yours".to_owned());
    }
    if made.sessions.as_str() != "none" && maker.access.sessions.as_str() == "none"
        || made.sessions.as_str() == "manage" && maker.access.sessions.as_str() != "manage"
    {
        return Err("`sessions` is wider than yours".to_owned());
    }
    if rank_create(made.create_bots) > rank_create(maker.access.create_bots) {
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

const fn rank_oversee(oversee: Oversee) -> u8 {
    match oversee {
        Oversee::None => 0,
        Oversee::Reports => 1,
        Oversee::Team => 2,
    }
}

const fn rank_create(create: CreateBots) -> u8 {
    match create {
        CreateBots::No => 0,
        CreateBots::Ask => 1,
        CreateBots::Yes => 2,
    }
}
