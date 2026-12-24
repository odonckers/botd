//! Explicit owner actions on a confirmed assignment. No fresh submission
//! and no recovery by replaying a lost result.
use super::{Sender, dispatch::Guard, invalid};
use crate::links::outbox::ResultIntake;
use botd_domain::{Origin, TaskId};
use botd_engine::Engine;
use botd_protocol::{PeerWorkerAction, ReleasedText, ResponseBody};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpStream;

impl Sender {
    pub(super) fn check_worker(&self, task: TaskId) -> io::Result<()> {
        if self.worker_addr.is_none()
            || self.result.is_none()
            || self.confirmed()? != Some(task)
            || self.outbox.result_reservation(self.command)?.is_some()
        {
            return Err(invalid("no available worker exchange"));
        }
        self.check_restage(task)?;
        self.outbox.check_dispatch(
            &self.policy,
            &Self::attempt(&self.policy, self.command)?,
            self.result,
        )
    }

    pub(super) fn worker_review(
        &self,
        parent: TaskId,
        task: TaskId,
        action: PeerWorkerAction,
    ) -> io::Result<String> {
        let version = self
            .result
            .ok_or_else(|| invalid("missing result binding"))?;
        let addr = self
            .worker_addr
            .ok_or_else(|| invalid("missing worker address"))?;
        let kind = match action {
            PeerWorkerAction::Present => "Present confirmed work for a separate worker review",
            PeerWorkerAction::Receive => "Receive one reviewed summary for local display",
        };
        Ok(format!(
            "Parent: {parent}\nConfirmed task: {task}\nWorker endpoint: {addr}\nReceiver enrollment: {} revision {}\n{}",
            version.enrollment,
            version.revision,
            self.describe(kind, false)
        ))
    }

    pub(super) async fn exchange(
        mut self,
        engine: &Engine,
        by: &Origin,
        parent: TaskId,
        task: TaskId,
        action: PeerWorkerAction,
        guard: Box<Guard>,
    ) -> Result<ResponseBody, ()> {
        let command = self.command;
        let addr = self.worker_addr.ok_or(())?;
        guard
            .verify(&self.policy.link[0].scope, Some(parent))
            .await
            .map_err(|_| ())?;
        let (local, remote, token) = self.endpoints(Some(guard)).map_err(|_| ())?;
        let socket = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(addr))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        self.check_worker(task).map_err(|_| ())?;
        let intake = ResultIntake {
            outbox: &mut self.outbox,
            engine,
            owner: by,
            policy: Arc::new(Mutex::new(self.policy)),
        };
        match action {
            PeerWorkerAction::Present => {
                intake
                    .present_worker(command, task, socket, &local, &remote, &token)
                    .await
                    .map_err(|_| ())?;
                Ok(ResponseBody::PeerWorkerPresented {
                    parent,
                    command,
                    task,
                })
            }
            PeerWorkerAction::Receive => {
                let mut result = None;
                intake
                    .receive_once(command, socket, &local, &remote, &token, |summary| {
                        if summary.parent != parent || summary.task != task {
                            return Err(botd_engine::PeerError::Conflict);
                        }
                        result = Some(ResponseBody::PeerWorkerResult {
                            parent,
                            command,
                            task,
                            start: summary.start,
                            release: summary.release,
                            text: ReleasedText(summary.text.to_owned()),
                        });
                        Ok(())
                    })
                    .await
                    .map_err(|_| ())?;
                result.ok_or(())
            }
        }
    }
}
