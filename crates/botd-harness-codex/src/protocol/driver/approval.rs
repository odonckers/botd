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
    pub(super) name: String,
    pub(super) success: bool,
    pub(super) text: String,
}

pub(super) struct Pending {
    summary: String,
    #[cfg(feature = "local-codex")]
    ticket: Option<super::project::Ticket>,
    #[cfg(feature = "local-codex")]
    reviewed: Option<super::project::Reviewed>,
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
        let (action, accept) = if self.prompt.is_check() {
            (ApprovalAction::Command, "Check syntax")
        } else if self.prompt.is_edit() {
            (ApprovalAction::FileChange, "Replace file")
        } else if self.prompt.content().is_some() {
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
            return Some((project.policy, std::time::Duration::from_secs(120)));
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
                let request =
                    ids::request(thread, turn, &format!("{}:{}", actual, prompt.call_id()));
                let pending = self.review_file(policy, thread, turn, request, prompt, limit)?;
                self.routes.events.push_back(pending.opened());
                self.pending = Some(pending);
            }
        }
        Ok(())
    }

    fn review_file(
        &mut self,
        policy: FilePolicy,
        thread: ThreadId,
        turn: TurnId,
        request: RequestId,
        prompt: Prompt,
        limit: std::time::Duration,
    ) -> Result<Pending> {
        if self.routes.expected_file.is_some() {
            return Err(invalid());
        }
        #[cfg(feature = "local-codex")]
        let reviewed = self
            .routes
            .owner
            .project
            .as_mut()
            .and_then(|p| p.reviewed.take());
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
            FilePolicy::Edit | FilePolicy::Check if prompt.is_edit() => {
                let content = prompt.content().ok_or_else(invalid)?;
                let path = prompt.path();
                if !reviewed
                    .as_ref()
                    .is_some_and(|r| r.permits(turn, path, content))
                {
                    return Err(invalid());
                }
                let preview = serde_json::to_string(content).map_err(|_| invalid())?;
                format!(
                    "Replace entire file {path} ({} new bytes, JSON string)\n{preview}\nReplace {path} once? Review the full text above.",
                    content.len()
                )
            }
            #[cfg(feature = "local-codex")]
            FilePolicy::Check if prompt.is_check() => {
                if !super::project::checkable(prompt.path()) {
                    return Err(invalid());
                }
                format!(
                    "Check {} once with /bin/sh -n -s? Parse only. Send status only to Codex.",
                    prompt.path()
                )
            }
            #[cfg(feature = "local-codex")]
            FilePolicy::Source | FilePolicy::Create | FilePolicy::Edit | FilePolicy::Check => {
                if !super::project::allowed(prompt.path()) {
                    return Err(invalid());
                }
                format!("Send {} from this project to Codex once?", prompt.path())
            }
        };
        Ok(Pending {
            summary,
            #[cfg(feature = "local-codex")]
            reviewed: reviewed.filter(|_| prompt.is_edit()),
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
        })
    }

    fn record_write(
        &mut self,
        thread: ThreadId,
        turn: TurnId,
        call_id: &str,
        path: &str,
        edit: bool,
    ) {
        use botd_harness::domain::{
            ClosedStatus, FileChange, FileChangeKind, HarnessContent, ItemOutcome,
        };
        self.routes.events.push_back(HarnessEvent::Item {
            thread,
            turn,
            item: ids::item(thread, turn, call_id),
            content: HarnessContent::FileChange {
                files: vec![FileChange {
                    path: path.to_owned(),
                    change: if edit {
                        FileChangeKind::Modify
                    } else {
                        FileChangeKind::Add
                    },
                }],
            },
            outcome: Some(ItemOutcome {
                status: ClosedStatus::Completed,
                result: None,
            }),
        });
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
        #[cfg(feature = "local-codex")]
        if pending.prompt.is_check() {
            return self.answer_check(pending, decision).await;
        }
        let withdrawn = pending.withdrawn();
        let call_id = pending.prompt.call_id().to_owned();
        let path = pending.prompt.path().to_owned();
        let edit = pending.prompt.is_edit();
        let name = pending.prompt.tool().to_owned();
        let content = pending.prompt.content().map(str::to_owned);
        let mut output = "denied".to_owned();
        let mut success = false;
        let result = self
            .transport
            .answer_file(pending.prompt, decision, |path| {
                "read failed".clone_into(&mut output);
                #[cfg(feature = "local-codex")]
                if let Some(project) = &mut self.routes.owner.project {
                    if let Some(body) = &content {
                        if edit {
                            "edit failed".clone_into(&mut output);
                            let reviewed = pending
                                .reviewed
                                .ok_or(std::io::ErrorKind::PermissionDenied)?;
                            reviewed.replace(project, id, pending.turn, path, body)?;
                            "edited".clone_into(&mut output);
                            success = true;
                            return Ok(output.clone());
                        }
                        "create failed".clone_into(&mut output);
                        project.create(path, body)?;
                        "created".clone_into(&mut output);
                        success = true;
                        return Ok(output.clone());
                    }
                    let ticket = pending.ticket.ok_or(std::io::ErrorKind::PermissionDenied)?;
                    let text = project.read(path, &ticket)?;
                    project.remember(pending.turn, path, ticket, &text);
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
            self.record_write(thread, pending.turn, &call_id, &path, edit);
        }
        if result.is_err() {
            self.routes.events.push_back(withdrawn);
            self.retire().await;
        } else {
            self.routes.expected_file = Some(FileResult {
                id: call_id,
                path,
                content,
                name,
                success,
                text: output,
            });
        }
        result
    }

    #[cfg(feature = "local-codex")]
    async fn answer_check(&mut self, pending: Pending, decision: Decision) -> Result<()> {
        use botd_harness::domain::{ClosedStatus, HarnessContent, ItemOutcome, ItemResult};
        let withdrawn = pending.withdrawn();
        let thread = pending.thread;
        let call_id = pending.prompt.call_id().to_owned();
        let path = pending.prompt.path().to_owned();
        let mut output = "denied".to_owned();
        let mut exit_code = None;
        let result = self
            .transport
            .answer_file_with(pending.prompt, decision, || async {
                "check failed".clone_into(&mut output);
                let project = self
                    .routes
                    .owner
                    .project
                    .as_ref()
                    .ok_or(std::io::ErrorKind::PermissionDenied)?;
                let ticket = pending.ticket.ok_or(std::io::ErrorKind::PermissionDenied)?;
                let code = project
                    .check(&self.restriction.ledger, thread, &path, &ticket)
                    .await?;
                exit_code = Some(code);
                if code != 0 {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                "syntax OK".clone_into(&mut output);
                Ok(output.clone())
            })
            .await;
        let success = exit_code == Some(0);
        self.routes.events.push_back(HarnessEvent::Item {
            thread,
            turn: pending.turn,
            item: ids::item(thread, pending.turn, &call_id),
            content: HarnessContent::Command {
                command: format!("/bin/sh -n -s < {path}"),
            },
            outcome: Some(ItemOutcome {
                status: if success {
                    ClosedStatus::Completed
                } else {
                    ClosedStatus::Failed
                },
                result: Some(ItemResult::Command {
                    output: output.clone(),
                    exit_code,
                }),
            }),
        });
        if result.is_err() {
            self.routes.events.push_back(withdrawn);
            self.retire().await;
        } else {
            self.routes.expected_file = Some(FileResult {
                id: call_id,
                path,
                content: None,
                name: "botd_check".into(),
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
