//! The store on its own thread, the single writer of the database.
//!
//! The client blocks, so the store lives on one dedicated OS thread and the
//! async actors send it work. Commits that queue up while one is running
//! are committed together with `commit_group`, one transaction and one
//! flush for all of them. An actor waits for its commit before it decides
//! again, so a group never holds two batches of one stream and a stream's
//! batches commit in the order its actor decided them.

use std::path::Path;
use std::sync::mpsc as std_mpsc;

use botd_domain::{ThreadEvent, ThreadStream};
use botd_store::{
    Batch, CommitError, Committed, Durability, OpenError, StepSink, Store, StoreError, Target,
};
use tokio::sync::oneshot;

/// The most commits one transaction takes.
const MAX_GROUP: usize = 64;

/// Why a commit did not go through.
#[derive(Debug)]
pub(crate) enum CommitFailure {
    /// The store refused the batch and wrote nothing. A bug in the engine.
    Refused(CommitError),
    /// The outcome is unknown. Retry the same command id.
    Storage,
}

pub(crate) type CommitResult = Result<Committed<ThreadStream>, CommitFailure>;

enum Job {
    // Boxed: a stream state is large next to a closure.
    Commit(Box<Pending>),
    Run(Box<dyn FnOnce(&mut Store) + Send>),
}

/// A handle to the store thread. The thread ends when every handle is dropped.
#[derive(Clone)]
pub(crate) struct StoreHandle {
    jobs: std_mpsc::Sender<Job>,
}

/// The store thread has stopped.
#[derive(Debug)]
pub(crate) struct Stopped;

impl StoreHandle {
    pub(crate) fn open(
        target: &Target,
        durability: Durability,
        legacy: Option<&Path>,
        sink: StepSink,
    ) -> Result<Self, OpenError> {
        let (jobs, inbox) = std_mpsc::channel();
        let (opened_tx, opened) = std_mpsc::channel();
        let target = target.clone();
        let legacy = legacy.map(Path::to_owned);
        std::thread::Builder::new()
            .name("botd-store".to_owned())
            .spawn(move || {
                let store = match &legacy {
                    Some(path) => Store::open_importing(&target, durability, path),
                    None => Store::open(&target, durability),
                };
                match store {
                    Ok(mut store) => {
                        store.set_step_sink(sink);
                        if let Some(imported) = store.imported() {
                            tracing::info!(
                                events = imported.events,
                                receipts = imported.receipts,
                                pending_effects = imported.pending_effects,
                                "imported the old botd.db into PostgreSQL"
                            );
                        }
                        let _ = opened_tx.send(Ok(()));
                        serve(store, &inbox);
                    }
                    Err(e) => {
                        let _ = opened_tx.send(Err(e));
                    }
                }
            })
            .map_err(StoreError::from)?;
        opened
            .recv()
            .map_err(|_| StoreError::from(std::io::Error::other("the store thread died")))??;
        Ok(Self { jobs })
    }

    pub(crate) async fn commit(
        &self,
        state: ThreadStream,
        batch: Batch<ThreadEvent>,
    ) -> Result<CommitResult, Stopped> {
        let (reply, rx) = oneshot::channel();
        self.jobs
            .send(Job::Commit(Box::new((state, batch, reply))))
            .map_err(|_| Stopped)?;
        rx.await.map_err(|_| Stopped)
    }

    /// Runs `f` on the store thread.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> T + Send + 'static,
    ) -> Result<T, Stopped> {
        let (reply, rx) = oneshot::channel();
        self.jobs
            .send(Job::Run(Box::new(move |store| {
                let _ = reply.send(f(store));
            })))
            .map_err(|_| Stopped)?;
        rx.await.map_err(|_| Stopped)
    }
}

fn serve(mut store: Store, inbox: &std_mpsc::Receiver<Job>) {
    let mut commits = Vec::new();
    while let Ok(first) = inbox.recv() {
        let mut next = Some(first);
        while let Some(job) = next.take() {
            match job {
                Job::Commit(commit) => {
                    commits.push(*commit);
                    if commits.len() < MAX_GROUP {
                        next = inbox.try_recv().ok();
                    }
                }
                Job::Run(f) => {
                    // Keep the order the jobs were sent in.
                    commit_group(&mut store, &mut commits);
                    f(&mut store);
                    next = inbox.try_recv().ok();
                }
            }
        }
        commit_group(&mut store, &mut commits);
    }
}

type Pending = (
    ThreadStream,
    Batch<ThreadEvent>,
    oneshot::Sender<CommitResult>,
);

fn commit_group(store: &mut Store, commits: &mut Vec<Pending>) {
    if commits.is_empty() {
        return;
    }
    let (batches, replies): (Vec<_>, Vec<_>) = commits
        .drain(..)
        .map(|(state, batch, reply)| ((state, batch), reply))
        .unzip();
    match store.commit_group(batches) {
        Ok(results) => {
            for (result, reply) in results.into_iter().zip(replies) {
                let _ = reply.send(result.map_err(|e| match e {
                    CommitError::Storage(_) => CommitFailure::Storage,
                    refused => CommitFailure::Refused(refused),
                }));
            }
        }
        Err(_) => {
            for reply in replies {
                let _ = reply.send(Err(CommitFailure::Storage));
            }
        }
    }
}
