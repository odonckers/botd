//! `botd config` run as a process, in a temporary XDG environment.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn bot(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_botd"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .current_dir(home)
        .output()
        .expect("run botd")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn set_get_unset_check() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let set = bot(home, &["config", "set", "threads.run_in", "worktree"]);
    assert!(set.status.success(), "{}", stderr(&set));

    let get = bot(home, &["config", "get", "threads.run_in"]);
    let file = home.join("config/botd/config.toml");
    assert_eq!(
        stdout(&get),
        format!("threads.run_in = \"worktree\"  # {}:2:1\n", file.display())
    );

    let flag = bot(
        home,
        &[
            "-c",
            "threads.run_in=project",
            "config",
            "get",
            "threads.run_in",
        ],
    );
    assert_eq!(
        stdout(&flag),
        "threads.run_in = \"project\"  # -c threads.run_in\n"
    );

    assert!(bot(home, &["config", "check"]).status.success());
    assert!(
        bot(home, &["config", "unset", "threads.run_in"])
            .status
            .success()
    );
    let get = bot(home, &["config", "get", "threads.run_in"]);
    assert_eq!(stdout(&get), "threads.run_in = \"project\"  # default\n");
}

#[test]
fn an_unknown_key_in_the_file_fails_check_with_its_position() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let file = home.join("config/botd/config.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "[schedule]\nenabled = true\nenabeld = false\n").unwrap();
    let check = bot(home, &["config", "check"]);
    assert_eq!(check.status.code(), Some(3));
    assert_eq!(
        stderr(&check),
        format!(
            "{}:3:1: unknown key `schedule.enabeld`; did you mean `schedule.enabled`?\n",
            file.display()
        )
    );
}

/// A bare `botd` no longer runs the server: it prints the commands, and
/// `botd serve` is the one that serves.
#[test]
fn bare_botd_prints_help_and_serves_nothing() {
    let home = tempfile::tempdir().unwrap();
    let out = bot(home.path(), &[]);
    assert_eq!(out.status.code(), Some(2));
    let err = stderr(&out);
    assert!(err.contains("Usage: botd"), "{err}");
    assert!(err.contains("serve"), "{err}");
    assert!(!home.path().join("state").exists(), "{err}");
}

/// The TUI's tables and `ask.mode = "tui"` went to botui, and a file that
/// still has them says where.
#[test]
fn what_moved_to_botui_fails_check_and_names_it() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let file = home.join("config/botd/config.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "[tui]\nmouse = true\n").unwrap();
    let check = bot(home, &["config", "check"]);
    assert_eq!(check.status.code(), Some(3));
    let err = stderr(&check);
    assert!(err.contains("`tui`: moved to botui's config"), "{err}");
    assert!(err.contains("~/.config/botui/config.toml"), "{err}");

    fs::write(&file, "[ask]\nmode = \"tui\"\n").unwrap();
    let check = bot(home, &["config", "check"]);
    assert_eq!(check.status.code(), Some(3));
    let err = stderr(&check);
    assert!(err.contains("ask.mode"), "{err}");
    assert!(err.contains("`botui --session <id>`"), "{err}");
}

#[test]
fn usage_errors_and_invalid_config_exit_differently() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    assert_eq!(
        bot(home, &["config", "set", "schedule.mised", "skip"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        bot(home, &["config", "set", "schedule.missed", "maybe"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(bot(home, &["config", "frobnicate"]).status.code(), Some(2));
    let bad = home.join("presets/r.toml");
    fs::create_dir_all(bad.parent().unwrap()).unwrap();
    fs::write(&bad, "description = \"no instructions\"\n").unwrap();
    assert_eq!(
        bot(home, &["config", "check", bad.to_str().unwrap()])
            .status
            .code(),
        Some(3)
    );
}

#[test]
fn path_and_schema() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let config = bot(home, &["config", "path", "config"]);
    assert_eq!(
        stdout(&config),
        format!("{}\n", home.join("config/botd").display())
    );
    let runtime = bot(home, &["config", "path", "runtime"]);
    assert_eq!(
        stdout(&runtime),
        format!("{}\n", home.join(".local/state/botd/run").display())
    );
    assert_eq!(stdout(&bot(home, &["config", "path"])).lines().count(), 5);

    let schema = stdout(&bot(home, &["config", "schema"]));
    assert!(schema.contains("\"permission_mode\""), "{schema}");
    assert!(schema.contains("\"additionalProperties\": false"));
}

#[test]
fn version() {
    let home = tempfile::tempdir().unwrap();
    let out = bot(home.path(), &["--version"]);
    assert_eq!(
        stdout(&out),
        format!("botd {}\n", env!("CARGO_PKG_VERSION"))
    );
}

fn botd_in(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_botd"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .current_dir(cwd)
        .output()
        .expect("run botd")
}

#[test]
fn a_bad_flag_is_a_usage_error() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    for flag in [
        "nokv",
        "schedule.mised=skip",
        "schedule.missed=maybe",
        "profiles.claude.args=[--x, --y]",
    ] {
        let out = bot(home, &["-c", flag, "config", "get", "schedule.enabled"]);
        assert_eq!(out.status.code(), Some(2), "{flag}: {}", stderr(&out));
        assert!(!stderr(&out).contains("``"), "{flag}: {}", stderr(&out));
    }
    let out = bot(
        home,
        &["-c", "sk-ant-mistyped", "config", "get", "schedule.enabled"],
    );
    assert_eq!(stderr(&out), "-c: expected `key=value`\n");
}

#[test]
fn check_says_a_workflow_file_has_no_schema() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let file = home.join("config/botd/workflows/deploy.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "").unwrap();
    let out = bot(home, &["config", "check", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
    assert!(stderr(&out).contains("no schema"), "{}", stderr(&out));
}

#[test]
fn check_prints_a_project_file_problem_once() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let repo = home.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::write(
        repo.join(".botd.toml"),
        "[threads]\npermission_mode = \"full_access\"\n",
    )
    .unwrap();
    let out = botd_in(home, &repo, &["config", "check"]);
    assert_eq!(out.status.code(), Some(3));
    let err = stderr(&out);
    assert_eq!(err.matches("threads.permission_mode").count(), 1, "{err}");
}

/// Separate processes editing at once each keep their key.
#[test]
fn concurrent_set_processes_keep_every_key() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let keys: Vec<(String, String)> = (0..8)
        .map(|i| (format!("profiles.p{i}.harness"), "claude".to_owned()))
        .collect();
    let children: Vec<_> = keys
        .iter()
        .map(|(key, value)| {
            Command::new(env!("CARGO_BIN_EXE_botd"))
                .args(["config", "set", key, value])
                .env_clear()
                .env("HOME", home)
                .env("XDG_CONFIG_HOME", home.join("config"))
                .current_dir(home)
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    for (key, value) in &keys {
        let get = bot(home, &["config", "get", key]);
        assert!(
            stdout(&get).starts_with(&format!("{key} = \"{value}\"")),
            "{key} was lost: {}",
            stdout(&get)
        );
    }
}

/// A repository whose `.botd.toml` links to `/dev/zero` cannot hang or
/// exhaust botd: the project file is ignored with a warning.
#[cfg(unix)]
#[test]
fn a_project_file_linked_to_a_device_is_ignored_with_a_warning() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let repo = home.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", repo.join(".botd.toml")).unwrap();
    let out = botd_in(home, &repo, &["config", "get", "schedule.enabled"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stdout(&out), "schedule.enabled = true  # default\n");
    let err = stderr(&out);
    assert!(err.starts_with("warning: "), "{err}");
    assert!(err.contains("symbolic link"), "{err}");
}

#[cfg(unix)]
#[test]
fn set_of_a_secret_says_it_made_the_file_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let file = home.join("config/botd/config.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();

    let plain = bot(home, &["config", "set", "server.name", "box"]);
    assert!(plain.status.success(), "{}", stderr(&plain));
    assert_eq!(stderr(&plain), "");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o644
    );

    let secret = bot(
        home,
        &["config", "set", "profiles.claude.env", "{ KEY = \"sk-1\" }"],
    );
    assert!(secret.status.success(), "{}", stderr(&secret));
    assert_eq!(
        stderr(&secret),
        format!(
            "{} was readable by other users; it is now readable only by you\n",
            file.display()
        )
    );
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn help_agent_names_every_command_the_program_has() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let listing = bot(home, &["--help"]);
    let reference = bot(home, &["help", "--agent"]);
    assert!(reference.status.success(), "{}", stderr(&reference));
    let reference = stdout(&reference);
    let mut commands = 0;
    let mut in_commands = false;
    for line in stdout(&listing).lines() {
        if line.starts_with("Commands:") {
            in_commands = true;
        } else if in_commands && line.starts_with("  ") && !line.starts_with("   ") {
            let name = line.split_whitespace().next().unwrap();
            if name != "help" {
                commands += 1;
                assert!(
                    reference.contains(&format!("## `botd {name}`")),
                    "`botd {name}` is not in the reference"
                );
            }
        } else if in_commands && !line.starts_with(' ') && !line.is_empty() {
            in_commands = false;
        }
    }
    assert!(commands > 5, "{commands} commands found in {listing:?}");
    for sub in ["botd config set", "botd soul edit"] {
        assert!(reference.contains(&format!("## `{sub}`")), "{sub}");
    }
    assert!(reference.contains("`[access]`"));
}

#[test]
fn a_bot_file_and_a_preset_are_changed_with_a_diff_and_never_made_up() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let folder = home.join("config/botd");
    fs::create_dir_all(folder.join("bots")).unwrap();
    fs::create_dir_all(folder.join("presets")).unwrap();
    fs::write(
        folder.join("bots/scout.toml"),
        "instructions = \"Scout.\"\n",
    )
    .unwrap();
    fs::write(
        folder.join("presets/review.toml"),
        "instructions = \"Review.\"\n",
    )
    .unwrap();

    let set = bot(
        home,
        &[
            "config",
            "set",
            "--bot",
            "scout",
            "description",
            "Finds things",
        ],
    );
    assert!(set.status.success(), "{}", stderr(&set));
    assert!(
        stdout(&set).contains("+description = \"Finds things\""),
        "{}",
        stdout(&set)
    );
    assert!(
        fs::read_to_string(folder.join("bots/scout.toml"))
            .unwrap()
            .contains("description = \"Finds things\"")
    );
    let preset = bot(
        home,
        &[
            "config",
            "set",
            "--preset",
            "review",
            "permission_mode",
            "approval_required",
        ],
    );
    assert!(preset.status.success(), "{}", stderr(&preset));

    let missing = bot(
        home,
        &["config", "set", "--bot", "nobody", "description", "x"],
    );
    assert!(!missing.status.success());
    assert!(stderr(&missing).contains("nobody"), "{}", stderr(&missing));
    assert!(!folder.join("bots/nobody.toml").exists());

    let wrong = bot(
        home,
        &["config", "set", "--bot", "scout", "access.nope", "x"],
    );
    assert!(!wrong.status.success());
    assert!(
        !fs::read_to_string(folder.join("bots/scout.toml"))
            .unwrap()
            .contains("nope")
    );
}

#[test]
fn an_agent_with_no_server_to_answer_changes_nothing_on_the_files() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let run = Command::new(env!("CARGO_BIN_EXE_botd"))
        .args(["config", "set", "schedule.missed", "skip"])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env("BOTD_AGENT", "1")
        .current_dir(home)
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(
        stderr(&run).contains("through the server"),
        "{}",
        stderr(&run)
    );
    assert!(!home.join("config/botd/config.toml").exists());
}

/// A server whose record names a live process but does not answer on its
/// socket is not a reason to change the files behind it.
#[test]
fn a_live_server_record_without_an_answer_refuses_the_file_fallback() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let runtime = home.join("run/botd");
    fs::create_dir_all(&runtime).unwrap();
    fs::write(
        runtime.join("server.json"),
        format!("{{\"pid\":{}}}", std::process::id()),
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_botd"))
        .args(["config", "set", "schedule.missed", "skip"])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .current_dir(home)
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(stderr(&run).contains("is running"), "{}", stderr(&run));
    assert!(!home.join("config/botd/config.toml").exists());
}

/// A marked agent stays above the shell because macOS hides the environment
/// of /bin/sh. The shell waits for the command so both ancestors stay alive.
#[test]
fn an_agent_that_unsets_its_marker_for_one_command_is_still_an_agent() {
    if std::env::var_os("BOTD_TEST_AGENT_PARENT").is_some() {
        let status = Command::new("sh")
            .args([
                "-c",
                r#"env -u BOTD_AGENT XDG_RUNTIME_DIR="$HOME/elsewhere" "$0" config set schedule.missed skip; exit $?"#,
                env!("CARGO_BIN_EXE_botd"),
            ])
            .status()
            .unwrap();
        std::process::exit(status.code().unwrap_or(1));
    }

    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let run = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "an_agent_that_unsets_its_marker_for_one_command_is_still_an_agent",
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("BOTD_TEST_AGENT_PARENT", "1")
        .env("BOTD_AGENT", "1")
        .current_dir(home)
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(
        stderr(&run).contains("through the server"),
        "{}",
        stderr(&run)
    );
    assert!(!home.join("config/botd/config.toml").exists());
}

/// A server that holds the data directory's lock is found where the
/// environment does not point the runtime folder.
#[test]
fn a_held_server_lock_refuses_the_file_fallback_whatever_the_runtime_folder() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let data = home.join("data/botd");
    fs::create_dir_all(&data).unwrap();
    let lock = fs::File::create(data.join("server.lock")).unwrap();
    lock.lock().unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_botd"))
        .args(["config", "set", "schedule.missed", "skip"])
        .env_clear()
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_RUNTIME_DIR", home.join("elsewhere"))
        .current_dir(home)
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(stderr(&run).contains("holds the lock"), "{}", stderr(&run));
    assert!(!home.join("config/botd/config.toml").exists());
}
