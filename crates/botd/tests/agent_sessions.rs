//! What an agent is told about opening sessions.

use std::path::Path;
use std::process::{Command, Output};

fn bot(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_botd"))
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
        "Sessions: `botd new [--project <folder>] <prompt>`",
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
        "`botd session show <id>`",
        "`message_session`",
        "## `botd session show`",
        "## `botd session stop`",
    ] {
        assert!(text.contains(needle), "{needle} is missing from\n{text}");
    }
}

fn offline_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config/botd");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.toml"),
        "[hosts.local]\nautostart = false\n",
    )
    .unwrap();
    home
}

#[test]
fn stopping_a_session_without_a_server_reports_the_connection_error() {
    let home = offline_home();
    let id = "4f2a9c1e-7b3d-4e58-9a06-1c2d3e4f5a6b";
    let out = bot(home.path(), &["session", "stop", id]);
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(said.contains("server"), "{said}");
    assert!(!home.path().join("run/botd/server.sock").exists());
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
        "memory_socket",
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

#[test]
fn bot_paths_says_when_the_database_is_the_users_own() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config/botd");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.toml"),
        "[store]\ndatabase = \"postgres://botd@db.example/botd\"\n",
    )
    .unwrap();

    let json = bot(home.path(), &["paths", "--json"]);
    let json: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let database = json["paths"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "database")
        .unwrap();
    assert_eq!(database["url"], "postgres://botd@db.example/botd");
    assert!(database.get("path").is_none(), "{database}");

    let text = bot(home.path(), &["paths"]);
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(
        text.contains("postgres://botd@db.example/botd  (your own server)")
            && !text.contains("postgres/  (not there"),
        "{text}"
    );
}

#[test]
fn bot_paths_still_lists_the_files_when_the_configuration_does_not_load() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config/botd");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("config.toml"), "not toml [[[").unwrap();
    let out = bot(home.path(), &["paths"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("config_file"));
}

/// Runs `botd session send <id> -` with `input` on standard input.
fn send_dash(home: &Path, input: &str) -> Output {
    use std::io::Write as _;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_botd"))
        .args([
            "session",
            "send",
            "4f2a9c1e-7b3d-4e58-9a06-1c2d3e4f5a6b",
            "-",
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run bot");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn a_dash_reads_the_message_from_standard_input() {
    let home = offline_home();
    // Nothing on the input is no message, where a literal `-` would have
    // been one.
    let empty = send_dash(home.path(), "  \n");
    let said = String::from_utf8_lossy(&empty.stderr).into_owned();
    assert!(said.contains("give the message"), "{said}");
    // A message advances to the connection attempt.
    let some = send_dash(home.path(), "Also check the Firefox build.\n");
    let said = String::from_utf8_lossy(&some.stderr).into_owned();
    assert!(!said.contains("give the message"), "{said}");
    assert!(said.contains("server"), "{said}");
    assert!(!home.path().join("run/botd/server.sock").exists());
}
