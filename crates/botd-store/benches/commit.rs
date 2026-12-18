//! Commit throughput. Run with `cargo bench -p botd-store --bench commit`.
//!
//! It runs on the server the tests use. The cluster a test starts for itself
//! has `fsync` off, which makes `Durability::Full` as fast as `Normal`, so
//! set `BOTD_TEST_DATABASE_URL` to a server with its defaults for numbers
//! that mean anything.
//!
//! Each configuration commits the same number of batches. Every batch is one
//! step of a real turn on one of many threads (queue, start, run, items, end,
//! settle), owing one pending effect, except where noted:
//!
//! - `single`: one batch per transaction, through `Store::commit`.
//! - `rename`: one small event per transaction (a thread rename).
//! - `batch10`: ten item events in one batch, one batch per transaction.
//! - `groupN`: N batches on N different threads per transaction, through
//!   `Store::commit_group`.
//!
//! Configurations are interleaved inside each repeat so that drift and other
//! load on the machine hit them alike. The summary gives the median and
//! range over the repeats. Every run checks that every batch committed and
//! that the log holds exactly the events it decided.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use botd_domain::{
    ClosedStatus, CommandId, EngineCommand, HarnessContent, ItemId, ItemOutcome, ItemResult,
    ModelId, ModelSelection, PermissionMode, ProfileId, ProjectId, StreamId, ThreadCommand,
    ThreadEvent, ThreadId, ThreadStream, Timestamp, TurnCheckpoint, TurnId, TurnOutcome, TurnPhase,
    UserMessage,
};
use botd_store::testing::TestDatabase;
use botd_store::{Batch, Decision, Durability, EffectKind, NewEffect, Store};

/// Batches each configuration commits per run.
const BATCHES: usize = 1024;
const REPEATS: usize = 5;
const THREADS: u128 = 64;

const SHAPES: &[Shape] = &[
    Shape::Single,
    Shape::Rename,
    Shape::Batch10,
    Shape::Group(4),
    Shape::Group(16),
    Shape::Group(64),
];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Shape {
    Single,
    Rename,
    Batch10,
    Group(usize),
}

impl Shape {
    fn name(self) -> String {
        match self {
            Self::Single => "single".to_owned(),
            Self::Rename => "rename".to_owned(),
            Self::Batch10 => "batch10".to_owned(),
            Self::Group(n) => format!("group{n}"),
        }
    }

    /// Batches per transaction.
    const fn per_transaction(self) -> usize {
        match self {
            Self::Single | Self::Rename | Self::Batch10 => 1,
            Self::Group(n) => n,
        }
    }

    const fn events_per_batch(self) -> usize {
        match self {
            Self::Batch10 => 10,
            _ => 1,
        }
    }
}

struct Bench {
    store: Store,
    threads: Vec<ThreadStream>,
    next_id: u128,
    /// Events committed by the timed batches, checked against the log.
    events: u64,
    _db: TestDatabase,
}

impl Bench {
    fn new(durability: Durability) -> Self {
        let db = TestDatabase::new();
        let mut store = Store::open(db.target(), durability).unwrap();
        let threads = (0..THREADS)
            .map(|t| {
                let state = ThreadStream::new(ThreadId::from_u128(t + 1));
                let created = state
                    .decide(&ThreadCommand::Create {
                        spec: botd_domain::ThreadSpec {
                            project: ProjectId::from_u128(2),
                            title: "bench".to_owned(),
                            profile: ProfileId("claude".to_owned()),
                            model: ModelSelection {
                                model: ModelId("opus".to_owned()),
                                options: BTreeMap::new(),
                            },
                            permission_mode: PermissionMode::ApprovalRequired,
                            tools: botd_domain::Tools::all(),
                            origin: botd_domain::ThreadOrigin::Session,
                            ..botd_domain::ThreadSpec::for_test()
                        },
                    })
                    .unwrap();
                let id = CommandId::from_u128(u128::MAX - t);
                store
                    .commit(state, batch(id, created, vec![]))
                    .unwrap()
                    .state
            })
            .collect();
        let events = high_water(&mut store);
        Self {
            store,
            threads,
            next_id: 1,
            events,
            _db: db,
        }
    }

    fn id(&mut self) -> u128 {
        self.next_id += 1;
        self.next_id
    }

    /// The next turn step of thread `t` and the effect it owes.
    fn turn_step(&mut self, t: usize) -> Batch<ThreadEvent> {
        let n = self.id();
        let state = &self.threads[t];
        let thread = state.thread().unwrap();
        let events = if let Some(turn) = thread.in_flight_turn() {
            let id = turn.id();
            let cmd = match turn.phase() {
                TurnPhase::Starting => EngineCommand::ConfirmTurnStarted { turn: id },
                TurnPhase::Running
                    if thread.items().iter().filter(|i| i.turn() == id).count() < 4 =>
                {
                    EngineCommand::RecordItem {
                        turn: id,
                        item: ItemId::from_u128(n),
                        content: HarnessContent::AssistantMessage {
                            text: "a typical paragraph of assistant output ".repeat(8),
                        },
                        outcome: Some(ItemOutcome {
                            status: ClosedStatus::Completed,
                            result: None,
                        }),
                    }
                }
                TurnPhase::Running => EngineCommand::ReportTurnEnded {
                    turn: id,
                    outcome: TurnOutcome::Completed,
                },
                _ => EngineCommand::SettleTurn {
                    turn: id,
                    checkpoint: TurnCheckpoint::Captured {
                        commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                    },
                },
            };
            state.decide_engine(&cmd).unwrap()
        } else if let Some(turn) = thread.next_queued_turn() {
            let turn = turn.id();
            state
                .decide_engine(&EngineCommand::StartTurn { turn })
                .unwrap()
        } else {
            state
                .decide(&ThreadCommand::SendMessage {
                    turn: TurnId::from_u128(n),
                    item: ItemId::from_u128(n),
                    message: UserMessage {
                        text: "please fix the failing test".to_owned(),
                        attachments: vec![],
                    },
                })
                .unwrap()
        };
        let effect = NewEffect {
            command: CommandId::from_u128(n | (1 << 100)),
            target: StreamId::Thread(state.id()),
            kind: EffectKind("harness.deliver".to_owned()),
            schema_version: 1,
            payload: serde_json::json!({ "turn": n.to_string() }),
            origin: botd_store::testing::origin(),
        };
        batch(CommandId::from_u128(n), events, vec![effect])
    }

    fn rename(&mut self, t: usize) -> Batch<ThreadEvent> {
        let n = self.id();
        let events = self.threads[t]
            .decide(&ThreadCommand::Rename {
                title: format!("title {n}"),
            })
            .unwrap();
        batch(CommandId::from_u128(n), events, vec![])
    }

    /// Ten item events in one batch, in a turn of thread `t` that is running.
    fn batch10(&mut self, t: usize) -> Batch<ThreadEvent> {
        loop {
            let phase = self.threads[t]
                .thread()
                .unwrap()
                .in_flight_turn()
                .map(botd_domain::Turn::phase);
            if phase == Some(TurnPhase::Running) {
                break;
            }
            let b = self.turn_step(t);
            self.commit_untimed(t, b);
        }
        let turn = self.threads[t]
            .thread()
            .unwrap()
            .in_flight_turn()
            .unwrap()
            .id();
        let mut scratch = self.threads[t].clone();
        let mut events = Vec::new();
        for _ in 0..10 {
            let n = self.id();
            let decided = scratch
                .decide_engine(&EngineCommand::RecordItem {
                    turn,
                    item: ItemId::from_u128(n),
                    content: HarnessContent::Command {
                        command: "cargo test".to_owned(),
                    },
                    outcome: Some(ItemOutcome {
                        status: ClosedStatus::Completed,
                        result: Some(ItemResult::Command {
                            output: "test result: ok".to_owned(),
                            exit_code: Some(0),
                        }),
                    }),
                })
                .unwrap();
            for e in &decided {
                scratch.apply(e, Timestamp(0)).unwrap();
            }
            events.extend(decided);
        }
        batch(CommandId::from_u128(self.id()), events, vec![])
    }

    fn commit_untimed(&mut self, t: usize, b: Batch<ThreadEvent>) {
        if let Decision::Accept { events, .. } = &b.decision {
            self.events += u64::try_from(events.len()).unwrap();
        }
        let state = self.take(t);
        self.threads[t] = self.store.commit(state, b).unwrap().state;
    }

    fn take(&mut self, t: usize) -> ThreadStream {
        std::mem::replace(
            &mut self.threads[t],
            ThreadStream::new(ThreadId::from_u128(0)),
        )
    }

    /// Commits one transaction of `shape` starting at thread `t`, and
    /// returns how long the commit took.
    fn transaction(&mut self, shape: Shape, t: usize) -> Duration {
        let batches: Vec<(usize, Batch<ThreadEvent>)> = (0..shape.per_transaction())
            .map(|k| {
                let t = (t + k) % self.threads.len();
                let b = match shape {
                    Shape::Rename => self.rename(t),
                    Shape::Batch10 => self.batch10(t),
                    Shape::Single | Shape::Group(_) => self.turn_step(t),
                };
                (t, b)
            })
            .collect();
        let events: usize = batches
            .iter()
            .map(|(_, b)| match &b.decision {
                Decision::Accept { events, .. } => events.len(),
                Decision::Reject(_) => 0,
            })
            .sum();
        self.events += u64::try_from(events).unwrap();
        if let Shape::Group(_) = shape {
            let (targets, group): (Vec<usize>, Vec<_>) = batches
                .into_iter()
                .map(|(t, b)| (t, (self.take(t), b)))
                .unzip();
            let started = Instant::now();
            let results = self.store.commit_group(group).unwrap();
            let took = started.elapsed();
            for (t, result) in targets.into_iter().zip(results) {
                self.threads[t] = result.expect("every grouped batch commits").state;
            }
            took
        } else {
            let (t, b) = batches.into_iter().next().unwrap();
            let state = self.take(t);
            let started = Instant::now();
            let committed = self.store.commit(state, b).unwrap();
            let took = started.elapsed();
            self.threads[t] = committed.state;
            took
        }
    }

    /// Commits `BATCHES` batches of `shape` and returns the batches per second.
    fn run(&mut self, shape: Shape) -> f64 {
        let transactions = BATCHES / shape.per_transaction();
        let mut total = Duration::ZERO;
        for k in 0..transactions {
            total += self.transaction(shape, k * shape.per_transaction());
        }
        assert_eq!(
            high_water(&mut self.store),
            self.events,
            "the log holds every decided event"
        );
        f64::from(u32::try_from(BATCHES).unwrap()) / total.as_secs_f64()
    }
}

fn batch(
    command: CommandId,
    events: Vec<ThreadEvent>,
    effects: Vec<NewEffect>,
) -> Batch<ThreadEvent> {
    Batch {
        command,
        recorded_at: Timestamp(0),
        origin: botd_store::testing::origin(),
        steps: vec![],
        decision: Decision::Accept { events, effects },
    }
}

/// The method path the lint suggests does not satisfy `read`'s higher-ranked bound.
#[allow(clippy::redundant_closure_for_method_calls)]
fn high_water(store: &mut Store) -> u64 {
    store.read(|r| r.high_water()).unwrap().unwrap().0
}

fn median_and_range(mut runs: Vec<f64>) -> (f64, f64, f64) {
    runs.sort_by(f64::total_cmp);
    (runs[runs.len() / 2], runs[0], runs[runs.len() - 1])
}

fn main() {
    if std::env::args().any(|a| a == "--test") {
        return; // `cargo test --all-targets` builds benches as tests.
    }
    // BOTD_BENCH_DURABILITY=full or normal runs one durability only.
    let only = std::env::var("BOTD_BENCH_DURABILITY").unwrap_or_default();
    let durabilities: Vec<Durability> = [Durability::Full, Durability::Normal]
        .into_iter()
        .filter(|d| only.is_empty() || format!("{d:?}").eq_ignore_ascii_case(&only))
        .collect();
    let mut runs: BTreeMap<(String, Shape), Vec<f64>> = BTreeMap::new();
    for repeat in 1..=REPEATS {
        for &durability in &durabilities {
            for &shape in SHAPES {
                let per_sec = Bench::new(durability).run(shape);
                println!(
                    "run {repeat} {durability:?} {:8} {per_sec:9.0} batches/s",
                    shape.name()
                );
                runs.entry((format!("{durability:?}"), shape))
                    .or_default()
                    .push(per_sec);
            }
        }
    }
    println!(
        "\n| durability | shape | batches/txn | events/batch | batches/s median | range | txn/s median |"
    );
    println!("|---|---|---|---|---|---|---|");
    for ((durability, shape), per_sec) in runs {
        let (median, low, high) = median_and_range(per_sec);
        let per_txn = shape.per_transaction();
        println!(
            "| {durability} | {} | {per_txn} | {} | {median:.0} | {low:.0} to {high:.0} | {:.0} |",
            shape.name(),
            shape.events_per_batch(),
            median / f64::from(u32::try_from(per_txn).unwrap()),
        );
    }
}
