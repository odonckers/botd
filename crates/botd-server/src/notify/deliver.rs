//! The configured notifiers: what each kind does with a notification. Every
//! delivery has a deadline, and none can answer what it was sent.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use botd_config::value::{Notifier, NotifierKind, SecretSource, WebhookUrl};
use botd_domain::clip;
use botd_protocol::Notification;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, Command};

/// How long a notifier has to deliver.
pub(crate) const DEADLINE: Duration = Duration::from_secs(10);

/// How long a program that has exited is given to finish what it wrote to
/// standard error. A program it started may hold the pipe open for ever.
const GRACE: Duration = Duration::from_millis(100);

/// The most of a failure's text that is kept.
const WHY: usize = 300;

/// The most a program's standard error is read for.
const SAID: usize = 2048;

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

/// Delivers `notification` through `notifier`. The error says why not, for
/// the server's log: it never holds a secret or the URL of a webhook, and
/// it is not written to the activity log, since it may be what a program
/// said.
pub(crate) async fn deliver(
    notifier: &Notifier,
    notification: &Notification,
    env: &Env,
) -> Result<(), String> {
    let sent = match &notifier.kind {
        NotifierKind::System => {
            let (program, args) = system(notification);
            let mut command = Command::new(program);
            command.args(args);
            run(command, None, program, DEADLINE).await
        }
        NotifierKind::Command { command } => {
            let json = serde_json::to_vec(notification).map_err(|e| e.to_string())?;
            command_line(command, &json, env.home.as_deref(), DEADLINE).await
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

/// The program that shows a notification on this system, and its arguments.
fn system(n: &Notification) -> (&'static str, Vec<String>) {
    let body = n
        .ask
        .as_ref()
        .map(|a| a.question().to_owned())
        .or_else(|| n.detail.clone())
        .unwrap_or_default();
    if cfg!(target_os = "macos") {
        // The text is passed as arguments, never put into the script.
        let args = [
            "-e",
            "on run argv",
            "-e",
            "display notification (item 2 of argv) with title (item 1 of argv)",
            "-e",
            "end run",
            "--",
        ];
        let args = args.map(str::to_owned).into_iter();
        ("osascript", args.chain([n.title.clone(), body]).collect())
    } else {
        // `notify-send` reads its text as markup.
        let args = ["--app-name=botd".to_owned(), "--".to_owned()];
        let args = args.into_iter().chain([escape(&n.title), escape(&body)]);
        ("notify-send", args.collect())
    }
}

/// `text` with the characters markup reads as its own written out.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Runs the `command` array with the notification on standard input.
async fn command_line(
    argv: &[String],
    json: &[u8],
    home: Option<&Path>,
    deadline: Duration,
) -> Result<(), String> {
    let (first, rest) = argv.split_first().ok_or("the command is empty")?;
    let program = match first.strip_prefix("~/") {
        Some(rest) => home
            .ok_or("the command is under ~/ and HOME is not set")?
            .join(rest)
            .into_os_string(),
        None => first.into(),
    };
    // The environment is the server's, so a script finds `PATH` and `HOME`.
    let mut command = Command::new(&program);
    command.args(rest);
    if let Some(home) = home {
        command.current_dir(home);
    }
    run(command, Some(json), &program.to_string_lossy(), deadline).await
}

/// What a program wrote to standard error, as far as it is kept.
#[derive(Default)]
struct Said(Vec<u8>);

impl Said {
    /// Reads what is there. Ends `pipe` at its end, or when it cannot be
    /// read, and never returns while `pipe` is not there.
    async fn read(&mut self, pipe: &mut Option<ChildStderr>) {
        let Some(open) = pipe else {
            return std::future::pending().await;
        };
        let mut chunk = [0_u8; 1024];
        match open.read(&mut chunk).await {
            Ok(n) if n > 0 => {
                // What is past the limit is read and dropped, so the program
                // never blocks on a full pipe.
                let room = SAID.saturating_sub(self.0.len());
                self.0.extend_from_slice(&chunk[..n.min(room)]);
            }
            _ => *pipe = None,
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0).trim().to_owned()
    }
}

/// Runs `command` to the end within the deadline, in a process group of its
/// own. After the deadline the whole group is killed.
async fn run(
    mut command: Command,
    stdin: Option<&[u8]>,
    shown: &str,
    deadline: Duration,
) -> Result<(), String> {
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("`{shown}` is not installed")
        } else {
            format!("`{shown}` did not start: {e}")
        }
    })?;
    let group = child.id();
    let finished = tokio::time::timeout(deadline, finish(&mut child, stdin, shown)).await;
    finished.unwrap_or_else(|_| {
        // The child has not been waited for, so its pid is still its
        // group's, and no other group has it.
        if let Some(group) = group {
            kill_group(group);
        }
        Err(format!("`{shown}` took longer than {deadline:?}"))
    })
}

/// Writes the input, and waits for the exit while reading standard error.
async fn finish(child: &mut Child, stdin: Option<&[u8]>, shown: &str) -> Result<(), String> {
    if let (Some(json), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // A program that exits without reading its input is not a failure
        // of the write; its status says how it went.
        let _ = pipe.write_all(json).await;
    }
    let mut pipe = child.stderr.take();
    let mut said = Said::default();
    let status = loop {
        tokio::select! {
            status = child.wait() => break status.map_err(|e| e.to_string())?,
            () = said.read(&mut pipe) => {}
        }
    };
    if status.success() {
        return Ok(());
    }
    let _ = tokio::time::timeout(GRACE, async {
        while pipe.is_some() {
            said.read(&mut pipe).await;
        }
    })
    .await;
    Err(format!("`{shown}` exited with {status}: {}", said.text()))
}

/// Kills every process in the group `pid` leads.
fn kill_group(pid: u32) {
    use rustix::process::{Pid, Signal, kill_process_group};
    if let Some(group) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(group, Signal::KILL);
    }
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

async fn webhook(url: &WebhookUrl, secret: Option<&str>, body: Vec<u8>) -> Result<(), String> {
    let mut client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(DEADLINE)
        .user_agent("botd");
    if url.is_loopback() {
        client = client.no_proxy();
    }
    let client = client.build().map_err(|e| e.without_url().to_string())?;
    let mut request = client
        .post(url.as_str())
        .header("Content-Type", "application/json");
    if let Some(secret) = secret {
        request = request.header(SIGNATURE, signature(secret, &body));
    }
    let response = request
        .body(body)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!("the server answered {}", response.status()))
    }
}

#[cfg(test)]
mod tests {
    use botd_config::value::{EnvName, Scalar as _};

    use super::*;

    #[test]
    fn the_signature_is_hmac_sha256_of_the_body() {
        // RFC 4231, test case 2.
        assert_eq!(
            signature("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    const ENOUGH: Duration = Duration::from_secs(5);

    async fn sh(script: &str, deadline: Duration) -> Result<(), String> {
        let argv = ["sh".to_owned(), "-c".to_owned(), script.to_owned()];
        command_line(&argv, b"{}", None, deadline).await
    }

    #[tokio::test]
    async fn a_command_that_fails_or_is_missing_is_an_error() {
        assert!(sh("cat >/dev/null", ENOUGH).await.is_ok());
        let failed = sh("echo nope >&2; exit 2", ENOUGH).await.unwrap_err();
        assert!(failed.contains("nope"), "{failed}");
        let missing = command_line(
            &["/nonexistent/botd-notifier".to_owned()],
            b"{}",
            None,
            ENOUGH,
        )
        .await
        .unwrap_err();
        assert_ne!(missing, "");
        assert!(command_line(&[], b"{}", None, ENOUGH).await.is_err());
    }

    #[tokio::test]
    async fn a_program_that_started_another_does_not_hold_the_failure_up() {
        // The second program keeps standard error open after the first exits.
        let started = std::time::Instant::now();
        let failed = sh("sleep 5 & echo nope >&2; exit 3", ENOUGH)
            .await
            .unwrap_err();
        assert!(failed.contains("nope"), "{failed}");
        assert!(started.elapsed() < Duration::from_secs(3), "{failed}");
    }

    #[tokio::test]
    async fn after_the_deadline_the_whole_process_group_is_killed() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let script = format!("sleep 30 & echo $! > '{}'; sleep 30", pidfile.display());
        let failed = sh(&script, Duration::from_millis(500)).await.unwrap_err();
        assert!(failed.contains("took longer"), "{failed}");
        let pid = std::fs::read_to_string(&pidfile).unwrap();
        // Gone, or killed and not yet collected by its new parent.
        let alive = || {
            std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
                .is_ok_and(|stat| !stat.rsplit(") ").next().is_some_and(|r| r.starts_with('Z')))
        };
        for _ in 0..50 {
            if !alive() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the program the command started is still running");
    }

    #[test]
    fn markup_in_the_text_is_escaped_for_notify_send() {
        assert_eq!(escape("a & b <i>c</i>"), "a &amp; b &lt;i&gt;c&lt;/i&gt;");
        if !cfg!(target_os = "macos") {
            let n = Notification {
                event: botd_domain::NotifiedEvent::TaskFailed,
                at: botd_domain::Timestamp(0),
                title: "<b>x</b>".to_owned(),
                detail: Some("a & b".to_owned()),
                bot: None,
                thread: None,
                task: None,
                ask: None,
            };
            let (program, args) = system(&n);
            assert_eq!(program, "notify-send");
            assert_eq!(args[2..], ["&lt;b&gt;x&lt;/b&gt;", "a &amp; b"]);
        }
    }

    #[test]
    fn a_secret_names_a_file_or_a_variable_of_the_server() {
        let env = Env {
            home: None,
            var: |name| (name == "HOOK_SECRET").then(|| "s3cret\n".to_owned()),
        };
        let from =
            |name: &str| read_secret(&SecretSource::Env(EnvName::parse_str(name).unwrap()), &env);
        assert_eq!(from("HOOK_SECRET").unwrap(), "s3cret");
        assert!(from("OTHER").unwrap_err().contains("not set"));
    }
}
