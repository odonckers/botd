//! Which changes to a file an agent may not make on its own word.
//!
//! An agent that may `configure` a file still cannot widen what agents may
//! do, change what runs as the person, or reach outside the machine. Those
//! keys are named here, once, so that the engine holds every change to them
//! for the person's yes. A key that is not named is one an agent may change
//! at once, as far as its `configure` list reaches the file.
//!
//! The rule is deny by default for `config.toml`: only the tables listed as
//! free are, and a table added later waits until it is listed.

use crate::load::{FileKind, parse_key};

/// Tables of `config.toml` whose keys change how botd looks and behaves, and
/// grant nothing: an agent may set these at once.
const FREE_TABLES: &[&str] = &[
    "threads",
    "worktrees",
    "git",
    "tui",
    "keys",
    "schedule",
    "ask",
    "bots",
];

/// Why a change to `key` of a file of `kind` waits for the person's yes, or
/// `None` when it does not. A key that is not in the schema is not decided
/// here: the schema refuses it first.
pub fn why_it_waits(kind: FileKind, key: &str) -> Option<&'static str> {
    let segments = parse_key(key).ok()?;
    let first = segments.first()?.as_str();
    let last = segments.last()?.as_str();
    match last {
        "ask_before" => return Some("it changes which steps wait for your approval"),
        "permission_mode" => return Some("it changes a permission mode"),
        "tools" => return Some("it changes which tools an agent may use"),
        "max_hops" => return Some("it changes how long a chain of bots may run"),
        _ => {}
    }
    match kind {
        FileKind::Bot if first == "access" => Some("it changes a bot's `[access]` table"),
        FileKind::Bot if first == "soul" => Some("it names the file the bot's soul is read from"),
        FileKind::Bot if first == "id" => Some("it changes which bot the file is"),
        FileKind::Config | FileKind::Project if !FREE_TABLES.contains(&first) => {
            Some("it can run commands, open the network, name a credential or reach another server")
        }
        _ => None,
    }
}

/// Why the key is one no agent may change, even with the person's yes, or
/// `None`. They are the id that makes a bot the bot it is, which keeps its
/// history and memory, and what holds for every bot at once.
pub fn never_for_an_agent(kind: FileKind, key: &str) -> Option<&'static str> {
    match (kind, key) {
        (FileKind::Bot, "id") => {
            Some("the id makes a bot the bot it is, with its history and memory")
        }
        (
            FileKind::Config | FileKind::Project,
            "threads.ask_before" | "threads.permission_mode",
        ) => Some("it holds for every bot at once"),
        (FileKind::Config | FileKind::Project, "bots.max_hops") => {
            Some("it holds for every bot at once")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_holds_for_every_bot_is_the_persons_alone() {
        assert!(never_for_an_agent(FileKind::Config, "threads.ask_before").is_some());
        assert!(never_for_an_agent(FileKind::Config, "threads.permission_mode").is_some());
        assert!(never_for_an_agent(FileKind::Bot, "id").is_some());
        assert!(never_for_an_agent(FileKind::Config, "tui.border").is_none());
    }

    fn waits(kind: FileKind, key: &str) -> bool {
        why_it_waits(kind, key).is_some()
    }

    #[test]
    fn access_gates_and_modes_wait_wherever_they_are() {
        assert!(waits(FileKind::Bot, "access.talk_to"));
        assert!(waits(FileKind::Bot, "access.ask_before"));
        assert!(waits(FileKind::Bot, "permission_mode"));
        assert!(waits(FileKind::Profile, "permission_mode"));
        assert!(waits(FileKind::Profile, "tools"));
        assert!(waits(FileKind::Config, "threads.ask_before"));
        assert!(waits(FileKind::Config, "threads.permission_mode"));
        assert!(waits(FileKind::Config, "bots.max_hops"));
    }

    #[test]
    fn what_a_bot_says_and_how_botd_looks_do_not() {
        assert!(!waits(FileKind::Bot, "instructions"));
        assert!(!waits(FileKind::Bot, "description"));
        assert!(!waits(FileKind::Config, "tui.border"));
        assert!(!waits(FileKind::Config, "bots.default"));
        assert!(!waits(FileKind::Profile, "instructions"));
    }

    #[test]
    fn what_runs_as_the_person_or_reaches_out_waits() {
        for key in [
            "providers.claude.binary",
            "providers.claude.env",
            "server.listen",
            "store.database",
            "hosts.work.routes",
            "notifications.desktop",
            "memory.server",
        ] {
            assert!(waits(FileKind::Config, key), "{key}");
        }
    }
}
