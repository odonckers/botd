//! A bot file written as text, so nothing that makes one writes TOML by hand.

use toml_edit::{Array, DocumentMut, InlineTable, Table, value};

use crate::build::BotDocument;
use crate::value::{ConfigureTarget, ModelOptions, OptionValue, Target};

/// Quote literal form input before passing it through the configuration editor.
pub fn quote_string(text: &str) -> String {
    toml_edit::Value::from(text).to_string()
}

impl BotDocument {
    /// Read only the explicit value, preserving omission versus an empty string.
    pub fn explicit_description(text: &str) -> Result<Option<String>, toml_edit::TomlError> {
        let doc = text.parse::<DocumentMut>()?;
        Ok(doc
            .get("description")
            .and_then(|item| item.as_str())
            .map(str::to_owned))
    }

    /// The file as text, which [`BotDocument::parse`] reads back as this
    /// document. `note` goes at the top as comments, one for each of its
    /// lines. Every key of `[access]` is written, so none takes a default
    /// that is wider than the document says.
    pub fn to_toml(&self, note: &str) -> String {
        let file = &self.file;
        let mut doc = DocumentMut::new();
        let root = doc.as_table_mut();
        if let Some(id) = &file.id {
            root.insert("id", value(id.as_str()));
        }
        root.insert("contact", value(file.contact.as_str()));
        if let Some(icon) = file.avatar {
            root.insert("avatar", value(icon.as_str()));
        }
        if let Some(path) = &file.avatar_still {
            root.insert("avatar_still", value(path.as_str()));
        }
        if !file.internal_senders.is_empty() {
            let ids: Array = file
                .internal_senders
                .iter()
                .map(crate::value::Uuid::as_str)
                .collect();
            root.insert("internal_senders", value(ids));
        }
        root.insert("description", value(file.description.as_str()));
        root.insert("instructions", value(file.instructions.as_str()));
        if let Some(model) = &file.model {
            root.insert("model", value(model.as_str()));
        }
        if let Some(options) = &file.model_options {
            root.insert("model_options", value(options_table(options)));
        }
        if let Some(mode) = &file.permission_mode {
            root.insert("permission_mode", value(mode.as_str()));
        }
        if let Some(soul) = &file.soul {
            root.insert("soul", value(soul.as_str()));
        }
        let access = &self.access;
        let mut table = Table::new();
        table.insert("reports_to", value(access.reports_to.as_str()));
        table.insert("talk_to", value(targets(&access.talk_to)));
        table.insert("delegate_to", value(targets(&access.delegate_to)));
        table.insert("escalate", value(access.escalate));
        table.insert("oversee", value(access.oversee.as_str()));
        table.insert("create_bots", value(access.create_bots.as_str()));
        let configure: Array = access
            .configure
            .iter()
            .map(ConfigureTarget::as_str)
            .collect();
        table.insert("configure", value(configure));
        table.insert("soul", value(access.soul.as_str()));
        let asked: Array = access.ask_before.iter().map(|s| s.as_str()).collect();
        table.insert("ask_before", value(asked));
        root.insert("access", toml_edit::Item::Table(table));
        let mut text = String::new();
        for line in note.lines() {
            text.push_str("# ");
            text.push_str(line);
            text.push('\n');
        }
        text.push_str(&doc.to_string());
        text
    }
}

fn targets(list: &[Target]) -> Array {
    list.iter().map(Target::as_str).collect()
}

fn options_table(options: &ModelOptions) -> InlineTable {
    let mut table = InlineTable::new();
    for (id, option) in &options.0 {
        let item = match option {
            OptionValue::Str(s) => toml_edit::Value::from(s.as_str()),
            OptionValue::Bool(b) => toml_edit::Value::from(*b),
            OptionValue::Int(n) => toml_edit::Value::from(*n),
            OptionValue::Float(x) => toml_edit::Value::from(*x),
        };
        table.insert(id, item);
    }
    table
}
