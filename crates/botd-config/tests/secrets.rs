//! `invariant.config_holds_no_secrets`, as far as this crate reaches: no value
//! of `profiles.<profile>.env`, and no rejected value of a key that names a
//! credential, appears in anything this crate prints.

mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use botd_config::{Effective, Error, FileKind, Location, Sources, XdgPaths, check_text, describe};
use common::paths_in;
use proptest::prelude::*;

/// A value as a TOML basic string.
fn toml_string(value: &str) -> String {
    let mut out = String::from('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn write(paths: &XdgPaths, text: &str) -> std::path::PathBuf {
    let path = paths.path(Location::ConfigFile);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

fn load(paths: &XdgPaths, env: &[(&str, &str)], flags: &[String]) -> Result<Effective, Error> {
    let env: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect();
    botd_config::load(&Sources {
        paths,
        project_root: None,
        env: &env,
        flags,
    })
}

/// Everything this crate can print about a load: the effective config by
/// `Debug`, every setting by `Display` and `Debug`, `get` of the table and of
/// a variable in it, and any error by `Display` and `Debug`.
fn printed(result: &Result<Effective, Error>) -> Vec<String> {
    match result {
        Ok(e) => {
            let mut out = vec![format!("{e:?}"), format!("{:?}", e.config)];
            for s in e.settings() {
                out.push(s.to_string());
                out.push(format!("{s:?}"));
            }
            for key in ["profiles.work.env", "profiles.work.env.NAME"] {
                match e.get(key) {
                    Ok(s) => out.extend([s.to_string(), format!("{s:?}")]),
                    Err(d) => out.extend([d.to_string(), format!("{d:?}")]),
                }
            }
            out
        }
        Err(error) => vec![error.to_string(), format!("{error:?}")],
    }
}

fn printed_check(path: &Path, text: &str) -> Vec<String> {
    match check_text(FileKind::Config, path, text) {
        Ok(()) => Vec::new(),
        Err(ds) => ds
            .iter()
            .flat_map(|d| [d.to_string(), format!("{d:?}")])
            .collect(),
    }
}

fn assert_hidden(marker: &str, how: &str, texts: &[String]) -> Result<(), TestCaseError> {
    for text in texts {
        prop_assert!(!text.contains(marker), "{how} printed the secret: {text}");
    }
    Ok(())
}

/// A secret: a marker of letters and digits, which survives any escaping and
/// so finds an escaped leak too, then arbitrary text.
fn secret() -> impl Strategy<Value = (String, String)> {
    ("sk[A-Za-z0-9]{16}", "[^\0]{0,16}").prop_map(|(marker, tail)| {
        let value = format!("{marker}{tail}");
        (marker, value)
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn no_value_of_an_env_table_is_printed((marker, value) in secret()) {
        let home = tempfile::tempdir().unwrap();
        let paths = paths_in(home.path());
        let file = paths.path(Location::ConfigFile);
        let quoted = toml_string(&value);
        let table = format!("{{ NAME = {quoted} }}");
        let driver = "[profiles.work]\nharness = \"claude\"\n";

        // Through the file.
        let text = format!("{driver}env = {table}\n");
        write(&paths, &text);
        let loaded = load(&paths, &[], &[]);
        let env = &loaded.as_ref().unwrap().config.profiles["work"].settings.env;
        prop_assert_eq!(env["NAME"].expose_secret(), value.as_str());
        prop_assert_eq!(env["NAME"].to_string(), "<redacted>");
        assert_hidden(&marker, "a file", &printed(&loaded))?;
        assert_hidden(&marker, "check", &printed_check(&file, &text))?;

        // Through `set`, then a load of what it wrote.
        write(&paths, driver);
        common::set(&file, "profiles.work.env", &table, || {}).unwrap();
        prop_assert!(fs::read_to_string(&file).unwrap().contains(&marker));
        let loaded = load(&paths, &[], &[]);
        prop_assert!(loaded.is_ok());
        assert_hidden(&marker, "set", &printed(&loaded))?;

        // Through `-c`.
        write(&paths, driver);
        let flags = [format!("profiles.work.env={table}")];
        let loaded = load(&paths, &[], &flags);
        prop_assert!(loaded.is_ok());
        assert_hidden(&marker, "-c", &printed(&loaded))?;

        // Through `BOTD_*`, which cannot set a map table's keys.
        let loaded = load(&paths, &[("BOTD_PROFILES_WORK_ENV", value.as_str())], &[]);
        prop_assert!(loaded.is_err());
        assert_hidden(&marker, "BOTD_*", &printed(&loaded))?;

        // A raw suffix can complete the string and the table. Check
        // secrecy for both valid and invalid inputs through every route.
        let raw = format!("{{ NAME = \"{value}");
        let text = format!("{driver}env = {raw}\n");
        write(&paths, &text);
        assert_hidden(&marker, "raw file", &printed(&load(&paths, &[], &[])))?;
        assert_hidden(&marker, "raw check", &printed_check(&file, &text))?;
        write(&paths, driver);
        let flags = [format!("profiles.work.env={raw}")];
        assert_hidden(&marker, "raw flag", &printed(&load(&paths, &[], &flags)))?;
        match common::set(&file, "profiles.work.env", &raw, || {}) {
            Ok(_) => assert_hidden(&marker, "raw set", &printed(&load(&paths, &[], &[])))?,
            Err(error) => assert_hidden(&marker, "raw set", &[error.to_string(), format!("{error:?}")])?,
        }

        // Escape embedded quotes before dropping the closing delimiter.
        let unfinished = quoted.strip_suffix('"').unwrap();
        // Invalid values, in the file and on the command line.
        let invalid_files = [
            format!("{driver}env = {{ NAME = [{quoted}] }}\n"),
            format!("{driver}env = {{ NAME = {{ inner = {quoted} }} }}\n"),
            format!("{driver}env = {quoted}\n"),
            format!("{driver}env = {{ NAME = {unfinished}\n"),
            format!("{driver}env_files = {{ NAME = {quoted} }}\n"),
            format!("{driver}inherit_env = [{}]\n", toml_string(&format!("{value}-"))),
        ];
        for text in &invalid_files {
            write(&paths, text);
            let loaded = load(&paths, &[], &[]);
            prop_assert!(loaded.is_err(), "{}", text);
            assert_hidden(&marker, "an invalid file", &printed(&loaded))?;
            assert_hidden(&marker, "check of an invalid file", &printed_check(&file, text))?;
        }
        write(&paths, driver);
        let invalid_text = [
            ("profiles.work.env", value.clone()),
            ("profiles.work.env", format!("{{ NAME = [{quoted}] }}")),
            ("profiles.work.env", format!("{{ NAME = {unfinished}")),
            ("profiles.work.env_files", format!("{{ NAME = {quoted} }}")),
            ("profiles.work.inherit_env", format!("{value}-")),
        ];
        for (key, text) in &invalid_text {
            let error = common::set(&file, key, text, || {}).unwrap_err();
            assert_hidden(&marker, "set", &[error.to_string(), format!("{error:?}")])?;
            let loaded = load(&paths, &[], &[format!("{key}={text}")]);
            prop_assert!(loaded.is_err(), "{}={}", key, text);
            assert_hidden(&marker, "-c", &printed(&loaded))?;
        }
    }
}

/// The schema marks the env table's values and the notifiers secret, and the
/// JSON Schema and the docs page say so.
#[test]
fn the_schema_marks_env_values_secret() {
    let secret_values: Vec<String> = FileKind::Config
        .schema()
        .keys()
        .into_iter()
        .filter(|(_, d)| d.kind.holds_secrets())
        .map(|(p, _)| p)
        .collect();
    assert_eq!(
        secret_values,
        ["profiles.<profile>.env", "notify.notifiers"]
    );

    let schema = describe::json_schema(FileKind::Config);
    assert_eq!(schema.matches("\"x-botd-secret-values\": true").count(), 2);
    let tables = describe::reference_tables();
    let (_, profiles) = tables
        .iter()
        .find(|(id, _)| id == "config.profiles")
        .unwrap();
    let env_row = profiles
        .lines()
        .find(|l| l.starts_with("| `env` "))
        .unwrap();
    assert!(env_row.contains("redacts every value"), "{env_row}");
}

/// Every key that names a credential or holds one keeps a rejected value out
/// of its errors, so a secret typed into the wrong key is not printed back.
#[test]
fn every_secret_key_hides_rejected_values() {
    for (path, def) in FileKind::Config.schema().keys() {
        if def.names_credential || def.kind.holds_secrets() {
            assert!(def.kind.hides_rejected_values(), "{path}");
        }
    }
}
