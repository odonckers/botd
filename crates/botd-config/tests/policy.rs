//! What an agent may do with a key is decided by the schema, for the key as
//! the parser reads it and never for the text a caller typed.

mod common;

use botd_config::{AgentPolicy, Change, Error, FileKind, ResolvedKey, apply};
use common::paths_in;

fn policy(kind: FileKind, key: &str) -> AgentPolicy {
    ResolvedKey::new(kind, key)
        .unwrap_or_else(|e| panic!("{key}: {e}"))
        .agent()
}

#[test]
fn what_holds_for_every_bot_is_never_an_agents() {
    for key in [
        "threads.ask_before",
        "threads.permission_mode",
        "bots.max_hops",
    ] {
        assert!(
            matches!(policy(FileKind::Config, key), AgentPolicy::Never(_)),
            "{key}"
        );
    }
    assert!(matches!(policy(FileKind::Bot, "id"), AgentPolicy::Never(_)));
}

#[test]
fn a_key_is_the_same_key_however_it_is_written() {
    for key in [
        r#"threads."permission_mode""#,
        r#""threads"."permission_mode""#,
        "threads . permission_mode",
        "threads.'permission_mode'",
    ] {
        let resolved = ResolvedKey::new(FileKind::Config, key).unwrap();
        assert_eq!(resolved.path(), "threads.permission_mode", "{key}");
        assert!(matches!(resolved.agent(), AgentPolicy::Never(_)), "{key}");
    }
    let id = ResolvedKey::new(FileKind::Bot, r#""id""#).unwrap();
    assert!(matches!(id.agent(), AgentPolicy::Never(_)));
    let hops = ResolvedKey::new(FileKind::Config, "bots . max_hops").unwrap();
    assert!(matches!(hops.agent(), AgentPolicy::Never(_)));
}

#[test]
fn the_same_name_in_another_table_has_its_own_policy() {
    assert!(matches!(
        policy(FileKind::Bot, "permission_mode"),
        AgentPolicy::Held(_)
    ));
    assert!(matches!(
        policy(FileKind::Preset, "permission_mode"),
        AgentPolicy::Held(_)
    ));
    assert!(matches!(
        policy(FileKind::Bot, "access.ask_before"),
        AgentPolicy::Held(_)
    ));
    assert_eq!(policy(FileKind::Bot, "instructions"), AgentPolicy::Free);
    assert_eq!(
        policy(FileKind::Config, "schedule.missed"),
        AgentPolicy::Free
    );
}

#[test]
fn what_starts_or_steers_a_session_waits() {
    for key in [
        "ask.preset",
        "ask.run_in",
        "ask.instructions",
        "ask.tools",
        "ask.model",
        "threads.run_in",
        "threads.default_model",
        "bots.default",
        "schedule.enabled",
        "git.commit_instructions",
        "profiles.claude.binary",
        "server.listen",
    ] {
        assert!(
            matches!(policy(FileKind::Config, key), AgentPolicy::Held(_)),
            "{key}"
        );
    }
    for key in ["instructions", "run_in", "tools", "permission_mode"] {
        assert!(
            matches!(policy(FileKind::Preset, key), AgentPolicy::Held(_)),
            "preset {key}"
        );
    }
}

#[test]
fn removing_a_secret_is_a_secret_change_too() {
    let removing = ResolvedKey::new(FileKind::Config, "profiles.claude.env").unwrap();
    assert!(removing.secret());
    assert!(
        !ResolvedKey::new(FileKind::Config, "profiles.claude.binary")
            .unwrap()
            .secret()
    );
}

const FILE: &str = "[ask]\nmode = \"once\"\n\n[profiles.claude]\nbinary = \"claude\"\nenv = { KEY = \"sk-secret\" }\n";

#[test]
fn a_diff_never_shows_a_secret_next_to_the_change_or_removed() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = paths.path(botd_config::Location::ConfigFile);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, FILE).unwrap();
    // A change next to the secret line.
    let next_to = Change::Set {
        key: "profiles.claude.binary".to_owned(),
        value: "other".to_owned(),
    };
    let applied = apply(FileKind::Config, &file, &next_to, None, || {}).unwrap();
    assert!(
        applied.diff.contains("+binary = \"other\""),
        "{}",
        applied.diff
    );
    assert!(!applied.diff.contains("sk-secret"), "{}", applied.diff);
    // Removing the secret itself.
    let removing = Change::Unset {
        key: "profiles.claude.env".to_owned(),
    };
    let applied = apply(FileKind::Config, &file, &removing, None, || {}).unwrap();
    assert!(applied.key.secret());
    assert!(!applied.diff.contains("sk-secret"), "{}", applied.diff);
    assert_ne!(applied.diff, "");
}

#[test]
fn an_edit_is_made_on_the_text_it_was_worked_out_against_or_not_at_all() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = paths.path(botd_config::Location::ConfigFile);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[schedule]\nmissed = \"run_once\"\n").unwrap();
    let change = Change::Set {
        key: "schedule.missed".to_owned(),
        value: "skip".to_owned(),
    };
    let stale = "[schedule]\nmissed = \"run_once\"\ntimezone = \"UTC\"\n";
    let error = apply(FileKind::Config, &file, &change, Some(stale), || {}).unwrap_err();
    assert!(matches!(error, Error::Changed(_)), "{error}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "[schedule]\nmissed = \"run_once\"\n"
    );
    let current = "[schedule]\nmissed = \"run_once\"\n";
    apply(FileKind::Config, &file, &change, Some(current), || {}).unwrap();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "[schedule]\nmissed = \"skip\"\n"
    );
}
