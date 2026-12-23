//! Local parent evidence must survive restart and never outlive the task.
mod support;

use botd_config::value::ContactMode;
use botd_domain::federation::{Action, Actor, Denial, Principal, Scope, Subject};
use botd_domain::{Address, BotCommand, BotId, DaemonName, DeviceName, Hops, Origin, TaskId};
use botd_engine::{BotsConfig, Engine, Outcome, PeerError, TaskRequest};
use botd_store::testing::{identity, origin};
use support::{Env, Setup, command};
use uuid::Uuid;

const CHIEF: BotId = BotId::from_u128(10);

#[test]
fn fake_harness() {
    support::fake_harness();
}

fn scope() -> Scope {
    let issuer = Uuid::from_u128(1);
    Scope {
        action: Action::HandOff,
        person: Actor {
            principal: Principal {
                issuer,
                subject: Subject::Person(Uuid::from_u128(2)),
            },
            address: identity().owner().clone(),
        },
        bots: vec![Actor {
            principal: Principal {
                issuer,
                subject: Subject::Bot(CHIEF),
            },
            address: Address::new("chief", identity().daemon()).unwrap(),
        }],
        recipient: Actor {
            principal: Principal {
                issuer: Uuid::from_u128(3),
                subject: Subject::Bot(BotId::from_u128(4)),
            },
            address: Address::new("builder", &DaemonName::new("nas").unwrap()).unwrap(),
        },
    }
}

fn configured(root: &std::path::Path) -> BotsConfig {
    BotsConfig {
        declared: vec![support::bot(root, "chief", CHIEF, None)],
        max_hops: Hops::new(1),
        ..BotsConfig::default()
    }
}

async fn start(env: &Env, bots: BotsConfig) -> Engine {
    let mut setup = Setup::new("started\nhang\n");
    setup.bots = bots;
    let (engine, boot) = env.start_setup(setup).await;
    assert!(boot.bots.is_empty());
    engine
}

async fn submit(engine: &Engine, id: u128, by: Origin) -> TaskId {
    let request = TaskRequest {
        bot: "chief".parse().unwrap(),
        prompt: "Inspect the build".into(),
        title: None,
        project: None,
        after: vec![],
    };
    engine
        .submit_task(command(id), by, request)
        .await
        .unwrap()
        .task
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_original_local_submission_can_parent_a_handoff() {
    let root = tempfile::tempdir().unwrap();
    let env = Env::new(root.path());
    let bots = configured(root.path());
    let engine = start(&env, bots.clone()).await;
    let task = submit(&engine, 1, origin()).await;
    let scope = scope();
    engine
        .check_peer_parent(&origin(), task, &scope)
        .await
        .unwrap();
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    let engine = start(&env, bots).await;
    engine
        .check_peer_parent(&origin(), task, &scope)
        .await
        .unwrap();
    let paired = identity().device_origin(DeviceName::new("phone").unwrap());
    assert!(
        engine
            .check_peer_parent(&paired, task, &scope)
            .await
            .is_err()
    );
    let phone_task = submit(&engine, 2, paired).await;
    let daemon_task = submit(
        &engine,
        3,
        identity().daemon_origin(std::slice::from_ref(identity().owner())),
    )
    .await;
    for invalid in [phone_task, daemon_task, TaskId::from_u128(999)] {
        assert_eq!(
            engine.check_peer_parent(&origin(), invalid, &scope).await,
            Err(PeerError::Denied(Denial::InvalidOrigin))
        );
    }
    let outcome = engine
        .bot_command(CHIEF, command(4), origin(), BotCommand::CancelTask { task })
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Accepted { .. }));
    assert!(
        engine
            .check_peer_parent(&origin(), task, &scope)
            .await
            .is_err()
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn current_bot_and_actor_bindings_are_required_for_an_open_parent() {
    let root = tempfile::tempdir().unwrap();
    let env = Env::new(root.path());
    let bots = configured(root.path());
    let engine = start(&env, bots.clone()).await;
    let task = submit(&engine, 1, origin()).await;
    let scope = scope();
    let mut other = scope.clone();
    other.person.address = Address::new("other", identity().daemon()).unwrap();
    let mut renamed = scope.clone();
    renamed.bots[0].address = Address::new("other", identity().daemon()).unwrap();
    let mut replaced = scope.clone();
    replaced.bots[0].principal.subject = Subject::Bot(BotId::from_u128(11));
    let mut forwarded = scope.clone();
    forwarded.bots.push(Actor {
        principal: replaced.bots[0].principal,
        address: renamed.bots[0].address.clone(),
    });
    let mut wrong_issuer = scope.clone();
    wrong_issuer.bots[0].principal.issuer = Uuid::from_u128(9);
    for invalid in [other, renamed, replaced, forwarded, wrong_issuer] {
        assert!(
            engine
                .check_peer_parent(&origin(), task, &invalid)
                .await
                .is_err()
        );
    }
    let mut disabled = bots.clone();
    disabled.max_hops = Hops::ZERO;
    let mut broken = bots.clone();
    broken.broken.push(broken.declared.pop().unwrap().name);
    let mut internal = bots;
    internal.declared[0].contact = ContactMode::Internal;
    for settings in [disabled, broken, internal, BotsConfig::default()] {
        assert!(engine.set_bots(settings).await.is_empty());
        assert!(
            engine
                .check_peer_parent(&origin(), task, &scope)
                .await
                .is_err()
        );
    }
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_submission_attribution_never_defaults_to_the_owner() {
    let root = tempfile::tempdir().unwrap();
    let env = Env::new(root.path());
    let engine = start(&env, configured(root.path())).await;
    let db = env.session();
    db.execute(
        "CREATE FUNCTION legacy_task() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             IF NEW.type = 'task_submitted' THEN NEW.origin := NULL; END IF;
             RETURN NEW;
         END $$;",
    );
    db.execute("CREATE TRIGGER old_writer BEFORE INSERT ON events FOR EACH ROW EXECUTE FUNCTION legacy_task()");
    let task = submit(&engine, 1, origin()).await;
    assert_eq!(
        engine.check_peer_parent(&origin(), task, &scope()).await,
        Err(PeerError::Denied(Denial::InvalidOrigin))
    );
    engine.shutdown().await;
}
