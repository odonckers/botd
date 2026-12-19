//! A bot keeps its identity across renames, removals and new standing threads.

mod support;

use botd_domain::{
    BotEngineCommand, BotEvent, BotId, BotStream, PermissionMode, ProfileId, Rejection, ThreadId,
    ThreadOrigin, ThreadSpec, Timestamp, Tools,
};
use support::{PROJECT, model};

const BOT: BotId = BotId::from_u128(0xb0);

fn run(stream: &mut BotStream, command: &BotEngineCommand) -> Result<Vec<BotEvent>, Rejection> {
    let events = stream.decide(command)?;
    for event in &events {
        stream
            .apply(event, Timestamp(1))
            .expect("a decided event fits");
    }
    Ok(events)
}

fn spec(profile: &str) -> ThreadSpec {
    ThreadSpec {
        project: PROJECT,
        title: "chief".to_owned(),
        profile: ProfileId(profile.to_owned()),
        model: model("opus"),
        permission_mode: PermissionMode::Auto,
        tools: Tools::all(),
        origin: ThreadOrigin::Session,
        ..ThreadSpec::for_test()
    }
}

/// The file declares `name` and `description`, and a thread `n` on `harness`
/// if the bot needs one.
fn declare(name: &str, description: &str, n: u128, profile: &str) -> BotEngineCommand {
    BotEngineCommand::Declare {
        name: name.parse().unwrap(),
        description: description.to_owned(),
        standing: ThreadId::from_u128(n),
        spec: spec(profile),
    }
}

#[test]
fn a_bot_must_be_declared_first() {
    let mut bot = BotStream::new(BOT);
    assert_eq!(
        run(&mut bot, &BotEngineCommand::Remove),
        Err(Rejection::NotCreated)
    );
}

#[test]
fn the_first_declaration_registers_the_bot_and_opens_its_thread() {
    let mut bot = BotStream::new(BOT);
    let events = run(&mut bot, &declare("chief", "Takes any task.", 1, "claude")).unwrap();
    assert!(matches!(
        events.as_slice(),
        [
            BotEvent::BotRegistered { .. },
            BotEvent::BotDescribed { .. },
            BotEvent::StandingThreadOpened { .. },
        ]
    ));
    let state = bot.bot().unwrap();
    assert_eq!(state.name().as_str(), "chief");
    assert_eq!(state.description(), "Takes any task.");
    assert_eq!(state.standing().unwrap().thread, ThreadId::from_u128(1));
    // Declaring the same again, even with another thread id to hand, changes nothing.
    assert_eq!(
        run(&mut bot, &declare("chief", "Takes any task.", 2, "claude")).unwrap(),
        Vec::new()
    );
}

#[test]
fn a_new_name_or_description_changes_the_bot_and_not_its_thread() {
    let mut bot = BotStream::new(BOT);
    run(&mut bot, &declare("chief", "", 1, "claude")).unwrap();
    assert_eq!(
        run(&mut bot, &declare("boss", "In charge.", 2, "claude")).unwrap(),
        vec![
            BotEvent::BotRenamed {
                name: "boss".parse().unwrap()
            },
            BotEvent::BotDescribed {
                description: "In charge.".to_owned()
            },
        ]
    );
    let state = bot.bot().unwrap();
    assert_eq!(state.name().as_str(), "boss");
    assert_eq!(state.standing().unwrap().thread, ThreadId::from_u128(1));
}

#[test]
fn a_new_harness_opens_a_new_standing_thread() {
    let mut bot = BotStream::new(BOT);
    run(&mut bot, &declare("chief", "", 1, "claude")).unwrap();
    let events = run(&mut bot, &declare("chief", "", 2, "codex")).unwrap();
    assert_eq!(events.len(), 1);
    let standing = bot.bot().unwrap().standing().unwrap();
    assert_eq!(standing.thread, ThreadId::from_u128(2));
    assert_eq!(standing.profile().0, "codex");
}

#[test]
fn a_removed_bot_keeps_its_thread_and_comes_back_with_it() {
    let mut bot = BotStream::new(BOT);
    run(&mut bot, &declare("chief", "", 1, "claude")).unwrap();
    run(&mut bot, &BotEngineCommand::Remove).unwrap();
    assert!(bot.bot().unwrap().is_removed());
    assert_eq!(
        run(&mut bot, &declare("chief", "", 2, "claude")).unwrap(),
        vec![BotEvent::BotRevived]
    );
    let state = bot.bot().unwrap();
    assert!(!state.is_removed());
    assert_eq!(state.standing().unwrap().thread, ThreadId::from_u128(1));
}
