//! The configured notifiers: what each kind does with a notification. Every
//! delivery has a deadline, and none can answer what it was sent.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use botd_config::value::{Notifier, NotifierKind, SecretSource};
use botd_protocol::Notification;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use super::source::clip;

/// How long a notifier has to deliver.
pub(crate) const DEADLINE: Duration = Duration::from_secs(10);

/// The most of a failure's text that is kept.
const WHY: usize = 300;

/// The header a signed webhook carries.
pub(crate) const SIGNATURE: &str = "X-Botd-Signature";

/// What a delivery needs from the server's surroundings.
#[derive(Clone)]
pub(crate) struct Env {
    pub(crate) home: Option<PathBuf>,
    /// The server's environment, for a `secret` that names a variable.
    pub(crate) var: fn(&str) -> Option<String>,
}

impl Env {
    pub(crate) fn of_process() -> Self {
        Self {
            home: std::env::var_os("HOME").map(PathBuf::from),
            var: |name| std::env::var(name).ok(),
        }
    }
}

/// The kind's name, as the log writes it.
pub(crate) const fn name(kind: &NotifierKind) -> &'static str {
    match kind {
        NotifierKind::System => "system",
        NotifierKind::Command { .. } => "command",
        NotifierKind::Webhook { .. } => "webhook",
    }
}

/// Delivers `notification` through `notifier`. The error says why not, and
/// never holds a secret or the URL of a webhook.
pub(crate) async fn deliver(
    notifier: &Notifier,
    notification: &Notification,
    env: &Env,
) -> Result<(), String> {
    let sent = match &notifier.kind {
        NotifierKind::System => system(notification).await,
        NotifierKind::Command { command } => {
            let json = serde_json::to_vec(notification).map_err(|e| e.to_string())?;
            command_line(command, &json, env.home.as_deref()).await
        }
        NotifierKind::Webhook { url, secret } => {
            let json = serde_json::to_vec(notification).map_err(|e| e.to_string())?;
            let key = match secret {
                Some(source) => Some(read_secret(source, env)?),
                None => None,
            };
            webhook(url, key.as_deref(), json).await
        }
    };
    sent.map_err(|why| clip(&why, WHY))
}

/// The program that shows a notification on this system.
async fn system(n: &Notification) -> Result<(), String> {
    let body = n
        .ask
        .as_ref()
        .map(|a| a.question().to_owned())
        .or_else(|| n.detail.clone())
        .unwrap_or_default();
    let mut command;
    if cfg!(target_os = "macos") {
        command = Command::new("osascript");
        // The text is passed as arguments, never put into the script.
        command
            .args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
                "-e",
                "end run",
                "--",
            ])
            .arg(&n.title)
            .arg(body);
    } else {
        command = Command::new("notify-send");
        command
            .args(["--app-name=botd", "--"])
            .arg(&n.title)
            .arg(body);
    }
    let program = if cfg!(target_os = "macos") {
        "osascript"
    } else {
        "notify-send"
    };
    run(command, None, program).await
}

/// Runs the `command` array with the notification on standard input.
async fn command_line(argv: &[String], json: &[u8], home: Option<&Path>) -> Result<(), String> {
    let (first, rest) = argv.split_first().ok_or("the command is empty")?;
    let program = match first.strip_prefix("~/") {
        Some(rest) => home
            .ok_or("the command is under ~/ and HOME is not set")?
            .join(rest)
            .into_os_string(),
        None => first.into(),
    };
    let mut command = Command::new(&program);
    command.args(rest);
    if let Some(home) = home {
        command.current_dir(home);
    }
    run(command, Some(json), &program.to_string_lossy()).await
}

/// Runs `command` to the end within the deadline. It is killed after that.
async fn run(mut command: Command, stdin: Option<&[u8]>, shown: &str) -> Result<(), String> {
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("`{shown}` is not installed")
        } else {
            format!("`{shown}` did not start: {e}")
        }
    })?;
    let work = async {
        if let (Some(json), Some(mut pipe)) = (stdin, child.stdin.take()) {
            // A program that exits without reading its input is not a failure
            // of the write; its status says how it went.
            let _ = pipe.write_all(json).await;
        }
        let mut said = Vec::new();
        if let Some(stderr) = child.stderr.take() {
            let _ = stderr.take(2048).read_to_end(&mut said).await;
        }
        let status = child.wait().await.map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            let said = String::from_utf8_lossy(&said);
            Err(format!("`{shown}` exited with {status}: {}", said.trim()))
        }
    };
    tokio::time::timeout(DEADLINE, work)
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "`{shown}` took longer than {}s",
                DEADLINE.as_secs()
            ))
        })
}

/// The secret a webhook signs with.
fn read_secret(source: &SecretSource, env: &Env) -> Result<String, String> {
    let text = match source {
        SecretSource::Env(name) => (env.var)(name.as_str())
            .ok_or_else(|| format!("the variable {} is not set", name.as_str()))?,
        SecretSource::File(path) => {
            let file = path
                .resolve(env.home.as_deref())
                .ok_or("the secret file is under ~/ and HOME is not set")?;
            read_file(&file)?
        }
    };
    let text = text.trim_end_matches(['\n', '\r']).to_owned();
    if text.is_empty() {
        return Err("the secret is empty".to_owned());
    }
    Ok(text)
}

/// A small regular file that only its owner can use.
fn read_file(path: &Path) -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt as _;
    let shown = path.display();
    let meta = std::fs::metadata(path).map_err(|e| format!("the secret file {shown}: {e}"))?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return Err(format!("{shown} is not a small regular file"));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "{shown} can be read by other users; run chmod 600 on it"
        ));
    }
    std::fs::read_to_string(path).map_err(|e| format!("the secret file {shown}: {e}"))
}

/// The signature header's value for `body`.
pub(crate) fn signature(secret: &str, body: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(secret.as_bytes())
        .expect("HMAC takes a key of any length");
    mac.update(body);
    let digest = mac.finalize().into_bytes();
    let mut out = String::from("sha256=");
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

async fn webhook(url: &str, secret: Option<&str>, body: Vec<u8>) -> Result<(), String> {
    let url = reqwest::Url::parse(url).map_err(|_| "the url does not parse".to_owned())?;
    let loopback = url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    let host = url.host_str().unwrap_or("the host").to_owned();
    let mut client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(DEADLINE)
        .user_agent("botd");
    if loopback {
        client = client.no_proxy();
    }
    let client = client.build().map_err(|e| e.without_url().to_string())?;
    let mut request = client.post(url).header("Content-Type", "application/json");
    if let Some(secret) = secret {
        request = request.header(SIGNATURE, signature(secret, &body));
    }
    let response = request
        .body(body)
        .send()
        .await
        .map_err(|e| format!("{host}: {}", e.without_url()))?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!("{host} answered {}", response.status()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_signature_is_hmac_sha256_of_the_body() {
        // RFC 4231, test case 2.
        assert_eq!(
            signature("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[tokio::test]
    async fn a_command_that_fails_or_is_missing_is_an_error() {
        let sh = |script: &str| vec!["sh".to_owned(), "-c".to_owned(), script.to_owned()];
        assert!(
            command_line(&sh("cat >/dev/null"), b"{}", None)
                .await
                .is_ok()
        );
        let failed = command_line(&sh("echo nope >&2; exit 2"), b"{}", None)
            .await
            .unwrap_err();
        assert!(failed.contains("nope"), "{failed}");
        let missing = command_line(&["/nonexistent/botd-notifier".to_owned()], b"{}", None)
            .await
            .unwrap_err();
        assert_ne!(missing, "");
        assert!(command_line(&[], b"{}", None).await.is_err());
    }
}
