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

use serde::Serialize;
use serde::de::DeserializeOwned;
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

    /// Whether no secret is held, so there is nothing to replace.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    /// Redacts every string in `value`, object keys included. Returns
    /// whether anything changed.
    pub fn redact_value(&self, value: &mut Value) -> bool {
        self.walk(value, false)
    }

    /// Redacts `value` as the JSON it serializes to and builds it again from
    /// the result, so a typed event or command is redacted without a walk
    /// over its fields. A value no secret is in is left as it is. Returns
    /// whether anything changed, or why the value does not survive the
    /// round trip, in which case it is unchanged.
    pub fn redact_json<T>(&self, value: &mut T) -> Result<bool, serde_json::Error>
    where
        T: Serialize + DeserializeOwned,
    {
        if self.is_empty() {
            return Ok(false);
        }
        let mut json = serde_json::to_value(&*value)?;
        let changed = self.redact_value(&mut json);
        if changed {
            *value = serde_json::from_value(json)?;
        }
        Ok(changed)
    }

    /// [`redact_value`](Self::redact_value), and a NUL, which `jsonb` cannot
    /// hold, becomes U+FFFD, as read models do. For a step's body.
    pub(crate) fn scrub_value(&self, value: &mut Value) {
        self.walk(value, true);
    }

    /// Redacts every string of `value`, keys included, and with `nul` cleans
    /// NULs too. Returns whether a secret was replaced.
    fn walk(&self, value: &mut Value, nul: bool) -> bool {
        let clean = |s: &str| -> String {
            if nul {
                crate::codec::nul_free(s).into_owned()
            } else {
                s.to_owned()
            }
        };
        match value {
            Value::String(s) => {
                let cleaned = clean(s);
                let redacted = self.redact(&cleaned);
                let hit = matches!(redacted, Cow::Owned(_));
                if hit || cleaned != *s {
                    *s = redacted.into_owned();
                }
                hit
            }
            Value::Array(items) => items
                .iter_mut()
                .fold(false, |hit, v| self.walk(v, nul) | hit),
            Value::Object(map) => {
                let renamed = map
                    .keys()
                    .any(|k| (nul && k.contains('\0')) || matches!(self.redact(k), Cow::Owned(_)));
                if !renamed {
                    return map
                        .values_mut()
                        .fold(false, |hit, v| self.walk(v, nul) | hit);
                }
                let mut hit = false;
                for (key, mut item) in std::mem::take(map) {
                    let cleaned = clean(&key);
                    let redacted = self.redact(&cleaned);
                    hit |= matches!(redacted, Cow::Owned(_));
                    hit |= self.walk(&mut item, nul);
                    map.insert(redacted.into_owned(), item);
                }
                hit
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => false,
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
    fn redacting_a_value_says_whether_a_secret_was_in_it() {
        let r = redactor(&["s3cr3t-token"]);
        let mut clean = json!({ "a": ["b", 1], "k\0": "x\0y" });
        assert!(!r.redact_value(&mut clean));
        // Only a step's body is scrubbed of NULs.
        assert_eq!(clean, json!({ "a": ["b", 1], "k\0": "x\0y" }));
        let mut dirty = json!({ "a": ["with s3cr3t-token"], "s3cr3t-token": 1 });
        assert!(r.redact_value(&mut dirty));
        assert_eq!(
            dirty,
            json!({ "a": [format!("with {REDACTED}")], REDACTED: 1 })
        );
    }

    #[test]
    fn a_typed_value_is_redacted_through_its_json() {
        #[derive(Serialize, serde::Deserialize, PartialEq, Debug)]
        struct Item {
            id: u32,
            text: String,
            tags: Vec<String>,
        }
        let r = redactor(&["s3cr3t-token"]);
        let mut item = Item {
            id: 7,
            text: "uses s3cr3t-token twice: s3cr3t-token".to_owned(),
            tags: vec!["ok".to_owned(), "s3cr3t-token".to_owned()],
        };
        assert!(r.redact_json(&mut item).unwrap());
        assert_eq!(
            item,
            Item {
                id: 7,
                text: format!("uses {REDACTED} twice: {REDACTED}"),
                tags: vec!["ok".to_owned(), REDACTED.to_owned()],
            }
        );
        assert!(!r.redact_json(&mut item).unwrap());
        assert!(!Redactor::new().redact_json(&mut item).unwrap());
    }

    #[test]
    fn a_nul_in_a_body_becomes_the_replacement_character() {
        let r = Redactor::new();
        let mut body = json!({ "out": "a\0b", "k\0": ["\0"] });
        r.scrub_value(&mut body);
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
