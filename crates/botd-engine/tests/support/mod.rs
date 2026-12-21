//! An engine over a real on-disk store, with the fake harness as a real
//! child process.
//!
//! Each test binary runs itself again as the fake harness: it must have a
//! test named `fake_harness` that calls [`fake_harness`].

#![allow(dead_code, reason = "each test binary uses part of the support")]

pub mod configure;
pub mod standing;
pub mod team;

use botd_store::testing::origin;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use botd_domain::{
    BotId, BotName, CommandId, HarnessCapabilities, ItemId, ModelId, ModelSelection,
    PermissionMode, ProfileId, ProjectId, ThreadCommand, ThreadId, ThreadStream, TurnCheckpoint,
    TurnId, TurnPhase, UserMessage,
};
use botd_engine::{
    ActivityConfig, Boot, BotDecl, Checkpointer, Engine, EngineConfig, NoCheckpoints,
};
use botd_harness::fake::{FakeDriver, FakeProgram};
use botd_harness::{BoxFuture, ProcessLedger, ServerInstanceId};
use botd_store::testing::{Session, TestDatabase};
use botd_store::{Durability, Outcome, Target};

/// A bot named `name`, with the id `id`, whose soul file holds `soul`, or is
/// missing. Its home is under `root`.
pub fn bot(root: &Path, name: &str, id: BotId, soul: Option<&str>) -> BotDecl {
    let config = root.join("config");
    let paths = botd_config::XdgPaths::resolve(root, |var| {
        (var == "XDG_CONFIG_HOME").then(|| config.clone().into())
    })
    .unwrap();
    let dir = paths.path(botd_config::Location::Bots);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.toml")), "instructions = \"x\"\n").unwrap();
    if let Some(soul) = soul {
        std::fs::write(dir.join(format!("{name}.soul.md")), soul).unwrap();
    }
    let loaded = botd_config::bots::load(&paths).unwrap();
    let declaration = loaded
        .bots
        .into_iter()
        .find(|b| b.name.as_str() == name)
        .unwrap();
    BotDecl {
        id,
        name: BotName::new(name).unwrap(),
        avatar: declaration.file.avatar,
        contact: declaration.file.contact,
        internal_senders: Vec::new(),
        description: format!("The bot {name}."),
        instructions: format!("You are {name}."),
        profile: ProfileId(HARNESS.to_owned()),
        model: ModelSelection {
            model: ModelId("fake-model".to_owned()),
            options: std::collections::BTreeMap::new(),
        },
        permission_mode: PermissionMode::Auto,
        follows_defaults: false,
        soul: declaration.soul,
        home: root.join("bots").join(name),
        access: botd_config::schema::Access::none(),
    }
}

pub const THREAD: ThreadId = ThreadId::from_u128(0x7);
pub const PROJECT: ProjectId = ProjectId::from_u128(0x1);
pub const HARNESS: &str = "fake";

/// How long a test waits for the engine to reach a state.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// Runs this process as the fake harness when it was started as one.
pub fn fake_harness() {
    if botd_harness::fake::is_child() {
        botd_harness::fake::run_child();
    }
}

pub fn turn(n: u8) -> TurnId {
    TurnId::from_u128(0x100 + u128::from(n))
}

pub fn item(n: u8) -> ItemId {
    ItemId::from_u128(0x200 + u128::from(n))
}

pub fn command(n: u128) -> CommandId {
    CommandId::from_u128(0xC000 + n)
}

/// The folders of one server's data: the database, the process ledger,
/// the fake's log and the folder the harness works in.
///
/// Dropping it kills every process group still in its ledger, so a test
/// that fails leaves no fake running, whatever state the engine was in.
pub struct Env {
    pub root: PathBuf,
    /// The database this env made, which goes when it does. A server that
    /// runs in another process attaches to its parent's instead.
    db: Option<TestDatabase>,
    target: Target,
}

impl Drop for Env {
    fn drop(&mut self) {
        for entry in ProcessLedger::read_entries(&self.ledger_dir()).unwrap_or_default() {
            // A leader whose pid now names another process is not ours.
            let ours =
                botd_harness::start_time(entry.pid).is_none_or(|now| now == entry.start_time);
            if ours && entry.pgid > 0 {
                kill_group(entry.pgid);
            }
        }
    }
}

/// Sends SIGKILL to a process group.
pub fn kill_group(pgid: i32) {
    let _ = std::process::Command::new("kill")
        .args(["-KILL", "--", &format!("-{pgid}")])
        .stderr(std::process::Stdio::null())
        .status();
}

/// How a test's engine and its fake harness are set up.
pub struct Setup {
    /// What every fake session plays.
    pub script: String,
    pub checkpoints: Arc<dyn Checkpointer>,
    /// What runs as the harness, if not the fake.
    pub program: Option<FakeProgram>,
    /// What the harness declares, if not what the fake really does.
    pub capabilities: Option<HarnessCapabilities>,
    pub interrupt_timeout: Duration,
    pub call_timeout: Duration,
    pub session_idle_timeout: Duration,
    /// The fake profile's cap on sessions. None leaves it uncapped.
    pub max_sessions: Option<std::num::NonZeroUsize>,
    /// The memory server, if the test has one.
    pub memory: Option<botd_engine::MemoryClient>,
    /// The bots the engine starts with.
    pub bots: botd_engine::BotsConfig,
    /// Values the activity log and the event log must never hold.
    pub secrets: Vec<String>,
    /// The URL the engine gives the sessions of bot threads as the agent
    /// tool endpoint.
    pub tool_endpoint: Option<String>,
}

impl Setup {
    pub fn new(script: &str) -> Self {
        Self {
            script: script.to_owned(),
            checkpoints: Arc::new(NoCheckpoints),
            program: None,
            capabilities: None,
            interrupt_timeout: Duration::from_secs(1),
            call_timeout: Duration::from_secs(10),
            session_idle_timeout: Duration::from_secs(600),
            max_sessions: None,
            memory: None,
            bots: botd_engine::BotsConfig::default(),
            secrets: Vec::new(),
            tool_endpoint: None,
        }
    }
}

impl Env {
    pub fn new(root: &Path) -> Self {
        let db = TestDatabase::new();
        let target = db.target().clone();
        Self::at(root, Some(db), target)
    }

    /// The folders at `root` over the database at `url`, which another
    /// env made.
    pub fn attach(root: &Path, url: &str) -> Self {
        Self::at(root, None, Target::from_url(url).unwrap())
    }

    fn at(root: &Path, db: Option<TestDatabase>, target: Target) -> Self {
        let env = Self {
            root: root.to_owned(),
            db,
            target,
        };
        std::fs::create_dir_all(env.workdir()).unwrap();
        env
    }

    pub fn database(&self) -> Target {
        self.target.clone()
    }

    /// The database as a URL another process can open.
    pub fn database_url(&self) -> String {
        self.target.url()
    }

    /// A connection of its own to the database, to look at it or break it.
    pub fn session(&self) -> Session {
        Session::open(&self.target)
    }

    pub fn ledger_dir(&self) -> PathBuf {
        self.root.join("processes")
    }

    pub fn log(&self) -> PathBuf {
        self.root.join("fake.log")
    }

    pub fn asks(&self) -> PathBuf {
        self.workdir().join("asks")
    }

    pub fn workdir(&self) -> PathBuf {
        self.root.join("work")
    }

    /// Starts an engine as a new server instance whose fake plays `script`.
    pub async fn start(&self, script: &str) -> (Engine, Boot) {
        self.start_with(script, Arc::new(NoCheckpoints)).await
    }

    pub async fn start_with(
        &self,
        script: &str,
        checkpoints: Arc<dyn Checkpointer>,
    ) -> (Engine, Boot) {
        self.start_setup(Setup {
            checkpoints,
            ..Setup::new(script)
        })
        .await
    }

    pub async fn start_setup(&self, setup: Setup) -> (Engine, Boot) {
        let ledger = ProcessLedger::open(&self.ledger_dir(), ServerInstanceId::random()).unwrap();
        let program = setup.program.unwrap_or_else(|| FakeProgram {
            program: std::env::current_exe().unwrap(),
            args: ["fake_harness", "--exact", "--nocapture", "--test-threads=1"]
                .map(str::to_owned)
                .to_vec(),
        });
        let mut driver = FakeDriver::new(
            ProfileId(HARNESS.to_owned()),
            program,
            &setup.script,
            Some(self.log()),
            Arc::clone(&ledger),
        );
        if let Some(capabilities) = setup.capabilities {
            driver = driver.declaring(capabilities);
        }
        Engine::start(EngineConfig {
            database: self.database(),
            legacy_database: None,
            durability: Durability::Normal,
            ledger,
            drivers: vec![Arc::new(driver)],
            checkpoints: setup.checkpoints,
            workdir: self.workdir(),
            asks: self.asks(),
            interrupt_timeout: setup.interrupt_timeout,
            call_timeout: setup.call_timeout,
            session_idle_timeout: setup.session_idle_timeout,
            max_sessions: setup
                .max_sessions
                .map(|max| (ProfileId(HARNESS.to_owned()), max))
                .into_iter()
                .collect(),
            bots: Some(setup.bots),
            memory: setup
                .memory
                .ok_or_else(|| "no memory in these tests".to_owned()),
            activity: ActivityConfig {
                secrets: setup.secrets,
                ..ActivityConfig::new(self.root.join("attachments"))
            },
            tool_endpoint: setup.tool_endpoint,
            identity: botd_store::testing::identity(),
        })
        .await
        .unwrap()
    }

    /// The lines the fake processes logged so far.
    pub fn log_lines(&self) -> Vec<String> {
        std::fs::read_to_string(self.log())
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The pids the fakes logged: their own and their grandchildren's.
    pub fn logged_pids(&self) -> Vec<i32> {
        self.log_lines()
            .iter()
            .filter_map(|l| {
                l.strip_prefix("pid ")
                    .or_else(|| l.strip_prefix("grandchild "))
            })
            .map(|p| p.parse().unwrap())
            .collect()
    }

    /// Waits until the last engine's tasks let go of the ledger folder.
    pub async fn wait_ledger_free(&self) {
        let until = Instant::now() + PATIENCE;
        while ProcessLedger::open(&self.ledger_dir(), ServerInstanceId::random()).is_err() {
            assert!(Instant::now() < until, "the ledger stayed owned");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub fn ledger_entries(&self) -> usize {
        ProcessLedger::read_entries(&self.ledger_dir())
            .unwrap()
            .len()
    }
}

/// Whether `pid` names a live process. A zombie is not live.
pub fn alive(pid: i32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// Waits until every pid is gone, and says which are not.
pub fn still_alive(pids: &[i32]) -> Vec<i32> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let live: Vec<i32> = pids.iter().copied().filter(|&p| alive(p)).collect();
        if live.is_empty() || Instant::now() > until {
            return live;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub async fn create_thread(engine: &Engine) {
    let outcome = create_thread_on(engine, 0, HARNESS).await;
    assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
}

/// Creates another thread, under command id `id`.
pub async fn create_other(engine: &Engine, thread: ThreadId, id: CommandId) {
    let outcome = create(engine, thread, id, HARNESS).await;
    assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
}

/// Creates the thread on `harness`, under command `n`.
pub async fn create_thread_on(engine: &Engine, n: u128, profile: &str) -> Outcome {
    create(engine, THREAD, command(n), profile).await
}

pub async fn create(engine: &Engine, thread: ThreadId, id: CommandId, profile: &str) -> Outcome {
    engine
        .dispatch(
            thread,
            id,
            origin(),
            ThreadCommand::Create {
                spec: botd_domain::ThreadSpec {
                    project: PROJECT,
                    title: "test".to_owned(),
                    profile: ProfileId(profile.to_owned()),
                    model: ModelSelection {
                        model: ModelId("fake-model".to_owned()),
                        options: std::collections::BTreeMap::default(),
                    },
                    permission_mode: PermissionMode::ApprovalRequired,
                    tools: botd_domain::Tools::all(),
                    origin: botd_domain::ThreadOrigin::Session,
                    ..botd_domain::ThreadSpec::for_test()
                },
            },
        )
        .await
        .unwrap()
}

pub async fn send(engine: &Engine, n: u8, text: &str) -> Outcome {
    send_on(engine, THREAD, command(100 + u128::from(n)), n, text).await
}

/// Sends turn `n` on `thread` under command id `id`.
pub async fn send_on(
    engine: &Engine,
    thread: ThreadId,
    id: CommandId,
    n: u8,
    text: &str,
) -> Outcome {
    engine
        .dispatch(
            thread,
            id,
            origin(),
            ThreadCommand::SendMessage {
                turn: turn(n),
                item: item(n),
                message: UserMessage {
                    text: text.to_owned(),
                    attachments: vec![],
                },
            },
        )
        .await
        .unwrap()
}

/// Answers a request with its `allow` option, under a command id of its own.
pub async fn answer(engine: &Engine, n: u128, request: botd_domain::RequestId) {
    let outcome = engine
        .dispatch(
            THREAD,
            CommandId::from_u128(0xA00 + n),
            origin(),
            ThreadCommand::AnswerRequest {
                request,
                answer: botd_domain::RequestAnswer::Choose {
                    option: "allow".to_owned(),
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
}

/// The answers the fakes logged.
pub fn answers(env: &Env) -> Vec<String> {
    env.log_lines()
        .into_iter()
        .filter(|l| l.starts_with("answer"))
        .collect()
}

pub async fn state(engine: &Engine) -> ThreadStream {
    state_of(engine, THREAD).await
}

pub async fn state_of(engine: &Engine, thread: ThreadId) -> ThreadStream {
    engine.read(move |r| r.load(thread)).await.unwrap()
}

pub fn phase(state: &ThreadStream, t: TurnId) -> Option<TurnPhase> {
    state.thread()?.turn(t).map(botd_domain::Turn::phase)
}

/// Waits until `ready` holds for the thread's state, and returns it.
pub async fn wait_until(
    engine: &Engine,
    what: &str,
    ready: impl Fn(&ThreadStream) -> bool,
) -> ThreadStream {
    wait_until_on(engine, THREAD, what, ready).await
}

/// Waits until `ready` holds for `thread`'s state, and returns it.
pub async fn wait_until_on(
    engine: &Engine,
    thread: ThreadId,
    what: &str,
    ready: impl Fn(&ThreadStream) -> bool,
) -> ThreadStream {
    let until = Instant::now() + PATIENCE;
    loop {
        let s = state_of(engine, thread).await;
        if ready(&s) {
            return s;
        }
        assert!(
            Instant::now() < until,
            "timed out waiting for {what}: {s:#?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits until the turn of `thread` is in `want`.
pub async fn wait_phase_on(
    engine: &Engine,
    thread: ThreadId,
    t: TurnId,
    want: TurnPhase,
) -> ThreadStream {
    wait_until_on(engine, thread, &format!("{t} to be {want:?}"), |s| {
        phase(s, t) == Some(want)
    })
    .await
}

/// Waits until the turn is in `want`.
pub async fn wait_phase(engine: &Engine, t: TurnId, want: TurnPhase) -> ThreadStream {
    wait_until(engine, &format!("{t} to be {want:?}"), |s| {
        phase(s, t) == Some(want)
    })
    .await
}

/// Waits until the fakes logged a line starting with `prefix`.
pub async fn wait_logged(env: &Env, prefix: &str) {
    let until = Instant::now() + PATIENCE;
    while !env.log_lines().iter().any(|l| l.starts_with(prefix)) {
        assert!(Instant::now() < until, "the fake never logged `{prefix}`");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// How many lines the fakes logged that start with `prefix`.
pub fn count_lines(env: &Env, prefix: &str) -> usize {
    env.log_lines()
        .iter()
        .filter(|l| l.starts_with(prefix))
        .count()
}

/// Whether the turn has settled.
pub fn settled(state: &ThreadStream, t: TurnId) -> bool {
    state
        .thread()
        .and_then(|thread| thread.turn(t))
        .is_some_and(|turn| turn.phase().is_settled())
}

/// The turn's outcome, once it has one.
pub fn outcome(state: &ThreadStream, t: TurnId) -> Option<botd_domain::TurnOutcome> {
    state.thread()?.turn(t)?.outcome().cloned()
}

/// Waits until the store owes nothing more.
pub async fn wait_no_pending_effects(engine: &Engine) {
    let until = Instant::now() + PATIENCE;
    loop {
        let pending = engine.read(|r| r.pending_effects(None, 100)).await.unwrap();
        if pending.is_empty() {
            return;
        }
        assert!(
            Instant::now() < until,
            "effects still pending: {pending:#?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The `type` of every event stored on the thread's stream, in order.
pub async fn stored_types(engine: &Engine) -> Vec<String> {
    let events = engine
        .read(|r| {
            r.stream_events(
                botd_domain::StreamId::Thread(THREAD),
                botd_domain::StreamVersion(0),
                1000,
            )
        })
        .await
        .unwrap();
    events
        .into_iter()
        .map(|e| {
            e.event.encode().unwrap()["type"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// Asserts every item and request of every turn is closed.
pub fn assert_nothing_open(state: &ThreadStream) {
    let thread = state.thread().unwrap();
    for item in thread.items() {
        assert!(
            !item.status().is_open(),
            "item {} is still open: {item:?}",
            item.id()
        );
    }
    for request in thread.requests() {
        assert!(
            request.resolution().is_some(),
            "request {} is still open",
            request.id()
        );
    }
}

/// A checkpointer that never finishes, which holds a turn in finishing.
pub struct Stuck;

impl Checkpointer for Stuck {
    fn turn_end(&self, _thread: ThreadId, _turn: TurnId) -> BoxFuture<'_, TurnCheckpoint> {
        Box::pin(std::future::pending())
    }
}
