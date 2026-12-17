//! A thread stream's serialized window folds later events as the whole
//! stream does.

mod support;

use botd_domain::{
    ClosedStatus, EngineCommand, ItemOutcome, ItemResult, ProviderContent, ThreadEvent,
    ThreadStream, TurnCheckpoint, TurnOutcome, TurnPhase,
};
use support::{THREAD, apply, client, create, engine, item, send, turn};

/// Runs queued turn `t` to settled, with one command that printed `output`.
fn run(stream: &mut ThreadStream, t: u8, output: &str) -> Vec<ThreadEvent> {
    let mut events = Vec::new();
    let mut step = |cmd| events.extend(engine(stream, cmd).unwrap());
    step(EngineCommand::StartTurn { turn: turn(t) });
    step(EngineCommand::ConfirmTurnStarted { turn: turn(t) });
    step(EngineCommand::RecordItem {
        turn: turn(t),
        item: item(100 + t),
        content: ProviderContent::Command {
            command: "ls".to_owned(),
        },
        outcome: Some(ItemOutcome {
            status: ClosedStatus::Completed,
            result: Some(ItemResult::Command {
                output: output.to_owned(),
                exit_code: Some(0),
            }),
        }),
    });
    step(EngineCommand::ReportTurnEnded {
        turn: turn(t),
        outcome: TurnOutcome::Completed,
    });
    step(EngineCommand::SettleTurn {
        turn: turn(t),
        checkpoint: TurnCheckpoint::NotCaptured,
    });
    events
}

/// Three settled turns and a fourth queued.
fn long_thread() -> ThreadStream {
    let mut stream = ThreadStream::new(THREAD);
    client(&mut stream, create()).unwrap();
    for t in 0..3 {
        client(&mut stream, send(t, t)).unwrap();
        run(&mut stream, t, &format!("output {t}"));
    }
    client(&mut stream, send(3, 3)).unwrap();
    stream
}

fn round_trip(stream: &ThreadStream) -> ThreadStream {
    serde_json::from_value(serde_json::to_value(stream).unwrap()).unwrap()
}

#[test]
fn a_window_keeps_the_latest_turns_and_every_turn_not_over() {
    let stream = long_thread();
    let window = stream.window(2);
    let turns = window.thread().unwrap().turns();
    assert_eq!(
        turns.iter().map(botd_domain::Turn::id).collect::<Vec<_>>(),
        [turn(2), turn(3)]
    );
    assert_eq!(turns[0].ordinal(), 3, "the ordinal says two came before");
    assert!(
        window
            .thread()
            .unwrap()
            .items()
            .iter()
            .all(|i| i.turn() == turn(2) || i.turn() == turn(3))
    );
    window.assert_consistent();
    assert_eq!(window.version(), stream.version());

    // The queued turn is never left out.
    let none = stream.window(0);
    assert_eq!(none.thread().unwrap().turns().len(), 1);
    assert_eq!(stream.window(9).thread().unwrap().turns().len(), 4);
}

#[test]
fn a_window_read_back_folds_later_events_as_the_whole_stream() {
    let mut whole = long_thread();
    let mut window = whole.window(2);
    let stripped = window.strip_output_bodies();
    assert_eq!(stripped, [item(102)]);
    let mut window = round_trip(&window);
    window.assert_consistent();
    let result = window.thread().unwrap().item(item(102)).unwrap().result();
    assert_eq!(
        result,
        Some(&ItemResult::Command {
            output: String::new(),
            exit_code: Some(0)
        })
    );

    // Events the whole stream takes after the window was taken: a message
    // queued behind turn 3, then both turns run.
    let mut later = client(&mut whole, send(4, 4)).unwrap();
    later.extend(run(&mut whole, 3, "output 3"));
    later.extend(run(&mut whole, 4, "output 4"));
    for event in &later {
        apply(&mut window, event);
    }
    window.assert_consistent();
    assert_eq!(window.version(), whole.version());
    let (w, all) = (window.thread().unwrap(), whole.thread().unwrap());
    assert_eq!(w.turns(), &all.turns()[2..]);
    assert_eq!(w.requests(), all.requests());
    let kept: Vec<_> = all.items().iter().filter(|i| i.id() != item(102)).collect();
    let ours: Vec<_> = w.items().iter().filter(|i| i.id() != item(102)).collect();
    assert_eq!(ours, kept[kept.len() - ours.len()..]);
    assert_eq!(w.turn(turn(4)).unwrap().ordinal(), 5);
    assert_eq!(w.turn(turn(4)).unwrap().phase(), TurnPhase::Completed);
    assert_eq!(w.title(), all.title());
    assert_eq!(w.last_activity_at(), all.last_activity_at());
}

#[test]
fn a_whole_stream_reads_back_whole() {
    let stream = long_thread();
    let back = round_trip(&stream);
    back.assert_consistent();
    let (a, b) = (stream.thread().unwrap(), back.thread().unwrap());
    assert_eq!(a.turns(), b.turns());
    assert_eq!(a.items(), b.items());
    assert_eq!(a.requests(), b.requests());
    assert_eq!(stream.version(), back.version());
    assert_eq!(
        round_trip(&ThreadStream::new(THREAD)),
        ThreadStream::new(THREAD)
    );
}
