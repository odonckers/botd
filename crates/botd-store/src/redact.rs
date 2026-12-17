//! Keeping secrets out of the activity log.
//!
//! A [`Redactor`] holds the secret values botd knows of: the database
//! password, the values of config keys marked secret, and every token the
//! server mints. [`Redactor::redact`] is the one place a value is replaced,
//! and every step passes through it before it is queued or committed.
//! Whoever learns a secret calls [`Redactor::add`]; a token minted later is
//! added the moment it exists.

use std::borrow::Cow;
use std::sync::{Arc, PoisonError, RwLock};

use serde_json::Value;

/// What replaces a secret.
pub const REDACTED: &str = "[redacted]";

/// The shortest secret that is replaced. A shorter one would match inside
/// ordinary words and numbers, so the record would be ruined to hide a value
/// that anyone could guess anyway. Real keys and tokens are far longer.
pub const MIN_SECRET_LEN: usize = 6;

/// The secrets to keep out of the record. Cloning shares the set.
#[derive(Clone, Default)]
pub struct Redactor {
    secrets: Arc<RwLock<Vec<String>>>,
}

impl std::fmt::Debug for Redactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the secrets themselves.
        let count = self.read().len();
        write!(f, "Redactor({count} secrets)")
    }
}

impl Redactor {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a secret. It is replaced as written and as JSON writes it, since
    /// a body may hold it inside a string that is itself JSON. Returns
    /// `false` and adds nothing for a value under [`MIN_SECRET_LEN`]
    /// characters.
    pub fn add(&self, secret: &str) -> bool {
        if secret.chars().count() < MIN_SECRET_LEN {
            return false;
        }
        let mut forms = vec![secret.to_owned()];
        if let Ok(quoted) = serde_json::to_string(secret) {
            let escaped = quoted[1..quoted.len() - 1].to_owned();
            if escaped != secret {
                forms.push(escaped);
            }
        }
        let mut secrets = self.secrets.write().unwrap_or_else(PoisonError::into_inner);
        for form in forms {
            if !secrets.contains(&form) {
                secrets.push(form);
            }
        }
        // Longest first, so a secret that contains another goes whole.
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        true
    }

    /// `text` with every secret replaced by [`REDACTED`].
    pub fn redact<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let secrets = self.read();
        let mut out = Cow::Borrowed(text);
        for secret in secrets.iter() {
            if out.contains(secret.as_str()) {
                out = Cow::Owned(out.replace(secret.as_str(), REDACTED));
            }
        }
        out
    }

    /// Redacts every string in `value`, object keys included, and replaces a
    /// NUL, which `jsonb` cannot hold, with U+FFFD, as read models do.
    pub fn redact_value(&self, value: &mut Value) {
        match value {
            Value::String(s) => {
                let cleaned = crate::codec::nul_free(s);
                if let Cow::Owned(text) = self.redact(&cleaned) {
                    *s = text;
                } else if let Cow::Owned(text) = cleaned {
                    *s = text;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|v| self.redact_value(v)),
            Value::Object(map) => {
                let needs_rename = map
                    .keys()
                    .any(|k| k.contains('\0') || matches!(self.redact(k), Cow::Owned(_)));
                if needs_rename {
                    let old = std::mem::take(map);
                    for (key, mut item) in old {
                        let key = self.redact(&crate::codec::nul_free(&key)).into_owned();
                        self.redact_value(&mut item);
                        map.insert(key, item);
                    }
                } else {
                    map.values_mut().for_each(|v| self.redact_value(v));
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Vec<String>> {
        self.secrets.read().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn redactor(secrets: &[&str]) -> Redactor {
        let r = Redactor::new();
        for s in secrets {
            assert!(r.add(s), "{s}");
        }
        r
    }

    #[test]
    fn a_secret_is_replaced_wherever_it_appears() {
        let r = redactor(&["hunter2hunter2"]);
        assert_eq!(
            r.redact("login hunter2hunter2 then hunter2hunter2"),
            format!("login {REDACTED} then {REDACTED}")
        );
        assert_eq!(r.redact("nothing here"), "nothing here");
        assert!(matches!(r.redact("nothing here"), Cow::Borrowed(_)));
    }

    #[test]
    fn the_longer_of_two_overlapping_secrets_goes_whole() {
        let r = redactor(&["abcdef", "abcdefghijkl"]);
        assert_eq!(r.redact("x abcdefghijkl y"), format!("x {REDACTED} y"));
    }

    #[test]
    fn a_secret_that_json_escapes_is_found_in_its_escaped_form_too() {
        let secret = "pa\"ss\\word\n1";
        let r = redactor(&[secret]);
        let inner = serde_json::to_string(&json!({ "echo": secret })).unwrap();
        // A tool printed JSON that holds the secret: the text a string holds
        // has it escaped.
        let mut body = json!({ "output": inner, "raw": secret });
        r.redact_value(&mut body);
        let text = body.to_string();
        assert!(!text.contains("pa\\\"ss"), "{text}");
        assert!(!text.contains("word"), "{text}");
    }

    #[test]
    fn every_string_of_a_body_is_redacted_at_any_depth_and_in_keys() {
        let r = redactor(&["s3cr3t-token"]);
        let mut body = json!({
            "s3cr3t-token": 1,
            "input": { "headers": ["Bearer s3cr3t-token", 2, null, true] },
            "n": 5
        });
        r.redact_value(&mut body);
        assert_eq!(
            body,
            json!({
                REDACTED: 1,
                "input": { "headers": [format!("Bearer {REDACTED}"), 2, null, true] },
                "n": 5
            })
        );
    }

    #[test]
    fn a_nul_in_a_body_becomes_the_replacement_character() {
        let r = Redactor::new();
        let mut body = json!({ "out": "a\0b", "k\0": ["\0"] });
        r.redact_value(&mut body);
        assert_eq!(
            body,
            json!({ "out": "a\u{FFFD}b", "k\u{FFFD}": ["\u{FFFD}"] })
        );
    }

    #[test]
    fn a_value_too_short_to_hide_is_refused_and_changes_nothing() {
        let r = Redactor::new();
        assert!(!r.add("12345"));
        assert!(!r.add(""));
        assert_eq!(r.redact("12345 and 12345"), "12345 and 12345");
    }

    #[test]
    fn a_secret_added_later_applies_to_every_clone() {
        let r = Redactor::new();
        let shared = r.clone();
        assert_eq!(shared.redact("tok-abcdef"), "tok-abcdef");
        r.add("tok-abcdef");
        assert_eq!(shared.redact("tok-abcdef"), REDACTED);
    }

    #[test]
    fn debug_never_prints_a_secret() {
        let r = redactor(&["hunter2hunter2"]);
        assert!(!format!("{r:?}").contains("hunter"));
    }
}
