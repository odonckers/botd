//! The projects a bot's work happens in: the one a client names, a folder
//! made into one, and a bot's home.
//!
//! A project lives on its own stream, which has no actor, so each command is
//! decided and committed on the store's thread ([`stream::dispatch`]).

use std::path::{Path, PathBuf};

use botd_domain::{
    CommandId, ModelSelection, Origin, ProfileId, ProjectCommand, ProjectId, ProjectSelector,
    ProjectStream,
};
use botd_store::{MAX_PAGE, Outcome, ProjectView};
use uuid::Uuid;

use crate::bots::BotDecl;
use crate::tasks::{Handed, SubmitError};
use crate::{Engine, EngineError, stream};

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d70_726a_0000_0000_0000_0001);

impl Engine {
    /// Decides a command on a project's stream and commits it under `id`. A
    /// refusal is an answer, not an error.
    pub(crate) async fn project_fact(
        &self,
        project: ProjectId,
        id: CommandId,
        origin: Origin,
        command: ProjectCommand,
    ) -> Result<Outcome, EngineError> {
        stream::dispatch::<ProjectStream>(&self.shared, project, id, origin, move |s| {
            Ok((s.decide(&command)?, Vec::new()))
        })
        .await
    }

    /// The projects `keep` accepts, in id order.
    async fn projects_where(
        &self,
        keep: impl Fn(&ProjectView) -> bool,
    ) -> Result<Vec<ProjectView>, EngineError> {
        let mut found = Vec::new();
        let mut after = None;
        loop {
            let page = self.read(move |r| r.projects(after, MAX_PAGE)).await?;
            let Some(last) = page.last().map(|p| p.id) else {
                return Ok(found);
            };
            after = Some(last);
            found.extend(page.into_iter().filter(|p| keep(p)));
        }
    }

    /// The oldest project `keep` accepts, if there is one.
    async fn oldest_project(
        &self,
        keep: impl Fn(&ProjectView) -> bool,
    ) -> Result<Option<ProjectId>, EngineError> {
        let found = self.projects_where(keep).await?;
        Ok(oldest(&found))
    }

    /// The profile and model a worker starting in `project` takes, when the
    /// bot's file names none and the server gives the project its own. The
    /// settings are read from the files, off the runtime's threads.
    pub(crate) async fn project_model(
        &self,
        bot: &BotDecl,
        project: ProjectId,
    ) -> Option<(ProfileId, ModelSelection)> {
        if !bot.follows_defaults {
            return None;
        }
        let models = self.shared.bots.project_models()?;
        let root = self
            .projects_where(|p| p.id == project && !p.removed)
            .await
            .ok()?
            .pop()?
            .root;
        let (profile, model) = tokio::task::spawn_blocking(move || models(Path::new(&root)))
            .await
            .ok()??;
        self.shared
            .drivers
            .contains_key(&profile)
            .then_some((profile, model))
    }

    /// The root a selector names, without opening a project for a path
    /// that has none. A path must be absolute and name a folder.
    pub async fn project_root(&self, selector: &ProjectSelector) -> Result<PathBuf, SubmitError> {
        match selector {
            ProjectSelector::Name { name } => {
                let found = self
                    .projects_where(|p| !p.removed && &p.title == name)
                    .await?;
                let id = oldest(&found).ok_or_else(|| {
                    SubmitError::ProjectNotFound(format!("no project is titled `{name}`"))
                })?;
                found
                    .into_iter()
                    .find(|p| p.id == id)
                    .map(|p| PathBuf::from(p.root))
                    .ok_or(SubmitError::Engine(EngineError::Unavailable))
            }
            ProjectSelector::Path { path } => {
                let not_found = |why: &str| SubmitError::ProjectNotFound(format!("{path}: {why}"));
                let path = Path::new(path);
                if !path.is_absolute() {
                    return Err(not_found("the path is not absolute"));
                }
                let path: PathBuf = path.components().collect();
                let folder = {
                    let path = path.clone();
                    tokio::task::spawn_blocking(move || path.is_dir())
                        .await
                        .map_err(|_| EngineError::Unavailable)?
                };
                if folder {
                    Ok(path)
                } else {
                    Err(not_found("not a folder on the server's machine"))
                }
            }
        }
    }

    /// The project a client names, opening one for a path that has none.
    pub(crate) async fn resolve_project(
        &self,
        selector: &ProjectSelector,
        origin: &Origin,
    ) -> Result<ProjectId, SubmitError> {
        match selector {
            ProjectSelector::Name { name } => self
                .oldest_project(|p| !p.removed && &p.title == name)
                .await?
                .ok_or_else(|| {
                    SubmitError::ProjectNotFound(format!("no project is titled `{name}`"))
                }),
            ProjectSelector::Path { path } => self.open_project_at(Path::new(path), origin).await,
        }
    }

    /// The project whose root is the folder at `path`, made if there is
    /// none. The path must be absolute and name a folder; it is the same
    /// folder with or without a trailing slash.
    ///
    /// A project that was removed is not the folder's project any more, so
    /// the folder gets a new one, with an id that comes from how many were
    /// removed before it: two requests that race to open the folder open one.
    async fn open_project_at(
        &self,
        path: &Path,
        origin: &Origin,
    ) -> Result<ProjectId, SubmitError> {
        let not_found =
            |why: &str| SubmitError::ProjectNotFound(format!("{}: {why}", path.display()));
        if !path.is_absolute() {
            return Err(not_found("the path is not absolute"));
        }
        let path: PathBuf = path.components().collect();
        let folder = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || path.is_dir())
                .await
                .map_err(|_| EngineError::Unavailable)?
        };
        if !folder {
            return Err(not_found("not a folder on the server's machine"));
        }
        let root = path.to_string_lossy().into_owned();
        let same_root = self.projects_where(|p| p.root == root).await?;
        let live: Vec<ProjectView> = same_root.iter().filter(|p| !p.removed).cloned().collect();
        if let Some(id) = oldest(&live) {
            return Ok(id);
        }
        let key = format!("{root}\0{}", same_root.len());
        let id = ProjectId::from_uuid(Uuid::new_v5(&NAMESPACE, key.as_bytes()));
        let command =
            CommandId::from_uuid(Uuid::new_v5(&NAMESPACE, format!("create:{key}").as_bytes()));
        let title = path
            .file_name()
            .map_or_else(|| root.clone(), |n| n.to_string_lossy().into_owned());
        match self
            .project_fact(
                id,
                command,
                origin.clone(),
                ProjectCommand::Create { title, root },
            )
            .await?
        {
            Outcome::Accepted { .. } => Ok(id),
            Outcome::Rejected(rejection) => Err(SubmitError::Rejected {
                what: Handed::Project,
                rejection,
            }),
        }
    }
}

/// The id of the oldest of `projects`.
fn oldest(projects: &[ProjectView]) -> Option<ProjectId> {
    projects
        .iter()
        .min_by_key(|p| (p.created_at, p.id))
        .map(|p| p.id)
}
