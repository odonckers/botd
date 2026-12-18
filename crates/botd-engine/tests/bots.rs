//! A bot's standing thread and what its turns start with, through a real
//! store, the fake provider and a fake memory server.

mod support;

use std::path::Path;
use std::time::Duration;

use botd_config::bots::SoulSource;
use botd_domain::{
    BotId, BotName, BotStream, ModelId, ModelSelection, PermissionMode, ProviderInstanceId,
    StreamId, ThreadId, ThreadRole, ThreadStream, TurnPhase,
};
use botd_engine::{BotDecl, Engine, MemoryClient, MemoryDeadlines, MemoryTarget};
use botd_memory::fake::FakeMemoryServer;
use support::{
    Env, PROVIDER, Setup, command, send_on, turn, wait_no_pending_effects, wait_phase_on,
};

#[test]
fn fake_provider() {
    support::fake_provider();
}

const DEADLINES: MemoryDeadlines = MemoryDeadlines {
    call: Duration::from_secs(5),
    bulk: Duration::from_secs(5),
};

const SCRIPT: &str = "
started
say Noted. Memories used: 01938a6e
complete
";

fn chief(root: &Path) -> BotDecl {
    let name = BotName::new("chief").unwrap();
    BotDecl {
        id: BotDecl::id_for(&name, None),
        name,
        description: "The first bot.".to_owned(),
        instructions: "You are chief. Take any task.".to_owned(),
        provider: ProviderInstanceId(PROVIDER.to_owned()),
        model: ModelSelection {
            model: ModelId("fake-model".to_owned()),
            options: std::collections::BTreeMap::new(),
        },
        permission_mode: PermissionMode::Auto,
        soul: soul_in(root, Some("# chief\nPlain and short.")),
        home: root.join("bots/chief"),
    }
}

/// A soul source for a file that holds `text`, or is missing.
fn soul_in(root: &Path, text: Option<&str>) -> SoulSource {
    let config = root.join("config");
    let paths = botd_config::XdgPaths::resolve(root, |name| {
        (name == "XDG_CONFIG_HOME").then(|| config.clone().into())
    })
    .unwrap();
    let bots = paths.path(botd_config::Location::Bots);
    std::fs::create_dir_all(&bots).unwrap();
    std::fs::write(bots.join("scout.toml"), "instructions = \"x\"\n").unwrap();
    if let Some(text) = text {
        std::fs::write(bots.join("scout.soul.md"), text).unwrap();
    }
    botd_config::bots::load(&paths).bots.remove(0).soul
}

async fn standing_of(engine: &Engine, bot: BotId) -> Option<ThreadId> {
    let stream: BotStream = engine.read(move |r| r.load(bot)).await.unwrap();
    stream.bot()?.standing().map(|s| s.thread)
}

async fn bot_events(engine: &Engine, bot: BotId) -> usize {
    engine
        .read(move |r| r.stream_events(StreamId::Bot(bot), botd_domain::StreamVersion(0), 1000))
        .await
        .unwrap()
        .len()
}

fn memory_setup(socket: &Path, bots: Vec<BotDecl>) -> Setup {
    let mut setup = Setup::new(SCRIPT);
    setup.bots = bots;
    setup.memory = MemoryClient::new(MemoryTarget::Socket(socket.to_owned()), DEADLINES).ok();
    setup
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_gets_one_standing_thread_that_a_second_set_and_a_restart_keep() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    let bot = chief(dir.path());

    assert!(engine.set_bots(vec![bot.clone()], &[]).await.is_empty());
    let thread = standing_of(&engine, bot.id)
        .await
        .expect("a standing thread");
    let events = bot_events(&engine, bot.id).await;
    assert_eq!(events, 2, "registered, then the standing thread opened");

    let state: ThreadStream = engine.read(move |r| r.load(thread)).await.unwrap();
    let created = state.thread().unwrap();
    assert_eq!(created.role(), ThreadRole::Standing { bot: bot.id });
    assert_eq!(created.title(), "chief");
    assert!(dir.path().join("bots/chief").is_dir());

    // The same bots again do nothing.
    assert!(engine.set_bots(vec![bot.clone()], &[]).await.is_empty());
    assert_eq!(bot_events(&engine, bot.id).await, events);
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    // Nor does a server that starts again.
    let (engine, _) = env.start(SCRIPT).await;
    assert!(engine.set_bots(vec![bot.clone()], &[]).await.is_empty());
    assert_eq!(standing_of(&engine, bot.id).await, Some(thread));
    assert_eq!(bot_events(&engine, bot.id).await, events);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_a_bot_keeps_its_thread_and_a_new_provider_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    let mut bot = chief(dir.path());
    assert!(engine.set_bots(vec![bot.clone()], &[]).await.is_empty());
    let first = standing_of(&engine, bot.id).await.unwrap();

    bot.name = BotName::new("boss").unwrap();
    assert!(engine.set_bots(vec![bot.clone()], &[]).await.is_empty());
    assert_eq!(standing_of(&engine, bot.id).await, Some(first));
    let stream: BotStream = engine.read(move |r| r.load(bot.id)).await.unwrap();
    assert_eq!(stream.bot().unwrap().name().as_str(), "boss");

    bot.provider = ProviderInstanceId("another".to_owned());
    assert!(engine.set_bots(vec![bot.clone()], &[]).await.is_empty());
    let second = standing_of(&engine, bot.id).await.unwrap();
    assert_ne!(second, first);
    let old: ThreadStream = engine.read(move |r| r.load(first)).await.unwrap();
    assert!(old.thread().unwrap().is_archived());

    // A bot whose file cannot be used is kept as it was.
    let boss = BotName::new("boss").unwrap();
    assert!(engine.set_bots(vec![], &[boss]).await.is_empty());
    let stream: BotStream = engine.read(move |r| r.load(bot.id)).await.unwrap();
    assert!(!stream.bot().unwrap().is_removed());

    // A bot whose file is gone is removed, and its history stays.
    assert!(engine.set_bots(vec![], &[]).await.is_empty());
    let stream: BotStream = engine.read(move |r| r.load(bot.id)).await.unwrap();
    assert!(stream.bot().unwrap().is_removed());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_starts_with_the_soul_then_the_instructions_then_memory_then_the_event() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let socket = dir.path().join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, &["prime", "remember"]);
    fake.insert_pinned(
        "chief",
        "fact",
        "Owen keeps the seed list in the shared drive.",
    );
    let (engine, _) = env.start_setup(memory_setup(&socket, vec![])).await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(vec![bot.clone()], &[]).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();

    send_on(&engine, thread, command(1), 0, "where is the seed list?").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;

    let log = std::fs::read_to_string(env.log()).unwrap();
    let at = |needle: &str| {
        log.find(needle)
            .unwrap_or_else(|| panic!("`{needle}` is not in what the provider got:\n{log}"))
    };
    let order = [
        at("# Your soul"),
        at("Plain and short."),
        at("# Your instructions"),
        at("You are chief. Take any task."),
        at("Owen keeps the seed list"),
        at("# Event"),
        at("where is the seed list?"),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{log}");

    // Priming was asked for as the bot, with the event in the words it came.
    assert_eq!(fake.agents().first().map(String::as_str), Some("chief"));
    assert_eq!(fake.primes()[0]["event"]["text"], "where is the seed list?");

    // The turn was recorded as an episode that cites what the reply cited.
    let episodes: Vec<_> = fake
        .memories("chief")
        .into_iter()
        .filter(|m| m.kind == "episode")
        .collect();
    assert_eq!(episodes.len(), 1);
    assert_eq!(episodes[0].source_type, "conversation");
    assert!(episodes[0].content.contains("where is the seed list?"));
    assert!(episodes[0].content.contains("Noted."));
    assert_eq!(episodes[0].payload["prime"], "d1");
    assert_eq!(episodes[0].payload["cited"][0], "01938a6e");

    // The bot's steps carry its name, and are not a plain session's.
    assert!(engine.flush_steps(Duration::from_secs(5)).await);
    let db = env.session();
    let on_thread = format!("thread = '{thread}'");
    assert_eq!(
        db.scalar(&format!(
            "SELECT count(*) FROM steps WHERE {on_thread} AND bot = 'chief'"
        )),
        db.scalar(&format!("SELECT count(*) FROM steps WHERE {on_thread}")),
    );
    assert_eq!(
        db.scalar(&format!(
            "SELECT count(*) FROM steps WHERE {on_thread} AND session IS NOT NULL"
        )),
        "0"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_does_not_wait_for_memory_that_is_not_there() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let gone = dir.path().join("nobody.sock");
    let (engine, _) = env.start_setup(memory_setup(&gone, vec![])).await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(vec![bot.clone()], &[]).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();

    send_on(&engine, thread, command(1), 0, "hello").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;

    let log = std::fs::read_to_string(env.log()).unwrap();
    assert!(log.contains("your memory could not be reached"), "{log}");
    assert!(log.contains("You are chief"), "{log}");
    // The turn still owes its memory: the effect stays pending until the
    // memory server has it.
    let pending = engine.read(|r| r.pending_effects(None, 10)).await.unwrap();
    assert!(
        pending.iter().any(|p| p.kind.0 == "memory.remember"),
        "{pending:?}"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_owed_to_memory_is_recorded_when_the_server_starts_again() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let socket = dir.path().join("memory.sock");
    let (engine, _) = env.start_setup(memory_setup(&socket, vec![])).await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(vec![bot.clone()], &[]).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();
    send_on(&engine, thread, command(1), 0, "remember this").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    // The memory server comes up, and the next start carries the effect out.
    let fake = FakeMemoryServer::start(&socket, &["prime", "remember"]);
    let (engine, _) = env
        .start_setup(memory_setup(&socket, vec![bot.clone()]))
        .await;
    assert!(engine.set_bots(vec![bot], &[]).await.is_empty());
    wait_no_pending_effects(&engine).await;
    let episodes = fake.memories("chief");
    assert_eq!(episodes.len(), 1, "{episodes:?}");
    assert!(episodes[0].content.contains("remember this"));
    engine.shutdown().await;
}
