//! Parse a snapshot on stdin. Neither the path nor the file is a command argument.
use super::{FilePolicy, Project, Ticket, allowed, denied};
use botd_harness::{ProcessLedger, ProgramSpec, Stderr};
use serde_json::{Value, json};
use std::{io, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt as _;

pub(in super::super) fn check_tool() -> Value {
    json!({
        "type":"function","name":"botd_check",
        "description":"Ask the owner to check syntax of one existing .sh file with /bin/sh -n -s. Same path rules as botd_read. Returns status only. Never executes the script.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["path"],
            "properties":{"path":{"type":"string","maxLength":128}}}
    })
}

pub(in super::super) fn checkable(path: &str) -> bool {
    allowed(path)
        && std::path::Path::new(path)
            .extension()
            .is_some_and(|ext| ext == "sh")
}

impl Project {
    pub(in super::super) async fn check(
        &self,
        ledger: &Arc<ProcessLedger>,
        thread: botd_harness::domain::ThreadId,
        path: &str,
        ticket: &Ticket,
    ) -> io::Result<i32> {
        if !matches!(self.policy, FilePolicy::Check) || !checkable(path) {
            return Err(denied());
        }
        let source = self.read(path, ticket)?;
        tokio::time::timeout(Duration::from_secs(3), async {
            let mut process = ledger
                .spawn(ProgramSpec {
                    program: "/bin/sh".into(),
                    args: vec!["-n".into(), "-s".into()],
                    cwd: "/".into(),
                    thread: Some(thread),
                    env: vec![],
                    stderr: Stderr::Discarded,
                })
                .await?;
            // Never retain parser diagnostics. They can quote private lines.
            let child = process.child_mut();
            drop(child.stdout.take());
            let mut input = child.stdin.take().ok_or_else(denied)?;
            let sent = input.write_all(source.as_bytes()).await;
            drop(input);
            let code = child.wait().await?.code().ok_or_else(denied)?;
            if code == 0 {
                sent?;
            }
            Ok(code)
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use botd_harness::{ServerInstanceId, domain::ThreadId};
    use std::fs;

    #[tokio::test]
    async fn syntax_checks_never_execute_scripts_or_reuse_stale_approvals() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let ledger = ProcessLedger::open(&root, ServerInstanceId::random()).unwrap();
        let thread = ThreadId::from_u128(1);
        let path = "test.sh";
        let marker = root.join("executed");
        let source = root.join(path);
        fs::write(
            &source,
            format!("echo $(touch '{}')\nexit 9\n", marker.display()),
        )
        .unwrap();
        let p = Project::open(&root, FilePolicy::Check).unwrap();
        let ticket = p.inspect(path).unwrap();
        for policy in [FilePolicy::Source, FilePolicy::Create, FilePolicy::Edit] {
            let other = Project::open(&root, policy).unwrap();
            assert!(other.check(&ledger, thread, path, &ticket).await.is_err());
        }
        for invalid in [
            "test.py",
            "../test.sh",
            "/etc/test.sh",
            ".env.sh",
            "x;test.sh",
        ] {
            assert!(!checkable(invalid));
        }
        assert_eq!(p.check(&ledger, thread, path, &ticket).await.unwrap(), 0);
        assert!(!marker.exists());
        fs::write(&source, "if then\n").unwrap();
        assert!(p.check(&ledger, thread, path, &ticket).await.is_err());
        let ticket = p.inspect(path).unwrap();
        assert_ne!(p.check(&ledger, thread, path, &ticket).await.unwrap(), 0);
        assert_eq!(ledger.entries().unwrap().len(), 0);
    }
}
