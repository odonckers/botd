//! A bot that changes botd's settings, its own file or another bot's file
//! with `botd`: what its `[access]` allows, what waits for the person, what is
//! never allowed, and what the log keeps.

mod support;

use botd_domain::{ConfigChange, ConfigFile, ConfigOutcome, DecisionId};
use botd_engine::ToolError;
use serde_json::json;
use support::Env;
use support::configure::{bot, bot_file, config_dir, configure, set, settings, team};
use support::standing::{id_in, open_decisions, refused};
use support::team::{answer, steps};

#[test]
fn fake_harness() {
    support::fake_harness();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_with_configure_changes_a_setting_and_the_log_keeps_the_diff() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\nconfigure = [\"settings\"]\n", "", ""],
    )
    .await;

    let done = configure(&engine, alice, set(&settings(), "schedule.missed", "skip"))
        .await
        .unwrap();
    let outcome: ConfigOutcome = serde_json::from_value(done).unwrap();
    let ConfigOutcome::Changed { diff } = outcome else {
        panic!("not changed: {outcome:?}");
    };
    assert!(diff.contains("+missed = \"skip\""), "{diff}");
    let written = std::fs::read_to_string(config_dir(dir.path()).join("config.toml")).unwrap();
    assert!(written.contains("missed = \"skip\""), "{written}");

    let logged = steps(&engine, &env, "config.changed").await;
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].contains("schedule.missed"), "{logged:?}");

    // The same call again changes nothing and logs nothing more.
    let again = configure(&engine, alice, set(&settings(), "schedule.missed", "skip"))
        .await
        .unwrap();
    assert_eq!(again["result"], "unchanged");
    assert_eq!(steps(&engine, &env, "config.changed").await.len(), 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_without_configure_is_refused_and_the_refusal_is_logged() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, bob, _]) = team(
        &env,
        dir.path(),
        ["[access]\nconfigure = [\"settings\"]\n", "", ""],
    )
    .await;

    let refusal = configure(&engine, bob, set(&settings(), "schedule.missed", "skip")).await;
    assert!(refused(&refusal, "configure"), "{refusal:?}");
    // Alice may change settings, and still not another bot's file.
    let other = configure(&engine, alice, set(&bot("bob"), "description", "hi")).await;
    assert!(refused(&other, "configure"), "{other:?}");
    assert!(!config_dir(dir.path()).join("config.toml").exists());
    assert_eq!(steps(&engine, &env, "config.changed").await.len(), 0);
    assert_eq!(steps(&engine, &env, "bot.access_refused").await.len(), 2);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_to_access_waits_for_the_person_and_is_made_once_said_yes_to() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        [
            "[access]\nconfigure = [\"bob\"]\ntalk_to = [\"bob\", \"carol\"]\n",
            "",
            "",
        ],
    )
    .await;
    let before = bot_file(dir.path(), "bob");

    let waiting = configure(
        &engine,
        alice,
        set(&bot("bob"), "access.talk_to", "[\"carol\"]"),
    )
    .await
    .unwrap();
    assert_eq!(waiting["result"], "waiting", "{waiting}");
    assert_eq!(
        bot_file(dir.path(), "bob"),
        before,
        "nothing is written yet"
    );
    let open = open_decisions(&engine, alice).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(
        open[0].kind().gate().map(|g| g.tool.name()),
        Some("configure")
    );
    assert!(
        open[0].question().contains("access.talk_to"),
        "{}",
        open[0].question()
    );

    let decision: DecisionId = id_in(&waiting, "decision");
    answer(&engine, alice, 70, decision, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    assert!(
        bot_file(dir.path(), "bob").contains("talk_to"),
        "{}",
        bot_file(dir.path(), "bob")
    );
    assert_eq!(steps(&engine, &env, "config.changed").await.len(), 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_never_widens_access_beyond_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\nconfigure = [\"bob\", \"self\"]\n", "", ""],
    )
    .await;
    let before = bot_file(dir.path(), "bob");

    for (file, key, value) in [
        (bot("bob"), "access.create_bots", "yes"),
        (bot("bob"), "access.configure", "[\"all\"]"),
        (bot("bob"), "access.talk_to", "[\"carol\"]"),
        (bot("alice"), "access.create_bots", "yes"),
    ] {
        let result = configure(&engine, alice, set(&file, key, value)).await;
        assert!(
            matches!(result, Err(ToolError::Refused(_))),
            "{key}: {result:?}"
        );
    }
    assert_eq!(bot_file(dir.path(), "bob"), before);
    assert_eq!(open_decisions(&engine, alice).await.len(), 0);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_soul_follows_the_policy_of_the_bot_whose_soul_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let souls = |policy: &str| format!("[access]\nconfigure = [\"self\"]\nsoul = \"{policy}\"\n");
    let (engine, [alice, bob, carol]) = team(
        &env,
        dir.path(),
        [&souls("tell"), &souls("ask"), &souls("locked")],
    )
    .await;
    let write = |name: &str| json!({"change": "soul", "bot": name, "text": "Be brief.\n"});
    let soul = |name: &str| {
        config_dir(dir.path())
            .join("bots")
            .join(format!("{name}.soul.md"))
    };

    // `tell` writes at once.
    configure(&engine, alice, write("alice")).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(soul("alice")).unwrap(),
        "Be brief.\n"
    );
    // `ask` waits for the person.
    let waiting = configure(&engine, bob, write("bob")).await.unwrap();
    assert_eq!(waiting["result"], "waiting");
    assert!(!soul("bob").exists());
    // `locked` is the person's alone.
    let locked = configure(&engine, carol, write("carol")).await;
    assert!(matches!(locked, Err(ToolError::Refused(_))), "{locked:?}");
    assert!(!soul("carol").exists());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_is_no_valid_setting_is_refused_whole() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\nconfigure = [\"settings\"]\n", "", ""],
    )
    .await;
    for (key, value) in [("schedule.mised", "skip"), ("schedule.missed", "maybe")] {
        let result = configure(&engine, alice, set(&settings(), key, value)).await;
        assert!(result.is_err(), "{key}: {result:?}");
    }
    assert!(!config_dir(dir.path()).join("config.toml").exists());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_changes_what_an_agent_may_not() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = team(&env, dir.path(), ["", "", ""]).await;
    let change = ConfigChange::Set {
        file: ConfigFile::Bot {
            name: botd_domain::BotName::new("bob").unwrap(),
        },
        key: "access.create_bots".to_owned(),
        value: "yes".to_owned(),
    };
    let done = engine
        .configure_as_person(botd_store::testing::origin(), change)
        .await
        .unwrap();
    assert!(matches!(done, ConfigOutcome::Changed { .. }), "{done:?}");
    assert!(bot_file(dir.path(), "bob").contains("create_bots"));
    assert_eq!(steps(&engine, &env, "config.changed").await.len(), 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_owner_can_offer_a_contact() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\nconfigure = ['bob']\n", "", ""],
    )
    .await;
    let before = bot_file(dir.path(), "bob");
    let tried = configure(&engine, alice, set(&bot("bob"), "contact", "public")).await;
    assert!(matches!(tried, Err(ToolError::Refused(_))), "{tried:?}");
    assert_eq!(bot_file(dir.path(), "bob"), before);
    let change = ConfigChange::Set {
        file: ConfigFile::Bot {
            name: botd_domain::BotName::new("bob").unwrap(),
        },
        key: "contact".to_owned(),
        value: "public".to_owned(),
    };
    let done = engine
        .configure_as_person(botd_store::testing::origin(), change)
        .await
        .unwrap();
    assert!(matches!(done, ConfigOutcome::Changed { .. }));
    assert!(bot_file(dir.path(), "bob").contains("public"));
    engine.shutdown().await;
}
