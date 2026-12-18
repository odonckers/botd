//! A bot keeps its identity across renames, removals and new standing threads.

mod support;

use botd_domain::{
    BotEngineCommand, BotEvent, BotId, BotStream, ProviderInstanceId, Rejection, ThreadId,
    Timestamp,
};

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

fn register(name: &str) -> BotEngineCommand {
    BotEngineCommand::Register {
        name: name.parse().unwrap(),
    }
}

fn standing(n: u128) -> BotEngineCommand {
    BotEngineCommand::OpenStanding {
        thread: ThreadId::from_u128(n),
        provider: ProviderInstanceId("claude".to_owned()),
    }
}

#[test]
fn a_bot_must_be_registered_first() {
    let mut bot = BotStream::new(BOT);
    assert_eq!(run(&mut bot, &standing(1)), Err(Rejection::NotCreated));
    assert_eq!(
        run(&mut bot, &BotEngineCommand::Remove),
        Err(Rejection::NotCreated)
    );
}

#[test]
fn registering_again_changes_nothing_and_a_new_name_renames() {
    let mut bot = BotStream::new(BOT);
    assert_eq!(run(&mut bot, &register("chief")).unwrap().len(), 1);
    assert_eq!(run(&mut bot, &register("chief")).unwrap(), Vec::new());
    assert_eq!(
        run(&mut bot, &register("boss")).unwrap(),
        vec![BotEvent::BotRenamed {
            name: "boss".parse().unwrap()
        }]
    );
    assert_eq!(bot.bot().unwrap().name().as_str(), "boss");
}

#[test]
fn a_standing_thread_replaces_the_last_and_counts_generations() {
    let mut bot = BotStream::new(BOT);
    run(&mut bot, &register("chief")).unwrap();
    assert_eq!(run(&mut bot, &standing(1)).unwrap().len(), 1);
    assert_eq!(run(&mut bot, &standing(1)).unwrap(), Vec::new());
    assert_eq!(run(&mut bot, &standing(2)).unwrap().len(), 1);
    let state = bot.bot().unwrap();
    assert_eq!(state.generation(), 2);
    assert_eq!(state.standing().unwrap().thread, ThreadId::from_u128(2));
}

#[test]
fn a_removed_bot_keeps_its_thread_and_comes_back_with_it() {
    let mut bot = BotStream::new(BOT);
    run(&mut bot, &register("chief")).unwrap();
    run(&mut bot, &standing(1)).unwrap();
    run(&mut bot, &BotEngineCommand::Remove).unwrap();
    assert!(bot.bot().unwrap().is_removed());
    assert_eq!(run(&mut bot, &standing(2)), Err(Rejection::Removed));
    assert_eq!(
        run(&mut bot, &register("chief")).unwrap(),
        vec![BotEvent::BotRevived]
    );
    let state = bot.bot().unwrap();
    assert!(!state.is_removed());
    assert_eq!(state.standing().unwrap().thread, ThreadId::from_u128(1));
}
