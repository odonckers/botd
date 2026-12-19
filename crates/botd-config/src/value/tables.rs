//! Arrays of tables that say what they are in a `kind` key: a host's routes
//! and the server's notifiers. One table type describes the keys of each,
//! and one parser checks them, so the two read the same way and print the
//! same errors.

use toml_edit::{InlineTable, Value};

use super::{Kind, expected};

/// Which kinds of a table a key belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsedBy {
    /// The key means the same in every kind.
    All,
    /// The key is for this kind only.
    Kind(&'static str),
}

impl UsedBy {
    fn applies(self, kind: &str) -> bool {
        match self {
            Self::All => true,
            Self::Kind(only) => only == kind,
        }
    }

    /// How the docs name it.
    pub fn text(self) -> String {
        match self {
            Self::All => "all".to_owned(),
            Self::Kind(kind) => format!("`{kind}`"),
        }
    }
}

/// One key of a kinded table.
#[derive(Debug, Clone, Copy)]
pub struct TableKey {
    pub name: &'static str,
    pub kind: Kind,
    pub used_by: UsedBy,
    /// Whether an error about the key's value leaves the value out, since
    /// it may be a secret or carry one.
    pub private: bool,
    pub doc: &'static str,
}

impl TableKey {
    /// A key whose errors may quote its value.
    pub const fn new(name: &'static str, kind: Kind, used_by: UsedBy, doc: &'static str) -> Self {
        Self {
            name,
            kind,
            used_by,
            private: false,
            doc,
        }
    }

    /// The same key, whose errors never quote its value.
    #[must_use]
    pub const fn private(mut self) -> Self {
        self.private = true;
        self
    }
}

/// An array of tables, each with a `kind` that says which other keys it has.
#[derive(Debug)]
pub struct KindedTable {
    /// What one table is, as errors name it: `route` or `notifier`.
    pub what: &'static str,
    /// Its keys, `kind` among them.
    pub keys: &'static [TableKey],
    /// Whether the values of the whole array are secret, so botd shows only
    /// the names.
    pub secret: bool,
    /// A valid array that differs from the default, for the docs and tests.
    pub sample: &'static str,
    /// Checks a whole array.
    check: fn(&Value) -> Result<(), String>,
}

/// The key every kinded table has.
const KIND: &str = "kind";

impl PartialEq for KindedTable {
    fn eq(&self, other: &Self) -> bool {
        self.what == other.what
    }
}

impl Eq for KindedTable {}

/// One table of the array, with its `kind` read and every key checked.
pub(crate) struct Entry<'a> {
    pub kind: &'a str,
    table: &'a InlineTable,
}

impl<'a> Entry<'a> {
    pub fn get(&self, name: &str) -> Option<&'a Value> {
        self.table.get(name)
    }

    pub fn str(&self, name: &str) -> Option<&'a str> {
        self.get(name).and_then(Value::as_str)
    }

    /// The key's value, or the error that says a table of this kind needs it.
    pub fn need(&self, name: &str) -> Result<&'a Value, String> {
        self.get(name)
            .ok_or_else(|| format!("`{name}` is required for a `{}` table", self.kind))
    }
}

impl KindedTable {
    pub const fn new(
        what: &'static str,
        keys: &'static [TableKey],
        secret: bool,
        sample: &'static str,
        check: fn(&Value) -> Result<(), String>,
    ) -> Self {
        Self {
            what,
            keys,
            secret,
            sample,
            check,
        }
    }

    /// Checks that `value` is an array of this table.
    pub(crate) fn check(&self, value: &Value) -> Result<(), String> {
        (self.check)(value)
    }

    /// Reads every table of `value`, naming the one that fails.
    pub(crate) fn parse<T>(
        &self,
        value: &Value,
        one: impl Fn(&Entry<'_>) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        let array = value
            .as_array()
            .ok_or_else(|| expected(&format!("an array of {} tables", self.what)))?;
        array
            .iter()
            .enumerate()
            .map(|(i, v)| {
                self.entry(v)
                    .and_then(|entry| one(&entry))
                    .map_err(|e| format!("{} {}: {e}", self.what, i + 1))
            })
            .collect()
    }

    fn key(&self, name: &str) -> Option<&TableKey> {
        self.keys.iter().find(|key| key.name == name)
    }

    fn entry<'a>(&self, value: &'a Value) -> Result<Entry<'a>, String> {
        let table = value
            .as_inline_table()
            .ok_or_else(|| expected(&format!("a {} table", self.what)))?;
        let kind = table
            .get(KIND)
            .ok_or_else(|| format!("`{KIND}` is required"))?;
        if let Some(key) = self.key(KIND) {
            key.kind.check(kind).map_err(|e| format!("`{KIND}`: {e}"))?;
        }
        let kind = kind.as_str().unwrap_or_default();
        for (name, v) in table {
            let Some(key) = self.key(name) else {
                return Err(format!("unknown {} key `{name}`", self.what));
            };
            if !key.used_by.applies(kind) {
                return Err(format!(
                    "`{name}` does not apply to a `{kind}` {}",
                    self.what
                ));
            }
            key.kind.check(v).map_err(|e| {
                if key.private {
                    format!("`{name}` is not valid")
                } else {
                    format!("`{name}`: {e}")
                }
            })?;
        }
        Ok(Entry { kind, table })
    }
}
