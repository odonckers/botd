//! The botd skill: what an agent that botd runs is taught about botd.
//!
//! It is built from the bot's declaration each time a session opens, so it
//! says what the bot may do now. It points at `bot help --agent` for the
//! commands, which the CLI generates, and so it never lists them itself.

use std::fmt::Write as _;

use botd_config::schema::Access;
use botd_provider::Skill;

use crate::bots::BotDecl;

/// The skill's name.
const NAME: &str = "botd";

/// The botd skill for a thread of `bot`, or for a plain session.
pub(crate) fn botd(bot: Option<&BotDecl>) -> Skill {
    let mut body = String::from(INTRO);
    match bot {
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
    body.push_str(OUTRO);
    Skill {
        name: NAME.to_owned(),
        description: "How to use the `bot` command to work with botd and, if your access allows, \
                      change its settings. Use it when asked about botd, bots, tasks or botd's configuration."
            .to_owned(),
        body,
    }
}

const INTRO: &str = "# botd\n\n\
botd is the daemon that runs you. `bot` is its command line. Run `bot help --agent` first: it \
prints every command, generated from the program, so it is always current.\n\n\
Every `bot` call you make from your shell is checked against your bot's `[access]` \
table before it runs. A refusal names the key that would allow it. Do not look for a way \
around a refusal; ask the person.\n";

const OUTRO: &str = "\n## Changing settings\n\n\
- `bot config set <key> <value>` and `bot config unset <key>` change `config.toml`. Add \
`--bot <name>` to change a bot's file or `--profile <name>` for a profile.\n\
- `bot soul show <bot>` and `bot soul edit <bot>` read and write a bot's soul. \
`bot soul edit` reads the new text from standard input.\n\
- A change to any `[access]` table, `ask_before` list or permission mode always waits for the \
person's yes in the decision queue. The command prints the decision's id and returns. Do not \
retry it; tell the person what is waiting, and carry on with other work.\n\
- You can never widen your own access, or another bot's, beyond what you hold yourself.\n\
- Every change you make is in `bot log` with its diff and your name.\n\
- botd's files are the files the person edits. Never edit them with a shell command: \
`bot config` checks the change, and a file written by hand is not.\n";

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
            "You may change settings through `bot` for: {}.",
            configure.join(", ")
        ));
        lines.push(format!(
            "A soul you may change is `{}` for the bot whose soul it is.",
            access.soul.as_str()
        ));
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
        let skill = botd(None);
        assert_eq!(skill.name, "botd");
        assert!(skill.body.contains("bot help --agent"));
        assert!(skill.body.contains("cannot change botd's settings"));
    }

    #[test]
    fn the_skill_never_lists_commands() {
        assert!(!botd(None).body.contains("bot new"));
    }
}
