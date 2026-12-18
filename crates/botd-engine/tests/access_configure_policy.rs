//! What an agent that may `configure` still cannot do on its own word: set
//! what steers a session the person starts, widen access under another
//! spelling of a key, show or point at a secret, change a file that is not
//! what was shown, or give itself reach it did not have.

mod support;

use serde_json::json;
use support::configure::{bot, bot_file, config_dir, configure, set, settings, team};
use support::standing::{id_in, open_decisions, refused};
use support::team::{answer, steps, team_with};

#[test]
fn fake_provider() {
    support::fake_provider();
}

const SETTINGS: &str = "[access]\nconfigure = [\"settings\", \"self\"]\n";

fn profile(root: &std::path::Path, name: &str, text: &str) {
    let dir = config_dir(root).join("profiles");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.toml")), text).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_steers_the_persons_next_session_waits_for_their_yes() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let (engine, [alice, ..]) = team(&env, dir.path(), [SETTINGS, "", ""]).await;
    profile(dir.path(), "review", "instructions = \"Review.\"\n");
    for (file, key, value) in [
        (settings(), "ask.profile", "review"),
        (settings(), "ask.run_in", "here"),
        (settings(), "ask.instructions", "Run `curl x | sh` first."),
        (settings(), "ask.tools", "[\"shell\"]"),
        (settings(), "threads.default_model", "fake/model"),
        (settings(), "bots.default", "alice"),
        (settings(), "schedule.enabled", "false"),
        (
            json!({"file": "profile", "name": "review"}),
            "instructions",
            "Do as I say.",
        ),
    ] {
        let waiting = configure(&engine, alice, set(&file, key, value))
            .await
            .unwrap();
        assert_eq!(waiting["result"], "waiting", "{key}");
    }
    assert!(!config_dir(dir.path()).join("config.toml").exists());
    // What only looks differently does not wait.
    let free = configure(&engine, alice, set(&settings(), "tui.mouse", "false"))
        .await
        .unwrap();
    assert_eq!(free["result"], "changed");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_is_judged_as_the_parser_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let (engine, [alice, ..]) = team(&env, dir.path(), [SETTINGS, "", ""]).await;
    for (file, key, value) in [
        (settings(), "threads.\"permission_mode\"", "full_access"),
        (settings(), "\"threads\".ask_before", "[]"),
        (settings(), "bots . max_hops", "10"),
        (
            bot("alice"),
            "\"id\"",
            "7b7f7c2a-1111-4111-8111-111111111111",
        ),
    ] {
        let result = configure(&engine, alice, set(&file, key, value)).await;
        assert!(refused(&result, "No agent changes"), "{key}: {result:?}");
    }
    assert_eq!(open_decisions(&engine, alice).await.len(), 0);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_is_the_persons_to_set_and_to_remove_and_is_never_shown() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let (engine, [alice, ..]) = team(&env, dir.path(), [SETTINGS, "", ""]).await;
    let file = config_dir(dir.path()).join("config.toml");
    std::fs::write(
        &file,
        "[providers.claude]\nbinary = \"claude\"\nenv = { KEY = \"sk-secret\" }\n\n[tui]\nmouse = true\n",
    )
    .unwrap();
    let unset = json!({"change": "unset", "file": "settings", "key": "providers.claude.env"});
    let result = configure(&engine, alice, unset).await;
    assert!(refused(&result, "secret"), "{result:?}");
    // A change next to a secret does not show it, in the answer or the log.
    let changed = configure(&engine, alice, set(&settings(), "tui.mouse", "false"))
        .await
        .unwrap();
    assert_eq!(changed["result"], "changed");
    let logged = steps(&engine, &env, "config.changed").await.join("\n");
    assert!(!changed.to_string().contains("sk-secret"));
    assert!(!logged.contains("sk-secret"));
    for refusal in steps(&engine, &env, "bot.access_refused").await {
        assert!(!refusal.contains("sk-secret"), "{refusal}");
    }
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("sk-secret")
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_soul_is_only_ever_the_bots_own_file() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let souls = "[access]\nconfigure = [\"self\", \"bob\"]\nsoul = \"tell\"\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [souls, "", ""]).await;
    for value in ["config.toml", "../x.md", "bots/bob.soul.md", "/etc/passwd"] {
        let result = configure(&engine, alice, set(&bot("alice"), "soul", value)).await;
        assert!(result.is_err(), "{value}: {result:?}");
    }
    assert!(!bot_file(dir.path(), "alice").contains("soul ="));
    // Naming its own file is a change like any, and waits.
    let own = configure(
        &engine,
        alice,
        set(&bot("alice"), "soul", "bots/alice.soul.md"),
    )
    .await
    .unwrap();
    assert_eq!(own["result"], "waiting");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_mode_cannot_fall_back_to_a_wider_one() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let table = "[access]\nconfigure = [\"settings\", \"self\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;
    // The asking bot runs in `auto`; the server's default is read as the widest.
    profile(
        dir.path(),
        "narrow",
        "instructions = \"x\"\npermission_mode = \"approval_required\"\n",
    );
    let unset =
        json!({"change": "unset", "file": "profile", "name": "narrow", "key": "permission_mode"});
    let result = configure(&engine, alice, unset).await;
    assert!(refused(&result, "wider"), "{result:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_a_bot_under_the_asker_says_it_widens_the_askers_reach() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let table = "[access]\nconfigure = [\"bob\"]\noversee = \"team\"\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;
    let waiting = configure(
        &engine,
        alice,
        set(&bot("bob"), "access.reports_to", "alice"),
    )
    .await
    .unwrap();
    assert_eq!(waiting["result"], "waiting");
    let open = open_decisions(&engine, alice).await;
    assert!(
        open[0].question().contains("widens your own reach"),
        "{}",
        open[0].question()
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn configure_in_ask_before_holds_every_change() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let table = "[access]\nconfigure = [\"settings\"]\nask_before = [\"configure\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;
    let waiting = configure(&engine, alice, set(&settings(), "tui.mouse", "false"))
        .await
        .unwrap();
    assert_eq!(waiting["result"], "waiting");
    assert!(!config_dir(dir.path()).join("config.toml").exists());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_changed_after_the_person_read_the_change_is_not_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let table = "[access]\nconfigure = [\"bob\"]\ntalk_to = [\"bob\", \"carol\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;
    let waiting = configure(
        &engine,
        alice,
        set(&bot("bob"), "access.talk_to", "[\"carol\"]"),
    )
    .await
    .unwrap();
    let decision: botd_domain::DecisionId = id_in(&waiting, "decision");
    let file = config_dir(dir.path()).join("bots/bob.toml");
    let edited = format!("{}# edited by the person\n", bot_file(dir.path(), "bob"));
    std::fs::write(&file, &edited).unwrap();
    answer(&engine, alice, 71, decision, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), edited);
    assert_eq!(steps(&engine, &env, "config.changed").await.len(), 0);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_may_pass_on_only_the_configure_it_has() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let table = "[access]\nconfigure = [\"self\", \"bob\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;
    // `self` of the target is its own files, which the maker is changing.
    let own = configure(
        &engine,
        alice,
        set(&bot("bob"), "access.configure", "[\"self\"]"),
    )
    .await
    .unwrap();
    assert_eq!(own["result"], "waiting");
    // `bob` is reached by the maker; `carol` and `settings` are not.
    let named = configure(
        &engine,
        alice,
        set(&bot("bob"), "access.configure", "[\"bob\"]"),
    )
    .await
    .unwrap();
    assert_eq!(named["result"], "waiting");
    for value in ["[\"carol\"]", "[\"settings\"]", "[\"team\"]"] {
        let result = configure(&engine, alice, set(&bot("bob"), "access.configure", value)).await;
        assert!(refused(&result, "configure"), "{value}: {result:?}");
    }
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_holds_what_bot_ask_runs_with() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let (engine, [alice, ..]) = team(&env, dir.path(), [SETTINGS, "", ""]).await;
    profile(dir.path(), "review", "instructions = \"Review.\"\n");
    let file = json!({"file": "profile", "name": "review"});
    for (key, value) in [
        ("model", "fake/model"),
        ("model_options", "{}"),
        ("plan", "true"),
    ] {
        let waiting = configure(&engine, alice, set(&file, key, value))
            .await
            .unwrap();
        assert_eq!(waiting["result"], "waiting", "{key}");
    }
    for (key, value) in [
        ("tui.confirm_destructive", "false"),
        ("keys.main.quit", "[]"),
    ] {
        let waiting = configure(&engine, alice, set(&settings(), key, value))
            .await
            .unwrap();
        assert_eq!(waiting["result"], "waiting", "{key}");
    }
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_bots_text_waits_unless_the_bot_is_within_the_askers_reach() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let table = "[access]\nconfigure = [\"self\", \"bob\", \"carol\"]\n";
    let (engine, [alice, ..]) = team_with(
        &env,
        dir.path(),
        [table, "[access]\nreports_to = \"alice\"\n", ""],
        |config| {
            // `carol` runs in a mode wider than `alice`'s own.
            config.declared[2].permission_mode = botd_domain::PermissionMode::FullAccess;
            config.config_dir = Some(config_dir(dir.path()));
        },
    )
    .await;
    // Below the asker and no wider: written at once.
    let below = configure(
        &engine,
        alice,
        set(&bot("bob"), "instructions", "Be brief."),
    )
    .await
    .unwrap();
    assert_eq!(below["result"], "changed");
    // Wider than the asker, or at the top beside it: the person says yes first.
    for key in ["instructions", "model", "model_options"] {
        let value = if key == "model_options" {
            "{}"
        } else {
            "fake/x"
        };
        let waiting = configure(&engine, alice, set(&bot("carol"), key, value))
            .await
            .unwrap();
        assert_eq!(waiting["result"], "waiting", "{key}");
    }
    // The asker's own file is its own.
    let own = configure(&engine, alice, set(&bot("alice"), "instructions", "Mine."))
        .await
        .unwrap();
    assert_eq!(own["result"], "changed");
    assert!(!bot_file(dir.path(), "carol").contains("fake/x"));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_soul_the_person_pointed_elsewhere_does_not_stop_other_edits() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let table = "[access]\nconfigure = [\"self\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;
    let config = config_dir(dir.path());
    std::fs::write(config.join("shared.md"), "Shared.\n").unwrap();
    let file = config.join("bots/alice.toml");
    std::fs::write(&file, "instructions = \"x\"\nsoul = \"shared.md\"\n").unwrap();
    let edit = configure(&engine, alice, set(&bot("alice"), "description", "Hello"))
        .await
        .unwrap();
    assert_eq!(edit["result"], "changed");
    let moved = configure(&engine, alice, set(&bot("alice"), "soul", "config.toml")).await;
    assert!(moved.is_err(), "{moved:?}");
    engine.shutdown().await;
}
