//! `bot help`, and `bot help --agent`: the command reference an agent reads.
//!
//! The reference is made from the command definitions themselves, one
//! section for each command with its help as clap renders it, so it names
//! every command and option `bot` has and cannot say anything `bot` does not.

use std::fmt::Write as _;
use std::process::ExitCode;

use clap::{Args, Command};

use crate::exit;

#[derive(Args)]
pub struct Help {
    /// Print the full command reference for an agent, made from the commands
    /// themselves.
    #[arg(long)]
    agent: bool,
    /// The command to explain, as `config set`.
    command: Vec<String>,
}

/// What an agent reads before the commands.
const PREFACE: &str = "\
# bot, for agents

`bot` is botd's command line. You run it from your shell, and botd answers each \
command as the bot it started you for: it knows which bot you are from the process \
your command runs in, and holds every request to that bot's `[access]` table. A \
request the table does not allow fails with a sentence that names the key that \
would allow it, and changes nothing.

- What waits for the person's yes: any change to `[access]`, to a gate (`ask_before`) \
or to a permission mode; anything that decides what a session may run, where and on \
what instructions or model, such as `ask`, a preset, `threads.default_model` and \
`[git]`; `bots.default`, `schedule.enabled`, `tui.confirm_destructive` and `keys`; \
any change that can run commands or reach outside this machine; and a change to the \
file of another bot unless that bot is below you and has no more access and no wider \
permission mode than you. The command prints `waiting` and the decision's id, and you \
go on with other work: you are told what came of it.
- What you never change: a bot's `id`, `threads.ask_before`, `threads.permission_mode`, \
`bots.max_hops`, and any setting that holds a secret. You never widen your own access \
or another bot's, and the person alone answers a decision. A soul you change is the \
bot's own file, `bots/<name>.soul.md`. `bot config schema` says which keys wait.
- Sessions: `bot new [--project <folder>] <prompt>` opens a plain session on a \
project, with a first message, when your `sessions` is `start` or `manage`. The \
prompt is the words after the options, not a `--prompt` option. The folder is \
resolved, and a `..` part or a folder that does not exist is refused. You may have \
at most 3 open sessions you opened. `bot sessions` lists the newest 100 plain \
sessions when it is `manage`. A session you open runs on your own profile and model, \
in no wider a permission mode and with no more kinds of tool than you have, and \
`start_session` in your `ask_before` makes it wait for the person's yes. \
`bot session show <id>`, `send <id> <text>` and `stop <id>` read, message and stop a \
plain session, with the whole id `bot sessions` prints: a session you opened when \
your `sessions` is `start` or `manage`, any plain session when it is `manage`, and \
never a bot's thread. `read_session`, `message_session` and `stop_session` in your \
`ask_before` make each wait for the person's yes, and so does a message into a \
session that runs wider than you, in permission mode or tools. A stop also withdraws \
the decisions the session has open.
- Every change you make is in `bot log` with its diff and your name as its author. \
You read your own record there.
- Text you hand a command is data, not a command: a soul or an instruction you \
write is read by an agent later, so write it as you would to a colleague.
- `bot <command> --help` prints one command's help, which is the same text as the \
section below.

Commands that need no access, such as `bot log`, read only your own record.
";

pub fn run(args: &Help, mut root: Command) -> ExitCode {
    root.build();
    if args.agent {
        print!("{}", reference(&root));
        return ExitCode::SUCCESS;
    }
    let mut command = &root;
    for word in &args.command {
        let Some(found) = command.find_subcommand(word) else {
            eprintln!("bot: there is no command `{word}`; run `bot help` to list them");
            return ExitCode::from(exit::USAGE);
        };
        command = found;
    }
    println!("{}", command.clone().render_long_help());
    ExitCode::SUCCESS
}

/// The reference: the preface, then every command and subcommand.
pub fn reference(root: &Command) -> String {
    let mut text = String::from(PREFACE);
    section(&mut text, root, "bot");
    text
}

fn section(text: &mut String, command: &Command, path: &str) {
    let _ = write!(
        text,
        "\n## `{path}`\n\n```text\n{}\n```\n",
        command.clone().render_long_help().to_string().trim_end()
    );
    for sub in command.get_subcommands() {
        if sub.get_name() == "help" || sub.is_hide_set() {
            continue;
        }
        section(text, sub, &format!("{path} {}", sub.get_name()));
    }
}
