//! The bots of this server: their files, and what the engine is told of them.
//!
//! The files are the user's, so the server reads them at start and again
//! when one changes, or when the configuration they take their defaults from
//! does. A file that cannot be used is reported and its bot keeps what it
//! had, so a typo never removes a bot. A directory that cannot be listed
//! changes nothing at all.

use std::sync::Arc;
use std::time::Duration;

use botd_config::bots::{self, BotDeclaration};
use botd_config::schema::Access;
use botd_config::value::{AskStep, Name};
use botd_config::{Location, XdgPaths};
use botd_domain::BotId;
use botd_engine::{BotDecl, Bots, Engine};
use uuid::Uuid;

use crate::info::{Choice, Info, resolve_model};
use crate::watch::{self, Stamp};

/// The bot's name as the engine has it.
fn bot_name(name: &Name) -> Result<botd_domain::BotName, String> {
    botd_domain::BotName::new(name.as_str())
}

/// Writes chief if no `bots/` directory exists, which only a first start
/// finds. A failure is reported and the server goes on: the bots the user
/// already has do not wait on it.
pub(crate) fn write_chief(paths: &XdgPaths) {
    match bots::write_chief(paths, &Uuid::now_v7().to_string()) {
        Ok(true) => tracing::info!("the first start wrote chief"),
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, "chief could not be written"),
    }
}

/// What the bot files hold now, for [`crate::watch::follow`].
pub(crate) fn stamp(paths: &XdgPaths) -> Stamp {
    Stamp::of_dir(&paths.path(Location::Bots), "toml")
}

/// Reads every bot file and says what each declares, or `None` when the
/// directory cannot be listed, which says nothing about any bot.
pub(crate) fn read(paths: &XdgPaths, info: &Info) -> Option<Bots> {
    let held = info.ask_before();
    let info = info.get();
    let loaded = match bots::load(paths) {
        Ok(loaded) => loaded,
        Err(problem) => {
            tracing::warn!(
                path = %problem.path.display(),
                reason = %problem.reason,
                "the bot files cannot be read, so every bot stays as it is"
            );
            return None;
        }
    };
    let mut declared = Vec::new();
    let mut broken = Vec::new();
    for problem in loaded.problems {
        tracing::warn!(file = %problem.path.display(), reason = %problem.reason, "a bot file is not used");
        broken.extend(problem.name.as_ref().and_then(|name| bot_name(name).ok()));
    }
    for declaration in &loaded.bots {
        match declare(paths, &info, &held, declaration) {
            Ok(decl) => declared.push(decl),
            Err(reason) => {
                tracing::warn!(bot = %declaration.name.as_str(), %reason, "a bot is not used");
                broken.extend(bot_name(&declaration.name).ok());
            }
        }
    }
    Some(Bots { declared, broken })
}

/// A bot with every default filled in, or why it cannot run.
fn declare(
    paths: &XdgPaths,
    info: &botd_protocol::ServerInfo,
    held: &[AskStep],
    declaration: &BotDeclaration,
) -> Result<BotDecl, String> {
    let name = bot_name(&declaration.name)?;
    let file = &declaration.file;
    let chosen = resolve_model(
        &Choice {
            model: file.model.as_ref(),
            options: file.model_options.as_ref(),
            permission_mode: file.permission_mode.as_ref(),
        },
        &info.defaults,
    );
    let provider = chosen
        .provider
        .ok_or("no provider instance is configured")?;
    if !info.providers.iter().any(|p| p.instance == provider) {
        return Err(format!(
            "its provider instance `{}` is not configured",
            provider.0
        ));
    }
    Ok(BotDecl {
        id: BotId::from_uuid(declaration.id),
        name,
        description: file.description.clone(),
        instructions: file.instructions.clone(),
        provider,
        model: chosen.model,
        permission_mode: chosen.permission_mode,
        soul: declaration.soul.clone(),
        home: paths.bot_home(&declaration.name),
        access: access_of(&declaration.access, held),
    })
}

/// What the bot's file lets it do, with the steps `[threads]` holds for
/// approval added to its own `ask_before`: one list cannot lift what the
/// other asks for.
fn access_of(declared: &Access, held: &[AskStep]) -> Access {
    let mut access = declared.clone();
    for step in held {
        if !access.ask_before.contains(step) {
            access.ask_before.push(*step);
        }
    }
    access
}

/// Tells the engine what the bot files say, whenever either the files or the
/// defaults they take from the configuration change.
pub(crate) struct BotFiles {
    paths: XdgPaths,
    info: Info,
    engine: Engine,
    /// A change of the files and a change of the configuration may come
    /// together; the engine is told of one at a time.
    one_at_a_time: tokio::sync::Mutex<()>,
}

impl BotFiles {
    pub(crate) fn new(paths: &XdgPaths, info: &Info, engine: &Engine) -> Arc<Self> {
        Arc::new(Self {
            paths: paths.clone(),
            info: info.clone(),
            engine: engine.clone(),
            one_at_a_time: tokio::sync::Mutex::new(()),
        })
    }

    /// Looks at the files every `every`, and tells the engine when one was
    /// added, changed or removed since `seen`. Runs until the task is
    /// aborted.
    pub(crate) async fn follow(self: Arc<Self>, every: Duration, seen: Stamp) {
        watch::follow(every, seen, || stamp(&self.paths), || self.apply()).await;
    }

    /// Reads the files and tells the engine, which reports a bot it cannot
    /// set up.
    pub(crate) async fn apply(&self) {
        let _turn = self.one_at_a_time.lock().await;
        if let Some(bots) = read(&self.paths, &self.info) {
            self.engine.set_bots(bots).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use botd_config::BotDocument;

    use super::*;

    fn declared(table: &str) -> Access {
        BotDocument::parse(
            Path::new("x.toml"),
            &format!("instructions = \"x\"\n{table}"),
        )
        .unwrap()
        .access
    }

    #[test]
    fn the_steps_threads_holds_are_added_to_the_ones_a_bot_file_holds() {
        let own = declared("[access]\nask_before = [\"send\", \"message_bot\"]\n");
        let merged = access_of(&own, &[AskStep::MessageBot, AskStep::CreateBot]);
        assert_eq!(
            merged.ask_before,
            [AskStep::Send, AskStep::MessageBot, AskStep::CreateBot]
        );
        // Nothing else of the table changes.
        assert_eq!(merged.talk_to, own.talk_to);
        assert_eq!(merged.create_bots, own.create_bots);
    }

    #[test]
    fn a_bot_file_cannot_lift_a_step_threads_holds() {
        let none = declared("");
        assert_eq!(
            access_of(&none, &[AskStep::RunScript]).ask_before,
            [AskStep::RunScript]
        );
        assert_eq!(access_of(&none, &[]).ask_before, []);
    }
}
