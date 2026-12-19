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

/// The tool of `kind` for the thread on screen, if it can run: set, in a
/// folder on this machine, and in a Git repository for the Git client. A
/// command that needs a file is not offered until a file can be picked.
pub fn launch(model: &Model, data: &Data, kind: ToolKind) -> Option<Launch> {
    let template = model.tools.get(kind)?;
    let folder = folder(model, data)?;
    match model.folders.get(&folder)? {
        Folder::Absent => return None,
        Folder::Plain if kind == ToolKind::Git => return None,
        Folder::Plain | Folder::Git => {}
    }
    if template.contains("{file}") {
        return None;
    }
    Some(Launch {
        command: template.replace("{base}", "HEAD"),
        folder,
    })
}
