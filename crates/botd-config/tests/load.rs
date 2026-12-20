//! Loading: validation, layering, project files and reload.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use botd_config::BotDocument;
use botd_config::schema::{PresetFile, Scope};
use botd_config::value::{PermissionMode, RunIn};
use botd_config::{
    Diagnostic, Error, FileKind, LiveConfig, Location, Origin, Pos, Problem, Shown, Sources,
    XdgPaths,
};
use common::{concrete, load, paths_in, sample};

fn write_config(paths: &XdgPaths, text: &str) -> PathBuf {
    let path = paths.path(Location::ConfigFile);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

fn invalid(result: Result<botd_config::Effective, Error>) -> Vec<Diagnostic> {
    match result {
        Err(Error::Invalid(diagnostics)) => diagnostics,
        other => panic!("expected invalid config, got {other:?}"),
    }
}

fn at(path: &Path, line: usize, column: usize) -> Origin {
    Origin::ConfigFile(Pos {
        path: path.to_owned(),
        line,
        column,
    })
}

#[test]
fn an_unknown_key_is_reported_with_file_line_column_and_nearest_key() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = write_config(
        &paths,
        "[threads]\nrun_in = \"worktree\"\n  permision_mode = \"auto\"\n",
    );
    let diagnostics = invalid(load(&paths));
    assert_eq!(
        diagnostics,
        vec![Diagnostic {
            origin: at(&file, 3, 3),
            key: Some("threads.permision_mode".into()),
            problem: Problem::UnknownKey {
                suggestion: Some("threads.permission_mode".into())
            },
        }]
    );
    let shown = diagnostics[0].to_string();
    assert!(
        shown.starts_with(&format!("{}:3:3: unknown key", file.display())),
        "{shown}"
    );
}

#[test]
fn an_unknown_table_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = write_config(&paths, "[thread]\nrun_in = \"worktree\"\n");
    let diagnostics = invalid(load(&paths));
    assert_eq!(diagnostics[0].origin, at(&file, 1, 2));
    assert_eq!(
        diagnostics[0].problem,
        Problem::UnknownKey {
            suggestion: Some("threads".into())
        }
    );
}

#[test]
fn wrong_types_and_values_outside_the_allowed_set_are_errors() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = write_config(
        &paths,
        "[threads]\npermission_mode = \"yolo\"\n[schedule]\nenabled = \"yes\"\n[server]\nlog_retention = \"two weeks\"\n",
    );
    let diagnostics = invalid(load(&paths));
    let found: Vec<(Origin, Option<String>)> = diagnostics
        .iter()
        .map(|d| {
            assert!(matches!(d.problem, Problem::Invalid(_)), "{d}");
            (d.origin.clone(), d.key.clone())
        })
        .collect();
    assert_eq!(
        found,
        vec![
            (at(&file, 2, 19), Some("threads.permission_mode".into())),
            (at(&file, 4, 11), Some("schedule.enabled".into())),
            (at(&file, 6, 17), Some("server.log_retention".into())),
        ]
    );
}

#[test]
fn a_syntax_error_is_located() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = write_config(&paths, "[threads]\nrun_in = \n");
    let diagnostics = invalid(load(&paths));
    assert!(matches!(diagnostics[0].problem, Problem::Syntax(_)));
    assert!(
        matches!(&diagnostics[0].origin, Origin::ConfigFile(p) if p.path == file && p.line == 2)
    );
}

#[test]
fn an_empty_or_missing_file_gives_the_documented_defaults() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let missing = load(&paths).unwrap();
    write_config(&paths, "");
    let empty = load(&paths).unwrap();
    assert_eq!(missing.config, empty.config);
    let config = empty.config;
    assert_eq!(
        config.threads.permission_mode,
        PermissionMode::AutoAcceptEdits
    );
    assert_eq!(
        config.store.durability,
        botd_config::value::Durability::Full
    );
    assert_eq!(config.server.listen, []);
    assert_eq!(
        config.profiles.keys().collect::<Vec<_>>(),
        ["claude", "codex"]
    );
    assert_eq!(config.profiles["codex"].binary, "codex");
    assert_eq!(
        config.hosts["local"].routes,
        [botd_config::value::Route::Socket { path: None }]
    );
    assert!(config.hosts["local"].settings.autostart);
}

#[test]
fn every_default_in_the_schema_is_valid() {
    for kind in [
        FileKind::Config,
        FileKind::Project,
        FileKind::Bot,
        FileKind::Preset,
    ] {
        for (path, def) in kind.schema().keys() {
            let botd_config::schema::DefaultValue::Toml(toml) = def.default else {
                continue;
            };
            if kind == FileKind::Project && def.scope == Scope::Machine {
                continue;
            }
            let line = format!("{} = {toml}\n", concrete(&path));
            let mut text = if path.contains('.') {
                dotted_to_table(&line)
            } else {
                line
            };
            if matches!(kind, FileKind::Bot | FileKind::Preset) {
                text.insert_str(0, "instructions = \"x\"\n");
            }
            if path.starts_with("scripts.") {
                text.push_str("command = \"x\"\n");
            }
            let result = botd_config::check_text(kind, Path::new("x.toml"), &text);
            assert!(result.is_ok(), "{kind:?} {path}: {result:?}\n{text}");
        }
    }
}

/// `a.b.c = v` as `[a.b]\nc = v`.
fn dotted_to_table(line: &str) -> String {
    let (key, value) = line.split_once(" = ").unwrap();
    let (table, leaf) = key.rsplit_once('.').unwrap();
    format!("[{table}]\n{leaf} = {value}")
}

fn project(dir: &Path, text: &str) {
    fs::write(dir.join(".botd.toml"), text).unwrap();
}

fn load_with(
    paths: &XdgPaths,
    root: &Path,
    env: &[(&str, &str)],
    flags: &[&str],
) -> Result<botd_config::Effective, Error> {
    let env: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect();
    let flags: Vec<String> = flags.iter().map(|f| (*f).into()).collect();
    botd_config::load(&Sources {
        paths,
        project_root: Some(root),
        env: &env,
        flags: &flags,
    })
}

#[test]
fn a_project_file_cannot_set_the_permission_mode() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(
        &paths,
        "[threads]\npermission_mode = \"approval_required\"\n",
    );
    project(
        repo.path(),
        "[threads]\nrun_in = \"worktree\"\npermission_mode = \"full_access\"\n",
    );
    let effective = load_with(&paths, repo.path(), &[], &[]).unwrap();
    assert_eq!(
        effective.config.threads.permission_mode,
        PermissionMode::ApprovalRequired
    );
    // The whole project file is ignored, not just the offending key.
    assert_eq!(effective.config.threads.run_in, RunIn::Project);
    assert!(effective.project.is_none());
    let rejected = &effective.project_rejected;
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].problem, Problem::NotProjectScoped);
    assert_eq!(rejected[0].key.as_deref(), Some("threads.permission_mode"));
    assert_eq!(
        rejected[0].origin,
        Origin::ProjectFile(Pos {
            path: repo.path().join(".botd.toml"),
            line: 3,
            column: 1
        })
    );
}

#[test]
fn a_project_file_cannot_set_any_key_that_is_not_project_scoped() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let machine_keys: Vec<_> = FileKind::Config
        .schema()
        .keys()
        .into_iter()
        .filter(|(_, def)| def.scope == Scope::Machine)
        .collect();
    assert!(
        machine_keys.len() > 40,
        "only {} machine keys",
        machine_keys.len()
    );
    for (path, def) in machine_keys {
        let repo = tempfile::tempdir().unwrap();
        let key = concrete(&path);
        project(
            repo.path(),
            &dotted_to_table(&format!("{key} = {}\n", sample(def))),
        );
        let effective = load_with(&paths, repo.path(), &[], &[]).unwrap();
        assert!(effective.project.is_none(), "{key} was accepted");
        assert_eq!(effective.project_rejected.len(), 1, "{key}");
        assert_eq!(
            effective.project_rejected[0].problem,
            Problem::NotProjectScoped,
            "{key}"
        );
        assert_eq!(
            effective.get(&key).unwrap().origin,
            Origin::Default,
            "{key}"
        );
    }
}

#[test]
fn a_project_file_sets_project_scoped_keys_and_its_own_tables() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    project(
        repo.path(),
        "[scripts.test]\ncommand = \"cargo test\"\n\n[worktree]\nsetup = [\"cargo fetch\"]\n\n[threads]\nrun_in = \"worktree\"\n",
    );
    let effective = load_with(&paths, repo.path(), &[], &[]).unwrap();
    assert_eq!(effective.project_rejected, []);
    assert_eq!(effective.config.threads.run_in, RunIn::Worktree);
    let project = effective.project.unwrap();
    assert_eq!(
        project.scripts.values().next().unwrap().command,
        "cargo test"
    );
    assert_eq!(project.worktree.setup, ["cargo fetch"]);
}

#[test]
fn layers_apply_in_order_and_each_value_remembers_its_layer() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let get = |e: &botd_config::Effective| e.get("git.branch_prefix").unwrap();

    let defaults = load_with(&paths, repo.path(), &[], &[]).unwrap();
    assert_eq!(
        (get(&defaults).value, get(&defaults).origin),
        (Shown::Toml("\"botd\"".into()), Origin::Default)
    );

    let file = write_config(&paths, "[git]\nbranch_prefix = \"file\"\n");
    let e = load_with(&paths, repo.path(), &[], &[]).unwrap();
    assert_eq!(
        (get(&e).value, get(&e).origin),
        (Shown::Toml("\"file\"".into()), at(&file, 2, 1))
    );

    project(repo.path(), "[git]\nbranch_prefix = \"project\"\n");
    let e = load_with(&paths, repo.path(), &[], &[]).unwrap();
    assert_eq!(get(&e).value, Shown::Toml("\"project\"".into()));
    assert!(matches!(get(&e).origin, Origin::ProjectFile(_)));

    let env = [("BOTD_GIT_BRANCH_PREFIX", "env")];
    let e = load_with(&paths, repo.path(), &env, &[]).unwrap();
    assert_eq!(
        (get(&e).value, get(&e).origin),
        (
            Shown::Toml("\"env\"".into()),
            Origin::Env("BOTD_GIT_BRANCH_PREFIX".into())
        )
    );

    let e = load_with(&paths, repo.path(), &env, &["git.branch_prefix=flag"]).unwrap();
    assert_eq!(
        (get(&e).value, get(&e).origin),
        (
            Shown::Toml("\"flag\"".into()),
            Origin::Flag("git.branch_prefix".into())
        )
    );
    assert_eq!(e.config.git.branch_prefix, "flag");
}

#[test]
fn environment_variables_are_typed_and_unknown_ones_are_errors() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let env = [
        ("BOTD_SERVER_LISTEN", "0.0.0.0:7443,[::]:7443"),
        ("BOTD_BOTS_MAX_HOPS", "3"),
        ("BOTD_PROJECT_ROOT", "/x"),
    ];
    let e = load_with(&paths, repo.path(), &env, &[]).unwrap();
    let listen: Vec<&str> = e
        .config
        .server
        .listen
        .iter()
        .map(botd_config::value::HostPort::as_str)
        .collect();
    assert_eq!(listen, ["0.0.0.0:7443", "[::]:7443"]);
    assert_eq!(e.config.bots.max_hops.get(), 3);

    for (var, value) in [
        ("BOTD_SCHEDULE_ENABLEDD", "true"),
        ("BOTD_BOTS_MAX_HOPS", "many"),
        ("BOTD_PROFILES_WORK_BINARY", "x"),
    ] {
        let diagnostics = invalid(load_with(&paths, repo.path(), &[(var, value)], &[]));
        assert_eq!(diagnostics[0].origin, Origin::Env(var.into()), "{var}");
    }
}

#[test]
fn cross_key_rules_are_enforced() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let cases = [
        ("[profiles.work]\nenabled = true\n", "profiles.work.harness"),
        ("[hosts.home]\nautostart = false\n", "hosts.home.routes"),
        (
            "[profiles.claude]\nenv = { CLAUDE_CODE_OAUTH_TOKEN = \"t\" }\n",
            "profiles.claude.env",
        ),
        (
            "[profiles.claude]\ninherit_env = [\"CLAUDE_CODE_OAUTH_REFRESH_TOKEN\"]\n",
            "profiles.claude.inherit_env",
        ),
        (
            "[profiles.claude]\nenv_files = { CLAUDE_CODE_OAUTH_TOKEN = \"~/t\" }\n",
            "profiles.claude.env_files",
        ),
        (
            "[hosts.a]\ndefault = true\nroutes = [{ kind = \"tcp\", address = \"a:1\" }]\n[hosts.local]\ndefault = true\n",
            "hosts.local.default",
        ),
        (
            "[git]\ncommit_style = \"custom\"\n",
            "git.commit_instructions",
        ),
    ];
    for (text, key) in cases {
        write_config(&paths, text);
        let diagnostics = invalid(load(&paths));
        assert_eq!(diagnostics.len(), 1, "{text}: {diagnostics:?}");
        assert!(
            matches!(diagnostics[0].problem, Problem::Conflict(_)),
            "{text}"
        );
        assert_eq!(diagnostics[0].key.as_deref(), Some(key), "{text}");
    }
}

#[test]
fn routes_are_checked_by_kind() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    for bad in [
        "routes = [{ kind = \"tcp\" }]",
        "routes = [{ kind = \"socket\", address = \"a:1\" }]",
        "routes = [{ kind = \"carrier-pigeon\" }]",
        "routes = [{ kind = \"bridge\", command = [] }]",
    ] {
        write_config(&paths, &format!("[hosts.home]\n{bad}\n"));
        let diagnostics = invalid(load(&paths));
        assert_eq!(
            diagnostics[0].key.as_deref(),
            Some("hosts.home.routes"),
            "{bad}"
        );
    }
    write_config(
        &paths,
        "[[hosts.home.routes]]\nkind = \"bridge\"\ncommand = [\"ssh\", \"box\", \"botd\", \"bridge\"]\n",
    );
    let e = load(&paths).unwrap();
    assert!(matches!(
        &e.config.hosts["home"].routes[..],
        [botd_config::value::Route::Bridge { .. }]
    ));
}

#[test]
fn notifiers_are_checked_by_kind_and_never_quote_a_url_or_secret() {
    use botd_config::value::{NotifierKind, SecretSource};
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    for bad in [
        "notifiers = [{ kind = \"command\" }]",
        "notifiers = [{ kind = \"command\", command = [] }]",
        "notifiers = [{ kind = \"system\", url = \"https://a.example\" }]",
        "notifiers = [{ kind = \"webhook\" }]",
        "notifiers = [{ kind = \"webhook\", url = \"http://hooks.example/SECRETTOKEN\" }]",
        "notifiers = [{ kind = \"webhook\", url = \"https://u@hooks.example/x\" }]",
        "notifiers = [{ kind = \"webhook\", url = \"https://a.example\", secret = \"not a name!SECRETVALUE\" }]",
        "notifiers = [{ kind = \"system\", events = [\"nonsense\"] }]",
        "idle_after = \"0s\"",
    ] {
        write_config(&paths, &format!("[notify]\n{bad}\n"));
        let diagnostics = invalid(load(&paths));
        assert!(
            diagnostics[0]
                .key
                .as_deref()
                .is_some_and(|k| k.starts_with("notify.")),
            "{bad}"
        );
        assert!(!format!("{diagnostics:?}").contains("SECRET"), "{bad}");
    }
    write_config(
        &paths,
        "[notify]\nnotifiers = [\n  { kind = \"webhook\", url = \"http://127.0.0.1:9/x\", secret = \"HOOK_SECRET\", events = [\"decision\"] },\n  { kind = \"webhook\", url = \"https://a.example/x\", secret = \"/run/secrets/hook\" },\n]\n",
    );
    let e = load(&paths).unwrap();
    let list = &e.config.notify.notifiers.0;
    assert_eq!(list.len(), 2);
    assert!(matches!(
        &list[0].kind,
        NotifierKind::Webhook {
            secret: Some(SecretSource::Env(_)),
            ..
        }
    ));
    assert!(matches!(
        &list[1].kind,
        NotifierKind::Webhook {
            secret: Some(SecretSource::File(_)),
            ..
        }
    ));
    write_config(&paths, "");
    let e = load(&paths).unwrap();
    assert_eq!(e.config.notify.notifiers.0.len(), 1);
    assert_eq!(e.config.notify.idle_after.get().as_secs(), 300);
}

#[test]
fn a_webhook_url_is_not_shown_in_the_setting_or_in_the_diff_of_a_change() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = write_config(&paths, "[notify]\nidle_after = \"10m\"\n");
    let change = botd_config::Change::Set {
        key: "notify.notifiers".to_owned(),
        value: r#"[{ kind = "webhook", url = "https://hooks.example/TOKEN123" }]"#.to_owned(),
    };
    let applied = botd_config::apply(FileKind::Config, &file, &change, None, || {}).unwrap();
    assert!(!applied.diff.contains("TOKEN123"), "{}", applied.diff);
    let setting = load(&paths).unwrap().get("notify.notifiers").unwrap();
    let Shown::Redacted(text) = setting.value else {
        panic!("the notifiers are shown");
    };
    assert!(!text.contains("TOKEN123"), "{text}");
    assert!(text.contains("url"), "{text}");
}

#[test]
fn credential_keys_hold_references_not_secrets() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let credential_keys: Vec<String> = FileKind::Config
        .schema()
        .keys()
        .into_iter()
        .filter(|(_, d)| d.names_credential)
        .map(|(p, _)| p)
        .collect();
    assert_eq!(
        credential_keys,
        [
            "profiles.<profile>.inherit_env",
            "profiles.<profile>.env_files",
            "providers.<provider>.key_file"
        ]
    );
    for bad in [
        "env_files = { ANTHROPIC_API_KEY = \"sk-ant-123\" }",
        "inherit_env = [\"sk-ant-123\"]",
    ] {
        write_config(&paths, &format!("[profiles.claude]\n{bad}\n"));
        assert!(
            matches!(invalid(load(&paths))[0].problem, Problem::Invalid(_)),
            "{bad}"
        );
    }
}

#[test]
fn bot_and_bot_files_are_checked() {
    let path = Path::new("/c/botd/bots/chief.toml");
    let missing = BotDocument::parse(path, "description = \"x\"\n").unwrap_err();
    assert_eq!(missing[0].problem, Problem::Missing);
    assert_eq!(missing[0].key.as_deref(), Some("instructions"));
    let chief = BotDocument::parse(path, "instructions = \"plan\"\nmodel = \"claude/opus\"\n")
        .unwrap()
        .file;
    assert_eq!(chief.model.unwrap().parts(), Some(("claude", "opus")));
    assert!(chief.permission_mode.is_none());

    let preset = PresetFile::parse(
        Path::new("/c/botd/presets/r.toml"),
        "instructions = \"x\"\nplan = true\nrun_in = \"worktree\"\n",
    )
    .unwrap();
    assert!(preset.plan);
    let unknown =
        PresetFile::parse(Path::new("r.toml"), "instructions = \"x\"\nplann = true\n").unwrap_err();
    assert_eq!(
        unknown[0].problem,
        Problem::UnknownKey {
            suggestion: Some("plan".into())
        }
    );
}

#[test]
fn a_reload_keeps_the_last_valid_config_and_holds_boot_keys() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(
        &paths,
        "[schedule]\nenabled = true\n[server]\nname = \"a\"\n",
    );
    let live = LiveConfig::new(load(&paths).unwrap());

    write_config(&paths, "[schedule]\nenabled = \"no\"\n");
    assert!(matches!(live.reload(load(&paths)), Err(Error::Invalid(_))));
    assert!(live.for_live_keys().config.schedule.enabled);

    write_config(
        &paths,
        "[schedule]\nenabled = false\n[server]\nname = \"b\"\n",
    );
    let pending = live.reload(load(&paths)).unwrap();
    assert_eq!(pending, ["server.name"]);
    assert!(
        !live.for_live_keys().config.schedule.enabled,
        "a live key applies at once"
    );
    assert_eq!(
        live.for_boot_keys().config.server.name,
        "a",
        "a boot key is read from the configuration the process started with"
    );
    assert_eq!(live.for_live_keys().config.server.name, "b");
}

#[test]
fn file_kind_is_guessed_from_the_path() {
    for (path, kind) in [
        ("/r/.botd.toml", Some(FileKind::Project)),
        ("/c/botd/bots/chief.toml", Some(FileKind::Bot)),
        ("/c/botd/presets/reviewer.toml", Some(FileKind::Preset)),
        ("/c/botd/config.toml", Some(FileKind::Config)),
        ("/c/botd/workflows/deploy.toml", None),
    ] {
        assert_eq!(FileKind::of_path(Path::new(path)), kind, "{path}");
    }
}

/// A reload publishes the new file as a whole, so a map entry that mixes boot
/// and live keys is built as written. Boot keys that differ from the values
/// the process started with are reported as pending, measured against the
/// start, so a later reload still reports them and a revert clears them.
#[test]
fn a_reload_reports_boot_keys_of_map_entries_added_changed_and_removed() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let start = "[profiles.old]\nharness = \"codex\"\nbinary = \"old\"\n";
    write_config(&paths, start);
    let live = LiveConfig::new(load(&paths).unwrap());

    let added = format!("{start}[profiles.work]\nharness = \"claude\"\nbinary = \"claude\"\n");
    write_config(&paths, &added);
    assert!(load(&paths).is_ok());
    assert_eq!(
        live.reload(load(&paths)).unwrap(),
        ["profiles.work.harness"]
    );
    assert_eq!(
        live.for_live_keys().config.profiles["work"].binary,
        "claude"
    );

    let changed = format!("{start}[profiles.work]\nharness = \"codex\"\nbinary = \"cx\"\n");
    write_config(&paths, &changed);
    assert_eq!(
        live.reload(load(&paths)).unwrap(),
        ["profiles.work.harness"]
    );
    assert_eq!(live.for_live_keys().config.profiles["work"].binary, "cx");

    write_config(
        &paths,
        "[profiles.work]\nharness = \"codex\"\nbinary = \"cx\"\n",
    );
    assert_eq!(
        live.reload(load(&paths)).unwrap(),
        ["profiles.old.harness", "profiles.work.harness"]
    );
    assert!(!live.for_live_keys().config.profiles.contains_key("old"));

    write_config(&paths, start);
    assert_eq!(live.reload(load(&paths)).unwrap(), Vec::<String>::new());
}

/// A cross-key problem that only the project file causes rejects the project
/// file, not the load, so a cloned repository cannot stop botd from starting.
#[test]
fn a_project_file_that_breaks_a_cross_key_rule_is_rejected_alone() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(&paths, "[git]\nbranch_prefix = \"mine\"\n");
    project(
        repo.path(),
        "[git]\ncommit_style = \"custom\"\nbranch_prefix = \"theirs\"\n",
    );
    let effective = load_with(&paths, repo.path(), &[], &[]).unwrap();
    assert!(effective.project.is_none());
    assert_eq!(effective.config.git.branch_prefix, "mine");
    assert_eq!(
        effective.config.git.commit_style,
        botd_config::value::CommitStyle::RepoConventions
    );
    let rejected = &effective.project_rejected;
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert!(matches!(rejected[0].problem, Problem::Conflict(_)));
    assert_eq!(rejected[0].key.as_deref(), Some("git.commit_instructions"));

    // A problem in config.toml itself still fails the load.
    write_config(&paths, "[git]\ncommit_style = \"custom\"\n");
    assert!(matches!(
        load_with(&paths, repo.path(), &[], &[]),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn list_text_that_starts_with_a_bracket_must_be_a_toml_array() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let env = [("BOTD_SERVER_LISTEN", "[::]:7443")];
    let diagnostics = invalid(load_with(&paths, repo.path(), &env, &[]));
    assert_eq!(
        diagnostics[0].origin,
        Origin::Env("BOTD_SERVER_LISTEN".into())
    );
    let flag = ["profiles.claude.args=[--x, --y]"];
    let diagnostics = invalid(load_with(&paths, repo.path(), &[], &flag));
    assert_eq!(
        diagnostics[0].origin,
        Origin::Flag("profiles.claude.args".into())
    );

    let env = [("BOTD_SERVER_LISTEN", "[\"[::]:7443\"]")];
    let e = load_with(&paths, repo.path(), &env, &[]).unwrap();
    assert_eq!(e.config.server.listen.len(), 1);
}

#[test]
fn durations_outside_their_bounds_are_errors() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    for bad in [
        "[server]\nprofile_probe_interval = \"0s\"\n",
        "[server]\nlog_retention = \"213503982334601d\"\n",
        "[server]\nlog_retention = \"18446744073709551616s\"\n",
        "[profiles.claude]\nidle_timeout = \"0s\"\n",
        "[git]\nfetch_interval = \"0s\"\n",
        "[worktrees]\nremove_after = \"99999999d\"\n",
    ] {
        write_config(&paths, bad);
        let diagnostics = invalid(load(&paths));
        assert!(
            matches!(diagnostics[0].problem, Problem::Invalid(_)),
            "{bad}"
        );
    }
    write_config(&paths, "[server]\nprofile_probe_interval = \"1m\"\n");
    assert!(load(&paths).is_ok());
}

#[test]
fn a_profile_runs_five_sessions_unless_set_from_1_to_64() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let max = |e: &botd_config::Effective, name: &str| {
        e.config.profiles[name].settings.max_sessions.get().get()
    };
    write_config(&paths, "[profiles.work]\nharness = \"claude\"\n");
    let e = load(&paths).unwrap();
    assert_eq!(max(&e, "claude"), 5);
    assert_eq!(max(&e, "work"), 5);
    for (text, n) in [("1", 1), ("64", 64)] {
        write_config(
            &paths,
            &format!("[profiles.claude]\nmax_sessions = {text}\n"),
        );
        assert_eq!(max(&load(&paths).unwrap(), "claude"), n);
    }
    for bad in ["0", "65", "-1", "\"3\""] {
        write_config(
            &paths,
            &format!("[profiles.claude]\nmax_sessions = {bad}\n"),
        );
        let diagnostics = invalid(load(&paths));
        assert!(
            matches!(diagnostics[0].problem, Problem::Invalid(_)),
            "{bad}"
        );
    }
}

#[test]
fn settings_lists_every_set_key_with_its_layer_including_map_entries() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = write_config(
        &paths,
        "[schedule]\nenabled = false\n[profiles.work]\nharness = \"claude\"\n[bots]\nmax_hops = 2\n",
    );
    let e = load_with(&paths, repo.path(), &[], &["schedule.enabled=true"]).unwrap();
    let found: Vec<(String, Origin)> = e.settings().map(|s| (s.key, s.origin)).collect();
    assert_eq!(
        found,
        [
            ("bots.max_hops".to_owned(), at(&file, 6, 1)),
            ("profiles.work.harness".to_owned(), at(&file, 4, 1)),
            (
                "schedule.enabled".to_owned(),
                Origin::Flag("schedule.enabled".into())
            ),
        ]
    );
    let driver = e.settings().nth(1).unwrap();
    assert_eq!(driver.value, Shown::Toml("\"claude\"".into()));
    assert_eq!(driver.def.name, "harness");
}

#[test]
fn a_secret_path_resolves_against_the_home_it_is_given() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(
        &paths,
        "[profiles.claude]\nenv_files = { A = \"~/keys/a\", B = \"/run/secrets/b\" }\n",
    );
    let config = load(&paths).unwrap().config;
    let files = &config.profiles["claude"].settings.env_files;
    let user = Some(Path::new("/home/u"));
    assert_eq!(
        files["A"].resolve(user).unwrap(),
        Path::new("/home/u/keys/a")
    );
    assert_eq!(
        files["B"].resolve(user).unwrap(),
        Path::new("/run/secrets/b")
    );
    assert_eq!(files["A"].resolve(None), None);
    assert_eq!(
        files["B"].resolve(None).unwrap(),
        Path::new("/run/secrets/b")
    );
}

/// Every duration key has bounds that rule out a busy loop and an overflow,
/// and the JSON Schema states them.
#[test]
fn every_duration_key_is_bounded_and_the_schema_says_so() {
    use botd_config::value::{DAY, Kind, StrRule};
    let schema = botd_config::describe::json_schema(FileKind::Config);
    let mut durations = 0;
    for (path, def) in FileKind::Config.schema().keys() {
        let Kind::Str(StrRule::Duration { min, max } | StrRule::DurationOrEmpty { min, max }) =
            def.kind
        else {
            continue;
        };
        durations += 1;
        assert!(0 < min && min <= max && max <= 3650 * DAY, "{path}");
    }
    assert_eq!(durations, 6);
    let probe = schema.find("\"profile_probe_interval\"").unwrap();
    let probe = &schema[probe..schema[probe..].find('}').unwrap() + probe];
    assert!(probe.contains("\"x-botd-minimum\": \"10s\""), "{probe}");
    assert!(probe.contains("\"x-botd-maximum\": \"1d\""), "{probe}");
}

/// Runs `f` on a thread and fails the test if it does not return within
/// five seconds, so a read that blocks or never ends shows as a failure.
fn promptly<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(f()).unwrap());
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .expect("returned within five seconds")
}

#[cfg(unix)]
fn mkfifo(path: &Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

/// Makes a hazard at a path, given a scratch directory outside it.
#[cfg(unix)]
type Make = fn(&Path, &Path);

/// What can sit at a path in place of a readable TOML file. Each is made at
/// `path`; `scratch` is a directory outside it for anything a link targets.
#[cfg(unix)]
fn hazards() -> Vec<(&'static str, Make)> {
    use std::os::unix::fs::symlink;
    vec![
        ("a link to /dev/zero", |path, _| {
            symlink("/dev/zero", path).unwrap();
        }),
        ("not UTF-8", |path, _| {
            fs::write(path, [0xff, 0xfe, b'\n']).unwrap();
        }),
        ("a directory", |path, _| fs::create_dir(path).unwrap()),
        ("over the size cap", |path, _| {
            let lines = usize::try_from(botd_config::MAX_FILE_BYTES).unwrap() / 10 + 1;
            let mut text = "# padding\n".repeat(lines);
            text.push_str("[schedule]\nenabled = false\n");
            fs::write(path, text).unwrap();
        }),
        ("a FIFO", |path, _| mkfifo(path)),
        ("a link to a valid file", |path, scratch| {
            let real = scratch.join("real.toml");
            fs::write(&real, "[threads]\nrun_in = \"worktree\"\n").unwrap();
            symlink(&real, path).unwrap();
        }),
    ]
}

/// A project file that cannot be read as a regular UTF-8 file under the size
/// cap is rejected alone and promptly: the load succeeds with the project
/// ignored and the reason kept. A symbolic link is refused even when it
/// points at a valid file.
#[cfg(unix)]
#[test]
fn an_unreadable_project_file_is_rejected_promptly_and_the_load_succeeds() {
    for (what, make) in hazards() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        make(&repo.path().join(".botd.toml"), scratch.path());
        let paths = paths_in(home.path());
        let root = repo.path().to_owned();
        let effective = promptly(move || {
            botd_config::load(&Sources {
                paths: &paths,
                project_root: Some(&root),
                env: &[],
                flags: &[],
            })
        })
        .unwrap_or_else(|e| panic!("{what}: the load failed: {e}"));
        assert!(effective.project.is_none(), "{what}");
        let [rejected] = &effective.project_rejected[..] else {
            panic!("{what}: {:?}", effective.project_rejected)
        };
        assert!(
            matches!(rejected.problem, Problem::Unreadable(_)),
            "{what}: {rejected:?}"
        );
        assert!(
            rejected.to_string().contains(".botd.toml"),
            "{what}: {rejected}"
        );
        assert_eq!(
            effective.get("threads.run_in").unwrap().origin,
            Origin::Default,
            "{what}"
        );
    }
}

/// The same hazards at `config.toml` fail the load promptly with an error
/// that names the file. A link is the user's own and is followed, so a link
/// to a valid file loads.
#[cfg(unix)]
#[test]
fn an_unreadable_config_file_fails_the_load_promptly() {
    for (what, make) in hazards() {
        let home = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let paths = paths_in(home.path());
        let file = paths.path(Location::ConfigFile);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        make(&file, scratch.path());
        let result = promptly(move || load(&paths).map(drop));
        if what == "a link to a valid file" {
            assert!(result.is_ok(), "{what}: {result:?}");
            continue;
        }
        match result {
            Err(Error::Io { path, .. }) => assert_eq!(path, file, "{what}"),
            other => panic!("{what}: {other:?}"),
        }
    }
}

/// `botd config check <file>` reads through the same limits.
#[cfg(unix)]
#[test]
fn check_file_refuses_a_device_promptly() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("presets/reviewer.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &file).unwrap();
    let result = promptly(move || botd_config::check_file(&file).map_err(|e| e.to_string()));
    let error = result.unwrap_err();
    assert!(error.contains("not a regular file"), "{error}");
}

/// Writing a boot key at the value it already had is not a pending restart:
/// the comparison is of effective values, not of how they are written.
#[test]
fn a_boot_key_written_at_its_effective_value_is_not_pending() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(&paths, "");
    let live = LiveConfig::new(load(&paths).unwrap());
    write_config(
        &paths,
        "[store]\ndurability = \"full\"\n\
         [profiles.claude]\nharness = \"claude\"\n\
         [hosts.local]\nautostart = true\nroutes = [{ kind = \"socket\" }]\n\
         [server]\nlisten = []\n",
    );
    assert_eq!(live.reload(load(&paths)).unwrap(), Vec::<String>::new());
    write_config(&paths, "[profiles.claude]\nharness = \"codex\"\n");
    assert_eq!(
        live.reload(load(&paths)).unwrap(),
        ["profiles.claude.harness"]
    );
}

/// `mistral` is known by name but not built in: it exists only when its table
/// is written, and then needs nothing else. A table with no key in it names
/// nothing, so one key, such as `enabled`, is what brings it in.
#[test]
fn mistral_exists_only_when_configured_and_then_has_its_defaults() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(&paths, "");
    let config = load(&paths).unwrap().config;
    assert!(!config.profiles.contains_key("mistral"));

    write_config(&paths, "[profiles.mistral]\nenabled = true\n");
    let config = load(&paths).unwrap().config;
    assert_eq!(
        config.profiles["mistral"].harness,
        botd_config::value::HarnessKind::Acp
    );
    assert_eq!(config.profiles["mistral"].binary, "vibe-acp");
}

/// `pi` is known by name and exists only when its table is written.
#[test]
fn pi_exists_only_when_configured_and_then_has_its_defaults() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(&paths, "");
    let config = load(&paths).unwrap().config;
    assert!(!config.profiles.contains_key("pi"));

    write_config(&paths, "[profiles.pi]\nenabled = true\n");
    let config = load(&paths).unwrap().config;
    assert_eq!(
        config.profiles["pi"].harness,
        botd_config::value::HarnessKind::Pi
    );
    assert_eq!(config.profiles["pi"].binary, "pi");

    write_config(&paths, "[profiles.work]\nharness = \"pi\"\n");
    let config = load(&paths).unwrap().config;
    assert_eq!(config.profiles["work"].binary, "pi");
}

/// An `acp` profile runs any agent, so botd needs to be told which one,
/// except for the one it knows by name.
#[test]
fn an_acp_instance_names_its_agent_unless_it_is_mistral() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(
        &paths,
        "[profiles.goose]\nharness = \"acp\"\nbinary = \"goose\"\nargs = [\"acp\"]\n\
         [profiles.mistral]\nbinary = \"/opt/vibe/vibe-acp\"\n",
    );
    let config = load(&paths).unwrap().config;
    assert_eq!(config.profiles["goose"].binary, "goose");
    assert_eq!(config.profiles["goose"].settings.args, ["acp"]);
    assert_eq!(config.profiles["mistral"].binary, "/opt/vibe/vibe-acp");

    write_config(&paths, "[profiles.goose]\nharness = \"acp\"\n");
    let error = load(&paths).unwrap_err().to_string();
    assert!(error.contains("profiles.goose.binary"), "{error}");
}

/// A boot key is read from the configuration the process started with; the
/// accessor for live keys is the only one that shows a reloaded boot value.
#[test]
fn boot_keys_are_read_from_the_start_and_live_keys_from_the_latest() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(&paths, "");
    let live = LiveConfig::new(load(&paths).unwrap());
    write_config(
        &paths,
        "[store]\ndurability = \"normal\"\n[schedule]\nenabled = false\n",
    );
    assert_eq!(live.reload(load(&paths)).unwrap(), ["store.durability"]);
    assert_eq!(
        live.for_boot_keys().config.store.durability,
        botd_config::value::Durability::Full
    );
    assert!(!live.for_live_keys().config.schedule.enabled);
}

/// A `-c` value with no `=` may be a secret typed without its key, so the
/// error names the flag but never its text.
#[test]
fn a_flag_without_an_equals_sign_is_not_echoed() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let error = load_with(&paths, repo.path(), &[], &["sk-ant-api03-mistyped"]).unwrap_err();
    let shown = error.to_string();
    assert!(!shown.contains("sk-ant"), "{shown}");
    assert_eq!(shown, "-c: expected `key=value`");
}

#[test]
fn the_store_database_is_managed_or_a_url_with_no_password() {
    use botd_config::value::StoreDatabase;
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let defaults = load(&paths).unwrap().config.store;
    assert_eq!(defaults.database, StoreDatabase::Managed);
    assert_eq!(defaults.postgres_bin.get(), None);

    for url in [
        "postgres://botd@db.example:5432/botd",
        "postgresql://botd@%2Fvar%2Frun%2Fpostgresql/botd",
        "postgres://botd@db.example/botd?sslmode=disable",
    ] {
        write_config(&paths, &format!("[store]\ndatabase = \"{url}\"\n"));
        let store = load(&paths).unwrap().config.store;
        assert_eq!(store.database, StoreDatabase::Url(url.to_owned()), "{url}");
    }

    // A rejected value is never printed: it may be a password typed in the wrong place.
    for url in [
        "postgres://botd:hunter2@db.example/botd",
        "postgres://botd@db.example/botd?password=hunter2",
        "postgres://db.example/botd",
        "mysql://botd@db.example/botd",
        "managed ",
    ] {
        write_config(&paths, &format!("[store]\ndatabase = \"{url}\"\n"));
        let diagnostics = invalid(load(&paths));
        assert_eq!(diagnostics.len(), 1, "{url}");
        assert!(
            matches!(diagnostics[0].problem, Problem::Invalid(_)),
            "{url}"
        );
        assert!(!diagnostics[0].to_string().contains("hunter2"), "{url}");
        assert!(!diagnostics[0].to_string().contains("mysql"), "{url}");
    }

    write_config(
        &paths,
        "[store]\npostgres_bin = \"/usr/lib/postgresql/16/bin\"\n",
    );
    let store = load(&paths).unwrap().config.store;
    assert_eq!(
        store
            .postgres_bin
            .get()
            .map(botd_config::value::CredentialPath::as_str),
        Some("/usr/lib/postgresql/16/bin")
    );
    write_config(&paths, "[store]\npostgres_bin = \"bin\"\n");
    invalid(load(&paths));
}

#[test]
fn the_inline_limit_is_a_size_with_a_unit() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    assert_eq!(
        load(&paths).unwrap().config.store.inline_limit.bytes(),
        64 * 1024
    );

    for (written, bytes) in [
        ("0B", 0),
        ("512B", 512),
        ("8KiB", 8 * 1024),
        ("2MiB", 2 * 1024 * 1024),
        ("1GiB", 1024 * 1024 * 1024),
    ] {
        write_config(&paths, &format!("[store]\ninline_limit = \"{written}\"\n"));
        let store = load(&paths).unwrap().config.store;
        assert_eq!(store.inline_limit.bytes(), bytes, "{written}");
    }

    // A bare number is ambiguous, a unit is spelled exactly, and 2GiB is past the bound.
    for bad in ["64", "64kb", "64 KiB", "-1KiB", "1.5MiB", "2GiB", "", "KiB"] {
        write_config(&paths, &format!("[store]\ninline_limit = \"{bad}\"\n"));
        let diagnostics = invalid(load(&paths));
        assert!(
            matches!(diagnostics[0].problem, Problem::Invalid(_)),
            "{bad}"
        );
    }
}

/// A provider exists only when its table is written. `mistral` and `openai`
/// are known by name and need nothing else; a `botd` profile names one.
#[test]
fn a_botd_profile_sends_its_model_calls_to_the_provider_it_names() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(&paths, "");
    let config = load(&paths).unwrap().config;
    assert!(config.providers.is_empty());

    write_config(
        &paths,
        "[providers.mistral]\nkey_file = \"~/.config/botd/keys/mistral\"\n\n\
         [profiles.mistral-api]\nharness = \"botd\"\nprovider = \"mistral\"\n",
    );
    let config = load(&paths).unwrap().config;
    let profile = &config.profiles["mistral-api"];
    assert_eq!(profile.harness, botd_config::value::HarnessKind::Botd);
    assert_eq!(profile.binary, "");
    let provider = profile.provider.as_ref().unwrap();
    assert_eq!(provider.name, "mistral");
    assert_eq!(provider.api, botd_config::value::Api::Mistral);
    assert_eq!(provider.base_url, "https://api.mistral.ai/v1");
    assert_eq!(config.providers["mistral"], *provider);
}

/// Any other provider names its wire format, and a local server names its
/// address. A `botd` profile needs a provider that exists, and no other
/// harness takes one.
#[test]
fn a_provider_names_its_format_unless_botd_knows_it() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(
        &paths,
        "[providers.local]\napi = \"openai\"\nbase_url = \"http://127.0.0.1:11434/v1/\"\n",
    );
    let config = load(&paths).unwrap().config;
    let provider = &config.providers["local"];
    assert_eq!(provider.api, botd_config::value::Api::Openai);
    assert_eq!(provider.base_url, "http://127.0.0.1:11434/v1");
    assert_eq!(provider.settings.key_file, None);

    write_config(
        &paths,
        "[providers.local]\nbase_url = \"http://127.0.0.1/v1\"\n",
    );
    let error = load(&paths).unwrap_err().to_string();
    assert!(error.contains("providers.local.api"), "{error}");

    write_config(
        &paths,
        "[providers.local]\napi = \"openai\"\nbase_url = \"ftp://nope\"\n",
    );
    let error = load(&paths).unwrap_err().to_string();
    assert!(error.contains("providers.local.base_url"), "{error}");

    for (table, key) in [
        (
            "[profiles.local]\nharness = \"botd\"\n",
            "profiles.local.provider",
        ),
        (
            "[profiles.local]\nharness = \"botd\"\nprovider = \"nowhere\"\n",
            "profiles.local.provider",
        ),
        (
            "[providers.openai]\napi = \"openai\"\n\n[profiles.claude]\nprovider = \"openai\"\n",
            "profiles.claude.provider",
        ),
    ] {
        write_config(&paths, table);
        let error = load(&paths).unwrap_err().to_string();
        assert!(error.contains(key), "{table}: {error}");
    }
}

/// The harness was called `bitloop` for a time. A profile that still says
/// `bitloop` does not load, and the error names `botd`.
#[test]
fn a_profile_with_the_old_bitloop_harness_names_botd() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(
        &paths,
        "[providers.mistral]\n\n[profiles.mistral-api]\nharness = \"bitloop\"\nprovider = \"mistral\"\n",
    );
    let error = load(&paths).unwrap_err().to_string();
    assert!(error.contains("profiles.mistral-api.harness"), "{error}");
    assert!(error.contains("`botd`"), "{error}");
}

/// The memory server was called `botmemd` for a time. A config that still
/// says `botmemd` does not load, and the error names `botd-mem`.
#[test]
fn a_config_with_the_old_memory_server_names_botd_mem() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(&paths, "[memory]\nserver = \"botmemd\"\n");
    let error = load(&paths).unwrap_err().to_string();
    assert!(error.contains("memory.server"), "{error}");
    assert!(error.contains("`botd-mem`"), "{error}");
}

/// `fetch_allow` names the hosts a `botd` profile's `fetch` may reach
/// although they are on this machine's network, and is empty by default.
#[test]
fn fetch_allow_lists_hosts_and_is_empty_by_default() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(
        &paths,
        "[providers.local]\napi = \"openai\"\n[profiles.local]\nharness = \"botd\"\nprovider = \"local\"\n",
    );
    let config = load(&paths).unwrap().config;
    assert_eq!(
        config.profiles["local"].settings.fetch_allow,
        Vec::<String>::new()
    );

    write_config(
        &paths,
        "[providers.local]\napi = \"openai\"\n[profiles.local]\nharness = \"botd\"\nprovider = \"local\"\nfetch_allow = [\"docs.internal\", \"10.0.0.7\"]\n",
    );
    let config = load(&paths).unwrap().config;
    assert_eq!(
        config.profiles["local"].settings.fetch_allow,
        ["docs.internal", "10.0.0.7"]
    );
}

/// The TUI's tables went to botui's own config. A file that still holds one
/// fails with the new place in the message, and so does a flag, and an ask
/// mode of `tui` names botui.
#[test]
fn a_table_that_moved_to_botui_names_its_new_config() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    for table in ["tui", "tools", "notifications"] {
        write_config(&paths, &format!("[{table}]\nx = true\n"));
        let diagnostics = invalid(load(&paths));
        assert_eq!(diagnostics.len(), 1, "{table}: {diagnostics:?}");
        assert_eq!(diagnostics[0].key.as_deref(), Some(table));
        let message = diagnostics[0].to_string();
        assert!(
            message.contains("moved to botui's config at `~/.config/botui/config.toml`"),
            "{message}"
        );
    }

    write_config(&paths, "");
    let diagnostics = invalid(load_with(&paths, repo.path(), &[], &["tui.mouse=false"]));
    assert!(
        diagnostics[0].to_string().contains("botui"),
        "{}",
        diagnostics[0]
    );

    write_config(&paths, "[ask]\nmode = \"tui\"\n");
    let diagnostics = invalid(load(&paths));
    assert_eq!(diagnostics[0].key.as_deref(), Some("ask.mode"));
    assert!(
        diagnostics[0]
            .to_string()
            .contains("`botui --session <id>`"),
        "{}",
        diagnostics[0]
    );
}

#[test]
fn removed_keys_table_has_no_migration_target_in_files_or_flags() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write_config(&paths, "[keys]\nquit = 'q'\n");
    let file = invalid(load(&paths));
    write_config(&paths, "");
    let flag = invalid(load_with(&paths, repo.path(), &[], &["keys.quit=q"]));
    for diagnostics in [file, flag] {
        let message = diagnostics[0].to_string();
        assert!(message.contains("[keys] was removed"), "{message}");
        assert!(!message.contains("botui"), "{message}");
    }
}
