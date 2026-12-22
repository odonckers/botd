//! Opt-in synthetic integration test fixture. The caller cannot select a
//! program, home, model endpoint, project file or additional tool.
use super::{Restricted, runtime::Driver};
use crate::isolation::{Isolation, Scope, provider};
use botd_harness::{HarnessDriver, ProcessLedger, domain::ProfileId};
use std::{
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

/// One offline model script, two choices and a private synthetic file.
pub struct Fixture {
    driver: Arc<dyn HarnessDriver>,
    scope: Arc<Mutex<Scope>>,
    provider: thread::JoinHandle<()>,
}

impl Fixture {
    /// Binds a fresh loopback port and creates an empty confined home.
    pub fn new(ledger: Arc<ProcessLedger>) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let isolation = Isolation::new(listener.local_addr()?.port())?;
        let scope = Arc::new(Mutex::new(Scope::new()?));
        let restricted =
            Restricted::offline_reads(ledger, isolation, scope.clone(), Duration::from_secs(60));
        let driver = Arc::new(Driver::new(
            ProfileId("fixture".into()),
            Arc::new(restricted),
        ));
        let provider = thread::Builder::new().spawn(move || provider::serve_reads(&listener, 3))?;
        Ok(Self {
            driver,
            scope,
            provider,
        })
    }

    pub fn driver(&self) -> Arc<dyn HarnessDriver> {
        self.driver.clone()
    }

    pub fn reads(&self) -> Option<usize> {
        self.scope.lock().ok().map(|s| s.reads())
    }

    /// Verify that the provider saw the denial and then one read.
    pub fn finish(self) -> thread::Result<()> {
        self.provider.join()
    }
}
