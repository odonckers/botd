use std::collections::BTreeMap;

use super::*;

fn priming(refs: &[&str]) -> Priming {
    Priming {
        decision_id: "d".to_owned(),
        refs: refs.iter().map(|r| (*r).to_owned()).collect(),
    }
}

/// A bot with `tasks` working tasks, each titled at the longest, and the
/// notice its new standing thread reads.
fn restart_notice(tasks: u128) -> (String, usize) {
    let standing = ThreadId::from_u128(0x77);
    let mut state = BotStream::new(BotId::from_u128(0xb0));
    let declare = BotEngineCommand::Declare {
        name: BotName::new("chief").unwrap(),
        description: String::new(),
        standing,
        spec: ThreadSpec {
            project: ProjectId::from_u128(1),
            title: "chief".to_owned(),
            provider: ProviderInstanceId("fake".to_owned()),
            model: ModelSelection {
                model: botd_domain::ModelId("m".to_owned()),
                options: BTreeMap::new(),
            },
            permission_mode: PermissionMode::Auto,
            tools: Tools::all(),
            origin: ThreadOrigin::default(),
        },
    };
    let mut facts = vec![declare];
    for n in 0..tasks {
        let task = botd_domain::TaskId::from_u128(0x1000 + n);
        facts.push(BotEngineCommand::SubmitTask {
            task,
            title: "t".repeat(botd_domain::TITLE_LIMIT),
            brief: "go".to_owned(),
            project: None,
        });
        facts.push(BotEngineCommand::StartTask { task });
    }
    for fact in &facts {
        for event in state.decide(fact).unwrap() {
            state.apply(&event, botd_domain::Timestamp(1)).unwrap();
        }
    }
    let commands = creation(&state, standing, &Directory::empty()).unwrap();
    let text = commands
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
fn clipping_counts_characters_not_bytes() {
    let text = "é".repeat(10);
    assert_eq!(clip(&text, 10), text);
    assert_eq!(clip(&text, 4).chars().count(), 4);
    assert!(clip(&text, 4).ends_with('…'));
}
