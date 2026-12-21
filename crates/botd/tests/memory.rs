//! `botd memory` as a process, through a botd server in this process, to a
//! fake memory server on the memory socket `memory.server` names by
//! default.

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;

use botd_client::domain::ProfileId;
use botd_config::{Location, Sources};
use botd_engine::HarnessDriver;
use botd_engine::fake::{FakeDriver, FakeProgram};
use botd_engine::fake_memory::{ALL_CALLS, FakeMemoryServer};
use botd_server::Server;
use support::Home;
use tokio::sync::oneshot;

mod support;

impl Home {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_botd"));
        command
            .arg("memory")
            .args(args)
            .env_clear()
            .envs(self.vars())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .current_dir(self.path());
        command
    }

    /// `botd memory` with `args`, on a blocking thread so the server in
    /// this process keeps serving.
    async fn bot(&self, args: &[&str]) -> Output {
        let mut command = self.command(args);
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }

    async fn edit(&self, prefix: &str, program: &str) -> Output {
        let editor = self.path().join("editor.sh");
        write_program(&editor, program);
        let mut edit = self.command(&["edit", "scout", prefix]);
        edit.env("EDITOR", &editor);
        tokio::task::spawn_blocking(move || edit.output().unwrap())
            .await
            .unwrap()
    }

    /// A fake memory server on the default memory socket.
    fn memory(&self, calls: &[&str]) -> FakeMemoryServer {
        let socket = self.paths().path(Location::MemorySocket);
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        FakeMemoryServer::start(&socket, calls)
    }
}

async fn serve(home: &Home) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let paths = home.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
    })
    .unwrap()
    .config;
    // One instance no turn runs on, which a bot needs to be declared.
    let server = Server::start(&paths, &config, |ledger| {
        let driver: Arc<dyn HarnessDriver> = Arc::new(FakeDriver::new(
            ProfileId("fake".to_owned()),
            FakeProgram {
                program: std::env::current_exe().unwrap(),
                args: Vec::new(),
            },
            "",
            None,
            Arc::clone(ledger),
        ));
        vec![driver]
    })
    .await
    .unwrap();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    (stop, task)
}

/// What `botd log` prints for `args`, on a blocking thread, as rows of JSON.
async fn log(home: &Home, args: &[&str]) -> Vec<serde_json::Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_botd"));
    command
        .args(["log", "--json"])
        .args(args)
        .env_clear()
        .envs(home.vars())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir(home.path());
    let output = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();
    assert!(output.status.success(), "{}", err(&output));
    out(&output)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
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

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bots_memory_is_listed_shown_pinned_edited_forgotten_and_moved() {
    let home = Home::new();
    let (stop, task) = serve(&home).await;
    let fake = home.memory(ALL_CALLS);
    let seed = fake.insert(
        "scout",
        "fact",
        "Owen keeps the seed list in the shared drive.",
    );
    let older = fake.insert("scout", "episode", "Sent Alice the list.");
    fake.insert("person", "fact", "I prefer short replies.");

    let list = home.bot(&["list", "scout"]).await;
    assert!(list.status.success(), "{}", err(&list));
    let listed = out(&list);
    let lines: Vec<&str> = listed.lines().collect();
    assert_eq!(lines.len(), 2, "{}", out(&list));
    assert!(
        lines[0].starts_with(&older.id.to_string()),
        "newest first: {lines:?}"
    );
    assert!(lines[1].contains("Owen keeps the seed list"), "{lines:?}");

    let person = home.bot(&["list", "--person", "scout"]).await;
    assert!(person.status.success(), "{}", err(&person));
    assert!(out(&person).contains("I prefer short replies."));
    assert_eq!(out(&person).lines().count(), 1);

    let search = home.bot(&["search", "scout", "seed", "drive"]).await;
    assert_eq!(out(&search).lines().count(), 1, "{}", out(&search));

    // The fake's ids share their first 27 characters.
    let full = seed.id.to_string();
    let prefix = &full[..28];
    let show = home.bot(&["show", "scout", prefix]).await;
    assert!(show.status.success(), "{}", err(&show));
    assert!(out(&show).contains(&format!("id:       {full}")));
    assert!(out(&show).contains("\nOwen keeps the seed list in the shared drive.\n"));
    let ambiguous = home.bot(&["show", "scout", "0193"]).await;
    assert!(!ambiguous.status.success());
    assert!(
        err(&ambiguous).contains("more than one"),
        "{}",
        err(&ambiguous)
    );

    let pin = home.bot(&["pin", "scout", prefix]).await;
    assert!(pin.status.success(), "{}", err(&pin));
    assert!(fake.memories("scout")[0].pinned);
    let pinned = home.bot(&["list", "scout", "--pinned"]).await;
    assert_eq!(out(&pinned).lines().count(), 1);
    assert!(out(&pinned).contains("pinned"));
    let unpin = home.bot(&["unpin", "scout", &full]).await;
    assert!(unpin.status.success(), "{}", err(&unpin));
    assert!(!fake.memories("scout")[0].pinned);

    let edit = home
        .edit(
            prefix,
            "#!/bin/sh\nsed 's/shared drive/wiki/' \"$1\" > \"$1.new\" && mv \"$1.new\" \"$1\"\n",
        )
        .await;
    assert!(edit.status.success(), "{}", err(&edit));
    assert_eq!(
        fake.memories("scout")[0].content,
        "Owen keeps the seed list in the wiki."
    );

    let edit = home
        .edit(
            prefix,
            "#!/bin/sh\nprintf \"should not be saved\\n\" > \"$1\"\nexit 1\n",
        )
        .await;
    assert!(!edit.status.success());
    let reopened = home.bot(&["show", "scout", prefix]).await;
    assert!(reopened.status.success(), "{}", err(&reopened));
    assert!(out(&reopened).contains("Owen keeps the seed list in the wiki."));
    assert!(!out(&reopened).contains("should not be saved"));

    let folder = home.path().join("export");
    let export = home
        .bot(&["export", "scout", folder.to_str().unwrap()])
        .await;
    assert!(export.status.success(), "{}", err(&export));
    assert!(folder.join(format!("{full}.md")).is_file());

    let forget = home.bot(&["forget", "scout", &full]).await;
    assert!(forget.status.success(), "{}", err(&forget));
    assert_eq!(fake.memories("scout"), [fake.memories("scout")[0].clone()]);
    assert_eq!(fake.memories("scout")[0].id, older.id);
    let gone = home.bot(&["show", "scout", &full]).await;
    assert!(!gone.status.success());
    assert!(
        err(&gone).contains("No memory has that id in this mind."),
        "{}",
        err(&gone)
    );

    // Importing the export brings the forgotten memory back.
    let import = home
        .bot(&["import", "scout", folder.to_str().unwrap()])
        .await;
    assert!(import.status.success(), "{}", err(&import));
    assert!(
        err(&import).contains("imported 2 memories"),
        "{}",
        err(&import)
    );
    assert!(fake.memories("scout").iter().any(|m| m.id == seed.id));

    assert!(fake.agents().iter().all(|a| a.is_empty() || a == "scout"));
    let _ = stop.send(());
    task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_the_memory_server_lacks_or_a_missing_server_is_reported() {
    let home = Home::new();
    let (stop, task) = serve(&home).await;

    let none = home.bot(&["list", "scout"]).await;
    assert_eq!(none.status.code(), Some(1));
    assert!(
        err(&none).contains("memory is unavailable"),
        "{}",
        err(&none)
    );

    let fake = home.memory(&["list", "read"]);
    let seed = fake.insert("scout", "fact", "Keep me.");
    let id = seed.id.to_string();
    let forget = home.bot(&["forget", "scout", &id]).await;
    assert_eq!(forget.status.code(), Some(1));
    assert!(
        err(&forget).contains("does not offer `forget`"),
        "{}",
        err(&forget)
    );
    assert_eq!(fake.memories("scout"), [seed]);

    let bad = home.bot(&["list", "person"]).await;
    assert_eq!(bad.status.code(), Some(2), "a usage error: {}", err(&bad));
    let _ = stop.send(());
    task.await.unwrap();
}

#[test]
fn login_stores_the_token_for_the_bot_in_an_owner_only_file() {
    let home = Home::new();
    let tokens = home.paths().path(Location::MemoryTokens);
    let login = |bot: &str, token: &str| {
        let mut child = home
            .command(&["login", bot])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(token.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let first = login("scout", "s3cret\n");
    assert!(first.status.success(), "{}", err(&first));
    assert!(!out(&first).contains("s3cret") && !err(&first).contains("s3cret"));
    let second = login("helper", "other");
    assert!(second.status.success(), "{}", err(&second));
    let text = std::fs::read_to_string(&tokens).unwrap();
    assert!(text.contains("scout = \"s3cret\""), "{text}");
    assert!(text.contains("helper = \"other\""), "{text}");
    let mode = std::fs::metadata(&tokens).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(0o644)).unwrap();
    let open = login("scout", "again");
    assert!(!open.status.success());
    assert!(err(&open).contains("chmod 600"), "{}", err(&open));
}

/// A step of a bot holds the bot's id, which a rename leaves as it is. `bot
/// log` takes the bot by its name or its id, and lists it by its name.
#[tokio::test(flavor = "multi_thread")]
async fn a_curated_memory_is_a_step_of_the_bots_id_which_bot_log_takes_by_name() {
    let home = Home::new();
    let (stop, task) = serve(&home).await;
    let fake = home.memory(ALL_CALLS);
    fake.insert(
        "chief",
        "fact",
        "Owen keeps the seed list in the shared drive.",
    );
    let list = home.bot(&["list", "chief"]).await;
    assert!(list.status.success(), "{}", err(&list));

    // The steps reach the database a moment after the call.
    let mut by_name = Vec::new();
    for _ in 0..100 {
        by_name = log(&home, &["--bot", "chief", "--kind", "memory.*"]).await;
        if !by_name.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(!by_name.is_empty(), "no step of chief");
    let id = by_name[0]["bot"].as_str().expect("the bot of the step");
    assert!(id.parse::<uuid::Uuid>().is_ok(), "an id, not a name: {id}");
    assert_eq!(
        log(&home, &["--bot", id, "--kind", "memory.*"]).await,
        by_name
    );

    // Listed for people, it reads as the name.
    let mut human = Command::new(env!("CARGO_BIN_EXE_botd"));
    human
        .args(["log", "--bot", "chief", "--kind", "memory.*"])
        .env_clear()
        .envs(home.vars())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir(home.path());
    let human = tokio::task::spawn_blocking(move || human.output().unwrap())
        .await
        .unwrap();
    assert!(out(&human).contains("chief"), "{}", out(&human));
    assert!(!out(&human).contains(id), "{}", out(&human));

    stop.send(()).unwrap();
    task.await.unwrap();
}
