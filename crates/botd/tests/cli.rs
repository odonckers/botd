//! `bot config` run as a process, in a temporary XDG environment.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn bot(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bot"))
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
    let file = home.join("config").join("botd").join("config.toml");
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
    let file = home.join("config").join("botd").join("config.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "[tui]\nmouse = true\nmose = false\n").unwrap();
    let check = bot(home, &["config", "check"]);
    assert_eq!(check.status.code(), Some(3));
    assert_eq!(
        stderr(&check),
        format!(
            "{}:3:1: unknown key `tui.mose`; did you mean `tui.mouse`?\n",
            file.display()
        )
    );
}

#[test]
fn usage_errors_and_invalid_config_exit_differently() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    assert_eq!(
        bot(home, &["config", "set", "tui.mose", "false"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        bot(home, &["config", "set", "tui.mouse", "maybe"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(bot(home, &["config", "frobnicate"]).status.code(), Some(2));
    let bad = home.join("profiles").join("r.toml");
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
        format!("{}\n", home.join("config").join("botd").display())
    );
    let runtime = bot(home, &["config", "path", "runtime"]);
    assert_eq!(
        stdout(&runtime),
        format!(
            "{}\n",
            home.join(".local")
                .join("state")
                .join("botd")
                .join("run")
                .display()
        )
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
    assert_eq!(stdout(&out), format!("bot {}\n", env!("CARGO_PKG_VERSION")));
}

fn botd_in(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bot"))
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
        "tui.mose=true",
        "tui.mouse=maybe",
        "providers.claude.args=[--x, --y]",
    ] {
        let out = bot(home, &["-c", flag, "config", "get", "tui.mouse"]);
        assert_eq!(out.status.code(), Some(2), "{flag}: {}", stderr(&out));
        assert!(!stderr(&out).contains("``"), "{flag}: {}", stderr(&out));
    }
    let out = bot(
        home,
        &["-c", "sk-ant-mistyped", "config", "get", "tui.mouse"],
    );
    assert_eq!(stderr(&out), "-c: expected `key=value`\n");
}

#[test]
fn check_says_a_workflow_file_has_no_schema() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let file = home
        .join("config")
        .join("botd")
        .join("workflows")
        .join("deploy.toml");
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
        .map(|i| (format!("keys.global.action{i}"), format!("f{}", i + 1)))
        .collect();
    let children: Vec<_> = keys
        .iter()
        .map(|(key, value)| {
            Command::new(env!("CARGO_BIN_EXE_bot"))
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
    let out = botd_in(home, &repo, &["config", "get", "tui.mouse"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stdout(&out), "tui.mouse = true  # default\n");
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
    let file = home.join("config").join("botd").join("config.toml");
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
        &[
            "config",
            "set",
            "providers.claude.env",
            "{ KEY = \"sk-1\" }",
        ],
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
