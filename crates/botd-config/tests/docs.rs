//! The configuration page, `docs/configuration.md`, is generated from the schema.
//!
//! Run with `BOTD_BLESS=1` to rewrite the page's generated tables.

use std::path::{Path, PathBuf};

use botd_config::{FileKind, check_text, describe};

fn page_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/configuration.md")
}

#[test]
fn configuration_page_matches_the_schema() {
    let path = page_path();
    let page = std::fs::read_to_string(&path).expect("read configuration.md");
    let generated = describe::fill_reference(&page).expect("every table has a marker");
    if std::env::var_os("BOTD_BLESS").is_some() {
        std::fs::write(&path, &generated).expect("write configuration.md");
        return;
    }
    assert!(
        page == generated,
        "configuration.md differs from the schema; run `BOTD_BLESS=1 cargo test -p botd-config --test docs`"
    );
}

#[test]
fn fill_reference_rejects_a_page_missing_a_table() {
    let error = describe::fill_reference("no tables here").unwrap_err();
    assert!(error.contains("config.server"), "{error}");
}

/// Every TOML example on the page is valid for the file it shows.
#[test]
fn configuration_page_examples_are_valid() {
    let page = std::fs::read_to_string(page_path()).expect("read configuration.md");
    let mut examples = 0;
    let mut lines = page.lines();
    while let Some(line) = lines.next() {
        let Some(info) = line.strip_prefix("```toml") else {
            continue;
        };
        let body: Vec<&str> = lines
            .by_ref()
            .take_while(|l| !l.starts_with("```"))
            .collect();
        let shown = Path::new(info.trim());
        let kind = if info.trim().is_empty() {
            FileKind::Config
        } else {
            FileKind::of_path(shown).expect("examples show files with a schema")
        };
        let text = body.join("\n");
        if let Err(problems) = check_text(kind, shown, &text) {
            panic!("example is invalid:\n{text}\n{problems:?}");
        }
        examples += 1;
    }
    assert!(examples >= 10, "found only {examples} examples");
}

/// A secret typed into a command line is visible to every process on the
/// machine, so no example on the page does that: a command that sets the
/// `env` table, which holds the secret values themselves, is never shown.
#[test]
fn configuration_page_puts_no_secret_in_a_command_line() {
    let page = std::fs::read_to_string(page_path()).expect("read configuration.md");
    let uses_env_table = |code: &str| {
        code.match_indices(".env")
            .any(|(at, _)| matches!(code[at + 4..].chars().next(), Some(' ' | '=' | '.')))
    };
    let commands: Vec<&str> = page
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|code| code.contains("config set") || code.starts_with("-c "))
        .collect();
    assert!(!commands.is_empty(), "the page shows no config set command");
    for code in commands {
        assert!(!uses_env_table(code), "puts a secret in argv: {code}");
    }
}
