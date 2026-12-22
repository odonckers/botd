//! Opt-in offline integration only. No change to the daemon's registry.
#![cfg(all(target_os = "macos", feature = "offline-codex"))]
use botd_client::{
    Client, ConnectOptions, Route,
    domain::{RequestAnswer, ThreadCommand, ThreadId, TurnPhase},
    protocol::CommandOutcome,
};
use botd_config::{Location, Sources};
use botd_harness_codex::Fixture;
use botd_server::Server;
use std::time::Duration;
use support::Home;
use tokio::{sync::oneshot, time::timeout};

mod support;

const LIMIT: Duration = Duration::from_secs(60);

async fn exercise(home: &Home, fixture: &Fixture, manual: bool) {
    let project = home.path().join("sample");
    std::fs::create_dir(&project).unwrap();
    let operator = Client::connect(ConnectOptions {
        routes: vec![Route::Socket(home.paths().path(Location::Socket))],
        autostart: None,
        name: "fixture".into(),
    })
    .await
    .unwrap();
    let new = tokio::process::Command::new(env!("CARGO_BIN_EXE_botd"))
        .arg("new")
        .arg("--project")
        .arg(&project)
        .arg("Read the test sample twice")
        .env_clear()
        .envs(home.vars())
        .current_dir(&project)
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    assert!(
        new.status.success(),
        "{}",
        String::from_utf8_lossy(&new.stderr)
    );
    let id: ThreadId = String::from_utf8(new.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut transcript = operator.subscribe_thread(id);
    if manual {
        println!("FIXTURE_HOME {}", home.path().display());
        println!("FIXTURE_THREAD {id}");
    } else {
        let mut shell = operator.subscribe_shell();
        let mut previous = None;
        for option in ["decline", "accept"] {
            let request = {
                let view = shell
                    .wait_for(|v| {
                        v.mirror.as_ref().is_some_and(|m| {
                            m.shell
                                .decisions
                                .first()
                                .is_some_and(|d| Some(d.request) != previous)
                        })
                    })
                    .await
                    .unwrap();
                view.mirror.as_ref().unwrap().shell.decisions[0].request
            };
            assert_eq!(fixture.reads(), Some(0));
            let answer = RequestAnswer::Choose {
                option: option.into(),
            };
            let outcome = operator
                .thread_command(
                    id,
                    botd_client::command_id(),
                    ThreadCommand::AnswerRequest { request, answer },
                )
                .await
                .unwrap();
            assert!(
                matches!(outcome, CommandOutcome::Accepted { .. }),
                "{outcome:?}"
            );
            previous = Some(request);
        }
    }
    let view = transcript
        .wait_for(|v| {
            v.mirror
                .as_ref()
                .and_then(|m| m.stream.thread())
                .and_then(|t| t.turns().first())
                .is_some_and(|turn| turn.phase() == TurnPhase::Completed)
        })
        .await
        .unwrap();
    assert_eq!(
        view.mirror
            .as_ref()
            .unwrap()
            .stream
            .thread()
            .unwrap()
            .requests()
            .len(),
        2
    );
    assert_eq!(fixture.reads(), Some(1));
    drop(view);
    if manual {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn run(manual: bool) {
    assert!(
        std::env::var_os("BOTD_TEST_DATABASE_URL").is_none(),
        "use an isolated managed cluster"
    );
    let home = Home::new();
    home.write_config("[memory]\nserver = \"off\"\n[threads]\npermission_mode = \"approval_required\"\ndefault_model = \"fixture/gpt-5.4\"\n[profiles.fixture]\nharness = \"codex\"\n");
    let paths = home.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
    })
    .unwrap()
    .config;
    let mut fixture = None;
    let server = timeout(
        LIMIT,
        Server::start(&paths, &config, |ledger| {
            let f = Fixture::new(ledger.clone()).unwrap();
            let driver = f.driver();
            fixture = Some(f);
            vec![driver]
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let fixture = fixture.unwrap();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    let result = timeout(LIMIT, exercise(&home, &fixture, manual)).await;
    let _ = stop.send(());
    timeout(Duration::from_secs(15), task)
        .await
        .unwrap()
        .unwrap();
    result.unwrap();
    fixture.finish().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires pinned macOS Codex and disposable PostgreSQL"]
async fn second_client_answers_the_two_requests() {
    run(false).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "interactive botui rehearsal with BOTD_TEST_MANUAL_APPROVAL=1"]
async fn botui_fixture() {
    if std::env::var("BOTD_TEST_MANUAL_APPROVAL").as_deref() == Ok("1") {
        run(true).await;
    }
}
