//! Exercise the pinned owner launcher through the server and two real clients.
//! Only the ignored test can submit the fixed prompt to an installed CLI.
use std::{os::unix::fs::PermissionsExt as _, path::PathBuf, sync::Arc, time::Duration};

use botd_client::{
    Client, ConnectOptions, Route,
    domain::{HarnessContent, ItemContent, ModelId, ThreadId, TurnPhase},
};
use botd_config::{Location, Sources};
use botd_server::Server;
use support::Home;
use tokio::{sync::oneshot, time::timeout};

mod support;

const PROMPT: &str =
    "Reply with the exact text BOTD_SMOKE_OK and nothing else. Do not invoke tools.";
const LIMIT: Duration = Duration::from_secs(120);

async fn read_back(home: &Home, thread: ThreadId) {
    let client = Client::connect(ConnectOptions {
        routes: vec![Route::Socket(home.paths().path(Location::Socket))],
        autostart: None,
        name: "owner-check".into(),
    })
    .await
    .unwrap();
    let mut transcript = client.subscribe_thread(thread);
    let view = transcript
        .wait_for(|v| {
            v.mirror
                .as_ref()
                .and_then(|m| m.stream.thread())
                .and_then(|t| t.turns().first())
                .is_some_and(|turn| turn.phase().is_terminal())
        })
        .await
        .unwrap();
    let state = view.mirror.as_ref().unwrap().stream.thread().unwrap();
    assert_eq!(state.turns().len(), 1);
    assert_eq!(state.turns()[0].phase(), TurnPhase::Completed);
    let mut replies = state
        .items()
        .iter()
        .filter_map(|item| match item.content() {
            ItemContent::Harness(HarnessContent::AssistantMessage { text }) => Some(text.trim()),
            _ => None,
        });
    assert!(replies.next() == Some("BOTD_SMOKE_OK") && replies.next().is_none());
    assert_eq!(state.requests().len(), 0);
}

async fn exercise(home: &Home, project: &std::path::Path) -> ThreadId {
    let new = tokio::process::Command::new(env!("CARGO_BIN_EXE_botd"))
        .arg("new")
        .arg("--project")
        .arg(project)
        .arg(PROMPT)
        .env_clear()
        .envs(home.vars())
        .current_dir(project)
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    assert!(new.status.success(), "could not create session");
    let thread: ThreadId = String::from_utf8(new.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    read_back(home, thread).await;
    thread
}

// Finish server shutdown even if the client assertion fails or times out.
async fn serve<T: Send + 'static>(
    server: Server,
    client: impl Future<Output = T> + Send + 'static,
) -> T {
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    let result = tokio::spawn(timeout(LIMIT, client)).await;
    let _ = stop.send(());
    timeout(Duration::from_secs(20), task)
        .await
        .unwrap()
        .unwrap();
    result.unwrap().unwrap()
}

async fn run(live: bool) {
    if live {
        assert!(
            std::env::var_os("BOTD_TEST_DATABASE_URL").is_none(),
            "use an isolated managed database"
        );
    }
    let home = Home::new();
    home.write_config("[memory]\nserver = \"off\"\n[threads]\npermission_mode = \"approval_required\"\ndefault_model = \"owner/gpt-5.4\"\n[profiles.owner]\nharness = \"codex\"\n");
    let project = home.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let project = project.canonicalize().unwrap();
    let (program, cli_home, codex_home) = if live {
        let program =
            PathBuf::from(std::env::var_os("BOTD_LIVE_CODEX").expect("explicit CLI path required"));
        let user = PathBuf::from(std::env::var_os("HOME").unwrap());
        let codex =
            std::env::var_os("CODEX_HOME").map_or_else(|| user.join(".codex"), PathBuf::from);
        (program, user, codex)
    } else {
        let script = home.path().join("standin");
        std::fs::write(&script, include_str!("support/codex-owner.sh")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        (script, home.path().to_owned(), home.path().join(".codex"))
    };
    let paths = home.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
    })
    .unwrap()
    .config;
    assert_eq!(config.server.listen.len(), 0);
    let server = timeout(
        LIMIT,
        Server::start(&paths, &config, |ledger| {
            vec![
                botd_harness_codex::owner_check(
                    ledger.clone(),
                    program,
                    project.clone(),
                    cli_home,
                    codex_home,
                    ModelId("gpt-5.4".into()),
                )
                .unwrap(),
            ]
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let home = Arc::new(home);
    let first = home.clone();
    let cwd = project.clone();
    let thread = serve(server, async move { exercise(&first, &cwd).await }).await;

    // A second process must not be needed to recover the transcript. Start
    // with no drivers so another prompt cannot satisfy the read.
    let restarted = timeout(LIMIT, Server::start(&paths, &config, |_| vec![]))
        .await
        .unwrap()
        .unwrap();
    let second = home.clone();
    serve(restarted, async move { read_back(&second, thread).await }).await;
    assert!(project.read_dir().unwrap().next().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_transcript_survives_daemon_restart() {
    run(false).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires signed-in Codex 0.179.0 and sends one real gpt-5.4 prompt"]
async fn signed_in_owner_through_daemon() {
    run(true).await;
}
