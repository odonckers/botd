//! What the server reads from the configuration for the activity log: how it
//! is kept, which values never reach it, and the keys that change while the
//! server runs.

use std::path::Path;
use std::sync::Arc;

use botd_config::{Config, Location, Profile, XdgPaths};
use botd_engine::{ActivityConfig, Engine};

use crate::bots::BotFiles;
use crate::info::Info;
use crate::notify::Settings;

/// How the activity log is kept: where a large body goes, how large is
/// large, and the secret values that never reach a step or an event.
pub(crate) fn activity(paths: &XdgPaths, config: &Config) -> ActivityConfig {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let secrets = config
        .profiles
        .values()
        .flat_map(|profile| {
            harness_secrets(profile, |name| std::env::var(name).ok(), home.as_deref())
        })
        .chain(config.providers.values().filter_map(|provider| {
            credential_file(
                &provider
                    .settings
                    .key_file
                    .as_ref()?
                    .resolve(home.as_deref())?,
            )
        }))
        .collect();
    ActivityConfig {
        attachments: paths.path(Location::Attachments),
        inline_limit: inline_limit(config),
        secrets,
    }
}

/// `store.inline_limit` in bytes.
fn inline_limit(config: &Config) -> usize {
    usize::try_from(config.store.inline_limit.bytes()).unwrap_or(usize::MAX)
}

/// The secret values a profile's configuration leads to: the values of
/// its `env` table, which the schema marks secret, the values of the
/// variables `inherit_env` passes through from `env`, and what each file in
/// `env_files` holds. Those two keys hold names and paths, not secrets, but
/// the values they lead to are what a harness's process is given and what
/// a tool can print.
///
/// A file is read here only to keep its text out of the record. The
/// profile's own start-up, which refuses a file other users can read, is
/// what decides whether the file is used; a file read here that it would
/// refuse is kept out of the record all the same.
fn harness_secrets(
    profile: &Profile,
    env: impl Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Vec<String> {
    let settings = &profile.settings;
    let configured = settings
        .env
        .values()
        .map(|value| value.expose_secret().to_owned());
    let inherited = settings
        .inherit_env
        .iter()
        .filter_map(|name| env(name.as_str()));
    let files = settings
        .env_files
        .values()
        .filter_map(|path| credential_file(&path.resolve(home)?));
    configured.chain(inherited).chain(files).collect()
}

/// The text of a credential file less its line ending, or `None` for a
/// file that is not a small regular file.
fn credential_file(path: &Path) -> Option<String> {
    /// No credential is larger, and a larger file is not one.
    const LARGEST: u64 = 64 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > LARGEST {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.trim_end_matches(['\n', '\r']).to_owned())
}

/// The keys the server applies while it runs, from a configuration loaded
/// again: `store.inline_limit`, the `[notify]` table, and the defaults a thread takes, which a bot
/// whose file leaves a model unsaid takes too.
#[derive(Clone)]
pub struct LiveKeys {
    engine: Engine,
    info: Info,
    bots: Arc<BotFiles>,
    notify: tokio::sync::watch::Sender<Settings>,
    devices: Arc<crate::devices::Devices>,
}

impl LiveKeys {
    pub(crate) fn new(
        engine: Engine,
        info: Info,
        bots: Arc<BotFiles>,
        notify: tokio::sync::watch::Sender<Settings>,
        devices: Arc<crate::devices::Devices>,
    ) -> Self {
        Self {
            engine,
            info,
            bots,
            notify,
            devices,
        }
    }

    /// Applies the live keys of `config`. A step written from now on follows
    /// them; one already written stays as it was. A bot's standing thread
    /// follows once the bot has been told, which is when this returns.
    pub async fn apply(&self, config: &Config) {
        self.engine.set_inline_limit(inline_limit(config));
        self.info.reload(config);
        self.bots.reload(config).await;
        self.notify.send_replace(Settings::of(config));
        self.devices.set_default_role(crate::device_role(config));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt as _;

    use botd_config::{Sources, XdgPaths};

    use super::*;

    fn profile(dir: &Path, toml: &str) -> Profile {
        let root = dir.to_owned();
        let paths = XdgPaths::resolve(&root, |name| {
            name.strip_prefix("XDG_")
                .map(|n| root.join(n.to_lowercase()).into_os_string())
        })
        .unwrap();
        std::fs::create_dir_all(paths.dir(botd_config::Dir::Config)).unwrap();
        std::fs::write(paths.path(Location::ConfigFile), toml).unwrap();
        let config = botd_config::load(&Sources {
            paths: &paths,
            project_root: None,
            env: &[],
            flags: &[],
            key_names: None,
        })
        .unwrap()
        .config;
        config.profiles["claude"].clone()
    }

    #[test]
    fn the_values_the_credential_keys_lead_to_are_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("anthropic-key");
        std::fs::write(&key, "sk-from-a-file\n").unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let profile = profile(
            dir.path(),
            &format!(
                "[profiles.claude]\n\
                 env = {{ PLAIN = \"sk-from-env-table\" }}\n\
                 inherit_env = [\"FROM_THE_SERVER\", \"NOT_SET\"]\n\
                 env_files = {{ ANTHROPIC_API_KEY = \"{}\", MISSING = \"{}/none\" }}\n",
                key.display(),
                dir.path().display()
            ),
        );
        let environment: BTreeMap<&str, &str> =
            BTreeMap::from([("FROM_THE_SERVER", "sk-from-the-environment")]);
        let mut secrets = harness_secrets(
            &profile,
            |name| environment.get(name).map(|v| (*v).to_owned()),
            None,
        );
        secrets.sort();
        assert_eq!(
            secrets,
            [
                "sk-from-a-file",
                "sk-from-env-table",
                "sk-from-the-environment"
            ]
        );
    }

    #[test]
    fn a_file_that_is_not_a_small_regular_file_is_no_secret() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(credential_file(dir.path()), None);
        assert_eq!(credential_file(&dir.path().join("none")), None);
        let large = dir.path().join("large");
        std::fs::write(&large, vec![b'x'; 70 * 1024]).unwrap();
        assert_eq!(credential_file(&large), None);
    }
}
