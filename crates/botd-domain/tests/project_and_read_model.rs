mod support;

use botd_domain::{
    ApplyOutcome, CommandId, Event, Ignored, ProjectCommand, ProjectEvent, ProjectStream,
    ReadModel, RecordedEvent, Rejection, Sequence, StreamVersion, ThreadEvent, ThreadStream,
    Timestamp, TurnCheckpoint, TurnPhase,
};
use support::{PROJECT, THREAD, at, client, create, send, turn};

fn create_project() -> ProjectCommand {
    ProjectCommand::Create {
        title: "botd".to_owned(),
        root: "/home/me/botd".to_owned(),
    }
}

fn dispatch(stream: &mut ProjectStream, command: &ProjectCommand) -> Result<usize, Rejection> {
    let events = stream.decide(command)?;
    for event in &events {
        stream.apply(event, at(stream.version().next())).unwrap();
    }
    Ok(events.len())
}

#[test]
fn a_project_is_created_renamed_and_removed_and_repeats_change_nothing() {
    let mut stream = ProjectStream::new(PROJECT);
    assert_eq!(
        stream.decide(&ProjectCommand::Remove),
        Err(Rejection::NotCreated)
    );
    let rename = ProjectCommand::Rename {
        title: "botd rust".to_owned(),
    };
    for command in [create_project(), rename.clone(), ProjectCommand::Remove] {
        assert_eq!(dispatch(&mut stream, &command), Ok(1));
        assert_eq!(dispatch(&mut stream, &command), Ok(0), "{command:?} again");
    }
    let project = stream.project().unwrap();
    assert_eq!(project.title(), "botd rust");
    assert!(project.is_removed());
    assert_eq!(stream.version(), StreamVersion(3));
    assert_eq!(stream.decide(&rename), Err(Rejection::Removed));
    assert_eq!(
        stream.decide(&ProjectCommand::Create {
            title: "other".to_owned(),
            root: "/elsewhere".to_owned(),
        }),
        Err(Rejection::AlreadyExists)
    );
}

#[test]
fn a_project_starts_untrusted_and_trust_is_given_and_taken_back_once() {
    let mut stream = ProjectStream::new(PROJECT);
    assert_eq!(
        stream.decide(&ProjectCommand::Trust),
        Err(Rejection::NotCreated)
    );
    dispatch(&mut stream, &create_project()).unwrap();
    assert!(!stream.project().unwrap().is_trusted());
    assert_eq!(dispatch(&mut stream, &ProjectCommand::Untrust), Ok(0));

    assert_eq!(
        stream.decide(&ProjectCommand::Trust),
        Ok(vec![ProjectEvent::ProjectTrusted])
    );
    assert_eq!(dispatch(&mut stream, &ProjectCommand::Trust), Ok(1));
    assert_eq!(dispatch(&mut stream, &ProjectCommand::Trust), Ok(0));
    assert!(stream.project().unwrap().is_trusted());

    assert_eq!(
        stream.decide(&ProjectCommand::Untrust),
        Ok(vec![ProjectEvent::ProjectUntrusted])
    );
    assert_eq!(dispatch(&mut stream, &ProjectCommand::Untrust), Ok(1));
    assert_eq!(dispatch(&mut stream, &ProjectCommand::Untrust), Ok(0));
    assert!(!stream.project().unwrap().is_trusted());

    dispatch(&mut stream, &ProjectCommand::Remove).unwrap();
    for command in [ProjectCommand::Trust, ProjectCommand::Untrust] {
        assert_eq!(
            stream.decide(&command),
            Err(Rejection::Removed),
            "{command:?}"
        );
    }
}

fn recorded(sequence: u64, version: u64, event: Event) -> RecordedEvent {
    RecordedEvent {
        sequence: Sequence(sequence),
        version: StreamVersion(version),
        command: CommandId::from_u128(u128::from(sequence)),
        recorded_at: Timestamp(1_700_000_000_000),
        origin: None,
        event,
    }
}

#[test]
fn the_read_model_folds_streams_in_sequence_and_reports_duplicates_and_gaps() {
    let mut project = ProjectStream::new(PROJECT);
    let project_events = project.decide(&create_project()).unwrap();
    project
        .apply(&project_events[0], Timestamp(1_700_000_000_000))
        .unwrap();

    let mut thread = ThreadStream::new(THREAD);
    let created = client(&mut thread, create()).unwrap();
    let sent = client(&mut thread, send(0, 0)).unwrap();

    let log = [
        recorded(
            1,
            1,
            Event::Project {
                project: PROJECT,
                event: project_events[0].clone(),
            },
        ),
        recorded(
            2,
            1,
            Event::Thread {
                thread: THREAD,
                event: created[0].clone(),
            },
        ),
        recorded(
            3,
            2,
            Event::Thread {
                thread: THREAD,
                event: sent[0].clone(),
            },
        ),
    ];

    let mut model = ReadModel::default();
    assert_eq!(model.apply(&log[0]), ApplyOutcome::Applied);
    assert_eq!(model.apply(&log[2]), ApplyOutcome::Gap);
    assert_eq!(model.thread(THREAD), None, "a gap changes nothing");
    assert_eq!(model.apply(&log[1]), ApplyOutcome::Applied);
    assert_eq!(model.apply(&log[1]), ApplyOutcome::AlreadyApplied);
    assert_eq!(model.apply(&log[2]), ApplyOutcome::Applied);

    assert_eq!(model.sequence(), Some(Sequence(3)));
    assert_eq!(model.project(PROJECT), project.project());
    assert_eq!(model.threads().count(), 1);
    let folded = model.thread(THREAD).unwrap();
    assert_eq!(folded.turns(), thread.thread().unwrap().turns());
    assert_eq!(folded.items(), thread.thread().unwrap().items());
}

fn thread_event(sequence: u64, version: u64, at: i64, event: ThreadEvent) -> RecordedEvent {
    RecordedEvent {
        recorded_at: Timestamp(at),
        origin: None,
        ..recorded(
            sequence,
            version,
            Event::Thread {
                thread: THREAD,
                event,
            },
        )
    }
}

#[test]
fn the_read_model_reports_an_event_its_reducer_ignores_and_moves_on() {
    let mut thread = ThreadStream::new(THREAD);
    let created = client(&mut thread, create()).unwrap();
    let not_queued = ThreadEvent::TurnSettled {
        turn: turn(0),
        checkpoint: TurnCheckpoint::NotCaptured,
    };
    let renamed = ThreadEvent::ThreadRenamed {
        title: "renamed".to_owned(),
    };

    let mut model = ReadModel::default();
    assert_eq!(
        model.apply(&thread_event(1, 1, 10, created[0].clone())),
        ApplyOutcome::Applied
    );
    assert_eq!(
        model.apply(&thread_event(2, 2, 20, not_queued)),
        ApplyOutcome::Ignored(Ignored::TurnNotFound(turn(0)))
    );
    assert_eq!(
        model.apply(&thread_event(3, 3, 30, renamed)),
        ApplyOutcome::Applied,
        "the ignored event still took version 2"
    );
    assert_eq!(model.thread(THREAD).unwrap().title(), "renamed");
}

#[test]
fn a_stream_reports_an_event_that_does_not_fit_and_still_advances() {
    let mut thread = ThreadStream::new(THREAD);
    assert_eq!(
        thread.apply(
            &ThreadEvent::ThreadRenamed {
                title: "x".to_owned()
            },
            Timestamp(0)
        ),
        Err(Ignored::NotCreated)
    );
    client(&mut thread, create()).unwrap();
    client(&mut thread, send(0, 0)).unwrap();
    let before = thread.thread().cloned();
    let settled = ThreadEvent::TurnSettled {
        turn: turn(0),
        checkpoint: TurnCheckpoint::NotCaptured,
    };
    assert_eq!(
        thread.apply(&settled, Timestamp(99)),
        Err(Ignored::WrongPhase {
            turn: turn(0),
            phase: TurnPhase::Queued
        })
    );
    assert_eq!(thread.thread().cloned(), before, "nothing else changed");
    assert_eq!(thread.version(), StreamVersion(4));

    let mut project = ProjectStream::new(PROJECT);
    assert_eq!(
        project.apply(&ProjectEvent::ProjectRemoved, Timestamp(0)),
        Err(Ignored::NotCreated)
    );
}

#[test]
fn threads_and_projects_carry_when_they_were_created_and_last_changed() {
    let mut thread = ThreadStream::new(THREAD);
    let created = client(&mut thread, create()).unwrap();
    let sent = client(&mut thread, send(0, 0)).unwrap();
    let ignored = ThreadEvent::TurnRunning { turn: turn(0) };

    let mut model = ReadModel::default();
    model.apply(&RecordedEvent {
        recorded_at: Timestamp(5),
        origin: None,
        ..recorded(
            1,
            1,
            Event::Project {
                project: PROJECT,
                event: ProjectEvent::ProjectCreated {
                    title: "botd".to_owned(),
                    root: "/".to_owned(),
                },
            },
        )
    });
    model.apply(&thread_event(2, 1, 100, created[0].clone()));
    model.apply(&thread_event(3, 2, 250, sent[0].clone()));
    model.apply(&thread_event(4, 3, 400, ignored));

    assert_eq!(model.project(PROJECT).unwrap().created_at(), Timestamp(5));
    let folded = model.thread(THREAD).unwrap();
    assert_eq!(folded.created_at(), Timestamp(100));
    assert_eq!(
        folded.last_activity_at(),
        Timestamp(250),
        "an ignored event is no activity"
    );
}
