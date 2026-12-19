//! A thread started in a project takes the defaults its folder gives it:
//! `[[folders]]` picks the profile of every project under a folder, and a
//! project's own `.botd.toml` still wins over it. The server, `bot new` and
//! `describe_server` together, with the fake harness registered under two
//! profile names, one for each sign-in.

use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;

use botd_client::domain::{ProfileId, ProjectSelector};
use botd_client::protocol::{ErrorCode, ThreadSummary};
use botd_client::{Client, CommandError, ConnectOptions, Route};
use botd_config::{Location, Sources};
use botd_engine::HarnessDriver;
use botd_engine::fake::{FakeDriver, FakeProgram};
use botd_server::Server;
use support::Home;
use tokio::sync::oneshot;

mod support;

#[test]
fn fake_harness() {
    if botd_engine::fake::is_child() {
        botd_engine::fake::run_child();
    }
}

const PATIENCE: Duration = Duration::from_secs(30);

/// A server with a fake harness for each of `profiles`.
async fn serve(
    home: &Home,
    profiles: &[&str],
) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let paths = home.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
        key_names: None,
    })
    .unwrap()
    .config;
    let server = Server::start(&paths, &config, |ledger| {
        profiles
            .iter()
            .map(|name| {
                let driver: Arc<dyn HarnessDriver> = Arc::new(FakeDriver::new(
                    ProfileId((*name).to_owned()),
                    FakeProgram {
                        program: std::env::current_exe().unwrap(),
                        args: ["fake_harness", "--exact", "--nocapture", "--test-threads=1"]
                            .map(str::to_owned)
                            .to_vec(),
                    },
                    "started\nsay hi\ncomplete\n",
                    None,
                    Arc::clone(ledger),
                ));
                driver
            })
            .collect()
    })
    .await
    .unwrap();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    (stop, task)
}

async fn client(home: &Home) -> Client {
    Client::connect(ConnectOptions {
        routes: vec![Route::Socket(home.paths().path(Location::Socket))],
        autostart: None,
        name: "test".to_owned(),
    })
    .await
    .unwrap()
}

fn bot_new(home: &Home, project: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bot"))
        .args(["new", "--project", project.to_str().unwrap(), "hi"])
        .env_clear()
        .envs(home.vars())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir(home.path())
        .output()
        .expect("run bot")
}

/// The session `bot new` started in `project`, once the shell shows it.
async fn session_in(client: &Client, project: &std::path::Path) -> ThreadSummary {
    let canonical = project.canonicalize().unwrap();
    let mut shell = client.subscribe_shell();
    let view = tokio::time::timeout(
        PATIENCE,
        shell.wait_for(|v| {
            v.mirror.as_ref().is_some_and(|m| {
                m.shell.projects.iter().any(|p| {
                    std::path::Path::new(&p.root) == canonical
                        && m.shell.threads.iter().any(|t| t.project == p.id)
                })
            })
        }),
    )
    .await
    .expect("the session appears")
    .unwrap();
    let shell = &view.mirror.as_ref().unwrap().shell;
    let project = shell
        .projects
        .iter()
        .find(|p| std::path::Path::new(&p.root) == canonical)
        .unwrap();
    shell
        .threads
        .iter()
        .find(|t| t.project == project.id)
        .unwrap()
        .clone()
}

/// The folders, a project in one with a file of its own, and one outside.
struct Layout {
    shop: std::path::PathBuf,
    side: std::path::PathBuf,
    own: std::path::PathBuf,
    elsewhere: std::path::PathBuf,
}

fn layout(home: &Home) -> Layout {
    let dir = |path: &str| {
        let path = home.path().join(path);
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    let layout = Layout {
        shop: dir("work/shop"),
        side: dir("work/side/app"),
        own: dir("work/own"),
        elsewhere: dir("play/app"),
    };
    std::fs::write(
        layout.own.join(".botd.toml"),
        "[threads]\ndefault_model = \"personal/haiku\"\n",
    )
    .unwrap();
    let work = home.path().join("work");
    home.write_config(&format!(
        "[threads]\ndefault_model = \"personal/opus\"\n\n\
         [[folders]]\npath = \"{work}\"\n[folders.threads]\ndefault_model = \"work/opus\"\n\n\
         [[folders]]\npath = \"{side}\"\n[folders.threads]\ndefault_model = \"side/sonnet\"\n",
        work = work.display(),
        side = home.path().join("work/side").display(),
    ));
    layout
}

#[tokio::test(flavor = "multi_thread")]
async fn bot_new_starts_a_session_on_the_profile_its_folder_names() {
    let home = Home::new();
    let layout = layout(&home);
    let (stop, served) = serve(&home, &["work", "personal", "side"]).await;
    let client = client(&home).await;

    for (project, profile, model) in [
        (&layout.shop, "work", "opus"),
        (&layout.side, "side", "sonnet"),
        (&layout.elsewhere, "personal", "opus"),
        // The project's own file wins over the folder that holds it.
        (&layout.own, "personal", "haiku"),
    ] {
        let new = bot_new(&home, project);
        assert!(
            new.status.success(),
            "{}",
            String::from_utf8_lossy(&new.stderr)
        );
        let thread = session_in(&client, project).await;
        assert_eq!(thread.profile, ProfileId(profile.to_owned()), "{project:?}");
        assert_eq!(thread.model.model.0, model, "{project:?}");
    }

    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_server_answers_the_defaults_of_the_project_it_names() {
    let home = Home::new();
    let layout = layout(&home);
    let (stop, served) = serve(&home, &["work", "personal", "side"]).await;
    let client = client(&home).await;
    let path = |p: &std::path::Path| ProjectSelector::Path {
        path: p.to_string_lossy().into_owned(),
    };
    let defaults = async |selector: Option<ProjectSelector>| {
        client.describe_server_for(selector).await.unwrap().defaults
    };

    // No project is the server's own answer.
    assert_eq!(
        defaults(None).await.profile,
        Some(ProfileId("personal".to_owned()))
    );
    assert_eq!(
        defaults(Some(path(&layout.shop))).await.profile,
        Some(ProfileId("work".to_owned()))
    );
    let own = defaults(Some(path(&layout.own))).await;
    assert_eq!(own.model.model.0, "haiku");

    // A project the server knows is found by its title.
    assert!(bot_new(&home, &layout.shop).status.success());
    session_in(&client, &layout.shop).await;
    let by_name = ProjectSelector::Name {
        name: "shop".to_owned(),
    };
    assert_eq!(
        defaults(Some(by_name)).await.profile,
        Some(ProfileId("work".to_owned()))
    );

    // A name or a path that is nothing is refused.
    for selector in [
        ProjectSelector::Name {
            name: "nothing".to_owned(),
        },
        path(&home.path().join("no/such/folder")),
        ProjectSelector::Path {
            path: "relative".to_owned(),
        },
    ] {
        match client.describe_server_for(Some(selector)).await {
            Err(CommandError::Server { code, .. }) => assert_eq!(code, ErrorCode::ProjectNotFound),
            other => panic!("{other:?}"),
        }
    }

    stop.send(()).unwrap();
    served.await.unwrap();
}
