//! Keeping secrets out of what botd records. The tool endpoint's token and
//! the instance's own credentials are in pi's environment, and so in the
//! environment of every command pi runs, so a command that prints its
//! environment would put them in the transcript. They are replaced here, as
//! written and as JSON writes them, longest first. A secret shorter than six
//! characters is left alone, because it would match inside ordinary words.

use std::borrow::Cow;

use serde_json::Value;

/// What replaces a secret.
const REDACTED: &str = "[redacted]";
const MIN_SECRET_LEN: usize = 6;

#[derive(Clone, Default)]
pub struct Redactor {
    forms: Vec<String>,
}

impl Redactor {
    pub fn new<S: AsRef<str>>(secrets: impl IntoIterator<Item = S>) -> Self {
        let mut forms = Vec::new();
        for secret in secrets {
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
        Self { forms }
    }

    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut out = Cow::Borrowed(text);
        for form in &self.forms {
            if out.contains(form.as_str()) {
                out = Cow::Owned(out.replace(form.as_str(), REDACTED));
            }
        }
        out
    }

    pub fn string(&self, text: String) -> String {
        match self.text(&text) {
            Cow::Borrowed(_) => text,
            Cow::Owned(redacted) => redacted,
        }
    }

    /// `value` with every string in it redacted.
    pub fn value(&self, value: Value) -> Value {
        match value {
            Value::String(s) => Value::String(self.string(s)),
            Value::Array(items) => Value::Array(items.into_iter().map(|v| self.value(v)).collect()),
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(k, v)| (self.string(k), self.value(v)))
                    .collect(),
            ),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_replaced_as_written_and_as_json_writes_it() {
        let redactor = Redactor::new(["tok\"en-1234"]);
        assert_eq!(redactor.text("a tok\"en-1234 b"), "a [redacted] b");
        let value = serde_json::json!({"command": "echo tok\"en-1234", "n": 1});
        assert_eq!(
            redactor.value(value),
            serde_json::json!({"command": "echo [redacted]", "n": 1})
        );
    }

    #[test]
    fn a_short_secret_is_left_alone() {
        assert_eq!(Redactor::new(["abc"]).text("abc"), "abc");
    }
}
