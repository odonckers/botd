use std::collections::BTreeMap;

use super::*;

fn priming(refs: &[&str]) -> Priming {
    Priming {
        decision_id: "d".to_owned(),
        refs: refs.iter().map(|r| (*r).to_owned()).collect(),
    }
}

const STANDING: u128 = 0x77;

/// A bot that was told `facts` in turn, and its standing thread.
fn bot_after(facts: &[BotEngineCommand]) -> (BotStream, ThreadId) {
    let standing = ThreadId::from_u128(STANDING);
    let mut state = BotStream::new(BotId::from_u128(0xb0));
    let declare = BotEngineCommand::Declare {
        name: BotName::new("chief").unwrap(),
        description: String::new(),
        standing,
        spec: ThreadSpec {
            project: ProjectId::from_u128(1),
            title: "chief".to_owned(),
            profile: ProfileId("fake".to_owned()),
            model: ModelSelection {
                model: botd_domain::ModelId("m".to_owned()),
                options: BTreeMap::new(),
            },
            permission_mode: PermissionMode::Auto,
            tools: Tools::all(),
            origin: ThreadOrigin::default(),
            ..ThreadSpec::for_test()
        },
    };
    for fact in std::iter::once(&declare).chain(facts) {
        for event in state.decide(fact).unwrap() {
            state.apply(&event, botd_domain::Timestamp(1)).unwrap();
        }
    }
    (state, standing)
}

/// A bot with `tasks` working tasks, each titled at the longest, and the
/// notice its new standing thread reads.
fn restart_notice(tasks: u128) -> (String, usize) {
    let mut facts = Vec::new();
    for n in 0..tasks {
        let task = botd_domain::TaskId::from_u128(0x1000 + n);
        facts.push(BotEngineCommand::SubmitTask {
            after: Vec::new(),
            task,
            title: "t".repeat(botd_domain::TITLE_LIMIT),
            brief: "go".to_owned(),
            project: None,
        });
        facts.push(BotEngineCommand::StartTask { task });
    }
    let (state, standing) = bot_after(&facts);
    let text = creation(&state, standing, &Directory::empty())
        .unwrap()
        .into_iter()
        .find_map(|c| match c {
            EngineCommand::QueueInbox {
                source: InboxSource::Restart,
                text,
                ..
            } => Some(text),
            _ => None,
        })
        .unwrap();
    let listed = text.matches("\n- ").count();
    (text, listed)
}

/// A task another bot handed over, `hops` steps into its chain, that this
/// bot has taken up or not.
fn received(n: u128, hops: u32, taken: bool) -> Vec<BotEngineCommand> {
    let task = botd_domain::TaskId::from_u128(0x2000 + n);
    let mut facts = vec![BotEngineCommand::ReceiveTask {
        task,
        handed_from: botd_domain::HandedFrom {
            bot: BotId::from_u128(0xa1),
            chain: vec![BotId::from_u128(0xa1)],
        },
        title: format!("received {n}"),
        brief: "go".to_owned(),
        hops: botd_domain::Hops::new(hops),
    }];
    if taken {
        facts.push(BotEngineCommand::StartTask { task });
    }
    facts
}

#[test]
fn a_restarted_thread_reads_the_work_under_way_at_the_hops_that_led_to_it() {
    let facts = [
        received(1, 2, true),
        received(2, 4, true),
        received(3, 5, false),
    ]
    .concat();
    let (state, standing) = bot_after(&facts);
    let hops: Vec<_> = creation(&state, standing, &Directory::empty())
        .unwrap()
        .into_iter()
        .filter_map(|c| match c {
            EngineCommand::QueueInbox { source, hops, .. } => Some((source, hops)),
            _ => None,
        })
        .collect();
    // The notice counts the deepest work it tells of, and the task not yet
    // read comes in at its own count.
    assert!(
        hops.contains(&(InboxSource::Restart, botd_domain::Hops::new(4))),
        "{hops:?}"
    );
    assert!(
        hops.iter().any(|(source, hops)| {
            matches!(source, InboxSource::Task { .. }) && *hops == botd_domain::Hops::new(5)
        }),
        "{hops:?}"
    );
}

#[test]
fn a_task_read_again_by_a_new_thread_still_says_who_handed_it_over() {
    let (state, standing) = bot_after(&received(1, 2, false));
    let commands = creation(&state, standing, &Directory::empty()).unwrap();
    let text = commands
        .into_iter()
        .find_map(|c| match c {
            EngineCommand::QueueInbox {
                source: InboxSource::Task { .. },
                text,
                ..
            } => Some(text),
            _ => None,
        })
        .unwrap();
    // The bot's file is gone from the directory, but the hand-over is not.
    assert!(
        text.starts_with("Handed to you by another bot (step 2 of "),
        "{text}"
    );
}

#[test]
fn a_restart_notice_lists_what_an_inbox_item_holds_and_counts_the_rest() {
    let (all, listed) = restart_notice(3);
    assert_eq!(listed, 3);
    assert!(!all.contains("more are open"), "{all}");

    let (some, listed) = restart_notice(400);
    assert!(listed > 3 && listed < 400, "{listed}");
    assert!(some.chars().count() <= botd_domain::INBOX_LIMIT);
    assert!(
        some.contains(&format!("{} more are open", 400 - listed)),
        "{some}"
    );
    assert!(some.ends_with("Report on each, and carry on."));
}

#[test]
fn a_reply_cites_only_refs_the_priming_offered() {
    let reply = "Done. Memories used: 0193a1b2, deadbeef";
    assert_eq!(cited(reply, Some(&priming(&["0193a1b2"]))), ["0193a1b2"]);
    assert_eq!(
        cited("No citation.", Some(&priming(&["0193a1b2"]))),
        Vec::<String>::new()
    );
}

#[test]
fn a_mention_in_prose_or_an_earlier_line_is_not_a_citation() {
    let offered = priming(&["0193a1b2"]);
    for text in [
        "Memories used: 0193a1b2\nThat was an example.",
        "> Memories used: 0193a1b2",
        "Do not write Memories used: 0193a1b2",
        "Example: `Memories used: 0193a1b2`",
        "Memories used: 0193a1b2 was not relevant",
        "Memories used: 0193a1b2,",
        "Memories used: 0193a1b2,,0193a1b2",
        "Memories used: 0193a1b2/other",
        "Memories used: 0193a1b2\nMemories used: 12345678",
    ] {
        assert!(cited(text, Some(&offered)).is_empty(), "{text}");
    }
}

#[test]
fn a_final_list_matches_whole_refs_in_first_use_order() {
    let offered = priming(&["0193a1b2", "0193a1b304", "0193a1b305"]);
    let text = "Answer.\r\nMemories used: 0193a1b305, 0193a1b3 0193a1b2, 0193a1b305.\r\n \n";
    assert_eq!(cited(text, Some(&offered)), ["0193a1b305", "0193a1b2"]);
    assert_eq!(
        cited("Done. Memories used: 0193a1b304", Some(&offered)),
        ["0193a1b304"]
    );
}

#[test]
fn a_turn_that_was_not_primed_cites_nothing() {
    assert_eq!(
        cited("Done. Memories used: 0193a1b2", None),
        Vec::<String>::new()
    );
}

#[test]
fn an_episode_fits_what_the_memory_protocol_takes() {
    let long = "x".repeat(50_000);
    let content = episode(&long, &long);
    assert_eq!(content.chars().count(), MEMORY_LIMIT);
    assert!(content.starts_with("Event: "));
    assert!(content.contains("\n\nReply: "));
    // A short event leaves the reply the rest.
    let short = episode("hi", &long);
    assert_eq!(short.chars().count(), MEMORY_LIMIT);
    // What fits is kept whole.
    assert_eq!(episode("hi", "yo"), "Event: hi\n\nReply: yo");
}

#[test]
fn replacing_a_standing_thread_does_not_import_a_peer_task_as_local_work() {
    let submit = |id| BotEngineCommand::SubmitTask {
        task: botd_domain::TaskId::from_u128(id),
        title: "Review".into(),
        brief: format!("work {id}"),
        project: None,
        after: Vec::new(),
    };
    let (mut state, standing) = bot_after(&[submit(1), submit(2)]);
    state
        .bind_peer_task(
            botd_domain::TaskId::from_u128(2),
            botd_domain::CommandId::from_u128(3),
            botd_domain::Hops::new(2),
        )
        .unwrap();
    let commands = creation(&state, standing, &Directory::empty()).unwrap();
    assert_eq!(commands.len(), 2);
    assert!(matches!(&commands[1], EngineCommand::QueueInbox {
        source: InboxSource::Task {task}, ..
    } if *task == botd_domain::TaskId::from_u128(1)));
}

#[test]
fn peer_descendants_stay_restricted_and_removal_closes_the_entire_tree() {
    use botd_domain::{BotEvent, CommandId, Hops, TaskId, Timestamp};
    let task = TaskId::from_u128(1);
    let child = TaskId::from_u128(2);
    let (mut state, _) = bot_after(&[BotEngineCommand::SubmitTask {
        task,
        title: "Review".into(),
        brief: "Read".into(),
        project: None,
        after: vec![],
    }]);
    let command = CommandId::from_u128(3);
    state.bind_peer_task(task, command, Hops::new(2)).unwrap();
    state
        .apply(
            &BotEvent::SubtaskCreated {
                task: child,
                parent: task,
                title: "Part".into(),
                brief: "Check".into(),
            },
            Timestamp(2),
        )
        .unwrap();
    let bot = state.bot().unwrap();
    assert!(bot.local_task(child).is_none());
    assert_eq!(bot.task(child).unwrap().peer_command(), Some(command));
    assert_eq!(bot.task(child).unwrap().hops(), Hops::new(2));
    for event in state.decide(&BotEngineCommand::Remove).unwrap() {
        state.apply(&event, Timestamp(3)).unwrap();
    }
    state.apply(&BotEvent::BotRevived, Timestamp(4)).unwrap();
    for id in [task, child] {
        assert!(!state.bot().unwrap().task(id).unwrap().phase().is_open());
    }
}
