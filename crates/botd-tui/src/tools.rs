//! External tools: the commands `[tools]` names, run in the folder of the
//! thread on screen. The TUI draws no diff viewer, Git client, Markdown
//! reader, file manager or browser of its own.

use botd_client::domain::{HarnessContent, ItemContent};

use crate::model::{Data, Model};

/// A kind of tool, one per `[tools]` key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolKind {
    Diff,
    Git,
    Markdown,
    Files,
    Browser,
}

/// The command line set for each kind, as `[tools]` holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tools {
    pub diff: Option<String>,
    pub git: Option<String>,
    pub markdown: Option<String>,
    pub files: Option<String>,
    pub browser: Option<String>,
}

impl Tools {
    pub fn from_config(tools: &botd_config::schema::Tools) -> Self {
        Self {
            diff: tools.diff.clone(),
            git: tools.git.clone(),
            markdown: tools.markdown.clone(),
            files: tools.files.clone(),
            browser: tools.browser.clone(),
        }
    }

    fn get(&self, kind: ToolKind) -> Option<&str> {
        match kind {
            ToolKind::Diff => &self.diff,
            ToolKind::Git => &self.git,
            ToolKind::Markdown => &self.markdown,
            ToolKind::Files => &self.files,
            ToolKind::Browser => &self.browser,
        }
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    }
}

/// What the runtime found at a thread's folder on this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    /// Not here: the server runs on another machine, or the folder is gone.
    Absent,
    Plain,
    /// A Git repository.
    Git,
}

/// A tool ready to run: its command line, with the placeholders filled in,
/// and the folder it runs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub command: String,
    pub folder: String,
}

/// The folder of the thread on screen.
pub fn folder(model: &Model, data: &Data) -> Option<String> {
    let shell = data.shell()?;
    let thread = shell.thread(model.thread()?)?;
    shell
        .projects
        .iter()
        .find(|p| p.id == thread.project)
        .map(|p| p.root.clone())
}

/// The thread's folder when it is on this machine.
fn local_folder(model: &Model, data: &Data) -> Option<(String, Folder)> {
    let f = folder(model, data)?;
    match model.folders.get(&f) {
        Some(&found @ (Folder::Git | Folder::Plain)) => Some((f, found)),
        Some(Folder::Absent) | None => None,
    }
}

/// Whether the tool of `kind` can run for the thread on screen: it is
/// set, and its folder is on this machine, a Git repository for the Git
/// client. A browser needs only a thread on screen, since a link is
/// anywhere.
pub fn available(model: &Model, data: &Data, kind: ToolKind) -> bool {
    model.tools.get(kind).is_some()
        && match kind {
            ToolKind::Browser => model.thread().is_some(),
            ToolKind::Git => matches!(local_folder(model, data), Some((_, Folder::Git))),
            _ => local_folder(model, data).is_some(),
        }
}

/// The word in a command that the person's pick replaces.
pub const fn placeholder(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Browser => "{url}",
        _ => "{file}",
    }
}

/// Whether the person picks what the tool of `kind` opens first: a file,
/// or for the browser a link.
pub fn needs_pick(model: &Model, kind: ToolKind) -> bool {
    model
        .tools
        .get(kind)
        .is_some_and(|c| c.contains(placeholder(kind)))
}

/// The tool of `kind` for the thread on screen, ready to run with `pick`
/// in place of its placeholder, if it is available. A browser runs in the
/// thread's folder when that is here, else in the folder `bot` started in.
pub fn launch(model: &Model, data: &Data, kind: ToolKind, pick: Option<&str>) -> Option<Launch> {
    if !available(model, data, kind) {
        return None;
    }
    let template = model.tools.get(kind)?;
    let slot = placeholder(kind);
    let command = template.replace("{base}", "HEAD");
    let command = match pick {
        Some(pick) => command.replace(slot, &quote(pick)),
        None if command.contains(slot) => return None,
        None => command,
    };
    let folder = match (kind, local_folder(model, data)) {
        (_, Some((folder, _))) => folder,
        (ToolKind::Browser, None) => model.home.clone(),
        _ => return None,
    };
    Some(Launch { command, folder })
}

/// The web links in the thread on screen, newest first, each once.
pub fn links(model: &Model, data: &Data) -> Vec<String> {
    let Some(thread) = data.mirror(model).and_then(|m| m.stream.thread()) else {
        return Vec::new();
    };
    let mut found: Vec<String> = Vec::new();
    for item in thread.items().iter().rev() {
        let text = match item.content() {
            ItemContent::UserMessage(message) => &message.text,
            ItemContent::Harness(HarnessContent::AssistantMessage { text }) => text,
            ItemContent::Harness(_) => continue,
        };
        for link in links_in(text) {
            if !found.contains(&link) {
                found.push(link);
            }
        }
    }
    found
}

/// The `http` and `https` links in `text`, in order. A link ends at a
/// space, a quote or an angle bracket, and leaves out the punctuation
/// that ends a sentence and a closing bracket it did not open, so
/// `[docs](https://botd.sh/x).` gives `https://botd.sh/x`.
fn links_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("http") {
        let tail = &rest[at..];
        let scheme = ["https://", "http://"]
            .iter()
            .find(|s| tail.starts_with(**s));
        let Some(scheme) = scheme else {
            rest = &tail[4..];
            continue;
        };
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
            .unwrap_or(tail.len());
        let mut link = &tail[..end];
        loop {
            let trimmed = link.trim_end_matches(['.', ',', ';', ':', '!', '?']);
            let unopened = |close: char, open: char| {
                trimmed.ends_with(close)
                    && trimmed.matches(close).count() > trimmed.matches(open).count()
            };
            let trimmed = if unopened(')', '(') || unopened(']', '[') || unopened('}', '{') {
                &trimmed[..trimmed.len() - 1]
            } else {
                trimmed
            };
            if trimmed == link {
                break;
            }
            link = trimmed;
        }
        if link.len() > scheme.len() {
            out.push(link.to_owned());
        }
        rest = &tail[end..];
    }
    out
}

/// `text` as one word for `sh`.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The files the thread on screen changed, as paths from its folder where
/// they are inside it.
pub fn changed_files(model: &Model, data: &Data) -> Vec<String> {
    let Some(thread) = data.mirror(model).and_then(|m| m.stream.thread()) else {
        return Vec::new();
    };
    let folder = folder(model, data).unwrap_or_default();
    let prefix = format!("{}/", folder.trim_end_matches('/'));
    crate::tasks::changed_files(thread)
        .into_iter()
        .map(|(path, _)| {
            path.strip_prefix(&prefix)
                .map_or(path.clone(), str::to_owned)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_leave_out_the_sentence_around_them() {
        assert_eq!(
            links_in(
                "See [the docs](https://botd.sh/x?a=(1)). Or <http://a.b/c>, then https://e.f/g!"
            ),
            ["https://botd.sh/x?a=(1)", "http://a.b/c", "https://e.f/g"]
        );
        assert_eq!(
            links_in("an https:// alone, and httpx://no"),
            Vec::<String>::new()
        );
    }
}
