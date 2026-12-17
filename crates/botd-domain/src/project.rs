//! The project stream.

use serde::{Deserialize, Serialize};

use crate::id::{ProjectId, StreamVersion, Timestamp};
use crate::ignored::Ignored;
use crate::rejection::Rejection;

/// What a client asks of a project.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProjectCommand {
    Create { title: String, root: String },
    Rename { title: String },
    Remove,
}

/// What happened to a project.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProjectEvent {
    ProjectCreated { title: String, root: String },
    ProjectRenamed { title: String },
    ProjectRemoved,
}

/// Read model of one project.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Project {
    id: ProjectId,
    title: String,
    root: String,
    removed: bool,
    created_at: Timestamp,
}

impl Project {
    pub const fn id(&self) -> ProjectId {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// The project folder, as a path on the server's machine.
    pub fn root(&self) -> &str {
        &self.root
    }

    pub const fn is_removed(&self) -> bool {
        self.removed
    }

    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }
}

/// The state of one project stream: what `decide` reads and `apply` folds into.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProjectStream {
    id: ProjectId,
    version: StreamVersion,
    project: Option<Project>,
}

impl ProjectStream {
    pub const fn new(id: ProjectId) -> Self {
        Self {
            id,
            version: StreamVersion(0),
            project: None,
        }
    }

    pub const fn id(&self) -> ProjectId {
        self.id
    }

    /// The version `decide` ran against, which the store checks at commit.
    pub const fn version(&self) -> StreamVersion {
        self.version
    }

    pub const fn project(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    pub fn decide(&self, command: &ProjectCommand) -> Result<Vec<ProjectEvent>, Rejection> {
        let Some(project) = &self.project else {
            return match command {
                ProjectCommand::Create { title, root } => Ok(vec![ProjectEvent::ProjectCreated {
                    title: title.clone(),
                    root: root.clone(),
                }]),
                _ => Err(Rejection::NotCreated),
            };
        };
        match command {
            ProjectCommand::Create { title, root } => {
                if &project.title == title && &project.root == root && !project.removed {
                    Ok(vec![])
                } else {
                    Err(Rejection::AlreadyExists)
                }
            }
            ProjectCommand::Rename { .. } if project.removed => Err(Rejection::Removed),
            ProjectCommand::Rename { title } if &project.title == title => Ok(vec![]),
            ProjectCommand::Rename { title } => Ok(vec![ProjectEvent::ProjectRenamed {
                title: title.clone(),
            }]),
            ProjectCommand::Remove if project.removed => Ok(vec![]),
            ProjectCommand::Remove => Ok(vec![ProjectEvent::ProjectRemoved]),
        }
    }

    /// Folds one event recorded at `at`. Like
    /// [`ThreadStream::apply`](crate::ThreadStream::apply), the version always
    /// advances and an event that does not fit changes nothing else.
    pub fn apply(&mut self, event: &ProjectEvent, at: Timestamp) -> Result<(), Ignored> {
        self.version = self.version.next();
        match (event, &mut self.project) {
            (ProjectEvent::ProjectCreated { title, root }, slot @ None) => {
                *slot = Some(Project {
                    id: self.id,
                    title: title.clone(),
                    root: root.clone(),
                    removed: false,
                    created_at: at,
                });
            }
            (ProjectEvent::ProjectCreated { .. }, Some(_)) => return Err(Ignored::AlreadyCreated),
            (_, None) => return Err(Ignored::NotCreated),
            (ProjectEvent::ProjectRenamed { title }, Some(project)) => {
                project.title.clone_from(title);
            }
            (ProjectEvent::ProjectRemoved, Some(project)) => project.removed = true,
        }
        Ok(())
    }
}
