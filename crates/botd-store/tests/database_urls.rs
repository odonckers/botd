//! `Target::from_url` takes the same URLs `store.database` does.
//!
//! The rule is in `src/url.rs`, and `botd-config` has its own copy, because
//! the two crates cannot depend on each other. Both test the rows of
//! `botd-config/tests/database_urls.tsv`, so a URL one accepts and the other
//! refuses fails a test in whichever crate changed.

use botd_store::Target;

const TABLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../botd-config/tests/database_urls.tsv"
);

#[test]
fn every_row_of_the_table_is_decided_as_it_says() {
    let table = std::fs::read_to_string(TABLE).unwrap_or_else(|e| panic!("{TABLE}: {e}"));
    let rows: Vec<_> = table
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .collect();
    assert!(rows.len() > 40, "the table was not read");
    for row in rows {
        let (verdict, url) = row
            .split_once('\t')
            .expect("a row is `ok` or `bad`, a tab, and a URL");
        let parsed = Target::from_url(url);
        match verdict {
            "ok" => {
                let target = parsed.unwrap_or_else(|e| panic!("{url} is refused: {e}"));
                // The URL a target prints names the same place and role.
                let again = Target::from_url(&target.url()).expect("a target's own URL parses");
                assert_eq!(again.to_string(), target.to_string(), "{url}");
            }
            "bad" => {
                let error = parsed.expect_err(&format!("{url} is accepted"));
                // The reasons never quote the URL, which may hold a password.
                assert!(!error.to_string().contains("hunter2"), "{url}: {error}");
            }
            other => panic!("unknown verdict `{other}`"),
        }
    }
}
