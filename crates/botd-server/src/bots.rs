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
use botd_config::value::{AskStep, ModelRef, Name};
use botd_config::{Config, Location, XdgPaths};
use botd_domain::{BotId, Hops, Identity, PermissionMode};
use botd_engine::{BotDecl, BotsConfig, Engine};
use uuid::Uuid;

use crate::info::{Choice, Info, resolve_model};
use crate::watch::{self, Stamp};

/// The bot's name as the engine has it.
///
/// A name that would give a bot the address of the daemon or of the person
/// is refused here, so the file is not used and says why.
fn bot_name(identity: &Identity, name: &Name) -> Result<botd_domain::BotName, String> {
    let bot = botd_domain::BotName::new(name.as_str())?;
    identity.bot(&bot)?;
    Ok(bot)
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

/// What holds for every bot, whatever its file says: keys of the
/// configuration, which a reload can change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// `[bots] max_hops`.
    max_hops: Hops,
    /// `[threads] ask_before`.
    held: Vec<AskStep>,
    /// `[threads] permission_mode`.
    permission_mode: PermissionMode,
}

impl Settings {
    pub(crate) fn of(config: &Config) -> Self {
        Self {
            max_hops: Hops::new(config.bots.max_hops.get()),
            held: config.threads.ask_before.clone(),
            permission_mode: botd_engine::presets::domain_mode(config.threads.permission_mode),
        }
    }
}

/// Reads every bot file and says what each declares, or `None` when the
/// directory cannot be listed, which says nothing about any bot.
pub(crate) fn read(
    paths: &XdgPaths,
    info: &Info,
    settings: &Settings,
    identity: &Identity,
) -> Option<BotsConfig> {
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
        broken.extend(
            problem
                .name
                .as_ref()
                .and_then(|name| bot_name(identity, name).ok()),
        );
    }
    for declaration in &loaded.bots {
        match declare(paths, identity, &info, declaration) {
            Ok(decl) => declared.push(decl),
            Err(reason) => {
                tracing::warn!(bot = %declaration.name.as_str(), %reason, "a bot is not used");
                broken.extend(bot_name(identity, &declaration.name).ok());
            }
        }
    }
    // A derived ID follows a file name. A replacement created under that
    // name must never inherit a retired sender's approval.
    let explicit = explicit_ids(&loaded.bots);
    for bot in &mut declared {
        bot.internal_senders.retain(|id| explicit.contains(id));
    }
    Some(BotsConfig {
        declared,
        broken,
        max_hops: settings.max_hops,
        held: settings.held.clone(),
        permission_mode: Some(settings.permission_mode),
        default_model: info
            .defaults
            .profile
            .clone()
            .map(|profile| (profile, info.defaults.model.clone())),
        config_dir: Some(paths.dir(botd_config::Dir::Config).to_owned()),
    })
}

fn explicit_ids(files: &[BotDeclaration]) -> std::collections::BTreeSet<BotId> {
    files
        .iter()
        .filter(|b| b.file.id.is_some())
        .map(|b| BotId::from_uuid(b.id))
        .collect()
}

/// A bot with every default filled in, or why it cannot run.
fn declare(
    paths: &XdgPaths,
    identity: &Identity,
    info: &botd_protocol::ServerInfo,
    declaration: &BotDeclaration,
) -> Result<BotDecl, String> {
    let name = bot_name(identity, &declaration.name)?;
    let file = &declaration.file;
    let chosen = resolve_model(
        &Choice {
            model: file.model.as_ref(),
            options: file.model_options.as_ref(),
            permission_mode: file.permission_mode.as_ref(),
        },
        &info.defaults,
    );
    let profile = chosen.profile.ok_or("no profile is configured")?;
    if !info.profiles.iter().any(|p| p.profile == profile) {
        return Err(format!("its profile `{}` is not configured", profile.0));
    }
    Ok(BotDecl {
        id: BotId::from_uuid(declaration.id),
        name,
        avatar: file.avatar,
        contact: file.contact,
        internal_senders: file
            .internal_senders
            .iter()
            .map(|id| {
                id.as_str()
                    .parse::<BotId>()
                    .map_err(|_| "invalid internal sender UUID".to_owned())
            })
            .collect::<Result<_, _>>()?,
        description: file.description.clone(),
        instructions: file.instructions.clone(),
        profile,
        model: chosen.model,
        permission_mode: chosen.permission_mode,
        follows_defaults: file.model.as_ref().and_then(ModelRef::parts).is_none()
            && file.model_options.is_none(),
        soul: declaration.soul.clone(),
        home: paths.bot_home(&declaration.name),
        access: declaration.access.clone(),
    })
}

/// Tells the engine what the bot files say, whenever either the files or the
/// defaults they take from the configuration change.
pub(crate) struct BotFiles {
    paths: XdgPaths,
    info: Info,
    engine: Engine,
    /// What holds for every bot, as the configuration last said.
    settings: std::sync::Mutex<Settings>,
    /// A change of the files and a change of the configuration may come
    /// together; the engine is told of one at a time.
    one_at_a_time: tokio::sync::Mutex<()>,
}

impl BotFiles {
    pub(crate) fn new(
        paths: &XdgPaths,
        info: &Info,
        engine: &Engine,
        settings: Settings,
    ) -> Arc<Self> {
        Arc::new(Self {
            paths: paths.clone(),
            info: info.clone(),
            engine: engine.clone(),
            settings: std::sync::Mutex::new(settings),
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
        let settings = self
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(bots) = read(&self.paths, &self.info, &settings, self.engine.identity()) {
            self.engine.set_bots(bots).await;
        }
    }

    /// Takes what the configuration says holds for every bot, and tells the
    /// engine the bots again with it.
    pub(crate) async fn reload(&self, config: &Config) {
        *self
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Settings::of(config);
        self.apply().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_alone_cannot_inherit_an_internal_grant() {
        let root = tempfile::tempdir().unwrap();
        let paths = XdgPaths::resolve(root.path(), |_| None).unwrap();
        let dir = paths.path(Location::Bots);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sender.toml");
        std::fs::write(&file, "instructions='first'").unwrap();
        let derived = bots::load(&paths).unwrap();
        let id = derived.bots[0].id;
        assert!(!explicit_ids(&derived.bots).contains(&BotId::from_uuid(id)));
        std::fs::write(&file, format!("instructions='named'\nid='{id}'")).unwrap();
        let explicit = bots::load(&paths).unwrap();
        assert!(explicit_ids(&explicit.bots).contains(&BotId::from_uuid(id)));
    }

    fn identity() -> Identity {
        Identity::new(botd_domain::DaemonName::new("home").unwrap(), "owen")
    }

    #[test]
    fn a_bot_file_that_would_take_the_daemons_or_the_persons_address_is_refused() {
        let who = identity();
        for reserved in ["botd", "owen"] {
            let name = Name::new(reserved).unwrap();
            assert!(bot_name(&who, &name).is_err(), "{reserved}");
        }
        assert!(bot_name(&who, &Name::new("chief").unwrap()).is_ok());
    }

    #[test]
    fn editor_model_cases_match_bot_loading_and_declaration() {
        use botd_domain::{ModelId, ModelSelection, ProfileId};
        use botd_protocol::{ProfileInfo, ServerInfo, ThreadDefaults};
        use serde_json::{Value, json};
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/editor-model-validation.json"
        ))
        .unwrap();
        let defaults = &fixture["defaults"];
        let info = ServerInfo {
            name: "home".into(),
            profiles: fixture["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| ProfileInfo {
                    profile: ProfileId(name.as_str().unwrap().into()),
                    capabilities: botd_engine::fake::FakeDriver::capabilities(),
                    sessions: None,
                })
                .collect(),
            defaults: ThreadDefaults {
                profile: Some(ProfileId(defaults["profile"].as_str().unwrap().into())),
                model: ModelSelection {
                    model: ModelId(defaults["model"].as_str().unwrap().into()),
                    options: serde_json::from_value(defaults["options"].clone()).unwrap(),
                },
                permission_mode: PermissionMode::ApprovalRequired,
            },
            asks: String::new(),
            default_bot: None,
        };
        let root = tempfile::tempdir().unwrap();
        let paths = XdgPaths::resolve(root.path(), |_| None).unwrap();
        let dir = paths.path(Location::Bots);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("helper.toml");
        for case in fixture["cases"].as_array().unwrap() {
            let label = &case["case"];
            let text = format!(
                "instructions='fixture'\n{}\n",
                case["toml"].as_str().unwrap()
            );
            std::fs::write(&file, &text).unwrap();
            let loaded = bots::load(&paths).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
            if case["error"] == "invalid_file" {
                assert!(
                    !loaded.problems.is_empty() && loaded.bots.is_empty(),
                    "{label}"
                );
                continue;
            }
            assert!(loaded.problems.is_empty(), "{label}");
            if let Some(types) = case.get("types") {
                use botd_config::{BotDocument, value::OptionValue};
                let doc = BotDocument::parse(&file, &text).unwrap();
                let options = &doc.file.model_options.as_ref().unwrap().0;
                assert_eq!(options.len(), types.as_object().unwrap().len());
                for (key, value) in options {
                    let kind = match value {
                        OptionValue::Str(_) => "string",
                        OptionValue::Bool(_) => "bool",
                        OptionValue::Int(_) => "integer",
                        OptionValue::Float(_) => "float",
                    };
                    assert_eq!(types[key], kind, "{key}");
                }
                assert_eq!(BotDocument::parse(&file, &doc.to_toml("")).unwrap(), doc);
            }
            let declaration = declare(&paths, &identity(), &info, &loaded.bots[0]);
            if case["error"] == "unregistered_profile" {
                assert!(
                    declaration.is_err_and(|reason| reason.contains("not configured")),
                    "{label}"
                );
                continue;
            }
            let bot = declaration.unwrap();
            assert_eq!(bot.permission_mode, PermissionMode::ApprovalRequired);
            assert_eq!(
                json!({"profile":bot.profile.0,"model":bot.model.model.0,"options":bot.model.options,"follows_defaults":bot.follows_defaults}),
                case["resolved"],
                "{label}"
            );
        }
    }
}
