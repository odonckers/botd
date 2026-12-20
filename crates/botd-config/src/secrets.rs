//! Hiding the keys that hold secrets from a text that is about to be shown.
//!
//! A diff shows two lines of context around a change, and the line next to
//! a change can be a key that holds a secret. So the text is made safe
//! before it is compared: every line of a secret key's value is replaced, in
//! the old text and in the new, and what is left is what may be shown.

use std::ops::Range;

use toml_edit::{Document, Item};

use crate::load::{FileKind, KeyPath, resolve};

/// What stands in for a line that holds a secret.
const HIDDEN: &str = "<secret value not shown>";

/// `text` with every line of every secret value replaced. A text that is not
/// TOML shows nothing, since its secrets cannot be told from the rest.
pub(crate) fn hide(kind: FileKind, text: &str) -> String {
    let Ok(doc) = Document::parse(text) else {
        return String::new();
    };
    let mut spans = Vec::new();
    let mut path = KeyPath::new();
    collect(kind, doc.as_item(), &mut path, &mut spans);
    if spans.is_empty() {
        return text.to_owned();
    }
    let mut hidden = vec![false; text.lines().count().max(1)];
    for span in spans {
        let first = text[..span.start.min(text.len())].matches('\n').count();
        let last = text[..span.end.min(text.len())]
            .trim_end_matches('\n')
            .matches('\n')
            .count();
        for line in first..=last.min(hidden.len() - 1) {
            hidden[line] = true;
        }
    }
    let mut out = String::with_capacity(text.len());
    for (line, hide) in text.lines().zip(hidden) {
        out.push_str(if hide { HIDDEN } else { line });
        out.push('\n');
    }
    out
}

/// The byte ranges of the values of keys that hold secrets, below `item`.
fn collect(kind: FileKind, item: &Item, path: &mut KeyPath, spans: &mut Vec<Range<usize>>) {
    let Some(table) = item.as_table_like() else {
        return;
    };
    for (name, child) in table.iter() {
        path.push(name.to_owned());
        match resolve(kind.schema(), path) {
            Ok(def) if def.kind.holds_secrets() => whole(child, spans),
            // A table, or a name the schema does not know, which a file that
            // passed its check does not have: look inside.
            _ => collect(kind, child, path, spans),
        }
        path.pop();
    }
}

/// The range of `item` and of everything in it: a table written with its own
/// header has a range for the header alone, and one written in dotted keys
/// has none.
fn whole(item: &Item, spans: &mut Vec<Range<usize>>) {
    spans.extend(item.span());
    if let Some(table) = item.as_table_like() {
        for (_, child) in table.iter() {
            whole(child, spans);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "[schedule]\nenabled = true\n\n[profiles.work]\nbinary = \"claude\"\nenv = { KEY = \"sk-secret\", OTHER = \"x\" }\n\n[profiles.home.env]\nTOKEN = \"sk-more\"\n\n[ask]\nmode = \"once\"\n";

    #[test]
    fn a_secret_value_is_not_in_the_text_that_is_shown() {
        let shown = hide(FileKind::Config, FILE);
        assert!(!shown.contains("sk-"), "{shown}");
        assert!(shown.contains("enabled = true"));
        assert!(shown.contains("binary = \"claude\""));
        assert!(shown.contains("mode = \"once\""));
        assert_eq!(shown.lines().count(), FILE.lines().count());
    }

    #[test]
    fn dotted_keys_and_quoted_keys_are_found_too() {
        let text = "[profiles.work]\nbinary = \"claude\"\nenv.KEY = \"sk-dotted\"\n";
        assert!(!hide(FileKind::Config, text).contains("sk-"));
        let quoted = "profiles.\"work\".\"env\" = { KEY = \"sk-quoted\" }\n";
        assert!(!hide(FileKind::Config, quoted).contains("sk-"));
    }

    #[test]
    fn a_text_that_is_not_toml_shows_nothing() {
        assert_eq!(hide(FileKind::Config, "env = {{ sk-1"), "");
    }
}
