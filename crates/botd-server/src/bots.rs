//! The bots of this server: their files, and what the engine is told of them.
//!
//! The files are the user's, so the server reads them at start and again
//! when one changes. A file that cannot be used is reported and its bot
//! keeps what it had, so a typo never removes a bot.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use botd_config::XdgPaths;
use botd_config::bots::{self, BotDeclaration, Bots};
use botd_domain::{BotName, ModelId, ModelSelection, ProviderInstanceId};
use botd_engine::{BotDecl, Engine};
use botd_protocol::ServerInfo;
use uuid::Uuid;

/// The bots a read of the files found.
pub(crate) struct Loaded {
    pub(crate) bots: Vec<BotDecl>,
    /// The bots whose files exist and cannot be used.
    pub(crate) unusable: Vec<BotName>,
}

/// Where the bot files are, and what a bot takes from the server when its
/// file says nothing.
#[derive(Clone)]
pub(crate) struct BotFiles {
    paths: XdgPaths,
    info: ServerInfo,
}

/// A bot file as it was when last looked at.
type Fingerprint = Vec<(PathBuf, Option<(SystemTime, u64)>)>;

impl BotFiles {
    pub(crate) fn new(paths: &XdgPaths, info: &ServerInfo) -> Self {
        Self {
            paths: paths.clone(),
            info: info.clone(),
        }
    }

    /// Writes chief if no `bots/` directory exists, which only a first
    /// start finds. A failure is reported and the server goes on: the bots
    /// the user already has do not wait on it.
    pub(crate) fn write_chief(&self) {
        match bots::write_chief(&self.paths, &Uuid::now_v7().to_string()) {
            Ok(true) => tracing::info!("the first start wrote chief"),
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "chief could not be written"),
        }
    }

    /// Reads every bot file and says what each declares.
    pub(crate) fn load(&self) -> Loaded {
        let Bots { bots, problems } = bots::load(&self.paths);
        let mut unusable: Vec<BotName> = Vec::new();
        for problem in problems {
            tracing::warn!(file = %problem.path.display(), reason = %problem.reason, "a bot file is not used");
            if let Some(name) = problem
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| BotName::new(s).ok())
            {
                unusable.push(name);
            }
        }
        let mut declared = Vec::new();
        for declaration in bots {
            match self.declare(&declaration) {
                Ok(decl) => declared.push(decl),
                Err(reason) => {
                    tracing::warn!(bot = %declaration.name.as_str(), %reason, "a bot is not used");
                    unusable.extend(BotName::new(declaration.name.as_str()).ok());
                }
            }
        }
        Loaded {
            bots: declared,
            unusable,
        }
    }

    /// A bot with every default filled in, or why it cannot run.
    fn declare(&self, declaration: &BotDeclaration) -> Result<BotDecl, String> {
        let name = BotName::new(declaration.name.as_str())?;
        let file = &declaration.file;
        let (instance, model) = match file.model.as_ref().and_then(|m| m.parts()) {
            Some((instance, model)) => (Some(ProviderInstanceId(instance.to_owned())), model),
            None => (
                self.info.defaults.provider.clone(),
                self.info.defaults.model.model.0.as_str(),
            ),
        };
        let provider = instance.ok_or("no provider instance is configured")?;
        if !self.info.providers.iter().any(|p| p.instance == provider) {
            return Err(format!(
                "its provider instance `{}` is not configured",
                provider.0
            ));
        }
        let options = file.model_options.as_ref().map_or_else(
            || self.info.defaults.model.options.clone(),
            crate::model_options,
        );
        let declared = file
            .id
            .as_ref()
            .map(|id| Uuid::parse_str(id.as_str()))
            .transpose()
            .map_err(|e| format!("its id is not a UUID: {e}"))?;
        Ok(BotDecl {
            id: BotDecl::id_for(&name, declared),
            description: file.description.clone(),
            instructions: file.instructions.clone(),
            provider,
            model: ModelSelection {
                model: ModelId(model.to_owned()),
                options,
            },
            permission_mode: file
                .permission_mode
                .as_ref()
                .map_or(self.info.defaults.permission_mode, |m| {
                    crate::permission_mode(m.as_str())
                }),
            soul: declaration.soul.clone(),
            home: self.paths.bot_home(&declaration.name),
            name,
        })
    }

    /// Reads the files and tells the engine.
    pub(crate) async fn apply(&self, engine: &Engine) {
        let loaded = self.load();
        report(engine.set_bots(loaded.bots, &loaded.unusable).await);
    }

    /// Looks at the files every `every`, and tells the engine when one was
    /// added, changed or removed. Runs until the task is aborted.
    pub(crate) async fn follow(self, engine: Engine, every: Duration) {
        let mut seen = self.fingerprint();
        loop {
            tokio::time::sleep(every).await;
            let now = self.fingerprint();
            if now != seen {
                seen = now;
                self.apply(&engine).await;
            }
        }
    }

    fn fingerprint(&self) -> Fingerprint {
        let dir = self.paths.path(botd_config::Location::Bots);
        let mut files: Fingerprint = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .map(|p| {
                let stamp = std::fs::metadata(&p)
                    .ok()
                    .and_then(|m| Some((m.modified().ok()?, m.len())));
                (p, stamp)
            })
            .collect();
        files.sort();
        files
    }
}

fn report(failed: Vec<(BotName, botd_engine::EngineError)>) {
    for (name, error) in failed {
        tracing::error!(bot = %name, %error, "a bot could not be set up");
    }
}
