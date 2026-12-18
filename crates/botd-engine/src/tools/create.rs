//! `create_bot`: a bot writes another bot's file.
//!
//! botd renders the file from the arguments, so an agent never writes TOML
//! of its own, checks it as a bot file and against the maker's access, and
//! writes it only where no file is. A new bot never outranks its maker: see
//! [`crate::access::within`].

use std::fmt::Write as _;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::Path;

use botd_config::BotDocument;
use botd_config::value::Name;
use botd_domain::PermissionMode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{AgentTool, Caller, ToolError, refuse};
use crate::Engine;
use crate::access::within;

/// What `create_bot` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
pub(super) struct CreateBot {
    /// The new bot's name: lowercase letters, digits and `-`. It must not be
    /// the name of a bot or of a group (`all`, `team`, ...).
    name: String,
    /// What the bot is always told, ahead of everything else.
    instructions: String,
    /// A line that says what the bot is for.
    description: Option<String>,
    /// `instance/model`. Defaults to the person's default model.
    model: Option<String>,
    /// The bot's permission mode. It may not be wider than yours, and
    /// defaults to yours.
    permission_mode: Option<PermissionMode>,
    /// What the bot may reach. Anything you leave out is the narrowest
    /// there is, and no key may be wider than yours.
    access: Option<NewAccess>,
}

/// The `[access]` of a new bot. Names only: a group would mean other bots
/// for the new bot than for you.
#[derive(Default, Serialize, Deserialize, JsonSchema)]
pub(super) struct NewAccess {
    /// The bot above it: you, or a bot below you. Defaults to you.
    reports_to: Option<String>,
    /// Bots it may message, by name. Each must be one you may message.
    talk_to: Option<Vec<String>>,
    /// Bots it may hand tasks to, by name. Each must be one you may.
    delegate_to: Option<Vec<String>>,
    /// Whether it may escalate to its manager.
    escalate: Option<bool>,
    /// `none`, `reports` or `team`.
    oversee: Option<String>,
    /// `no`, `ask` or `yes`.
    create_bots: Option<String>,
    /// Steps that wait for the person. Every step yours holds is added.
    ask_before: Option<Vec<String>>,
}

/// A TOML basic string.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn quoted_list(items: &[String]) -> String {
    let items: Vec<String> = items.iter().map(|i| quoted(i)).collect();
    format!("[{}]", items.join(", "))
}

impl Engine {
    /// Writes a new bot's file.
    pub(super) async fn create_bot(
        &self,
        caller: &Caller,
        call: CreateBot,
    ) -> Result<Value, ToolError> {
        let maker = caller.me();
        if maker.access.create_bots.as_str() == "no" {
            return self.refuse_access(
                caller,
                "You may not write bots: your `create_bots` is `no`. Ask the person to set it to \
                 `ask` or `yes`."
                    .to_owned(),
            );
        }
        let Ok(name) = Name::new(&call.name) else {
            return refuse("The name must be lowercase letters, digits and `-`.");
        };
        if botd_config::bots::GROUPS.contains(&name.as_str()) {
            return refuse(format!(
                "`{name}` is a group name, which the access keys read as a group of bots.",
                name = name.as_str()
            ));
        }
        let directory = self.directory();
        if directory.named(name.as_str()).is_some() {
            return refuse(format!(
                "A bot called `{}` exists, and `create_bot` never replaces one.",
                name.as_str()
            ));
        }
        let Some(dir) = self.shared.bots.bots_dir() else {
            return refuse("This server cannot write bot files.");
        };
        let mode = call.permission_mode.unwrap_or(caller.view.permission_mode);
        if mode > caller.view.permission_mode {
            return refuse(format!(
                "You run in {} mode and may not write a bot in the wider {mode} mode.",
                caller.view.permission_mode
            ));
        }
        let text = Self::render(caller, &name, &call, mode);
        let path = dir.join(format!("{}.toml", name.as_str()));
        // The file is checked as the loader will read it, and against what
        // the maker may hand on.
        let document = BotDocument::parse(&path, &text).map_err(|diagnostics| {
            ToolError::Refused(format!(
                "The file would not load: {}.",
                diagnostics
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            ))
        })?;
        if let Err(why) = within(&directory, maker, &document.access) {
            return self.refuse_access(
                caller,
                format!("A bot you write may not outrank you: {why}."),
            );
        }
        let asked = format!("Write the bot file `{}.toml`:\n\n{text}", name.as_str());
        if let Some(waiting) = self
            .gated(caller, AgentTool::CreateBot, &call, None, asked)
            .await?
        {
            return Ok(waiting);
        }
        match write_new(&path, &text).await? {
            Written::New | Written::Same => {}
            Written::Other => {
                return refuse(format!(
                    "A file `{}.toml` exists already, and `create_bot` never replaces one.",
                    name.as_str()
                ));
            }
        }
        Ok(json!({"bot": name.as_str(), "file": path.display().to_string()}))
    }

    /// The text of the new bot's file. Every `[access]` key that reaches
    /// another bot is written out, so none takes a default that is wider
    /// than the caller's access.
    fn render(caller: &Caller, name: &Name, call: &CreateBot, mode: PermissionMode) -> String {
        let maker = caller.me();
        let access = call.access.as_ref();
        let strings = |items: Option<&Vec<String>>| items.cloned().unwrap_or_default();
        let mut held: Vec<String> = maker
            .access
            .ask_before
            .iter()
            .map(|step| step.as_str().to_owned())
            .collect();
        for step in strings(access.and_then(|a| a.ask_before.as_ref())) {
            if !held.contains(&step) {
                held.push(step);
            }
        }
        let mut text = format!(
            "# Written by the bot `{}` with `create_bot`, as `{}`.\n",
            maker.name.as_str(),
            name.as_str()
        );
        let _ = writeln!(
            text,
            "description = {}",
            quoted(call.description.as_deref().unwrap_or(""))
        );
        let _ = writeln!(text, "instructions = {}", quoted(&call.instructions));
        if let Some(model) = &call.model {
            let _ = writeln!(text, "model = {}", quoted(model));
        }
        let _ = writeln!(text, "permission_mode = {}", quoted(&mode.to_string()));
        let _ = writeln!(text, "\n[access]");
        let reports_to = access
            .and_then(|a| a.reports_to.clone())
            .unwrap_or_else(|| maker.name.as_str().to_owned());
        let _ = writeln!(text, "reports_to = {}", quoted(&reports_to));
        let _ = writeln!(
            text,
            "talk_to = {}",
            quoted_list(&strings(access.and_then(|a| a.talk_to.as_ref())))
        );
        let _ = writeln!(
            text,
            "delegate_to = {}",
            quoted_list(&strings(access.and_then(|a| a.delegate_to.as_ref())))
        );
        let escalate = access
            .and_then(|a| a.escalate)
            .unwrap_or(maker.access.escalate);
        let _ = writeln!(text, "escalate = {escalate}");
        let _ = writeln!(
            text,
            "oversee = {}",
            quoted(access.and_then(|a| a.oversee.as_deref()).unwrap_or("none"))
        );
        let _ = writeln!(
            text,
            "create_bots = {}",
            quoted(
                access
                    .and_then(|a| a.create_bots.as_deref())
                    .unwrap_or("no")
            )
        );
        let _ = writeln!(text, "ask_before = {}", quoted_list(&held));
        text
    }
}

enum Written {
    New,
    /// The same file is there: this is the call made again.
    Same,
    Other,
}

/// Writes `text` to `path` if no file is there.
async fn write_new(path: &Path, text: &str) -> Result<Written, ToolError> {
    let (path, text) = (path.to_owned(), text.to_owned());
    tokio::task::spawn_blocking(move || {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => file.write_all(text.as_bytes()).map(|()| Written::New),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(match fs::read_to_string(&path) {
                Ok(held) if held == text => Written::Same,
                _ => Written::Other,
            }),
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|_| ToolError::Unavailable)?
    .map_err(|error| {
        tracing::warn!(%error, "a bot file could not be written");
        ToolError::Unavailable
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_quoted_so_that_it_reads_back_the_same() {
        let text = "line one\nsays \"hi\"\\ and\ttabs \u{1}";
        let file = format!("instructions = {}", quoted(text));
        let parsed = BotDocument::parse(Path::new("/c/botd/bots/x.toml"), &file).unwrap();
        assert_eq!(parsed.file.instructions, text);
    }
}
