//! A server killed with SIGKILL while a turn is in each phase, then started
//! again: the turn settles, nothing it opened stays open, the provider
//! processes the dead server left are gone, and no approval was answered
//! but by the user, once.
//!
//! The killed server is this test binary run again as `engine_server`, so
//! the kill is a real SIGKILL of a real process holding the database and
//! the provider children.
//!
//! Unix only: it kills with SIGKILL and process groups.
#![cfg(unix)]

mod support;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{ItemStatus, RequestResolution, TurnOutcome, TurnPhase};
use botd_engine::{Checkpointer, Engine, NoCheckpoints};
use support::{
    Env, Stuck, answer, answers, assert_nothing_open, count_lines, create_thread, kill_group,
    phase, send, still_alive, turn, wait_no_pending_effects, wait_phase, wait_until,
};

const SERVER_ENV: &str = "BOTD_TEST_ENGINE_SERVER";
const PHASE_ENV: &str = "BOTD_TEST_CRASH_PHASE";
const DATABASE_ENV: &str = "BOTD_TEST_ENGINE_DATABASE";

/// The script of the server that starts after the crash.
const AFTER: &str = "started\nsay again\ncomplete\n";

#[test]
fn fake_provider() {
    support::fake_provider();
}

#[derive(Clone, Copy, Debug)]
enum Crash {
    /// A second turn waits in the queue behind a running one.
    Queued,
    /// The provider took the turn and has not said it started.
    Starting,
    /// A command item is open and the provider has a grandchild running.
    Running,
    /// An approval is open.
    WaitingOnUser,
    /// The user answered an approval and the provider has not taken the
    /// answer: the answer effect is still pending.
    Answering,
    /// The provider ended the turn; the turn-end checkpoint never finishes.
    Finishing,
}

impl Crash {
    fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::WaitingOnUser => "waiting_on_user",
            Self::Answering => "answering",
            Self::Finishing => "finishing",
        }
    }

    fn from_name(name: &str) -> Self {
        [
            Self::Queued,
            Self::Starting,
            Self::Running,
            Self::WaitingOnUser,
            Self::Answering,
            Self::Finishing,
        ]
        .into_iter()
        .find(|c| c.name() == name)
        .unwrap()
    }

    fn script(self) -> &'static str {
        match self {
            Self::Queued => "started\nhang\n",
            Self::Starting => "hang\n",
            // Outlives the dead server's closed stdin, as a stuck CLI would.
            Self::Running => "ignore-eof\nstarted\ncommand make\ngrandchild\nhang\n",
            Self::WaitingOnUser => "started\nask delete the build folder\nhang\n",
            Self::Answering => "started\nswallow-answers\nask delete the build folder\nhang\n",
            Self::Finishing => "started\nsay hi\ncomplete\n",
        }
    }

    fn checkpoints(self) -> Arc<dyn Checkpointer> {
        match self {
            Self::Finishing => Arc::new(Stuck),
            _ => Arc::new(NoCheckpoints),
        }
    }

    /// Drives the server to the phase.
    async fn drive(self, engine: &Engine, env: &Env) {
        send(engine, 0, "go").await;
        match self {
            Self::Queued => {
                wait_phase(engine, turn(0), TurnPhase::Running).await;
                send(engine, 1, "then this").await;
                wait_phase(engine, turn(1), TurnPhase::Queued).await;
            }
            Self::Starting => {
                wait_until(engine, "the fake to get the turn", |s| {
                    phase(s, turn(0)) == Some(TurnPhase::Starting)
                        && env.log_lines().iter().any(|l| l.starts_with("start_turn"))
                })
                .await;
            }
            Self::Running => {
                wait_until(engine, "an open command and a grandchild", |s| {
                    phase(s, turn(0)) == Some(TurnPhase::Running)
                        && s.thread()
                            .unwrap()
                            .items()
                            .iter()
                            .any(|i| i.status() == ItemStatus::InProgress)
                        && env.log_lines().iter().any(|l| l.starts_with("grandchild"))
                })
                .await;
            }
            Self::WaitingOnUser => {
                wait_phase(engine, turn(0), TurnPhase::WaitingOnUser).await;
            }
            Self::Answering => {
                let state = wait_phase(engine, turn(0), TurnPhase::WaitingOnUser).await;
                answer(engine, 0, state.thread().unwrap().requests()[0].id()).await;
                wait_until(engine, "the fake to get the answer", |_| {
                    !answers(env).is_empty()
                })
                .await;
                let pending = engine.read(|r| r.pending_effects(None, 100)).await.unwrap();
                assert_eq!(pending.len(), 1, "{pending:#?}");
            }
            Self::Finishing => {
                wait_phase(engine, turn(0), TurnPhase::Finishing).await;
            }
        }
    }
}

/// The server that is killed. Runs only as a child of a crash test.
#[test]
fn engine_server() {
    let Ok(root) = std::env::var(SERVER_ENV) else {
        return;
    };
    let crash = Crash::from_name(&std::env::var(PHASE_ENV).unwrap());
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let url = std::env::var(DATABASE_ENV).unwrap();
            let env = Env::attach(root.as_ref(), &url);
            let (engine, _) = env.start_with(crash.script(), crash.checkpoints()).await;
            create_thread(&engine).await;
            crash.drive(&engine, &env).await;
            println!("ready");
            std::future::pending::<()>().await;
        });
}

/// The killed server's process group, killed again when the test ends
/// however it ends.
struct Server(i32);

impl Drop for Server {
    fn drop(&mut self) {
        kill_group(self.0);
    }
}

/// Starts a server, drives it to the phase, and SIGKILLs it.
async fn crash_at(crash: Crash, env: &Env) {
    use std::os::unix::process::CommandExt as _;
    let mut server = Command::new(std::env::current_exe().unwrap())
        .args([
            "engine_server",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(SERVER_ENV, &env.root)
        .env(PHASE_ENV, crash.name())
        .env(DATABASE_ENV, env.database_url())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let _group = Server(i32::try_from(server.id()).unwrap());
    let stdout = server.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut lines = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            if lines.read_line(&mut line).unwrap() == 0 {
                return false;
            }
            // libtest may have written `test engine_server ... ` first.
            if line.trim_end().ends_with("ready") {
                return true;
            }
        }
    });
    let ready = tokio::time::timeout(Duration::from_secs(30), ready).await;
    // Only the server's own pid: its provider children are in their own
    // groups, as they are when a real server dies.
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(
        matches!(ready, Ok(Ok(true))),
        "the server did not reach {crash:?}"
    );
}

async fn crash_and_recover(crash: Crash) {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    crash_at(crash, &env).await;
    let orphans = env.logged_pids();
    assert!(!orphans.is_empty(), "the fake never logged its pid");
    if matches!(crash, Crash::Running) {
        assert!(orphans.len() >= 2, "no grandchild: {orphans:?}");
    }
    assert!(
        env.ledger_entries() > 0,
        "the dead server left no ledger entry"
    );

    let (engine, boot) = env.start(AFTER).await;

    // Reaped at boot, before any turn was recovered. Most fakes left on
    // their own when the dead server's pipe closed; the running one did not.
    assert_eq!(boot.reaped.reused, vec![], "{boot:?}");
    if matches!(crash, Crash::Running) {
        assert!(!boot.reaped.killed.is_empty(), "{boot:?}");
    }
    assert_eq!(still_alive(&orphans), Vec::<i32>::new());
    assert_eq!(boot.recovered, 1, "{boot:?}");
    if matches!(crash, Crash::Answering) {
        assert_eq!(boot.effects, 1, "{boot:?}");
    }

    let state = support::state(&engine).await;
    let first = state.thread().unwrap().turn(turn(0)).unwrap();
    assert!(
        first.checkpoint().is_some(),
        "not settled at boot: {first:?}"
    );
    let expected = match crash {
        Crash::Finishing => TurnOutcome::Completed,
        _ => TurnOutcome::Interrupted,
    };
    assert_eq!(first.outcome(), Some(&expected));

    if matches!(crash, Crash::Queued) {
        // The queued turn starts on the new server and runs to the end.
        wait_phase(&engine, turn(1), TurnPhase::Completed).await;
    }
    wait_no_pending_effects(&engine).await;
    let state = support::state(&engine).await;
    assert_nothing_open(&state);
    if matches!(crash, Crash::Answering) {
        // The user's answer stands, and the provider that never took it
        // is not handed it again: its turn is over.
        let request = &state.thread().unwrap().requests()[0];
        assert!(
            matches!(
                request.resolution(),
                Some(RequestResolution::Answered { .. })
            ),
            "{request:?}"
        );
        assert_eq!(answers(&env), ["answer r1 allow"]);
        // Every answer the engine asked a session to pass on, whether a
        // process got it or not: the one before the crash.
        assert_eq!(count_lines(&env, "sent answer"), 1);
    } else {
        // Recovery expired the request; nothing answered it.
        assert_eq!(answers(&env), Vec::<String>::new());
        assert_eq!(count_lines(&env, "sent answer"), 0);
    }

    engine.shutdown().await;
    assert_eq!(still_alive(&env.logged_pids()), Vec::<i32>::new());
    assert_eq!(env.ledger_entries(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_while_a_turn_is_queued_recovers() {
    crash_and_recover(Crash::Queued).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_while_a_turn_is_starting_recovers() {
    crash_and_recover(Crash::Starting).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_while_a_turn_is_running_recovers() {
    crash_and_recover(Crash::Running).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_while_waiting_on_the_user_recovers_without_answering() {
    crash_and_recover(Crash::WaitingOnUser).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_while_an_answer_is_pending_does_not_answer_again() {
    crash_and_recover(Crash::Answering).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_while_a_turn_is_finishing_recovers() {
    crash_and_recover(Crash::Finishing).await;
}
