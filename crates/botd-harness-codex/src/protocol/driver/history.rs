//! Only the explicit history profile may restore a saved CLI conversation.
//! The engine already checks the issuing profile. Bind its opaque reference
//! to the daemon thread too. Never interpret a reference as a filesystem path.
use super::{Environment, Profile, Result, Resume, ThreadId, invalid, json};
use botd_harness::{HarnessError, domain::NativeThreadRef};
use serde::Deserialize;

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn saved(thread: ThreadId, reference: &NativeThreadRef) -> Result<&str> {
    reference
        .0
        .strip_prefix(&format!("codex-v1:{thread}:"))
        .filter(|id| valid_id(id))
        .ok_or(HarnessError::Unsupported)
}

#[derive(Deserialize)]
struct Reply {
    result: Metadata,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    model: String,
    model_provider: String,
    cwd: String,
    thread: Native,
    runtime_workspace_roots: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Native {
    id: String,
    model_provider: String,
    cwd: String,
    ephemeral: bool,
    status: Status,
    // No historical output should have been returned with excludeTurns.
    turns: Vec<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Status {
    r#type: String,
}

fn metadata(raw: &str, model: &str, provider: &str, cwd: &str, restoring: bool) -> Result<()> {
    // Deserialize from the original bytes to catch duplicate settings.
    let reply: Reply = serde_json::from_str(raw).map_err(|_| invalid())?;
    let r = reply.result;
    if !valid_id(&r.thread.id)
        || !r.thread.turns.is_empty()
        || r.model != model
        || r.model_provider != provider
        || r.thread.model_provider != provider
        || r.thread.ephemeral
        || r.thread.status.r#type != "idle"
        || r.cwd != cwd
        || r.thread.cwd != cwd
        || (!restoring && !r.runtime_workspace_roots.is_empty())
    {
        return Err(invalid());
    }
    Ok(())
}

impl Profile {
    pub(super) fn check_history(&self, raw: &str, provider: &str, restoring: bool) -> Result<()> {
        metadata(
            raw,
            self.restriction.account.model(),
            provider,
            self.restriction.home(),
            restoring,
        )
    }

    pub(super) async fn ensure_history(
        &mut self,
        thread: ThreadId,
        resume: Option<NativeThreadRef>,
        active: Option<String>,
    ) -> Result<NativeThreadRef> {
        let old = resume.as_ref().map(|r| saved(thread, r)).transpose()?;
        let native = match (active, old) {
            (Some(current), Some(old)) if current != old => return Err(invalid()),
            (Some(current), _) => current,
            (None, Some(old)) => match self.restore_history(thread, old, "openai").await {
                Ok(id) => id,
                Err(error) => {
                    self.retire().await;
                    return Err(error);
                }
            },
            (None, None) => self.create(thread, false).await?,
        };
        Ok(NativeThreadRef(format!("codex-v1:{thread}:{native}")))
    }

    pub(super) async fn restore_history(
        &mut self,
        thread: ThreadId,
        native: &str,
        provider: &str,
    ) -> Result<String> {
        if !valid_id(native) || !self.routes.threads.is_empty() {
            return Err(invalid());
        }
        let (guard, mut frame) = Resume::request(self.id + 1, native).ok_or_else(invalid)?;
        let params = &mut frame["params"];
        params["cwd"] = json!(self.restriction.home());
        params["model"] = json!(self.restriction.account.model());
        params["modelProvider"] = json!(provider);
        params["excludeTurns"] = json!(true);
        if let Some(skill) = &self.routes.owner_skill {
            params["developerInstructions"] = json!(skill);
        }
        let raw = self.exchange(frame).await?;
        self.check_history(&raw, provider, true)?;
        let state = guard.checked(&raw).ok_or_else(invalid)?;
        let root = self.restriction.home();
        let connection = match state.thread.environments.as_slice() {
            [] if state.runtime_workspace_roots.as_deref() == Some(&[]) => guard.finish(&raw),
            [
                Environment {
                    id,
                    cwd,
                    runtime_workspace_roots,
                },
            ] if id == "local"
                && cwd == root
                && runtime_workspace_roots.as_slice() == [root]
                && state
                    .runtime_workspace_roots
                    .as_deref()
                    .is_some_and(|paths| paths == [root]) =>
            {
                // 0.179.0 associates a local environment with an explicit cwd.
                // No turn can use this transient state. Repeating cwd here would
                // select that environment again, so verify a second resume by ID.
                self.call(
                    "thread/settings/update",
                    json!({"threadId":native,"environments":[]}),
                )
                .await?;
                let (again, mut request) =
                    Resume::request(self.id + 1, native).ok_or_else(invalid)?;
                request["params"]["excludeTurns"] = json!(true);
                let raw = self.exchange(request).await?;
                self.check_history(&raw, provider, false)?;
                again.finish(&raw)
            }
            _ => None,
        };
        self.routes.bind(thread, connection.ok_or_else(invalid)?)
    }
}

#[test]
fn references_are_scoped_to_the_issuing_daemon_thread() {
    let id = ThreadId::from_u128(1);
    let native = "01900000-abcd-7000-8000-123456789abc";
    let reference = NativeThreadRef(format!("codex-v1:{id}:{native}"));
    assert_eq!(saved(id, &reference).unwrap(), native);
    assert!(saved(ThreadId::from_u128(2), &reference).is_err());
    for bad in [native, "codex-v1:", "", "../unrelated", "codex-v1:../other"] {
        assert!(saved(id, &NativeThreadRef(bad.to_owned())).is_err());
    }
    for bad in ["../unrelated", "zzzzzzzz-0000-0000-0000-000000000000"] {
        assert!(saved(id, &NativeThreadRef(format!("codex-v1:{id}:{bad}"))).is_err());
    }
}

#[test]
fn reject_changed_context_and_nonempty_history() {
    let good = json!({"result":{"model":"gpt-5.4","modelProvider":"openai",
        "cwd":"/work","runtimeWorkspaceRoots":[],
        "thread":{"id":"01900000-abcd-7000-8000-123456789abc","cwd":"/work",
            "modelProvider":"openai","ephemeral":false,"status":{"type":"idle"},"turns":[]}}});
    let check =
        |v: &serde_json::Value| metadata(&v.to_string(), "gpt-5.4", "openai", "/work", false);
    assert!(check(&good).is_ok());
    for (field, value) in [
        ("/model", json!("different")),
        ("/modelProvider", json!("different")),
        ("/thread/modelProvider", json!("different")),
        ("/cwd", json!("/other")),
        ("/thread/cwd", json!("/other")),
        ("/thread/id", json!("not-an-id")),
        ("/thread/ephemeral", json!(true)),
        ("/thread/status/type", json!("active")),
        ("/thread/turns", json!([{"text":"private"}])),
        ("/runtimeWorkspaceRoots", json!(["/work"])),
    ] {
        let mut changed = good.clone();
        *changed["result"].pointer_mut(field).unwrap() = value;
        assert_eq!(
            check(&changed).unwrap_err().to_string(),
            invalid().to_string()
        );
    }
}
