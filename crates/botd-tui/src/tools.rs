//! External tools: the commands `[tools]` names, run in the folder of the
//! thread on screen. The TUI draws no diff viewer, Git client, Markdown
//! reader or file manager of its own.

use crate::model::{Data, Model};

/// A kind of tool, one per `[tools]` key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolKind {
    Diff,
    Git,
    Markdown,
    Files,
}

/// The command line set for each kind, as `[tools]` holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tools {
    pub diff: Option<String>,
    pub git: Option<String>,
    pub markdown: Option<String>,
    pub files: Option<String>,
}

impl Tools {
    pub fn from_config(tools: &botd_config::schema::Tools) -> Self {
        Self {
            diff: tools.diff.clone(),
            git: tools.git.clone(),
            markdown: tools.markdown.clone(),
            files: tools.files.clone(),
        }
    }

    fn get(&self, kind: ToolKind) -> Option<&str> {
        match kind {
            ToolKind::Diff => &self.diff,
            ToolKind::Git => &self.git,
            ToolKind::Markdown => &self.markdown,
            ToolKind::Files => &self.files,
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

/// Whether the tool of `kind` can run for the thread on screen: it is
/// set, its folder is on this machine, and for the Git client the folder
/// is a Git repository.
pub fn available(model: &Model, data: &Data, kind: ToolKind) -> bool {
    model.tools.get(kind).is_some()
        && folder(model, data).is_some_and(|f| match model.folders.get(&f) {
            Some(Folder::Git) => true,
            Some(Folder::Plain) => kind != ToolKind::Git,
            Some(Folder::Absent) | None => false,
        })
}

/// Whether the tool of `kind` runs on a file, which the person picks first.
pub fn needs_file(model: &Model, kind: ToolKind) -> bool {
    model.tools.get(kind).is_some_and(|c| c.contains("{file}"))
}

/// The tool of `kind` for the thread on screen, ready to run with `file`
/// in place of `{file}`, if it is available.
pub fn launch(model: &Model, data: &Data, kind: ToolKind, file: Option<&str>) -> Option<Launch> {
    if !available(model, data, kind) {
        return None;
    }
    let template = model.tools.get(kind)?;
    let command = template.replace("{base}", "HEAD");
    let command = match file {
        Some(file) => command.replace("{file}", &quote(file)),
        None if command.contains("{file}") => return None,
        None => command,
    };
    Some(Launch {
        command,
        folder: folder(model, data)?,
    })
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
