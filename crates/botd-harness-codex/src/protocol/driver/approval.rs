//! One outstanding file request per isolated session. No grant survives
//! a turn, and the caller can choose only the options shown in the event.
use super::{Profile, Result, State, invalid};
use crate::transport::{Decision, FilePolicy, Incoming, Prompt};
use botd_harness::{
    HarnessEvent, ThreadDisposition,
    domain::{
        ApprovalAction, RequestAnswer, RequestDetails, RequestId, RequestOption, ThreadId, TurnId,
        TurnOutcome,
    },
    ids,
};
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

pub(super) struct FileResult {
    pub(super) id: String,
    pub(super) path: String,
    pub(super) content: Option<String>,
    pub(super) success: bool,
    pub(super) text: String,
}

pub(super) struct Pending {
    summary: String,
    #[cfg(feature = "local-codex")]
    ticket: Option<super::project::Ticket>,
    thread: ThreadId,
    turn: TurnId,
    request: RequestId,
    prompt: Prompt,
    expires: Instant,
}

impl Pending {
    pub(super) fn withdrawn(&self) -> HarnessEvent {
        HarnessEvent::RequestWithdrawn {
            thread: self.thread,
            turn: self.turn,
            request: self.request,
        }
    }

    fn opened(&self) -> HarnessEvent {
        let (action, accept) = if self.prompt.content().is_some() {
            (ApprovalAction::FileChange, "Create file")
        } else {
            (ApprovalAction::FileRead, "Read once")
        };
        HarnessEvent::RequestOpened {
            thread: self.thread,
            turn: self.turn,
            request: self.request,
            details: RequestDetails::Approval {
                action,
                summary: self.summary.clone(),
                options: [
                    ("accept", accept),
                    ("decline", "Deny"),
                    ("cancel", "Cancel turn"),
                ]
                .into_iter()
                .map(|(id, label)| RequestOption {
                    id: id.into(),
                    label: label.into(),
                    description: None,
                })
                .collect(),
            },
        }
    }
}

impl Profile {
    pub(super) fn file_policy(&self) -> Option<(FilePolicy, std::time::Duration)> {
        #[cfg(feature = "local-codex")]
        if let Some(project) = &self.routes.owner.project {
            let policy = if project.can_create {
                FilePolicy::Create
            } else {
                FilePolicy::Source
            };
            return Some((policy, std::time::Duration::from_secs(120)));
        }
        self.restriction
            .sample
            .as_ref()
            .map(|sample| (FilePolicy::Sample, sample.limit))
    }

    pub(super) async fn next_file_event(
        &mut self,
        policy: FilePolicy,
        limit: std::time::Duration,
    ) -> Result<()> {
        if let Some(pending) = &self.pending {
            if pending.expires <= Instant::now() {
                return Err(invalid());
            }
            let raw = timeout_at(pending.expires, self.transport.receive_pending())
                .await
                .map_err(|_| invalid())??;
            return self
                .routes
                .notify(&serde_json::from_str(&raw).map_err(|_| invalid())?);
        }
        let Some((native, route)) = self
            .routes
            .threads
            .iter()
            .find(|(_, r)| r.running.is_some())
        else {
            return Err(invalid());
        };
        let State::Active { turn: actual, .. } = &route.connection.state else {
            return Err(invalid());
        };
        let thread = route.id;
        let turn = route.running.ok_or_else(invalid)?;
        match self.transport.receive_file(native, actual, policy).await? {
            Incoming::Frame(raw) => {
                let frame: Value = serde_json::from_str(&raw).map_err(|_| invalid())?;
                self.routes.notify(&frame)?;
            }
            Incoming::Approval(prompt) => {
                if self.routes.expected_file.is_some() {
                    return Err(invalid());
                }
                let request =
                    ids::request(thread, turn, &format!("{}:{}", actual, prompt.call_id()));
                let summary = match policy {
                    FilePolicy::Sample => "Read the synthetic file sample".into(),
                    #[cfg(feature = "local-codex")]
                    FilePolicy::Create if prompt.content().is_some() => {
                        let content = prompt.content().ok_or_else(invalid)?;
                        let path = prompt.path();
                        let project = self.routes.owner.project.as_ref().ok_or_else(invalid)?;
                        if !super::project::proposal(path, content) || !project.vacant(path) {
                            return Err(invalid());
                        }
                        let preview = serde_json::to_string(content).map_err(|_| invalid())?;
                        format!(
                            "New file {path} ({} bytes, JSON string)\n{preview}\nCreate {path} once? Review the full text above.",
                            content.len()
                        )
                    }
                    #[cfg(feature = "local-codex")]
                    FilePolicy::Source | FilePolicy::Create => {
                        if !super::project::allowed(prompt.path()) {
                            return Err(invalid());
                        }
                        format!("Send {} from this project to Codex once?", prompt.path())
                    }
                };
                let pending = Pending {
                    summary,
                    #[cfg(feature = "local-codex")]
                    ticket: self
                        .routes
                        .owner
                        .project
                        .as_ref()
                        .filter(|_| prompt.content().is_none())
                        .and_then(|p| p.inspect(prompt.path()).ok()),
                    thread,
                    turn,
                    request,
                    prompt,
                    expires: Instant::now() + limit,
                };
                self.routes.events.push_back(pending.opened());
                self.pending = Some(pending);
            }
        }
        Ok(())
    }

    pub(super) async fn answer(
        &mut self,
        thread: ThreadId,
        id: RequestId,
        answer: RequestAnswer,
    ) -> Result<()> {
        if self.restriction.command_limit.is_some() {
            return self.answer_command(thread, id, answer).await;
        }
        let pending = self.pending.as_ref().ok_or_else(invalid)?;
        if pending.thread != thread || pending.request != id || pending.expires <= Instant::now() {
            return Err(invalid());
        }
        let RequestAnswer::Choose { option } = answer else {
            return Err(invalid());
        };
        let decision = match option.as_str() {
            "accept" => Decision::Accept,
            "decline" => Decision::Decline,
            "cancel" => return self.cancel_file(thread, pending.turn).await,
            _ => return Err(invalid()),
        };
        let sample = self.restriction.sample.as_ref();
        let pending = self.pending.take().ok_or_else(invalid)?;
        let withdrawn = pending.withdrawn();
        let call_id = pending.prompt.call_id().to_owned();
        let path = pending.prompt.path().to_owned();
        let content = pending.prompt.content().map(str::to_owned);
        let mut output = "denied".to_owned();
        let mut success = false;
        let result = self
            .transport
            .answer_file(pending.prompt, decision, |path| {
                "read failed".clone_into(&mut output);
                #[cfg(feature = "local-codex")]
                if let Some(project) = &self.routes.owner.project {
                    if let Some(body) = &content {
                        "create failed".clone_into(&mut output);
                        project.create(path, body)?;
                        "created".clone_into(&mut output);
                        success = true;
                        return Ok(output.clone());
                    }
                    let ticket = pending.ticket.ok_or(std::io::ErrorKind::PermissionDenied)?;
                    let text = project.read(path, &ticket)?;
                    // Only the CLI receives the approved contents. Keep the
                    // approval and outcome in botd without duplicating the file.
                    "Sent to Codex once".clone_into(&mut output);
                    success = true;
                    return Ok(text);
                }
                let sample = sample.ok_or(std::io::ErrorKind::PermissionDenied)?;
                let text = (sample.read)(path)?;
                output.clone_from(&text);
                success = true;
                Ok(text)
            })
            .await;
        if success && content.is_some() {
            use botd_harness::domain::{
                ClosedStatus, FileChange, FileChangeKind, HarnessContent, ItemOutcome,
            };
            self.routes.events.push_back(HarnessEvent::Item {
                thread,
                turn: pending.turn,
                item: ids::item(thread, pending.turn, &call_id),
                content: HarnessContent::FileChange {
                    files: vec![FileChange {
                        path: path.clone(),
                        change: FileChangeKind::Add,
                    }],
                },
                outcome: Some(ItemOutcome {
                    status: ClosedStatus::Completed,
                    result: None,
                }),
            });
        }
        if result.is_err() {
            self.routes.events.push_back(withdrawn);
            self.retire().await;
        } else {
            self.routes.expected_file = Some(FileResult {
                id: call_id,
                path,
                content,
                success,
                text: output,
            });
        }
        result
    }

    pub(super) async fn cancel_file(&mut self, thread: ThreadId, turn: TurnId) -> Result<()> {
        if self
            .pending
            .as_ref()
            .is_none_or(|p| p.thread != thread || p.turn != turn)
        {
            return Err(invalid());
        }
        let p = self.pending.take().ok_or_else(invalid)?;
        self.routes.events.push_back(p.withdrawn());
        self.transport.shutdown().await;
        self.routes.threads.clear();
        self.routes.events.push_back(HarnessEvent::TurnEnded {
            thread,
            turn,
            outcome: TurnOutcome::Interrupted,
            disposition: ThreadDisposition::Broken,
            prompt_dropped: false,
        });
        Ok(())
    }
}
