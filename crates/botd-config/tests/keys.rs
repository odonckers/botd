//! Names under `[keys]` are checked against the action table the caller hands
//! to the loader, and accepted as written when it hands none.

mod common;

use std::fs;

use botd_config::{
    Diagnostic, Effective, Error, KeyNames, Location, Origin, Pos, Problem, Sources,
};
use common::paths_in;

const NAMES: KeyNames<'static> = KeyNames {
    actions: &[
        ("global", "help"),
        ("global", "command_palette"),
        ("composer", "send"),
        ("threads", "new_thread"),
    ],
    script_contexts: &["threads", "transcript"],
};

fn load_text(
    text: &str,
    flags: &[&str],
    names: Option<KeyNames<'_>>,
) -> (std::path::PathBuf, Result<Effective, Error>) {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = paths.path(Location::ConfigFile);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, text).unwrap();
    let flags: Vec<String> = flags.iter().map(|f| (*f).into()).collect();
    let result = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &flags,
        key_names: names,
    });
    (file, result)
}

fn invalid(result: Result<Effective, Error>) -> Vec<Diagnostic> {
    match result {
        Err(Error::Invalid(diagnostics)) => diagnostics,
        other => panic!("expected invalid config, got {other:?}"),
    }
}

fn unknown(origin: Origin, key: &str, suggestion: Option<&str>) -> Diagnostic {
    Diagnostic {
        origin,
        key: Some(key.into()),
        problem: Problem::UnknownKey {
            suggestion: suggestion.map(str::to_owned),
        },
    }
}

const TYPOS: &str = "[keys.global]\nhelp = \"?\"\nhlep = \"f1\"\n\n[keys.composr]\nsend = \"ctrl+enter\"\nnewline = \"enter\"\n";

#[test]
fn with_an_action_table_an_unknown_context_or_action_is_an_error() {
    let (file, result) = load_text(TYPOS, &[], Some(NAMES));
    let at = |line, column| {
        Origin::ConfigFile(Pos {
            path: file.clone(),
            line,
            column,
        })
    };
    assert_eq!(
        invalid(result),
        [
            unknown(at(3, 1), "keys.global.hlep", Some("keys.global.help")),
            unknown(at(6, 1), "keys.composr", Some("keys.composer")),
        ]
    );
}

#[test]
fn without_an_action_table_any_name_is_accepted() {
    let (_, result) = load_text(TYPOS, &[], None);
    let keys = result.unwrap().config.keys;
    assert_eq!(keys["composr"]["newline"].0, ["enter"]);
    assert_eq!(keys["global"]["hlep"].0, ["f1"]);
}

#[test]
fn known_names_and_scripts_in_script_contexts_are_accepted() {
    let text = "[keys.global]\ncommand_palette = \"ctrl+p\"\n\n[keys.threads]\nnew_thread = \"n\"\n\"script.test\" = \"t\"\n\n[keys.transcript]\n\"script.lint-all\" = \"l\"\n";
    let (_, result) = load_text(text, &[], Some(NAMES));
    assert_eq!(
        result.unwrap().config.keys["threads"]["script.test"].0,
        ["t"]
    );

    let (_, result) = load_text("[keys.global]\n\"script.test\" = \"t\"\n", &[], Some(NAMES));
    assert_eq!(
        invalid(result)[0].key.as_deref(),
        Some("keys.global.\"script.test\"")
    );
    let (_, result) = load_text("[keys.threads]\n\"script.Bad\" = \"t\"\n", &[], Some(NAMES));
    assert!(matches!(
        invalid(result)[0].problem,
        Problem::UnknownKey { .. }
    ));
}

#[test]
fn a_flag_is_checked_too() {
    let (_, result) = load_text("", &["keys.global.hepl=f1"], Some(NAMES));
    assert_eq!(
        invalid(result),
        [unknown(
            Origin::Flag("keys.global.hepl".into()),
            "keys.global.hepl",
            Some("keys.global.help")
        )]
    );
    let (_, result) = load_text("", &["keys.global.hepl=f1"], None);
    assert!(result.is_ok());
}

#[test]
fn an_empty_unknown_context_is_an_error() {
    let (file, result) = load_text("[keys.composr]\n", &[], Some(NAMES));
    let at = Origin::ConfigFile(Pos {
        path: file,
        line: 1,
        column: 7,
    });
    assert_eq!(
        invalid(result),
        [unknown(at, "keys.composr", Some("keys.composer"))]
    );
    let (_, result) = load_text("[keys.composer]\n", &[], Some(NAMES));
    assert!(result.is_ok(), "an empty known context is fine");
}

#[test]
fn unknown_contexts_are_reported_in_file_order() {
    let text = "[keys.zeta]\nhelp = \"?\"\n\n[keys.global]\nhlep = \"f1\"\n\n[keys.alpha]\n\n[keys.mid]\nx = \"y\"\n";
    let (file, result) = load_text(text, &["keys.beta.x=y"], Some(NAMES));
    let at = |line, column| {
        Origin::ConfigFile(Pos {
            path: file.clone(),
            line,
            column,
        })
    };
    let reported: Vec<(Origin, String)> = invalid(result)
        .into_iter()
        .map(|d| (d.origin, d.key.unwrap()))
        .collect();
    assert_eq!(
        reported,
        [
            (at(5, 1), "keys.global.hlep".to_owned()),
            (at(2, 1), "keys.zeta".to_owned()),
            (at(7, 7), "keys.alpha".to_owned()),
            (at(10, 1), "keys.mid".to_owned()),
            (Origin::Flag("keys.beta.x".into()), "keys.beta".to_owned()),
        ]
    );
}
