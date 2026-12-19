//! What an agent is told about opening sessions.

use std::path::Path;
use std::process::{Command, Output};

fn bot(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bot"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .current_dir(home)
        .output()
        .expect("run bot")
}

#[test]
fn the_agent_reference_says_how_to_open_a_session_and_what_it_needs() {
    let home = tempfile::tempdir().unwrap();
    let reference = bot(home.path(), &["help", "--agent"]);
    assert!(reference.status.success());
    let text = String::from_utf8_lossy(&reference.stdout).into_owned();
    for needle in [
        "Sessions: `bot new [--project <folder>] <prompt>`",
        "at most 3 open sessions",
        "`sessions` is `start`",
        "`start_session`",
    ] {
        assert!(text.contains(needle), "{needle} is missing from\n{text}");
    }
}
