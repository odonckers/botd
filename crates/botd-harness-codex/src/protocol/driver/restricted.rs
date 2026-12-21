//! No constructor outside the pinned macOS fixture. Keep its disposable home
//! alive through process termination and any explicit restart.
use super::{Result, Transport};
use botd_harness::{ProcessLedger, ProgramSpec};
use std::sync::Arc;

pub(super) struct Restricted {
    ledger: Arc<ProcessLedger>,
    spec: Box<dyn Fn() -> ProgramSpec + Send + Sync>,
    home: String,
}

impl Restricted {
    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn offline(
        ledger: Arc<ProcessLedger>,
        isolation: crate::isolation::Isolation,
    ) -> Self {
        Self {
            ledger,
            home: isolation.home().to_str().unwrap().to_owned(),
            spec: Box::new(move || isolation.spec()),
        }
    }

    pub(super) fn home(&self) -> &str {
        &self.home
    }

    pub(super) async fn spawn(&self) -> Result<Transport> {
        Transport::spawn(&self.ledger, (self.spec)()).await
    }
}
