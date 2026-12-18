//! `curate_memory`: the engine passes a curation call to the configured
//! memory server as the named bot.

use std::sync::Arc;
use std::time::Duration;

use botd_domain::{BotName, MemoryAnswer, MemoryCall, MemoryPage, MemoryQuery, Mind};
use botd_engine::{
    Durability, Engine, EngineConfig, MemoryClient, MemoryDeadlines, MemoryError, MemoryTarget,
    NoCheckpoints, ProcessLedger, ServerInstanceId,
};
use botd_memory::fake::FakeMemoryServer;
use botd_store::testing::{TestDatabase, origin};

const DEADLINES: MemoryDeadlines = MemoryDeadlines {
    call: Duration::from_secs(5),
    bulk: Duration::from_secs(5),
};

async fn start(
    dir: &std::path::Path,
    memory: Result<MemoryClient, String>,
) -> (Engine, TestDatabase) {
    let db = TestDatabase::new();
    let ledger = ProcessLedger::open(&dir.join("processes"), ServerInstanceId::random()).unwrap();
    let (engine, _) = Engine::start(EngineConfig {
        database: db.target().clone(),
        legacy_database: None,
        durability: Durability::Normal,
        ledger,
        drivers: Vec::new(),
        checkpoints: Arc::new(NoCheckpoints),
        workdir: dir.to_owned(),
        asks: dir.join("asks"),
        interrupt_timeout: Duration::from_secs(10),
        call_timeout: Duration::from_secs(10),
        session_idle_timeout: Duration::from_secs(600),
        max_sessions: std::collections::BTreeMap::new(),
        bots: Some(botd_engine::BotsConfig::default()),
        memory,
        activity: botd_engine::ActivityConfig::new(dir.join("attachments")),
        tool_endpoint: None,
        identity: botd_engine::Identity::new(botd_domain::DaemonName::new("test").unwrap(), "owen"),
    })
    .await
    .unwrap();
    (engine, db)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_curation_call_reaches_the_memory_server_as_the_bot() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, &["list", "read"]);
    fake.insert(
        "scout",
        "fact",
        "Owen keeps the seed list in the shared drive.",
    );
    let client = MemoryClient::new(MemoryTarget::Socket(socket), DEADLINES);
    let (engine, _db) = start(dir.path(), client).await;
    let scout = BotName::new("scout").unwrap();

    let answer = engine
        .curate_memory(
            origin(),
            &scout,
            Mind::Bot,
            MemoryCall::List(MemoryQuery::default()),
        )
        .await
        .unwrap();
    let MemoryAnswer::Page(MemoryPage { memories, .. }) = answer else {
        panic!("a list answers with a page: {answer:?}");
    };
    assert_eq!(memories.len(), 1);
    assert!(fake.agents().contains(&"scout".to_owned()));

    let id = memories[0].id;
    assert_eq!(
        engine
            .curate_memory(origin(), &scout, Mind::Bot, MemoryCall::Forget { id })
            .await,
        Err(MemoryError::Unsupported("forget".to_owned()))
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_memory_server_curation_is_unavailable_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, _db) = start(dir.path(), Err("memory.server is off".to_owned())).await;
    let scout = BotName::new("scout").unwrap();
    assert_eq!(
        engine
            .curate_memory(origin(), &scout, Mind::Bot, MemoryCall::Export)
            .await,
        Err(MemoryError::MemoryUnavailable(
            "memory.server is off".to_owned()
        ))
    );

    // Configured, but nothing listens.
    let gone = MemoryClient::new(
        MemoryTarget::Socket(dir.path().join("nobody.sock")),
        DEADLINES,
    );
    let engine2_dir = tempfile::tempdir().unwrap();
    let (engine2, _db2) = start(engine2_dir.path(), gone).await;
    let answer = engine2
        .curate_memory(origin(), &scout, Mind::Person, MemoryCall::Export)
        .await;
    assert!(
        matches!(answer, Err(MemoryError::MemoryUnavailable(_))),
        "{answer:?}"
    );
    engine.shutdown().await;
    engine2.shutdown().await;
}
