//! `apply` edits a config file in place.

mod common;

use std::fs;
use std::path::PathBuf;

use botd_config::{Error, FileKind, Location, Origin, Problem, Shown, XdgPaths};
use common::{concrete, load, paths_in, sample};

fn config_path(paths: &XdgPaths) -> PathBuf {
    paths.path(Location::ConfigFile)
}

#[test]
fn set_then_get_round_trips_every_key() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = config_path(&paths);
    // `provider` is only for a `botd` profile, and the sample profile is not
    // one; `a_botd_profile_sends_its_model_calls_to_the_provider_it_names`
    // sets it.
    let keys: Vec<_> = FileKind::Config
        .schema()
        .keys()
        .into_iter()
        .filter(|(path, _)| path != "profiles.<profile>.provider")
        .collect();
    assert!(keys.len() >= 60, "only {} keys", keys.len());
    for (path, def) in &keys {
        let key = concrete(path);
        let value = sample(def);
        common::set(&file, &key, &value, || {})
            .unwrap_or_else(|e| panic!("set {key} = {value}: {e}"));
        let setting = load(&paths).unwrap().get(&key).unwrap();
        if def.kind.holds_secrets() {
            assert!(matches!(setting.value, Shown::Redacted(_)), "{key}");
        } else {
            assert_eq!(setting.value, Shown::Toml(value.clone()), "{key}");
        }
        assert!(matches!(setting.origin, Origin::ConfigFile(_)), "{key}");
    }
    for (path, _) in &keys {
        let key = concrete(path);
        assert!(
            common::unset(&file, &key, || {}).unwrap(),
            "{key} was not in the file"
        );
        assert_eq!(
            load(&paths).unwrap().get(&key).unwrap().origin,
            Origin::Default,
            "{key}"
        );
    }
}

const FIXTURE: &str = r#"# bot config, written by hand
[server]
# the tailnet address
listen = ["100.64.0.12:7443"]   # tailnet
name   =   "home"     # aligned

[threads]
run_in = "worktree"  # keep
  # an indented comment above follow_up
follow_up = "queue"
default_model_options = {effort="high"}

# profiles
[profiles.claude]
binary = "/opt/homebrew/bin/claude"
"#;

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let file = config_path(&paths_in(home.path()));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, FIXTURE).unwrap();
    (home, file)
}

#[test]
fn set_on_an_existing_key_changes_only_its_value() {
    let (_home, file) = fixture();
    common::set(&file, "server.name", "box", || {}).unwrap();
    let expected = FIXTURE.replace(r#""home""#, r#""box""#);
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);
}

#[test]
fn set_on_a_new_key_adds_one_line_and_keeps_every_other_byte() {
    let (_home, file) = fixture();
    common::set(&file, "threads.permission_mode", "full_access", || {}).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    let added = "permission_mode = \"full_access\"\n";
    assert_eq!(text.matches(added).count(), 1, "{text}");
    assert_eq!(text.replacen(added, "", 1), FIXTURE);
}

#[test]
fn set_in_a_new_table_appends_it() {
    let (_home, file) = fixture();
    common::set(&file, "schedule.missed", "\"skip\"", || {}).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    let appended = text
        .strip_prefix(FIXTURE)
        .expect("the original text is untouched");
    assert_eq!(appended.trim(), "[schedule]\nmissed = \"skip\"");
}

#[test]
fn unset_removes_only_the_key_line() {
    let (_home, file) = fixture();
    assert!(common::unset(&file, "threads.follow_up", || {}).unwrap());
    let expected = FIXTURE.replace("follow_up = \"queue\"\n", "");
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);

    assert!(common::unset(&file, "server.listen", || {}).unwrap());
    let expected = expected.replace("listen = [\"100.64.0.12:7443\"]   # tailnet\n", "");
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);

    assert!(!common::unset(&file, "schedule.missed", || {}).unwrap());
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);
}

#[test]
fn an_invalid_value_changes_nothing() {
    let (_home, file) = fixture();
    for (key, value) in [
        ("threads.permission_mode", "yolo"),
        ("schedule.missed", "never"),
        ("threads.no_such_key", "1"),
        ("profiles.claude.env_files", "{ KEY = \"sk-secret\" }"),
    ] {
        let error = common::set(&file, key, value, || {}).unwrap_err();
        assert!(error.is_argument_error(), "{key}: {error}");
        assert_eq!(fs::read_to_string(&file).unwrap(), FIXTURE, "{key}");
    }
}

#[test]
fn an_edit_that_breaks_another_key_changes_nothing() {
    let (_home, file) = fixture();
    let error = common::set(&file, "git.commit_style", "custom", || {}).unwrap_err();
    let Error::Invalid(diagnostics) = error else {
        panic!("expected invalid")
    };
    assert!(matches!(diagnostics[0].problem, Problem::Conflict(_)));
    assert_eq!(
        diagnostics[0].key.as_deref(),
        Some("git.commit_instructions")
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), FIXTURE);
}

#[test]
fn set_on_a_missing_file_creates_it() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    common::set(&config_path(&paths), "store.durability", "normal", || {}).unwrap();
    assert_eq!(
        fs::read_to_string(config_path(&paths)).unwrap(),
        "[store]\ndurability = \"normal\"\n"
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_file_stays_a_symlink_and_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let (home, file) = fixture();
    let real = home.path().join("dotfiles-config.toml");
    fs::rename(&file, &real).unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&real, &file).unwrap();

    common::set(&file, "server.name", "box", || {}).unwrap();
    assert!(
        fs::symlink_metadata(&file)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(&real).unwrap(),
        FIXTURE.replace(r#""home""#, r#""box""#)
    );
    assert_eq!(
        fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn list_text_that_starts_with_a_bracket_must_be_a_toml_array() {
    let (_home, file) = fixture();
    let error = common::set(&file, "profiles.claude.args", "[--x, --y]", || {}).unwrap_err();
    assert!(error.is_argument_error(), "{error}");
    assert_eq!(fs::read_to_string(&file).unwrap(), FIXTURE);

    common::set(&file, "profiles.claude.args", "--x, --y", || {}).unwrap();
    common::set(&file, "profiles.codex.args", r#"["--a", "--b"]"#, || {}).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains(r#"args = ["--x", "--y"]"#), "{text}");
    assert!(text.contains(r#"args = ["--a", "--b"]"#), "{text}");
}

/// Edits from many threads at once each keep their key: none is lost to
/// another's read-modify-write, and no temporary file is left behind.
#[test]
fn concurrent_edits_keep_every_key() {
    let home = tempfile::tempdir().unwrap();
    let file = config_path(&paths_in(home.path()));
    let keys: Vec<(String, String)> = (0..12)
        .map(|i| (format!("profiles.p{i}.harness"), "claude".to_owned()))
        .collect();
    std::thread::scope(|scope| {
        for (key, value) in &keys {
            let file = &file;
            scope.spawn(move || common::set(file, key, value, || {}).unwrap());
        }
    });
    let paths = paths_in(home.path());
    let effective = load(&paths).unwrap();
    for (key, value) in &keys {
        assert_eq!(
            effective.get(key).unwrap().value,
            Shown::Toml(format!("\"{value}\"")),
            "{key} was lost"
        );
    }
    let mut files: Vec<_> = fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            paths.path(Location::ConfigLock),
            paths.path(Location::ConfigFile)
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_dangling_symlink_is_written_through() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = config_path(&paths);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let real = home.path().join("dotfiles/botd.toml");
    fs::create_dir_all(real.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, &file).unwrap();

    common::set(&file, "schedule.missed", "\"skip\"", || {}).unwrap();
    assert!(
        fs::symlink_metadata(&file)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(&real).unwrap(),
        "[schedule]\nmissed = \"skip\"\n"
    );
    let beside_target: Vec<_> = fs::read_dir(real.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(
        beside_target,
        [real],
        "the lock and temporary files stay out"
    );
    assert!(paths.path(Location::ConfigLock).exists());
}

#[cfg(unix)]
#[test]
fn a_read_only_file_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let (_home, file) = fixture();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    let error = common::set(&file, "server.name", "box", || {}).unwrap_err();
    assert!(
        matches!(&error, Error::Io { source, .. } if source.kind() == std::io::ErrorKind::PermissionDenied),
        "{error:?}"
    );
    assert!(error.to_string().contains("read-only"), "{error}");
    assert_eq!(fs::read_to_string(&file).unwrap(), FIXTURE);
    assert!(common::unset(&file, "server.name", || {}).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), FIXTURE);
}

/// A dangling link whose target's directory does not exist fails, and botd
/// creates no directory outside its XDG directories to make it.
#[cfg(unix)]
#[test]
fn a_dangling_symlink_into_a_missing_directory_creates_nothing() {
    let home = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = config_path(&paths_in(home.path()));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let target = outside.path().join("a/b/c/config.toml");
    std::os::unix::fs::symlink(&target, &file).unwrap();

    let error = common::set(&file, "schedule.missed", "\"skip\"", || {}).unwrap_err();
    assert!(
        error.to_string().contains("directory does not exist"),
        "{error}"
    );
    assert!(!outside.path().join("a").exists());
}

/// Whether the file can be written is found by trying, not from its mode
/// bits: a file whose owner may not write it is refused even when its group
/// may, since the rename would otherwise replace it.
#[cfg(unix)]
#[test]
fn a_file_its_owner_cannot_write_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let (_home, file) = fixture();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o464)).unwrap();
    if fs::OpenOptions::new().write(true).open(&file).is_ok() {
        return; // running as root, which may write any file
    }
    let error = common::set(&file, "server.name", "box", || {}).unwrap_err();
    assert!(error.to_string().contains("read-only"), "{error}");
    assert_eq!(fs::read_to_string(&file).unwrap(), FIXTURE);
}

/// A `set` that changes nothing succeeds on a read-only file.
#[cfg(unix)]
#[test]
fn a_set_that_changes_nothing_succeeds_on_a_read_only_file() {
    use std::os::unix::fs::PermissionsExt;
    let (_home, file) = fixture();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    common::set(&file, "server.name", "home", || {}).unwrap();
    assert!(!common::unset(&file, "schedule.missed", || {}).unwrap());
    assert_eq!(fs::read_to_string(&file).unwrap(), FIXTURE);
}

/// A new file is created readable only by its owner, whatever the umask.
#[cfg(unix)]
#[test]
fn a_new_file_is_readable_only_by_its_owner() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let file = config_path(&paths_in(home.path()));
    common::set(&file, "schedule.missed", "\"skip\"", || {}).unwrap();
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

/// Locking needs no write access, so a read-only lock file still works.
#[cfg(unix)]
#[test]
fn a_read_only_lock_file_still_locks() {
    use std::os::unix::fs::PermissionsExt;
    let (_home, file) = fixture();
    let lock = file.with_file_name(".config.toml.lock");
    fs::write(&lock, "").unwrap();
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o444)).unwrap();
    common::set(&file, "server.name", "box", || {}).unwrap();
    assert!(fs::read_to_string(&file).unwrap().contains("\"box\""));
}

/// An edit that finds the lock held says it is waiting, then finishes once
/// the lock is released.
#[test]
fn an_edit_that_must_wait_for_the_lock_says_so() {
    let (_home, file) = fixture();
    let held = fs::File::open(file.with_file_name(".config.toml.lock"))
        .or_else(|_| fs::File::create(file.with_file_name(".config.toml.lock")))
        .unwrap();
    held.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let edit = {
        let file = file.clone();
        std::thread::spawn(move || {
            common::set(&file, "server.name", "box", move || tx.send(()).unwrap())
        })
    };
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .expect("the edit said it was waiting");
    assert_eq!(fs::read_to_string(&file).unwrap(), FIXTURE);
    drop(held);
    edit.join().unwrap().unwrap();
    assert!(fs::read_to_string(&file).unwrap().contains("\"box\""));
}

/// A list item that starts with `[` and is not a TOML array says how to quote it.
#[test]
fn a_list_item_that_starts_with_a_bracket_hints_at_quoting() {
    let (_home, file) = fixture();
    let error = common::set(&file, "profiles.claude.args", "[x] y", || {}).unwrap_err();
    assert!(error.to_string().contains("quote an item"), "{error}");
}

/// Values are built from text only through validation.
#[test]
fn a_scalar_cannot_be_built_from_text_its_rule_rejects() {
    use botd_config::value::{Duration, HostPort, MaybeDuration, PermissionMode, Scalar};
    assert!(HostPort::parse_str("not a host port").is_err());
    assert!(Duration::<10, 60>::parse_str("1s").is_err());
    assert!(MaybeDuration::<10, 60>::parse_str("1s").is_err());
    assert!(PermissionMode::parse_str("yolo").is_err());
    assert_eq!(
        Duration::<10, 60>::parse_str("30s").unwrap().get(),
        std::time::Duration::from_secs(30)
    );
    assert_eq!(MaybeDuration::<10, 60>::parse_str("").unwrap().get(), None);
}

/// An edit reads `config.toml` through the same limits as a load, so a FIFO
/// there fails at once instead of blocking.
#[cfg(unix)]
#[test]
fn an_edit_of_a_fifo_fails_promptly() {
    let home = tempfile::tempdir().unwrap();
    let file = config_path(&paths_in(home.path()));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let status = std::process::Command::new("mkfifo")
        .arg(&file)
        .status()
        .unwrap();
    assert!(status.success());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = common::set(&file, "schedule.missed", "\"skip\"", || {});
        tx.send(result.map_err(|e| e.to_string())).unwrap();
    });
    let error = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("returned within five seconds")
        .unwrap_err();
    assert!(error.contains("not a regular file"), "{error}");
}

#[cfg(unix)]
mod modes {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn world_readable() -> (tempfile::TempDir, PathBuf) {
        let (home, file) = fixture();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        (home, file)
    }

    fn mode(file: &PathBuf) -> u32 {
        fs::metadata(file).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn setting_a_secret_makes_a_world_readable_file_owner_only() {
        let (_home, file) = world_readable();
        let tightened =
            common::set(&file, "profiles.claude.env", "{ KEY = \"sk-1\" }", || {}).unwrap();
        assert!(tightened);
        assert_eq!(mode(&file), 0o600);
        let again = common::set(&file, "profiles.claude.env", "{ KEY = \"sk-1\" }", || {}).unwrap();
        assert!(!again, "nothing left to tighten");
    }

    #[test]
    fn setting_the_same_secret_again_still_tightens_the_file() {
        let (_home, file) = world_readable();
        let value = "{ KEY = \"sk-1\" }";
        common::set(&file, "profiles.claude.env", value, || {}).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(common::set(&file, "profiles.claude.env", value, || {}).unwrap());
        assert_eq!(mode(&file), 0o600);
    }

    #[test]
    fn setting_an_ordinary_key_leaves_the_mode_alone() {
        let (_home, file) = world_readable();
        let tightened = common::set(&file, "server.name", "box", || {}).unwrap();
        assert!(!tightened);
        assert_eq!(mode(&file), 0o644);
    }
}

#[test]
fn bot_editor_preserves_unrelated_text_and_refuses_stale_or_unknown_files() {
    use botd_config::{Change, apply, preview};
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("chief.toml");
    let old = "# keep\ninstructions = 'hi'\n[access]\nescalate = false # keep too\n";
    fs::write(&file, old).unwrap();
    let edit = Change::Set {
        key: "avatar".into(),
        value: "orbit".into(),
    };
    let plan = preview(FileKind::Bot, &file, &edit).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), old);
    let concurrent = format!("# someone else\n{old}");
    fs::write(&file, &concurrent).unwrap();
    assert!(matches!(
        apply(FileKind::Bot, &file, &edit, Some(&plan.before), || {}),
        Err(Error::Changed(_))
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), concurrent);
    let applied = apply(FileKind::Bot, &file, &edit, Some(&concurrent), || {}).unwrap();
    assert!(applied.after.contains("escalate = false # keep too"));
    assert!(
        applied
            .after
            .contains("# someone else\n# keep\ninstructions = 'hi'")
    );
    let future = format!("future_key = 1\n{old}");
    fs::write(&file, &future).unwrap();
    assert!(apply(FileKind::Bot, &file, &edit, None, || {}).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), future);
}

#[test]
fn poster_paths_are_absent_from_change_and_context_diffs() {
    use botd_config::{Change, apply};
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("chief.toml");
    fs::write(&file, "instructions='hi'\n").unwrap();
    for (key, value) in [
        ("avatar_still", "avatars/confidential.png"),
        ("avatar", "orbit"),
    ] {
        let edit = Change::Set {
            key: key.into(),
            value: value.into(),
        };
        let made = apply(FileKind::Bot, &file, &edit, None, || {}).unwrap();
        assert!(!made.diff.contains("confidential"));
    }
}

#[test]
fn bot_editor_checks_every_schema_key_locally() {
    use botd_config::{Change, apply, preview};
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("helper.toml");
    let keys = FileKind::Bot.schema().keys();
    assert_eq!(keys.len(), 21, "update the editor matrix and fixture");
    for (key, def) in keys {
        fs::write(&file, "instructions='hi'\n").unwrap();
        let value = sample(def);
        let edit = Change::Set {
            key: key.clone(),
            value,
        };
        let plan = preview(FileKind::Bot, &file, &edit).unwrap_or_else(|e| panic!("{key}: {e}"));
        let made = apply(FileKind::Bot, &file, &edit, Some(&plan.before), || {}).unwrap();
        assert_eq!(made.after, plan.after);
        let required = key == "instructions";
        let unset = Change::Unset { key };
        let result = apply(FileKind::Bot, &file, &unset, Some(&made.after), || {});
        assert_eq!(result.is_err(), required, "{unset:?}");
    }
}

#[test]
fn presentation_rechecks_the_entire_file_after_waiting_for_the_lock() {
    use botd_config::{BotPresentation, value::Avatar};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("chief.toml");
    let original = "description='old' # private\ninstructions='hidden'\navatar_still='avatars/poster.png'\navatar='orbit'\n";
    fs::write(&path, original).unwrap();
    let planned =
        BotPresentation::plan(&path, original, Some("new".into()), Some(Avatar::Blink)).unwrap();
    let diff = planned.diff();
    assert!(diff.contains("new") && diff.contains("blink"));
    for hidden in ["private", "hidden", "poster"] {
        assert!(!diff.contains(hidden));
    }
    let lock = fs::File::create(root.path().join(".chief.toml.lock")).unwrap();
    lock.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let save = std::thread::spawn(move || planned.apply(|| tx.send(()).unwrap()));
    rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let concurrent = original.replace("poster", "updated");
    fs::write(&path, &concurrent).unwrap();
    drop(lock);
    assert!(matches!(save.join().unwrap(), Err(Error::Changed(_))));
    assert_eq!(fs::read_to_string(&path).unwrap(), concurrent);
}
