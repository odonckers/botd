//! `botd` running Claude Code sessions: the real binary's server,
//! with a stand-in `claude` on `PATH` that replays a recorded turn.
//!
//! The stand-in is a wrapper script in front of this test binary, whose
//! [`standin`] plays the script the wrapper names. The wrapper records the
//! arguments and the environment the server gave it, and answers
//! `--version` and `auth status` itself.

use std::io::{BufRead as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use botd_client::domain::{HarnessContent, ItemContent, ThreadId, TurnPhase};
use botd_client::{Client, ConnectOptions, Route, ThreadMirror, View};
use botd_config::Location;
use serde_json::Value;
use support::Home;

mod support;

const PATIENCE: Duration = Duration::from_secs(30);
const SCRIPT_ENV: &str = "BOTD_STANDIN_SCRIPT";
const REPLY: &str = "Hello from the stand-in.";

/// One turn that answers with [`REPLY`], as Claude Code 2.1.348 writes it.
const SCRIPT: &str = r#"expect initialize
emit {"type":"control_response","response":{"subtype":"success","request_id":"$REQ","response":{"commands":[],"models":[{"value":"default","resolvedModel":"claude-opus-5-5","displayName":"Default (recommended)"}],"account":{"tokenSource":"claude.ai","apiProvider":"firstParty"},"pid":4242,"claude_code_version":"2.1.348","current_permission_mode":"default","session_state":"idle"}}}
expect user
emit {"type":"command_lifecycle","command_uuid":"$UUID","state":"queued","uuid":"a1000000-0000-4000-8000-000000000000","session_id":"6f1c2d3e-0000-4000-8000-0000000000aa"}
emit {"type":"command_lifecycle","command_uuid":"$UUID","state":"started","uuid":"a2000000-0000-4000-8000-000000000000","session_id":"6f1c2d3e-0000-4000-8000-0000000000aa"}
emit {"type":"system","subtype":"init","cwd":"/work","session_id":"6f1c2d3e-0000-4000-8000-0000000000aa","tools":["Bash"],"model":"claude-opus-5-5","permissionMode":"default","claude_code_version":"2.1.348","uuid":"5c0a0000-0000-4000-8000-000000000001"}
emit {"type":"assistant","message":{"id":"msg_01StandIn","type":"message","role":"assistant","model":"claude-opus-5-5","content":[{"type":"text","text":"Hello from the stand-in."}],"stop_reason":null,"usage":{"input_tokens":3,"output_tokens":9}},"parent_tool_use_id":null,"session_id":"6f1c2d3e-0000-4000-8000-0000000000aa","uuid":"5a000000-0000-4000-8000-000000000001"}
emit {"type":"result","subtype":"success","is_error":false,"duration_ms":10,"duration_api_ms":9,"num_turns":1,"result":"Hello from the stand-in.","stop_reason":"end_turn","session_id":"6f1c2d3e-0000-4000-8000-0000000000aa","total_cost_usd":0.0,"usage":{"input_tokens":3,"output_tokens":9},"permission_denials":[],"uuid":"5f000000-0000-4000-8000-000000000001"}
emit {"type":"command_lifecycle","command_uuid":"$UUID","state":"completed","uuid":"a9000000-0000-4000-8000-000000000000","session_id":"6f1c2d3e-0000-4000-8000-0000000000aa"}
"#;

/// The stand-in's entry. A no-op in an ordinary test run.
#[test]
fn standin() {
    if let Ok(script) = std::env::var(SCRIPT_ENV) {
        play(&script);
    }
}

/// Plays `script`, then waits for the end of stdin, as the CLI does.
fn play(script: &str) -> ! {
    let mut stdin = std::io::stdin().lock().lines();
    let mut stdout = std::io::stdout().lock();
    // libtest has printed `test standin ... ` with no newline: end it, so
    // the first line the adapter reads is the script's.
    writeln!(stdout).expect("stdout writes");
    let (mut req, mut uuid) = (String::new(), String::new());
    for step in std::fs::read_to_string(script).expect("script").lines() {
        let (op, arg) = step.split_once(' ').unwrap_or((step, ""));
        match op {
            "expect" => {
                let line = stdin.next().expect("a line").expect("stdin reads");
                let value: Value = serde_json::from_str(&line).expect("json");
                let kind = match value["type"].as_str() {
                    Some("control_request") => value["request"]["subtype"].as_str(),
                    other => other,
                };
                if kind != Some(arg) {
                    eprintln!("stand-in expected {arg}, got {line}");
                    std::process::exit(3);
                }
                if let Some(id) = value["request_id"].as_str() {
                    id.clone_into(&mut req);
                }
                if let Some(id) = value["uuid"].as_str() {
                    id.clone_into(&mut uuid);
                }
            }
            "emit" => {
                let line = arg.replace("$REQ", &req).replace("$UUID", &uuid);
                writeln!(stdout, "{line}").expect("stdout writes");
                stdout.flush().expect("stdout flushes");
            }
            other => panic!("unknown step {other}"),
        }
    }
    for _ in stdin.map_while(Result::ok) {}
    std::process::exit(0);
}

impl Home {
    /// A home with a `bin` folder holding the stand-in `claude`.
    fn with_claude() -> Self {
        Self::with_claude_running(|_| String::new())
    }

    /// [`Self::with_claude`], whose stand-in first runs the shell commands
    /// `before` gives, as the agent's own process, in the harness's
    /// process group. Their output must go to files: the stand-in's stdout
    /// is the harness's protocol.
    fn with_claude_running(before: impl FnOnce(&Self) -> String) -> Self {
        let home = Self::new();
        let before = before(&home);
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let script = home.path().join("turn.script");
        std::fs::write(&script, SCRIPT).unwrap();
        let wrapper = format!(
            r#"#!/bin/sh
case "$1" in
  --version) echo '2.1.348 (Claude Code)'; exit 0 ;;
  auth) echo '{{"loggedIn":true,"authMethod":"claude.ai"}}'; exit 0 ;;
esac
printf '%s\n' "$@" > '{args}'
env > '{env}'
pwd > '{cwd}'
{before}
{SCRIPT_ENV}='{script}' exec '{exe}' --exact standin --nocapture --test-threads=1
"#,
            args = home.path().join("args").display(),
            env = home.path().join("env").display(),
            cwd = home.path().join("cwd").display(),
            script = script.display(),
            exe = std::env::current_exe().unwrap().display(),
        );
        let claude = bin.join("claude");
        write_program(&claude, &wrapper);
        home
    }

    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(self.vars())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path().join("bin").display()),
            )
            .current_dir(self.path());
        command
    }

    fn bot(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_botd"), args)
            .output()
            .expect("run bot")
    }

    /// Starts `botd`, run from inside a parent Claude Code session
    /// with `extra` set as well, and waits for its socket.
    async fn serve(&self, extra: &[(&str, &str)]) -> Server {
        let log = self.path().join("serve.log");
        let child = self
            .command(env!("CARGO_BIN_EXE_botd"), &["serve"])
            .env("CLAUDECODE", "1")
            .env("CLAUDE_CODE_SESSION_ID", "parent")
            .envs(extra.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .expect("botd starts");
        let socket = self.paths().path(Location::Socket);
        let deadline = tokio::time::Instant::now() + PATIENCE;
        let client = loop {
            let options = ConnectOptions {
                routes: vec![Route::Socket(socket.clone())],
                autostart: None,
                name: "test".to_owned(),
            };
            if let Ok(client) = Client::connect(options).await {
                break client;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the server never listened: {}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        Server { child, client, log }
    }

    /// `botd new` in a fresh project folder, and the thread it started.
    fn new_session(&self, prompt: &str) -> ThreadId {
        let project = self.path().join("demo");
        std::fs::create_dir_all(&project).unwrap();
        let new = self.bot(&["new", "--project", project.to_str().unwrap(), prompt]);
        let (out, err) = text(&new);
        assert!(new.status.success(), "{err}");
        out.trim()
            .parse()
            .unwrap_or_else(|e| panic!("{out:?}: {e}"))
    }

    /// `~/anthropic-key`, holding `sk-test`, at `mode`.
    fn key(&self, mode: u32) -> PathBuf {
        let key = self.path().join("anthropic-key");
        std::fs::write(&key, "sk-test\n").unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(mode)).unwrap();
        key
    }

    /// Serves with `key` as the `claude` instance's API key file, and checks
    /// that the profile does not register, for `why`.
    async fn refuses_key(&self, key: &Path, why: &str) {
        self.write_config(&format!(
            "[profiles.claude]\nenv_files = {{ ANTHROPIC_API_KEY = \"{}\" }}\n",
            key.display()
        ));
        let server = self.serve(&[]).await;
        let project = self.path().join("demo");
        std::fs::create_dir_all(&project).unwrap();
        let new = self.bot(&["new", "--project", project.to_str().unwrap(), "hi"]);
        assert!(!new.status.success());
        let (_, err) = text(&new);
        assert!(err.contains("no profile"), "{err}");
        let log = server.stop();
        assert!(
            log.contains("profile `claude` is not available") && log.contains(why),
            "{log}"
        );
        assert!(!self.path().join("args").exists());
    }

    /// What the stand-in was started with.
    fn args(&self) -> Vec<String> {
        lines(&self.path().join("args"))
    }

    fn env(&self) -> Vec<String> {
        lines(&self.path().join("env"))
    }
}

/// Writes a program `sh` can run. `sh` writes it, not this process: a file
/// this process has open for writing is open as well in every child another
/// test thread forks meanwhile, and running it then fails with "Text file
/// busy".
fn write_program(path: &std::path::Path, text: &str) {
    use std::io::Write as _;
    let mut sh = std::process::Command::new("sh")
        .args(["-c", r#"cat > "$0" && chmod 755 "$0""#])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = sh.stdin.take().unwrap();
    stdin.write_all(text.as_bytes()).unwrap();
    drop(stdin);
    assert!(sh.wait().unwrap().success(), "sh wrote {}", path.display());
}

struct Server {
    child: Child,
    client: Client,
    log: PathBuf,
}

impl Server {
    async fn settled(&self, thread: ThreadId) -> Vec<String> {
        let mut transcript = self.client.subscribe_thread(thread);
        let view = tokio::time::timeout(
            PATIENCE,
            transcript.wait_for(|v| phase(v).is_some_and(TurnPhase::is_terminal)),
        )
        .await
        .unwrap_or_else(|_| panic!("the turn settles: {}", self.log()))
        .unwrap();
        assert_eq!(phase(&view), Some(TurnPhase::Completed), "{}", self.log());
        said(&view)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn stop(mut self) -> String {
        let pid = self.child.id().to_string();
        assert!(Command::new("kill").arg(pid).status().unwrap().success());
        self.child.wait().unwrap();
        self.log()
    }
}

fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn said(view: &View<ThreadMirror>) -> Vec<String> {
    let Some(thread) = view.mirror.as_ref().and_then(|m| m.stream.thread()) else {
        return Vec::new();
    };
    thread
        .items()
        .iter()
        .filter_map(|i| match i.content() {
            ItemContent::Harness(HarnessContent::AssistantMessage { text }) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn phase(view: &View<ThreadMirror>) -> Option<TurnPhase> {
    view.mirror
        .as_ref()?
        .stream
        .thread()?
        .turns()
        .first()
        .map(botd_client::domain::Turn::phase)
}

fn set(env: &[String], name: &str) -> Option<String> {
    env.iter()
        .find_map(|line| Some(line.strip_prefix(name)?.strip_prefix('=')?.to_owned()))
}

/// With no config file at all, `claude` on `PATH` is the harness, at the
/// CLI's own default model, and the child gets none of the parent
/// session's variables.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_run_with_no_config_runs_a_session_on_claude() {
    let home = Home::with_claude();
    let server = home.serve(&[]).await;
    let thread = home.new_session("say hello");
    assert_eq!(server.settled(thread).await, [REPLY]);

    let args = home.args();
    assert!(!args.iter().any(|a| a == "--model"), "{args:?}");
    let env = home.env();
    for leaked in ["CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "CLAUDE_CONFIG_DIR"] {
        assert_eq!(set(&env, leaked), None, "{leaked} in {env:?}");
    }
    assert_eq!(set(&env, "HOME"), Some(home.path().display().to_string()));
    let log = server.stop();
    assert!(!log.contains("not available"), "{log}");
}

/// Every variable the profile's configuration sets reaches the child,
/// `CLAUDE_CODE_*` ones included, with the basics and proxy settings, and
/// nothing else of the server's.
#[tokio::test(flavor = "multi_thread")]
async fn the_child_gets_what_the_instance_configures() {
    let home = Home::with_claude();
    let key = home.path().join("anthropic-key");
    std::fs::write(&key, "sk-test\n").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    home.write_config(
        r#"
[profiles.claude]
home = "~/.claude-work"
inherit_env = ["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"]
env = { CLAUDE_CODE_MAX_OUTPUT_TOKENS = "64000" }
env_files = { ANTHROPIC_API_KEY = "~/anthropic-key" }
"#,
    );
    let server = home
        .serve(&[
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
            ("NOT_NAMED", "1"),
            ("HTTPS_PROXY", "http://proxy.test:3128"),
        ])
        .await;
    let thread = home.new_session("say hello");
    assert_eq!(server.settled(thread).await, [REPLY]);

    let env = home.env();
    let work = home.path().join(".claude-work").display().to_string();
    for (name, value) in [
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ("CLAUDE_CODE_MAX_OUTPUT_TOKENS", "64000"),
        ("ANTHROPIC_API_KEY", "sk-test"),
        ("CLAUDE_CONFIG_DIR", work.as_str()),
        ("HTTPS_PROXY", "http://proxy.test:3128"),
    ] {
        assert_eq!(set(&env, name).as_deref(), Some(value), "{name} in {env:?}");
    }
    for absent in ["NOT_NAMED", "CLAUDECODE", "CLAUDE_CODE_SESSION_ID"] {
        assert_eq!(set(&env, absent), None, "{absent} in {env:?}");
    }
    server.stop();
}

/// A credential file other users can read is refused, and the profile
/// with it does not register.
#[tokio::test(flavor = "multi_thread")]
async fn a_credential_file_others_can_read_is_refused() {
    let home = Home::with_claude();
    let key = home.key(0o644);
    home.refuses_key(&key, "open to other users").await;
}

/// A credential file other users can write is refused too: whoever can
/// write it chooses what the agent runs with.
#[tokio::test(flavor = "multi_thread")]
async fn a_credential_file_others_can_write_is_refused() {
    let home = Home::with_claude();
    let key = home.key(0o620);
    home.refuses_key(&key, "open to other users").await;
}

/// A credential file that belongs to another user is refused, whatever
/// its mode.
#[tokio::test(flavor = "multi_thread")]
async fn a_credential_file_another_user_owns_is_refused() {
    use std::os::unix::fs::MetadataExt as _;
    let home = Home::with_claude();
    let key = if home.path().metadata().unwrap().uid() == 0 {
        let key = home.key(0o600);
        std::os::unix::fs::chown(&key, Some(65534), Some(65534)).unwrap();
        key
    } else {
        PathBuf::from("/etc/passwd")
    };
    home.refuses_key(&key, "belongs to another user").await;
}

/// A credential file that is a symbolic link to a private file of this
/// user is read, as secret managers deliver them.
#[tokio::test(flavor = "multi_thread")]
async fn a_credential_file_behind_a_link_is_read() {
    let home = Home::with_claude();
    let key = home.key(0o600);
    let link = home.path().join("key-link");
    std::os::unix::fs::symlink(&key, &link).unwrap();
    home.write_config(&format!(
        "[profiles.claude]\nenv_files = {{ ANTHROPIC_API_KEY = \"{}\" }}\n",
        link.display()
    ));
    let server = home.serve(&[]).await;
    let thread = home.new_session("say hello");
    assert_eq!(server.settled(thread).await, [REPLY]);
    assert_eq!(
        set(&home.env(), "ANTHROPIC_API_KEY").as_deref(),
        Some("sk-test")
    );
    server.stop();
}

/// A `home` that is neither absolute nor under `~/` is refused when the
/// configuration is checked, since the CLI would resolve it against each
/// session's own folder.
#[test]
fn a_relative_home_is_refused_at_config_check() {
    let home = Home::with_claude();
    for bad in ["claude-work", "~", "./claude-work"] {
        home.write_config(&format!("[profiles.claude]\nhome = \"{bad}\"\n"));
        let check = home.bot(&["config", "check"]);
        let (_, err) = text(&check);
        assert!(!check.status.success(), "{bad}: {err}");
        assert!(
            err.contains("profiles.claude.home") && err.contains("absolute path"),
            "{bad}: {err}"
        );
    }
    for good in ["~/.claude-work", "/srv/claude", ""] {
        home.write_config(&format!("[profiles.claude]\nhome = \"{good}\"\n"));
        let check = home.bot(&["config", "check"]);
        assert!(check.status.success(), "{good}: {}", text(&check).1);
    }
}

/// `botd ask` with no config asks with web tools only, in a folder of its
/// own under the data directory, prints only the reply when its output is
/// not a terminal, and leaves a session `botd sessions --asks` lists.
#[tokio::test(flavor = "multi_thread")]
async fn a_quick_ask_prints_the_reply_and_keeps_its_session() {
    let home = Home::with_claude();
    let server = home.serve(&[]).await;
    let ask = home.bot(&["ask", "what", "is", "botd?"]);
    let (out, err) = text(&ask);
    assert!(ask.status.success(), "{err}\n{}", server.log());
    assert_eq!(out.trim(), REPLY);
    assert!(err.contains("botd ask -r"), "{err}");

    let args = home.args();
    assert!(
        args.iter().any(|a| a == "--tools=WebSearch,WebFetch"),
        "{args:?}"
    );
    assert!(args.iter().any(|a| a == "--strict-mcp-config"), "{args:?}");
    let cwd = lines(&home.path().join("cwd")).concat();
    let asks = home.paths().path(Location::Asks);
    assert!(
        Path::new(&cwd).parent() == Some(asks.as_path()),
        "{cwd} not in {}",
        asks.display()
    );

    let listed = home.bot(&["sessions", "--asks", "--json"]);
    let (out, err) = text(&listed);
    assert!(listed.status.success(), "{err}");
    let threads: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert_eq!(threads.len(), 1, "{out}");
    assert_eq!(threads[0]["origin"], "ask");
    let id = threads[0]["id"].as_str().unwrap();
    assert!(Path::new(&cwd).ends_with(id), "{cwd} for {id}");

    let session = home.new_session("say hello");
    server.settled(session).await;
    let all = home.bot(&["sessions"]);
    let (out, _) = text(&all);
    assert_eq!(out.lines().count(), 2, "{out}");
    let only_asks = home.bot(&["sessions", "--asks"]);
    let (out, _) = text(&only_asks);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.contains(id) && out.contains("ask"), "{out}");
    server.stop();
}

/// `botd ask --here` reads the folder it is run in: the ask runs there,
/// with read tools beside the web ones.
#[tokio::test(flavor = "multi_thread")]
async fn a_quick_ask_here_runs_in_this_folder_and_may_read_it() {
    let home = Home::with_claude();
    let server = home.serve(&[]).await;
    let ask = home.bot(&["ask", "--here", "what is this?"]);
    let (out, err) = text(&ask);
    assert!(ask.status.success(), "{err}\n{}", server.log());
    assert_eq!(out.trim(), REPLY);
    let args = home.args();
    assert!(
        args.iter()
            .any(|a| a == "--tools=WebSearch,WebFetch,Read,Glob,Grep"),
        "{args:?}"
    );
    let cwd = lines(&home.path().join("cwd")).concat();
    assert_eq!(Path::new(&cwd), home.path().canonicalize().unwrap());
    server.stop();
}

fn agent_environment(home: &Home) -> String {
    let mut exports = String::new();
    for (name, value) in home.vars() {
        exports.push_str("export ");
        exports.push_str(name);
        exports.push_str("='");
        exports.push_str(&value.display().to_string());
        exports.push_str("'\n");
    }
    exports
}

/// What an agent runs from inside its harness process: `botd log` as the
/// session it serves, and the things it must not be able to do. The
/// answers go to `agent/<pid>.*` files.
fn agent_reads(home: &Home) -> String {
    let dir = home.path().join("agent");
    let exports = agent_environment(home);
    let bot = env!("CARGO_BIN_EXE_botd");
    let run = |name: &str, args: &str| {
        format!(
            "'{bot}' log {args} < /dev/null > \"$out.{name}\" 2>&1; echo $? > \"$out.{name}.status\"\n"
        )
    };
    format!(
        "mkdir -p '{dir}'\nout='{dir}'/$$\n{exports}{all}{threads}{escape}{prune}",
        dir = dir.display(),
        all = run("all", "--json"),
        threads = run(
            "threads",
            "sql 'select count(distinct thread) from activity'"
        ),
        escape = run("escape", "sql 'reset role; select count(*) from steps'"),
        prune = run("prune", "prune --before 0s"),
    )
}

/// An agent that runs `botd log` reads the steps and the events of the
/// session it serves and no one else's, cannot step out of that role with
/// SQL, and cannot prune. The user, on the same server, reads both.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_reads_only_the_log_of_its_own_session() {
    let home = Home::with_claude_running(agent_reads);
    let server = home.serve(&[]).await;
    let first = home.new_session("first");
    server.settled(first).await;
    let second = home.new_session("second");
    server.settled(second).await;

    let agent = home.path().join("agent");
    let mut runs: Vec<String> = std::fs::read_dir(&agent)
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(".all").map(str::to_owned)
        })
        .collect();
    runs.sort();
    assert_eq!(runs.len(), 2, "{runs:?} {}", server.log());
    let file = |run: &str, name: &str| {
        std::fs::read_to_string(agent.join(format!("{run}.{name}"))).unwrap()
    };
    let mut threads = Vec::new();
    for run in &runs {
        assert_eq!(file(run, "all.status").trim(), "0", "{}", file(run, "all"));
        let rows: Vec<Value> = file(run, "all")
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(!rows.is_empty(), "the agent reads its own events");
        let mine: Vec<&str> = rows
            .iter()
            .map(|r| r["thread"].as_str().unwrap_or(""))
            .collect();
        assert!(
            mine.iter().all(|t| *t == mine[0] && !t.is_empty()),
            "{mine:?}"
        );
        threads.push(mine[0].to_owned());
        // Every row it reads is of one thread, which SQL says as well.
        assert_eq!(
            file(run, "threads.status").trim(),
            "0",
            "{}",
            file(run, "threads")
        );
        assert_eq!(
            file(run, "threads").lines().nth(1),
            Some("1"),
            "{}",
            file(run, "threads")
        );
        // It cannot change role, and cannot prune.
        assert_ne!(
            file(run, "escape.status").trim(),
            "0",
            "{}",
            file(run, "escape")
        );
        assert!(
            file(run, "escape").contains("botd:"),
            "{}",
            file(run, "escape")
        );
        assert_ne!(
            file(run, "prune.status").trim(),
            "0",
            "{}",
            file(run, "prune")
        );
        assert!(
            file(run, "prune").contains("cannot do this"),
            "{}",
            file(run, "prune")
        );
    }
    threads.sort();
    let mut both = [first.to_string(), second.to_string()];
    both.sort();
    assert_eq!(threads, both, "each agent read its own thread");

    // The user reads both, and the agents' prune deleted nothing. The server
    // has chief's standing thread as well, which no agent here reads.
    let output = home.bot(&[
        "log",
        "sql",
        &format!(
            "select count(distinct thread) from activity where thread in ('{first}', '{second}')"
        ),
    ]);
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    assert_eq!(out.lines().nth(1), Some("2"), "{out}");
    let _ = server.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cannot_choose_a_different_model_when_opening_a_session() {
    let home = Home::with_claude_running(|home| {
        let exports = agent_environment(home);
        let bot = env!("CARGO_BIN_EXE_botd");
        let result = home.path().join("model-choice");
        format!(
            "{exports}'{bot}' new --model claude/different hello </dev/null >'{path}' 2>&1\necho $? >'{path}.status'\n",
            path = result.display()
        )
    });
    let server = home.serve(&[]).await;
    server.settled(home.new_session("first")).await;
    let output = std::fs::read_to_string(home.path().join("model-choice")).unwrap();
    let status = std::fs::read_to_string(home.path().join("model-choice.status")).unwrap();
    server.stop();
    assert_ne!(status.trim(), "0");
    assert!(output.contains("--model requires an operator"), "{output}");
}

#[tokio::test(flavor = "multi_thread")]
async fn selecting_another_profile_passes_the_model_to_its_process() {
    let home = Home::with_claude();
    home.write_config(
        "[threads]\ndefault_model='claude/claude-opus-5-5'\ndefault_model_options={effort='low'}\n\
        [profiles.work]\nharness='claude'\nbinary='claude'\nenv={FIXTURE_PROFILE='work'}\n",
    );
    let server = home.serve(&[]).await;
    let new = home.bot(&["new", "--model", "work/claude-opus-5-5", "hello"]);
    assert!(new.status.success(), "{}", text(&new).1);
    let id = text(&new).0.trim().to_owned();
    let replies = server.settled(id.parse().unwrap()).await;
    let info = home.bot(&["sessions", "--inspect", &id]);
    server.stop();
    assert_eq!(replies, [REPLY]);
    assert_eq!(set(&home.env(), "FIXTURE_PROFILE").as_deref(), Some("work"));
    assert!(
        home.args()
            .windows(2)
            .any(|w| w == ["--model", "claude-opus-5-5"])
    );
    assert!(info.status.success(), "{}", text(&info).1);
    let data: Value = serde_json::from_slice(&info.stdout).unwrap();
    assert_eq!(data["recorded"]["profile"], "work");
    assert_eq!(
        data["recorded"]["model"],
        serde_json::json!({"model":"claude-opus-5-5"})
    );
}
