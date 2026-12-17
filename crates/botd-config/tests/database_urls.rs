//! `store.database` takes the same URLs `botd_store::Target::from_url` does.
//!
//! The rule is in `src/database_url.rs`, and `botd-store` has its own copy,
//! because the two crates cannot depend on each other. Both test the rows of
//! `database_urls.tsv`, so a URL one accepts and the other refuses fails a
//! test in whichever crate changed.

mod common;

use botd_config::value::StoreDatabase;
use botd_config::{Error, Location};
use common::{load, paths_in};

fn rows() -> Vec<(bool, &'static str)> {
    include_str!("database_urls.tsv")
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| {
            let (verdict, url) = line
                .split_once('\t')
                .expect("a row is `ok` or `bad`, a tab, and a URL");
            match verdict {
                "ok" => (true, url),
                "bad" => (false, url),
                other => panic!("unknown verdict `{other}`"),
            }
        })
        .collect()
}

#[test]
fn every_row_of_the_table_is_decided_as_it_says() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = paths.path(Location::ConfigFile);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let rows = rows();
    assert!(rows.len() > 40, "the table was not read");
    for (ok, url) in rows {
        std::fs::write(&file, format!("[store]\ndatabase = \"{url}\"\n")).unwrap();
        match (ok, load(&paths)) {
            (true, Ok(loaded)) => {
                assert_eq!(
                    loaded.config.store.database,
                    StoreDatabase::Url(url.to_owned())
                );
            }
            (false, Err(error @ Error::Invalid(_))) => {
                // A rejected value is never echoed: it may be a password
                // typed in the wrong place.
                let shown = format!("{error}");
                assert!(
                    !shown.contains("hunter2") && !shown.contains(url),
                    "{url}: {shown}"
                );
            }
            (true, other) => panic!("{url} is refused: {other:?}"),
            (false, other) => panic!("{url} is accepted: {other:?}"),
        }
    }
}

#[test]
fn managed_is_the_one_word_that_is_not_a_url() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let file = paths.path(Location::ConfigFile);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[store]\ndatabase = \"managed\"\n").unwrap();
    assert_eq!(
        load(&paths).unwrap().config.store.database,
        StoreDatabase::Managed
    );
    std::fs::write(&file, "[store]\ndatabase = \"Managed\"\n").unwrap();
    assert!(load(&paths).is_err());
}
