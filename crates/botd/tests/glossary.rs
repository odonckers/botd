//! The glossary in `docs/glossary.md` is the one list of botd's words. Its
//! table of retired words is checked here against every other page, so a word
//! botd stopped using cannot come back into the docs.

use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The rows of the Markdown table under `heading`, each as its cells.
fn table(page: &str, heading: &str) -> Vec<Vec<String>> {
    let section = page
        .split_once(&format!("\n{heading}\n"))
        .unwrap_or_else(|| panic!("the glossary has no `{heading}` section"))
        .1;
    section
        .lines()
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .map(|row| {
            row.trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().to_owned())
                .collect()
        })
        .collect()
}

fn pages() -> Vec<PathBuf> {
    let mut pages = vec![repo().join("README.md")];
    let mut dirs = vec![repo().join("docs")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "md") {
                pages.push(path);
            }
        }
    }
    // The glossary defines the retired words, and the upgrade page names the
    // old ones so people can find what to change.
    pages.retain(|p| !p.ends_with("docs/glossary.md") && !p.ends_with("docs/upgrading.md"));
    pages.sort();
    pages
}

/// Whether `text` holds `word` as a whole word or phrase, in any case.
fn holds(text: &str, word: &str) -> bool {
    let text = text.to_lowercase();
    let word = word.to_lowercase();
    let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(&word).any(|(at, _)| {
        !is_word(text[..at].chars().next_back()) && !is_word(text[at + word.len()..].chars().next())
    })
}

#[test]
fn no_page_uses_a_retired_word() {
    let glossary = std::fs::read_to_string(repo().join("docs/glossary.md")).unwrap();
    let retired = table(&glossary, "## Retired words");
    assert!(retired.len() >= 4, "{retired:?}");
    let mut found = Vec::new();
    for page in pages() {
        let text = std::fs::read_to_string(&page).unwrap();
        for (n, line) in text.lines().enumerate() {
            for row in &retired {
                if holds(line, &row[0]) {
                    found.push(format!(
                        "{}:{}: {} is retired; use {}",
                        page.strip_prefix(repo()).unwrap_or(&page).display(),
                        n + 1,
                        row[0],
                        row[1]
                    ));
                }
            }
        }
    }
    assert!(found.is_empty(), "\n{}", found.join("\n"));
}

#[test]
fn every_term_is_defined_once() {
    let glossary = std::fs::read_to_string(repo().join("docs/glossary.md")).unwrap();
    let terms: Vec<String> = table(&glossary, "## Terms")
        .into_iter()
        .map(|row| row[0].to_lowercase())
        .collect();
    assert!(terms.len() >= 20, "{terms:?}");
    let mut sorted = terms.clone();
    sorted.sort();
    assert_eq!(terms, sorted, "the terms are not in alphabetical order");
    sorted.dedup();
    assert_eq!(terms.len(), sorted.len(), "a term is defined twice");
}

#[test]
fn a_retired_word_is_found_where_a_page_uses_it() {
    assert!(holds(
        "one provider instance per account",
        "provider instance"
    ));
    assert!(holds("set `driver` to claude", "`driver`"));
    assert!(!holds("a `drivers` table", "`driver`"));
    assert!(!holds("the API drivers", "API driver"));
    assert!(holds("The API driver runs", "api driver"));
}

/// Both entry points publish the agreed repository split. Compare the
/// Markdown itself so a link or a reordered row cannot drift unnoticed.
#[test]
fn component_map_matches_the_readme() {
    fn component_map(page: &str) -> &str {
        let header = "| Layer | Component | Repository | Responsibility | Builds on | Status |";
        let start = page.find(header).expect("missing repository table");
        let section = &page[start..];
        let table = section
            .split_once("\n\n")
            .map_or(section, |(table, _)| table);
        assert!(table.lines().count() > 2, "empty repository table");
        table
    }

    let readme = std::fs::read_to_string(repo().join("README.md")).unwrap();
    let page = std::fs::read_to_string(repo().join("docs/architecture.md")).unwrap();
    assert_eq!(component_map(&readme), component_map(&page));
}
