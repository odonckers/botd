//! Bot files, souls and the one write of chief.

mod common;

use std::fs;

use botd_config::bots::{self, MAX_SOUL_CHARS, Soul};
use botd_config::{Location, XdgPaths};
use common::paths_in;

const ID: &str = "0198f2a4-7c3e-7d10-8a52-3b6f9e41c0d7";

fn bots_dir(paths: &XdgPaths) -> std::path::PathBuf {
    paths.path(Location::Bots)
}

fn write(paths: &XdgPaths, file: &str, text: &str) {
    let path = bots_dir(paths).join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn a_start_with_no_bots_directory_writes_chief_and_its_soul() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    assert!(bots::write_chief(&paths, ID).unwrap());

    let loaded = bots::load(&paths);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let [chief] = loaded.bots.as_slice() else {
        panic!("one bot expected: {loaded:?}")
    };
    assert_eq!(chief.name.as_str(), "chief");
    assert_eq!(
        chief.file.id.as_ref().map(botd_config::value::Uuid::as_str),
        Some(ID)
    );
    assert!(chief.file.instructions.contains("You are chief"));
    assert!(matches!(chief.soul.read(), Soul::Text(t) if t == bots::CHIEF_SOUL));
    let leftovers: Vec<_> = fs::read_dir(paths.path(Location::Bots).parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn chief_is_never_written_again_whatever_the_user_did() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    assert!(bots::write_chief(&paths, ID).unwrap());

    fs::remove_file(bots_dir(&paths).join("chief.toml")).unwrap();
    fs::write(bots_dir(&paths).join("chief.soul.md"), "mine").unwrap();
    assert!(!bots::write_chief(&paths, ID).unwrap());
    assert!(!bots_dir(&paths).join("chief.toml").exists());
    assert_eq!(
        fs::read_to_string(bots_dir(&paths).join("chief.soul.md")).unwrap(),
        "mine"
    );

    // An empty directory the user made counts as present.
    fs::remove_dir_all(bots_dir(&paths)).unwrap();
    fs::create_dir(bots_dir(&paths)).unwrap();
    assert!(!bots::write_chief(&paths, ID).unwrap());
    assert_eq!(bots::load(&paths).bots.len(), 0);
}

#[test]
fn a_bad_bot_file_is_reported_and_the_others_still_load() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "writer.toml", "instructions = \"You write.\"\n");
    write(&paths, "broken.toml", "description = \"no instructions\"\n");
    write(&paths, "Not-A-Name.toml", "instructions = \"x\"\n");
    write(&paths, "notes.md", "not a bot\n");

    let loaded = bots::load(&paths);
    let names: Vec<_> = loaded.bots.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["writer"]);
    let mut bad: Vec<_> = loaded
        .problems
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    bad.sort();
    assert_eq!(bad, ["Not-A-Name.toml", "broken.toml"]);
}

#[test]
fn a_bot_id_must_be_a_lowercase_uuid() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "a.toml", "id = \"nope\"\ninstructions = \"x\"\n");
    let loaded = bots::load(&paths);
    assert_eq!(loaded.bots.len(), 0);
    assert!(
        loaded.problems[0].reason.contains("UUID"),
        "{:?}",
        loaded.problems
    );
}

#[test]
fn a_missing_default_soul_is_no_soul_and_a_missing_named_soul_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "plain.toml", "instructions = \"x\"\n");
    write(
        &paths,
        "named.toml",
        "instructions = \"x\"\nsoul = \"souls/plain.md\"\n",
    );
    write(&paths, "none.toml", "instructions = \"x\"\nsoul = \"\"\n");
    write(&paths, "none.soul.md", "ignored because the key is empty");

    let loaded = bots::load(&paths);
    let soul = |name: &str| {
        loaded
            .bots
            .iter()
            .find(|b| b.name.as_str() == name)
            .unwrap()
            .soul
            .read()
    };
    assert_eq!(soul("plain"), Soul::None);
    assert_eq!(soul("none"), Soul::None);
    let Soul::Refused(reason) = soul("named") else {
        panic!("a named soul that is missing must be refused")
    };
    assert!(reason.contains("souls/plain.md"), "{reason}");

    let shared = paths.path(Location::ConfigFile);
    let shared = shared.parent().unwrap().join("souls/plain.md");
    fs::create_dir_all(shared.parent().unwrap()).unwrap();
    fs::write(&shared, "plain and dry").unwrap();
    assert_eq!(soul("named"), Soul::Text("plain and dry".to_owned()));
}

#[test]
fn a_soul_over_the_limit_is_refused_by_name_and_never_cut() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "big.toml", "instructions = \"x\"\n");
    write(&paths, "big.soul.md", &"a".repeat(MAX_SOUL_CHARS));
    let loaded = bots::load(&paths);
    assert!(matches!(loaded.bots[0].soul.read(), Soul::Text(t) if t.len() == MAX_SOUL_CHARS));

    write(&paths, "big.soul.md", &"a".repeat(MAX_SOUL_CHARS + 1));
    let Soul::Refused(reason) = loaded.bots[0].soul.read() else {
        panic!("a soul over the limit must be refused")
    };
    assert!(reason.contains("big.soul.md"), "{reason}");
}

/// The docs show the files botd writes. They must not drift from the code.
#[test]
fn the_docs_show_the_files_chief_is_written_with() {
    let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let souls = fs::read_to_string(docs.join("souls.md")).unwrap();
    let soul = bots::CHIEF_SOUL.trim_end();
    assert!(
        souls.contains(soul),
        "docs/souls.md does not show chief's soul"
    );

    let configuration = fs::read_to_string(docs.join("configuration.md")).unwrap();
    let file = bots::chief_file("<id>");
    for line in file.lines() {
        assert!(
            configuration.contains(line) || line.starts_with("id = "),
            "docs/configuration.md does not show chief's file line: {line}"
        );
    }
}
