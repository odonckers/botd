//! A bot's standing thread and what its turns start with, through a real
//! store, the fake harness and a fake memory server.

mod support;

use botd_store::testing::origin;
use std::path::Path;
use std::time::{Duration, Instant};

use botd_domain::{
    Attachment, Attention, BotId, BotName, BotStream, ContentHash, DecisionKind, ProfileId,
    StreamId, ThreadCommand, ThreadId, ThreadRole, ThreadStream, TurnPhase, UserMessage,
};
use botd_engine::{BotDecl, BotsConfig, Engine, MemoryClient, MemoryDeadlines, MemoryTarget};
use botd_memory::fake::FakeMemoryServer;
use support::standing::open_decisions;
use support::{
    Env, Setup, command, send_on, turn, wait_no_pending_effects, wait_phase_on, wait_until_on,
};

#[test]
fn fake_harness() {
    support::fake_harness();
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
    let mut chief = support::bot(
        root,
        "chief",
        BotId::from_u128(0xc1),
        Some("# chief\nPlain and short."),
    );
    "The first bot.".clone_into(&mut chief.description);
    "You are chief. Take any task.".clone_into(&mut chief.instructions);
    chief
}

fn declared(bots: &[&BotDecl]) -> BotsConfig {
    BotsConfig {
        declared: bots.iter().map(|b| (*b).clone()).collect(),
        ..BotsConfig::default()
    }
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

fn memory_setup(socket: &Path, bots: BotsConfig) -> Setup {
    let mut setup = Setup::new(SCRIPT);
    setup.bots = bots;
    setup.memory = MemoryClient::new(MemoryTarget::Socket(socket.to_owned()), DEADLINES).ok();
    setup
}

/// A bot set up on an engine with a fake memory server, and its thread.
async fn with_memory(
    dir: &Path,
    env: &Env,
    calls: &[&str],
) -> (Engine, FakeMemoryServer, BotDecl, ThreadId) {
    let socket = dir.join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, calls);
    let (engine, _) = env
        .start_setup(memory_setup(&socket, BotsConfig::default()))
        .await;
    let bot = chief(dir);
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();
    (engine, fake, bot, thread)
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::redundant_closure_for_method_calls,
    reason = "the method path is not general over the reader's lifetime"
)]
async fn a_bot_gets_one_standing_thread_that_a_second_set_and_a_restart_keep() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    let bot = chief(dir.path());

    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id)
        .await
        .expect("a standing thread");
    let events = bot_events(&engine, bot.id).await;
    assert_eq!(
        events, 3,
        "registered, described, then the standing thread opened"
    );
    // The thread's id is random, so no client can have made it first.
    assert_eq!(thread.as_uuid().get_version_num(), 7);

    let state: ThreadStream = engine.read(move |r| r.load(thread)).await.unwrap();
    let created = state.thread().unwrap();
    assert_eq!(created.role(), ThreadRole::Standing { bot: bot.id });
    assert_eq!(created.title(), "chief");
    assert!(dir.path().join("bots/chief").is_dir());
    // The shell lists the bot with its description and its thread.
    let bots = engine.read(|r| r.bots()).await.unwrap();
    assert_eq!(bots.len(), 1);
    assert_eq!(bots[0].description, "The first bot.");
    assert_eq!(bots[0].standing.as_ref().map(|s| s.0), Some(thread));
    wait_no_pending_effects(&engine).await;

    // The same bots again do nothing.
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    assert_eq!(bot_events(&engine, bot.id).await, events);
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    // Nor does a server that starts again with them.
    let mut setup = Setup::new(SCRIPT);
    setup.bots = declared(&[&bot]);
    let (engine, started) = env.start_setup(setup).await;
    assert!(started.bots.is_empty(), "{:?}", started.bots);
    assert_eq!(standing_of(&engine, bot.id).await, Some(thread));
    assert_eq!(bot_events(&engine, bot.id).await, events);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_a_bot_keeps_its_thread_and_a_new_harness_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    let mut bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let first = standing_of(&engine, bot.id).await.unwrap();

    bot.name = BotName::new("boss").unwrap();
    bot.description = "The boss.".to_owned();
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    assert_eq!(standing_of(&engine, bot.id).await, Some(first));
    let stream: BotStream = engine.read(move |r| r.load(bot.id)).await.unwrap();
    assert_eq!(stream.bot().unwrap().name().as_str(), "boss");
    assert_eq!(stream.bot().unwrap().description(), "The boss.");

    bot.profile = ProfileId("another".to_owned());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let second = standing_of(&engine, bot.id).await.unwrap();
    assert_ne!(second, first);
    let old: ThreadStream = engine.read(move |r| r.load(first)).await.unwrap();
    assert!(old.thread().unwrap().is_archived());
    let new: ThreadStream = engine.read(move |r| r.load(second)).await.unwrap();
    assert!(!new.thread().unwrap().is_archived());
    assert_eq!(new.thread().unwrap().profile().0, "another");
    wait_no_pending_effects(&engine).await;

    // A bot whose file cannot be used is kept as it was.
    let boss = BotName::new("boss").unwrap();
    let broken = BotsConfig {
        broken: vec![boss],
        ..BotsConfig::default()
    };
    assert!(engine.set_bots(broken).await.is_empty());
    let stream: BotStream = engine.read(move |r| r.load(bot.id)).await.unwrap();
    assert!(!stream.bot().unwrap().is_removed());

    // A bot whose file is gone is removed, and its history stays.
    assert!(engine.set_bots(BotsConfig::default()).await.is_empty());
    let stream: BotStream = engine.read(move |r| r.load(bot.id)).await.unwrap();
    assert!(stream.bot().unwrap().is_removed());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_whose_file_cannot_be_used_keeps_its_soul_and_instructions_for_its_turns() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let socket = dir.path().join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, &["prime", "remember"]);
    let (engine, _) = env
        .start_setup(memory_setup(&socket, BotsConfig::default()))
        .await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();

    // The user breaks the file. The bot stays what it was.
    let broken = BotsConfig {
        broken: vec![bot.name.clone()],
        ..BotsConfig::default()
    };
    assert!(engine.set_bots(broken).await.is_empty());

    send_on(&engine, thread, command(1), 0, "still there?").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;
    let log = std::fs::read_to_string(env.log()).unwrap();
    assert!(log.contains("Plain and short."), "no soul:\n{log}");
    assert!(log.contains("You are chief. Take any task."), "{log}");
    // The turn was remembered, not recorded done and lost.
    assert_eq!(fake.memories("chief").len(), 1);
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
    let (engine, _) = env
        .start_setup(memory_setup(&socket, BotsConfig::default()))
        .await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();

    send_on(&engine, thread, command(1), 0, "where is the seed list?").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;

    let log = std::fs::read_to_string(env.log()).unwrap();
    let at = |needle: &str| {
        log.find(needle)
            .unwrap_or_else(|| panic!("`{needle}` is not in what the harness got:\n{log}"))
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

    // What the turn was offered is in the log, on the turn.
    let state: ThreadStream = engine.read(move |r| r.load(thread)).await.unwrap();
    let primed = state.thread().unwrap().turn(turn(0)).unwrap().priming();
    assert_eq!(primed.map(|p| p.decision_id.as_str()), Some("d1"));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_progress_message_survives_without_crediting_an_unused_memory() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let socket = dir.path().join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, &["prime", "remember"]);
    fake.insert_pinned("chief", "fact", "The gate is green.");
    let mut setup = memory_setup(&socket, BotsConfig::default());
    setup.script = "
started
say Checking. Memories used: 01938a6e
say The sum is four.
complete
"
    .to_owned();
    let (engine, _) = env.start_setup(setup).await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();

    send_on(&engine, thread, command(1), 0, "Add two and two.").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;
    let state: ThreadStream = engine.read(move |r| r.load(thread)).await.unwrap();
    let turn = state.thread().unwrap().turn(turn(0)).unwrap();
    assert_eq!(turn.priming().unwrap().refs, ["01938a6e"]);

    let episode = fake
        .memories("chief")
        .into_iter()
        .find(|m| m.kind == "episode")
        .unwrap();
    assert!(
        episode
            .content
            .contains("Checking. Memories used: 01938a6e")
    );
    assert!(episode.content.contains("The sum is four."));
    assert_eq!(episode.payload["prime"], "d1");
    assert_eq!(episode.payload["cited"], serde_json::json!([]));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_steps_of_a_bots_thread_are_the_bots_by_id_and_its_threads_by_session() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _fake, bot, thread) = with_memory(dir.path(), &env, &["prime", "remember"]).await;
    send_on(&engine, thread, command(1), 0, "where is the seed list?").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;
    assert!(engine.flush_steps(Duration::from_secs(5)).await);

    let db = env.session();
    let on_thread = format!("thread = '{thread}'");
    let count = |extra: &str| {
        db.scalar(&format!(
            "SELECT count(*) FROM steps WHERE {on_thread}{extra}"
        ))
    };
    let all = count("");
    assert_ne!(all, "0");
    // The bot column holds the bot's id, which a rename does not change.
    assert_eq!(count(&format!(" AND bot = '{}'", bot.id)), all);
    // And the session is the thread, so the agent in it reads its own steps.
    assert_eq!(count(&format!(" AND session = '{thread}'")), all);
    // The memory calls made for the bot are its steps too.
    assert_ne!(
        db.scalar(&format!(
            "SELECT count(*) FROM steps WHERE kind = 'memory.prime' AND bot = '{}'",
            bot.id
        )),
        "0"
    );

    // The prompt step is what the person wrote. The soul, the instructions
    // and the memory a bot adds are its own.
    let summary = db.scalar(&format!(
        "SELECT summary FROM steps WHERE {on_thread} AND kind = 'prompt.sent'"
    ));
    assert_eq!(summary, "where is the seed list?");
    let body = db.scalar(&format!(
        "SELECT body::text FROM steps WHERE {on_thread} AND kind = 'prompt.sent'"
    ));
    assert!(body.contains("where is the seed list?"), "{body}");
    assert!(!body.contains("Your soul"), "{body}");
    assert!(!body.contains("Your instructions"), "{body}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_does_not_wait_for_memory_that_is_not_there() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let gone = dir.path().join("nobody.sock");
    let (engine, _) = env
        .start_setup(memory_setup(&gone, BotsConfig::default()))
        .await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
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

/// A turn that ran without its memory tells the person, in the decision
/// queue, with an item that has no answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_ran_without_its_memory_puts_an_item_in_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let gone = dir.path().join("nobody.sock");
    let (engine, _) = env
        .start_setup(memory_setup(&gone, BotsConfig::default()))
        .await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();

    send_on(&engine, thread, command(1), 0, "hello").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    let open = open_decisions(&engine, thread).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(
        *open[0].kind(),
        DecisionKind::Attention {
            cause: Attention::MemoryUnreachable
        }
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_memory_item_is_raised_once_and_leaves_the_queue_when_memory_is_reached() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let socket = dir.path().join("memory.sock");
    let (engine, _) = env
        .start_setup(memory_setup(&socket, BotsConfig::default()))
        .await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();

    send_on(&engine, thread, command(1), 0, "first").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    send_on(&engine, thread, command(2), 1, "second").await;
    wait_phase_on(&engine, thread, turn(1), TurnPhase::Completed).await;
    assert_eq!(open_decisions(&engine, thread).await.len(), 1);

    // The memory server comes up: the next turn reaches it, and the item goes.
    let _fake = FakeMemoryServer::start(&socket, &["prime", "remember"]);
    send_on(&engine, thread, command(3), 2, "third").await;
    wait_phase_on(&engine, thread, turn(2), TurnPhase::Completed).await;
    wait_until_on(&engine, thread, "the memory item to leave", |s| {
        s.thread()
            .is_some_and(|t| t.open_decisions().next().is_none())
    })
    .await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_owed_to_memory_is_recorded_when_the_server_starts_again() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let socket = dir.path().join("memory.sock");
    let (engine, _) = env
        .start_setup(memory_setup(&socket, BotsConfig::default()))
        .await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();
    send_on(&engine, thread, command(1), 0, "remember this").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    // The memory server comes up, and the next start carries the effect out.
    let fake = FakeMemoryServer::start(&socket, &["prime", "remember"]);
    let (engine, started) = env
        .start_setup(memory_setup(&socket, declared(&[&bot])))
        .await;
    assert!(started.bots.is_empty(), "{:?}", started.bots);
    wait_no_pending_effects(&engine).await;
    let episodes = fake.memories("chief");
    assert_eq!(episodes.len(), 1, "{episodes:?}");
    assert!(episodes[0].content.contains("remember this"));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_turn_was_primed_with_survives_a_restart_before_it_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, fake, bot, thread) = with_memory(dir.path(), &env, &["prime", "remember"]).await;
    // The first try fails, and the next waits a minute: the restart comes first.
    fake.fail_next_remembers(1);
    send_on(&engine, thread, command(1), 0, "where is the seed list?").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    // Both calls reached the server: the priming, and the memory it refused.
    let until = Instant::now() + Duration::from_secs(10);
    while fake.agents().len() < 2 {
        assert!(Instant::now() < until, "the memory call never came");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;
    assert_eq!(fake.memories("chief").len(), 0);

    let socket = dir.path().join("memory.sock");
    let (engine, _) = env
        .start_setup(memory_setup(&socket, declared(&[&bot])))
        .await;
    wait_no_pending_effects(&engine).await;
    let episodes = fake.memories("chief");
    assert_eq!(episodes.len(), 1, "{episodes:?}");
    assert_eq!(
        episodes[0].payload["prime"], "d1",
        "the restart lost what the turn was primed with"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_turn_is_remembered_within_what_the_memory_protocol_takes() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, fake, _, thread) = with_memory(dir.path(), &env, &["prime", "remember"]).await;

    // A message the memory server takes as an event, and that with the reply
    // is more than it takes as a memory.
    let message = "m".repeat(19_000);
    send_on(&engine, thread, command(1), 0, &message).await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;

    let episodes = fake.memories("chief");
    assert_eq!(episodes.len(), 1, "the memory was refused and lost");
    let chars = episodes[0].content.chars().count();
    assert!(chars <= 20_000, "{chars}");
    assert!(episodes[0].content.starts_with("Event: mmm"));
    assert!(
        episodes[0].content.contains("Noted."),
        "the reply must survive a long event"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_memory_server_that_will_not_take_a_turn_is_asked_once_and_the_log_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    // It primes and does not offer `remember`, which no retry changes.
    let (engine, fake, bot, thread) = with_memory(dir.path(), &env, &["prime"]).await;
    send_on(&engine, thread, command(1), 0, "hello").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;

    // The effect ends, with no wait of a minute.
    wait_no_pending_effects(&engine).await;
    assert_eq!(fake.memories("chief").len(), 0);
    assert!(engine.flush_steps(Duration::from_secs(5)).await);
    let db = env.session();
    let summary = db.scalar(&format!(
        "SELECT summary FROM steps WHERE kind = 'bot.remember_dropped' AND bot = '{}'",
        bot.id
    ));
    assert!(summary.contains("remember"), "{summary}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_with_no_text_is_not_primed_and_is_no_failure_of_memory() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, fake, _, thread) = with_memory(dir.path(), &env, &["prime", "remember"]).await;

    // Text and attachments make a message: this has only an attachment.
    let outcome = engine
        .dispatch(
            thread,
            command(1),
            origin(),
            ThreadCommand::SendMessage {
                turn: turn(0),
                item: support::item(0),
                message: UserMessage {
                    text: String::new(),
                    attachments: vec![Attachment {
                        hash: ContentHash::from_sha256([7; 32]),
                        name: "seed-list.txt".to_owned(),
                        media_type: "text/plain".to_owned(),
                    }],
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, botd_engine::Outcome::Accepted { .. }));
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;

    assert!(fake.primes().is_empty(), "an empty event cannot be primed");
    let log = std::fs::read_to_string(env.log()).unwrap();
    assert!(
        !log.contains("could not be reached"),
        "memory is fine, and was not asked:\n{log}"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_during_the_wait_for_priming_ends_the_turn_without_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, fake, _, thread) = with_memory(dir.path(), &env, &["prime", "remember"]).await;
    fake.delay_primes(Duration::from_secs(30));

    send_on(&engine, thread, command(1), 0, "slow memory").await;
    // Let the turn reach its priming wait.
    let until = Instant::now() + Duration::from_secs(10);
    while fake.agents().is_empty() {
        assert!(Instant::now() < until, "priming was never asked for");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let asked = Instant::now();
    let outcome = engine
        .dispatch(
            thread,
            command(2),
            origin(),
            ThreadCommand::Interrupt { turn: turn(0) },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, botd_engine::Outcome::Accepted { .. }));
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Interrupted).await;
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "the interrupt waited for priming: {:?}",
        asked.elapsed()
    );
    // The agent never got the prompt.
    let log = std::fs::read_to_string(env.log()).unwrap_or_default();
    assert!(!log.contains("slow memory"), "{log}");
    engine.shutdown().await;
}

/// A server that is slow is not one that is down: the turn goes on without
/// its memory, and the person is not told.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_memory_server_does_not_put_an_item_in_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, fake, _bot, thread) = with_memory(dir.path(), &env, &["prime", "remember"]).await;
    fake.delay_primes(Duration::from_secs(5));

    send_on(&engine, thread, command(1), 0, "hello").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    let log = std::fs::read_to_string(env.log()).unwrap();
    assert!(log.contains("your memory could not be reached"), "{log}");
    assert_eq!(open_decisions(&engine, thread).await, []);
    engine.shutdown().await;
}

/// A server that refuses the bot's token is named as that, and the item goes
/// when the server takes the bot again.
#[tokio::test(flavor = "multi_thread")]
async fn a_memory_server_that_refuses_the_bots_token_says_so_in_the_item() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, fake, _bot, thread) = with_memory(dir.path(), &env, &["prime", "remember"]).await;
    fake.refuse_agents(true);

    send_on(&engine, thread, command(1), 0, "hello").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    let open = open_decisions(&engine, thread).await;
    assert_eq!(open.len(), 1, "{open:?}");
    let said = open[0].question();
    assert!(said.contains("refused this bot's credentials"), "{said}");
    assert!(said.contains("does not know this bot's token"), "{said}");

    fake.refuse_agents(false);
    send_on(&engine, thread, command(2), 1, "again").await;
    wait_phase_on(&engine, thread, turn(1), TurnPhase::Completed).await;
    wait_until_on(&engine, thread, "the memory item to leave", |s| {
        s.thread()
            .is_some_and(|t| t.open_decisions().next().is_none())
    })
    .await;
    engine.shutdown().await;
}

fn foreign_work() -> botd_domain::Origin {
    let remote = botd_domain::DaemonName::new("mac").unwrap();
    let identity = botd_store::testing::identity();
    identity.daemon_origin(&[
        botd_domain::Address::new("ana", &remote).unwrap(),
        botd_domain::Address::new("reviewer", &remote).unwrap(),
        botd_domain::Address::new("helper", identity.daemon()).unwrap(),
    ])
}

#[tokio::test(flavor = "multi_thread")]
async fn foreign_work_without_a_task_cannot_prime_or_populate_local_memory() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, fake, _bot, thread) = with_memory(dir.path(), &env, &["prime", "remember"]).await;
    engine
        .dispatch(
            thread,
            command(1),
            foreign_work(),
            ThreadCommand::SendMessage {
                turn: turn(0),
                item: support::item(0),
                message: UserMessage {
                    text: "private peer context\0boundary".into(),
                    attachments: vec![],
                },
            },
        )
        .await
        .unwrap();
    let state = wait_until_on(&engine, thread, "the first turn to stop", |state| {
        state
            .thread()
            .and_then(|t| t.turn(turn(0)))
            .is_some_and(|t| t.phase() == TurnPhase::Cancelled || t.phase().is_settled())
    })
    .await;
    wait_no_pending_effects(&engine).await;
    assert_eq!(fake.primes().len(), 0);
    assert_eq!(fake.memories("chief").len(), 0);
    assert_eq!(
        state.thread().unwrap().turn(turn(0)).unwrap().phase(),
        TurnPhase::Cancelled
    );
    assert_eq!(env.log_lines(), Vec::<String>::new());
    send_on(&engine, thread, command(2), 1, "local context").await;
    wait_phase_on(&engine, thread, turn(1), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;
    assert_eq!(fake.primes().len(), 1);
    let episodes = fake.memories("chief");
    assert_eq!(episodes.len(), 1);
    assert!(episodes[0].content.contains("local context"));
    assert!(!episodes[0].content.contains("private peer context"));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recovered_foreign_memory_effect_is_denied_before_network_io() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let socket = dir.path().join("memory.sock");
    let (engine, _) = env
        .start_setup(memory_setup(&socket, BotsConfig::default()))
        .await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();
    send_on(&engine, thread, command(1), 0, "sensitive material").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    // Seed an old queued effect independently of today's admission checks.
    let db = env.session();
    let origin = serde_json::to_string(&foreign_work()).unwrap();
    assert_eq!(
        db.scalar("SELECT count(*) FROM pending_effects WHERE kind='memory.remember'"),
        "1"
    );
    db.execute(&format!(
        "UPDATE pending_effects SET origin=$json${origin}$json$::jsonb WHERE kind='memory.remember'"
    ));
    let fake = FakeMemoryServer::start(&socket, &["prime", "remember"]);
    let (engine, _) = env
        .start_setup(memory_setup(&socket, declared(&[&bot])))
        .await;
    wait_no_pending_effects(&engine).await;
    assert_eq!(fake.agents(), Vec::<String>::new());
    assert_eq!(fake.memories("chief").len(), 0);
    engine.shutdown().await;
    assert_eq!(
        db.scalar("SELECT summary FROM steps WHERE kind = 'bot.remember_dropped'"),
        "not remembered: peer work requires separate memory authorization"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unreadable_pending_origin_stays_pending_while_local_work_continues() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let socket = dir.path().join("memory.sock");
    let (engine, _) = env
        .start_setup(memory_setup(&socket, BotsConfig::default()))
        .await;
    let bot = chief(dir.path());
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await.unwrap();
    send_on(&engine, thread, command(1), 0, "sensitive material").await;
    wait_phase_on(&engine, thread, turn(0), TurnPhase::Completed).await;
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    // Seed an old queued effect independently of today's admission checks.
    let db = env.session();
    // A second, decodable effect refers to a missing queued turn. Give
    // it the exact derived command ID required by the durable format.
    let missing = turn(9);
    let namespace = uuid::Uuid::from_u128(0x7479_7433_2d65_6e67_696e_6500_0000_0001);
    let mut name = thread.as_uuid().as_bytes().to_vec();
    name.extend_from_slice(missing.as_uuid().as_bytes());
    name.extend_from_slice(b"memory.remember");
    let orphan = uuid::Uuid::new_v5(&namespace, &name);
    db.execute(&format!(
        "INSERT INTO pending_effects (command_id, source_command, target, kind, schema_version, payload, created_at, origin)
         SELECT '{orphan}', source_command, target, kind, schema_version,
                json_build_object('turn', '{missing}'::text)::text, created_at, origin
         FROM pending_effects WHERE kind='memory.remember'"
    ));
    db.execute(&format!(r#"UPDATE pending_effects SET origin = '{{"future":true}}'::jsonb WHERE kind='memory.remember' AND command_id <> '{orphan}'"#));
    let attempts = db.scalar("SELECT attempts FROM pending_effects WHERE origin ? 'future'");
    let fake = FakeMemoryServer::start(&socket, &["prime", "remember"]);
    let (engine, startup) = env
        .start_setup(memory_setup(&socket, declared(&[&bot])))
        .await;
    assert_eq!(startup.effects, 0);
    send_on(&engine, thread, command(2), 1, "local follow-up").await;
    wait_phase_on(&engine, thread, turn(1), TurnPhase::Completed).await;
    let until = Instant::now() + Duration::from_secs(10);
    while fake.memories("chief").is_empty() {
        assert!(Instant::now() < until, "local follow-up was never stored");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(fake.memories("chief").len(), 1);
    assert!(
        fake.memories("chief")[0]
            .content
            .contains("local follow-up")
    );
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;
    assert_eq!(
        db.scalar("SELECT attempts FROM pending_effects WHERE origin ? 'future'"),
        attempts
    );
    assert!(
        fake.memories("chief")
            .iter()
            .all(|m| !m.content.contains("sensitive material"))
    );
    let (engine, _) = env
        .start_setup(memory_setup(&socket, declared(&[&bot])))
        .await;
    engine.shutdown().await;
    assert_eq!(
        db.scalar("SELECT count(*) FROM pending_effects WHERE origin ? 'future'"),
        "1"
    );
    assert_eq!(
        db.scalar(&format!(
            "SELECT count(*) FROM pending_effects WHERE command_id='{orphan}' AND attempts=0"
        )),
        "1"
    );
}
