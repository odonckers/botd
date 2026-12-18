//! Keeping secrets out of what the model is shown. Whatever a tool brings
//! back goes into the conversation, which is sent to the model's API and
//! written to a file, so the instances' keys and the thread's tool token are
//! replaced there, wherever a command printed them or a page repeated them.
//!
//! The rule is the one botd's store applies to its activity log: a secret is
//! replaced as written and as JSON writes it, longest first, and one shorter
//! than six characters is left alone because it would match inside ordinary
//! words. This crate may not depend on the store, so the rule is kept here.

use std::borrow::Cow;
use std::sync::Arc;

/// What replaces a secret.
pub const REDACTED: &str = "[redacted]";
/// The shortest secret that is replaced.
const MIN_SECRET_LEN: usize = 6;

#[derive(Clone, Default)]
pub struct Redactor {
    forms: Arc<Vec<String>>,
}

impl Redactor {
    pub fn new<S: AsRef<str>>(secrets: impl IntoIterator<Item = S>) -> Self {
        Self::default().with(secrets)
    }

    /// This redactor and `more`.
    #[must_use]
    pub fn with<S: AsRef<str>>(&self, more: impl IntoIterator<Item = S>) -> Self {
        let mut forms = self.forms.as_ref().clone();
        for secret in more {
            let secret = secret.as_ref();
            if secret.chars().count() < MIN_SECRET_LEN {
                continue;
            }
            forms.push(secret.to_owned());
            if let Ok(quoted) = serde_json::to_string(secret) {
                let escaped = &quoted[1..quoted.len() - 1];
                if escaped != secret {
                    forms.push(escaped.to_owned());
                }
            }
        }
        forms.sort_by_key(|f| std::cmp::Reverse(f.len()));
        forms.dedup();
        Self {
            forms: Arc::new(forms),
        }
    }

    pub fn redact<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut out = Cow::Borrowed(text);
        for form in self.forms.iter() {
            if out.contains(form.as_str()) {
                out = Cow::Owned(out.replace(form.as_str(), REDACTED));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_replaced_as_written_and_as_json_writes_it() {
        let r = Redactor::new(["sk-live-1234", "quo\"te-secret"]);
        assert_eq!(r.redact("key=sk-live-1234!"), "key=[redacted]!");
        assert_eq!(
            r.redact(r#"{"a":"quo\"te-secret"}"#),
            r#"{"a":"[redacted]"}"#
        );
    }

    #[test]
    fn a_short_secret_is_left_alone_and_a_longer_one_goes_whole() {
        let r = Redactor::new(["abc", "token-1", "token-12345"]);
        assert_eq!(r.redact("abc token-12345"), "abc [redacted]");
    }

    #[test]
    fn text_with_no_secret_is_not_copied() {
        let r = Redactor::new(["sk-live-1234"]);
        assert!(matches!(r.redact("nothing here"), Cow::Borrowed(_)));
    }
}
