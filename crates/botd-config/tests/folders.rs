//! `[[folders]]`: settings by folder, between `config.toml` and the project file.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use botd_config::{Effective, Error, Location, Origin, Problem, Shown, Sources, XdgPaths};
use common::paths_in;

fn write_config(paths: &XdgPaths, text: &str) {
    let path = paths.path(Location::ConfigFile);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn load_in(
    paths: &XdgPaths,
    root: &Path,
    env: &[(String, String)],
    flags: &[String],
) -> Result<Effective, Error> {
    botd_config::load(&Sources {
        paths,
        project_root: Some(root),
        env,
        flags,
        key_names: None,
    })
}

fn prefix(e: &Effective) -> (Shown, Origin) {
    let s = e.get("git.branch_prefix").unwrap();
    (s.value, s.origin)
}

fn project_dir(base: &Path, rel: &str) -> PathBuf {
    let dir = base.join(rel);
    fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn entry(folder: &Path, value: &str) -> String {
    format!(
        "[[folders]]\npath = {:?}\n[folders.git]\nbranch_prefix = {value:?}\n",
        folder.display().to_string()
    )
}

/// `[[folders]]` is an array of tables, so its entries go after every plain table.
fn config(plain: &str, entries: &[String]) -> String {
    format!("{plain}\n{}", entries.join("\n"))
}

#[test]
fn the_narrowest_folder_wins_whatever_the_order_in_the_file() {
    let home = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let work = project_dir(base.path(), "work");
    let deep = project_dir(base.path(), "work/clients/acme");
    let repo = project_dir(base.path(), "work/clients/acme/app");
    let toml = config(
        "[git]\nbranch_prefix = \"config\"\n",
        &[
            entry(&deep, "narrow"),
            entry(&work, "wide"),
            entry(&work.join("elsewhere"), "other"),
        ],
    );
    write_config(&paths, &toml);
    let e = load_in(&paths, &repo, &[], &[]).unwrap();
    let (value, origin) = prefix(&e);
    assert_eq!(value, Shown::Toml("\"narrow\"".into()));
    assert!(matches!(origin, Origin::Folder(_)), "{origin:?}");

    // A project that only the wide folder holds gets the wide value.
    let sibling = project_dir(base.path(), "work/other");
    assert_eq!(
        prefix(&load_in(&paths, &sibling, &[], &[]).unwrap()).0,
        Shown::Toml("\"wide\"".into())
    );
}

#[test]
fn a_sibling_that_shares_a_name_prefix_is_not_held() {
    let home = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let work = project_dir(base.path(), "work");
    let workshop = project_dir(base.path(), "workshop/x");
    write_config(&paths, &entry(&work, "work"));
    let e = load_in(&paths, &workshop, &[], &[]).unwrap();
    assert_eq!(
        prefix(&e),
        (Shown::Toml("\"botd\"".into()), Origin::Default)
    );
    // The folder itself holds a project at its own root.
    let e = load_in(&paths, &work, &[], &[]).unwrap();
    assert_eq!(prefix(&e).0, Shown::Toml("\"work\"".into()));
}

#[test]
fn a_tilde_path_is_the_home_directory() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let repo = project_dir(home.path(), "work/x");
    write_config(
        &paths,
        "[[folders]]\npath = \"~/work\"\n[folders.git]\nbranch_prefix = \"home\"\n",
    );
    let e = load_in(&paths, &repo, &[], &[]).unwrap();
    assert_eq!(prefix(&e).0, Shown::Toml("\"home\"".into()));
}

#[test]
fn the_project_file_env_and_flags_still_win() {
    let home = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let work = project_dir(base.path(), "work");
    let repo = project_dir(base.path(), "work/app");
    write_config(&paths, &entry(&work, "folder"));
    assert_eq!(
        prefix(&load_in(&paths, &repo, &[], &[]).unwrap()).0,
        Shown::Toml("\"folder\"".into())
    );

    fs::write(
        repo.join(".botd.toml"),
        "[git]\nbranch_prefix = \"project\"\n",
    )
    .unwrap();
    let e = load_in(&paths, &repo, &[], &[]).unwrap();
    let (value, origin) = prefix(&e);
    assert_eq!(value, Shown::Toml("\"project\"".into()));
    assert!(matches!(origin, Origin::ProjectFile(_)));

    let env = [("BOTD_GIT_BRANCH_PREFIX".to_owned(), "env".to_owned())];
    let e = load_in(&paths, &repo, &env, &[]).unwrap();
    assert_eq!(prefix(&e).0, Shown::Toml("\"env\"".into()));

    let flags = ["git.branch_prefix=flag".to_owned()];
    let e = load_in(&paths, &repo, &env, &flags).unwrap();
    assert_eq!(prefix(&e).0, Shown::Toml("\"flag\"".into()));
}

#[test]
fn a_folder_sets_the_default_model_that_names_a_profile() {
    let home = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let work = project_dir(base.path(), "work/app");
    let own = project_dir(base.path(), "own/app");
    let toml = format!(
        "[profiles.work]\nharness = \"claude\"\nhome = \"/tmp/claude-work\"\n\
         [profiles.personal]\nharness = \"claude\"\nhome = \"/tmp/claude-personal\"\n\
         [threads]\ndefault_model = \"personal/sonnet\"\n\
         [[folders]]\npath = {:?}\n[folders.threads]\ndefault_model = \"work/sonnet\"\n",
        base.path().join("work").display().to_string()
    );
    write_config(&paths, &toml);
    let model = |root: &Path| {
        let e = load_in(&paths, root, &[], &[]).unwrap();
        e.config.threads.default_model.as_str().to_owned()
    };
    assert_eq!(model(&work), "work/sonnet");
    assert_eq!(model(&own), "personal/sonnet");
}

fn rejected(paths: &XdgPaths, repo: &Path) -> Vec<botd_config::Diagnostic> {
    match load_in(paths, repo, &[], &[]) {
        Err(Error::Invalid(d)) => d,
        other => panic!("expected invalid config, got {other:?}"),
    }
}

#[test]
fn a_key_that_is_not_project_scoped_is_reported_where_the_entry_sets_it() {
    let home = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let repo = project_dir(base.path(), "work/app");
    let toml = format!(
        "[[folders]]\npath = {:?}\n[folders.threads]\npermission_mode = \"auto\"\n",
        base.path().join("work").display().to_string()
    );
    write_config(&paths, &toml);
    let d = rejected(&paths, &repo);
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].problem, Problem::NotProjectScoped);
    assert_eq!(d[0].key.as_deref(), Some("threads.permission_mode"));
    let Origin::Folder(pos) = &d[0].origin else {
        panic!("{:?}", d[0].origin)
    };
    assert_eq!(pos.line, 4);
    assert!(d[0].to_string().contains("`[[folders]]` entry"), "{}", d[0]);
}

#[test]
fn scripts_and_worktree_setup_are_not_allowed_in_a_folder() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let repo = project_dir(home.path(), "work/app");
    write_config(
        &paths,
        "[[folders]]\npath = \"~/work\"\n[folders.worktree]\nsetup = [\"make\"]\n",
    );
    let d = rejected(&paths, &repo);
    assert!(matches!(d[0].problem, Problem::UnknownKey { .. }), "{d:?}");
}

#[test]
fn a_relative_path_is_refused_and_a_missing_path_is_reported() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let repo = project_dir(home.path(), "work/app");
    write_config(
        &paths,
        "[[folders]]\npath = \"work\"\n[folders.git]\nbranch_prefix = \"x\"\n",
    );
    let d = rejected(&paths, &repo);
    assert_eq!(d.len(), 1);
    assert!(matches!(d[0].problem, Problem::Invalid(_)));
    assert_eq!(d[0].key.as_deref(), Some("path"));
    assert!(matches!(d[0].origin, Origin::Folder(_)));

    write_config(
        &paths,
        "[[folders]]\n[folders.git]\nbranch_prefix = \"x\"\n",
    );
    let d = rejected(&paths, &repo);
    assert_eq!(d[0].problem, Problem::Missing);
}

#[test]
fn an_error_in_an_entry_fails_the_load_even_for_a_project_it_does_not_hold() {
    let home = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let repo = project_dir(base.path(), "elsewhere");
    let toml = format!(
        "[[folders]]\npath = {:?}\n[folders.git]\nbranch_prefx = \"x\"\n",
        base.path().join("work").display().to_string()
    );
    write_config(&paths, &toml);
    let d = rejected(&paths, &repo);
    assert!(matches!(d[0].problem, Problem::UnknownKey { .. }), "{d:?}");
}
