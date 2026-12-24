//! Keep the account expectation bound to the launcher across worker restarts.
use super::{AccountMode, Result, Transport};
use botd_harness::{ProcessLedger, ProgramSpec};
use std::sync::Arc;

type Reader = dyn Fn(&str) -> std::io::Result<String> + Send + Sync;

pub(super) struct Sample {
    pub(super) read: Box<Reader>,
    pub(super) limit: std::time::Duration,
}

pub(super) struct Restricted {
    pub(super) account: AccountMode,
    // The offline fixture must never accept native command callbacks.
    pub(super) command_limit: Option<std::time::Duration>,
    pub(super) sample: Option<Sample>,
    ledger: Arc<ProcessLedger>,
    spec: Box<dyn Fn() -> ProgramSpec + Send + Sync>,
    home: String,
}

impl Restricted {
    #[cfg(all(any(test, feature = "offline-codex"), target_os = "macos"))]
    pub(super) fn offline(
        ledger: Arc<ProcessLedger>,
        isolation: crate::isolation::Isolation,
    ) -> Self {
        Self {
            account: AccountMode::Offline,
            command_limit: None,
            sample: None,
            ledger,
            home: isolation.home().to_str().unwrap().to_owned(),
            spec: Box::new(move || isolation.spec()),
        }
    }

    #[cfg(all(any(test, feature = "offline-codex"), target_os = "macos"))]
    pub(super) fn offline_reads(
        ledger: Arc<ProcessLedger>,
        isolation: crate::isolation::Isolation,
        scope: Arc<std::sync::Mutex<crate::isolation::Scope>>,
        limit: std::time::Duration,
    ) -> Self {
        let mut restriction = Self::offline(ledger, isolation);
        restriction.sample = Some(Sample {
            limit,
            read: Box::new(move |path| {
                scope
                    .lock()
                    .map_err(|_| std::io::ErrorKind::PermissionDenied)?
                    .read(path)
            }),
        });
        restriction
    }

    pub(super) fn single_thread(&self) -> bool {
        self.sample.is_some() || self.account.ephemeral()
    }

    pub(super) fn home(&self) -> &str {
        &self.home
    }

    pub(super) async fn spawn(&self) -> Result<Transport> {
        Transport::spawn(&self.ledger, (self.spec)()).await
    }
}

#[cfg(test)]
impl Restricted {
    pub(super) fn scripted(
        ledger: Arc<ProcessLedger>,
        cwd: std::path::PathBuf,
        script: &'static str,
    ) -> Self {
        Self {
            account: AccountMode::Offline,
            command_limit: Some(std::time::Duration::from_secs(60)),
            sample: None,
            ledger,
            home: cwd.to_str().unwrap().into(),
            spec: Box::new(move || ProgramSpec {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                env: vec![],
                cwd: cwd.clone(),
                thread: None,
                stderr: botd_harness::Stderr::Piped,
            }),
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
impl Restricted {
    /// Test only. Keep the OS-level ban on child processes and the isolated
    /// home. Let the pinned server *request* a command so we can cancel it.
    pub(super) fn review_fixture(
        ledger: Arc<ProcessLedger>,
        isolation: crate::isolation::Isolation,
    ) -> Self {
        let mut fixture = Self::offline(ledger, isolation);
        let build = fixture.spec;
        fixture.spec = Box::new(move || {
            let mut spec = build();
            let index = spec
                .args
                .windows(2)
                .position(|args| args[0] == "--disable" && args[1] == "shell_tool")
                .unwrap();
            spec.args.drain(index..index + 2);
            spec
        });
        fixture.command_limit = Some(std::time::Duration::from_secs(30));
        fixture
    }
}

#[cfg(any(test, feature = "owner-check"))]
impl Restricted {
    pub(super) fn owner(
        ledger: Arc<ProcessLedger>,
        program: std::path::PathBuf,
        cwd: std::path::PathBuf,
        home: std::path::PathBuf,
        codex_home: std::path::PathBuf,
        model: super::ModelId,
    ) -> Self {
        // Like botd serve, preserve the system's route to the vendor. Do not
        // inherit the parent agent session, API keys or arbitrary overrides.
        let mut env = vec![
            ("HOME".into(), home.into_os_string()),
            ("CODEX_HOME".into(), codex_home.into_os_string()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ];
        for key in [
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "NO_PROXY",
            "no_proxy",
            "SSL_CERT_FILE",
        ] {
            if let Some(value) = std::env::var_os(key) {
                env.push((key.into(), value));
            }
        }
        Self {
            account: AccountMode::owner(model),
            command_limit: None,
            sample: None,
            ledger,
            home: cwd.to_str().unwrap().to_owned(),
            spec: Box::new(move || ProgramSpec {
                program: program.clone(),
                args: [
                    "app-server",
                    "--disable",
                    "shell_tool",
                    "--disable",
                    "multi_agent",
                    "-c",
                    "model_provider=\"openai\"",
                    "-c",
                    "web_search=\"disabled\"",
                    "-c",
                    "analytics.enabled=false",
                ]
                .map(Into::into)
                .into(),
                env: env.clone(),
                cwd: cwd.clone(),
                thread: None,
                stderr: botd_harness::Stderr::Discarded,
            }),
        }
    }
}

#[test]
fn owner_process_inherits_only_home_path_and_network_settings() {
    use botd_harness::{ServerInstanceId, domain::ModelId};
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_owned();
    let ledger = ProcessLedger::open(&cwd, ServerInstanceId::random()).unwrap();
    let launch = Restricted::owner(
        ledger,
        cwd.join("codex"),
        cwd.clone(),
        cwd.clone(),
        cwd.join(".codex"),
        ModelId("chosen".into()),
    );
    let mut names: Vec<_> = (launch.spec)()
        .env
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    let mut expected = vec!["HOME", "CODEX_HOME", "PATH"];
    expected.extend(
        [
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "NO_PROXY",
            "no_proxy",
            "SSL_CERT_FILE",
        ]
        .into_iter()
        .filter(|key| std::env::var_os(key).is_some()),
    );
    names.sort_unstable();
    expected.sort_unstable();
    assert_eq!(names, expected);
}
