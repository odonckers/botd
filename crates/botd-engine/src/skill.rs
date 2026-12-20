//! The botd skill: what an agent that botd runs is taught about botd.
//!
//! It is built from the bot's declaration each time a session opens, so it
//! says what the bot may do when the session opens: a change to the bot's
//! file applies from the next session. It points at `botd help --agent` for
//! the commands and for how access works, which the CLI generates, and so it
//! never lists commands or states the rules itself.

use std::fmt::Write as _;

use botd_config::schema::Access;
use botd_config::value::Sessions;
use botd_harness::Skill;

use crate::bots::BotDecl;

/// The skill's name.
const NAME: &str = "botd";

/// The botd skill for a thread of `bot`, or for a plain session. A worker
/// of a bot changes no settings, so its skill says so and nothing else.
pub(crate) fn botd(bot: Option<&BotDecl>, worker: bool) -> Skill {
    let mut body = String::from(INTRO);
    match bot {
        Some(bot) if worker => {
            let _ = write!(
                body,
                "\n## You\n\nYou are a worker of the bot `{}`. You cannot change botd's \
                 settings: say in your last message what should change, and the bot decides.\n",
                bot.name
            );
        }
        Some(bot) => {
            let _ = write!(
                body,
                "\n## You\n\nYou are the bot `{}`. {}\n\n{}",
                bot.name,
                bot.description,
                reach(&bot.access)
            );
        }
        None => body.push_str(
            "\n## You\n\nYou run as a plain session: no bot, so no `[access]`. \
             You cannot change botd's settings.\n",
        ),
    }
    if !worker {
        body.push_str(OUTRO);
    }
    Skill {
        name: NAME.to_owned(),
        description: "How to use the `botd` command to work with botd and, if your access allows, \
                      change its settings. Use it when asked about botd, bots, tasks or botd's configuration."
            .to_owned(),
        body,
    }
}

const INTRO: &str = "# botd\n\n\
botd is the daemon that runs you, and `botd` is also its command line. Run `botd help --agent` first: it \
prints every command, generated from the program, so it is always current.\n\n\
Every `botd` call you make from your shell is checked against your bot's `[access]` \
table before it runs. A refusal names the key that would allow it. Do not look for a way \
around a refusal; ask the person.\n";

const OUTRO: &str = "\n## Changing settings\n\n\
`botd config set`, `botd config unset` and `botd soul edit` change botd's files. What waits for \
the person's yes, and what you may never change, is in `botd help --agent`. Every change you \
make is in `botd log` with its diff and your name. Never edit botd's files with a shell \
command: `botd config` checks the change against your access, and a file written by hand \
goes round that check, which is not what the person allowed.\n";

/// What the bot's access allows, in words.
fn reach(access: &Access) -> String {
    let mut lines = Vec::new();
    let configure = access
        .configure
        .iter()
        .map(|target| target.as_str().to_owned())
        .collect::<Vec<_>>();
    if configure.is_empty() {
        lines.push("You may not change any settings (`configure` is empty).".to_owned());
    } else {
        lines.push(format!(
            "You may change settings through `botd` for: {}.",
            configure.join(", ")
        ));
        lines.push(format!(
            "A soul you may change is `{}` for the bot whose soul it is.",
            access.soul.as_str()
        ));
    }
    match access.sessions {
        Sessions::None => {
            lines.push("You may not open sessions (`sessions` is `none`).".to_owned());
        }
        Sessions::Start => lines.push("You may open plain sessions with `botd new`.".to_owned()),
        Sessions::Manage => lines.push(
            "You may open plain sessions with `botd new` and list them all with `botd sessions`."
                .to_owned(),
        ),
    }
    if !access.ask_before.is_empty() {
        let steps = access
            .ask_before
            .iter()
            .map(|step| step.as_str())
            .collect::<Vec<_>>();
        lines.push(format!(
            "These steps wait for the person's yes: {}.",
            steps.join(", ")
        ));
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_session_is_told_it_cannot_configure() {
        let skill = botd(None, false);
        assert_eq!(skill.name, "botd");
        assert!(skill.body.contains("botd help --agent"));
        assert!(skill.body.contains("cannot change botd's settings"));
    }

    #[test]
    fn the_skill_never_lists_commands() {
        assert!(!botd(None, false).body.contains("botd new"));
    }

    #[test]
    fn a_worker_is_told_it_cannot_change_settings_and_gets_no_how_to() {
        let bot = crate::bots::BotDecl::for_tests("scout");
        let skill = botd(Some(&bot), true);
        assert!(skill.body.contains("worker of the bot `scout`"));
        assert!(skill.body.contains("cannot change botd's settings"));
        assert!(!skill.body.contains("botd config set"));
        let own = botd(Some(&bot), false);
        assert!(own.body.contains("botd config set"));
        assert!(
            !own.body.contains("always waits"),
            "the rules are said once"
        );
    }
}
