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

#[test]
fn the_agent_reference_says_how_to_read_message_and_stop_a_session() {
    let home = tempfile::tempdir().unwrap();
    let reference = bot(home.path(), &["help", "--agent"]);
    let text = String::from_utf8_lossy(&reference.stdout).into_owned();
    for needle in [
        "`bot session show <id>`",
        "`message_session`",
        "## `bot session show`",
        "## `bot session stop`",
    ] {
        assert!(text.contains(needle), "{needle} is missing from\n{text}");
    }
}

#[test]
fn a_person_is_pointed_to_the_ways_they_have_to_reach_a_session() {
    let home = tempfile::tempdir().unwrap();
    let id = "4f2a9c1e-7b3d-4e58-9a06-1c2d3e4f5a6b";
    let out = bot(home.path(), &["session", "stop", id]);
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        said.contains("bot attach --session") || said.contains("server"),
        "{said}"
    );
}

#[test]
fn bot_paths_lists_every_location_under_the_resolved_directories() {
    let home = tempfile::tempdir().unwrap();
    let out = bot(home.path(), &["paths", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let config = home.path().join("config").join("botd");
    assert_eq!(
        json["directories"]["config"],
        config.to_string_lossy().as_ref()
    );
    let names: Vec<&str> = json["paths"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    for wanted in [
        "config_file",
        "bots",
        "attachments",
        "logs",
        "socket",
        "memory_minds",
        "database",
    ] {
        assert!(names.contains(&wanted), "{wanted} in {names:?}");
    }
    let socket = json["paths"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "socket")
        .unwrap();
    assert_eq!(
        socket["path"],
        home.path()
            .join("run/botd/server.sock")
            .to_string_lossy()
            .as_ref()
    );
    assert_eq!(socket["exists"], false);

    let text = bot(home.path(), &["paths"]);
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(
        text.contains("config_file") && text.contains("(not there yet)"),
        "{text}"
    );
}
