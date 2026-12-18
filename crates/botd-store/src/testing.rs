//! A fresh database for each test.
//!
//! [`TestDatabase::new`] makes an empty database with a random name on a
//! PostgreSQL server and drops it when the value drops, so tests that run in
//! parallel never see each other's rows.
//!
//! Which server comes from the environment. With `BOTD_TEST_DATABASE_URL`
//! set to the URL of a superuser, such as `postgresql://postgres@localhost/postgres`,
//! the databases are made there, and the password comes from `PGPASSWORD`
//! or a password file as it does for botd. Without it, the first test of a
//! process starts a managed cluster of its own in a temporary directory,
//! with `fsync` off, which stops by itself when the process ends however it
//! ends, and takes its directory with it. That needs `postgres` on `PATH`,
//! and a user that is not root, because `initdb` refuses root.
//!
//! A test inside a Tokio runtime can use everything here.
//!
//! This module is behind the `testing` feature. A crate whose tests open a
//! store turns it on as a dev-dependency, and this crate's own tests do the
//! same through a dev-dependency on itself.

// Test support panics, with a message, when it cannot do its job.
#![allow(clippy::missing_panics_doc)]

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::mpsc;
use std::thread::JoinHandle;

use crate::{Cluster, ClusterSpec, Target};
use postgres::{Client, SimpleQueryMessage};

/// The URL of a superuser on the server tests use, if the environment names one.
pub const DATABASE_URL_VARIABLE: &str = "BOTD_TEST_DATABASE_URL";

/// An empty database that lives as long as the value.
pub struct TestDatabase {
    admin: Target,
    name: String,
    target: Target,
}

impl TestDatabase {
    /// Makes the database. Panics if there is no server to make it on.
    #[must_use]
    pub fn new() -> Self {
        let admin = admin_target().clone();
        let name = format!("botd_test_{}", uuid::Uuid::new_v4().simple());
        let create = format!("CREATE DATABASE \"{name}\"");
        let from = admin.clone();
        on_a_thread(move || {
            from.connect()
                .and_then(|mut client| client.batch_execute(&create))
                .unwrap_or_else(|e| panic!("cannot create a test database on {from}: {e}"));
        });
        let target = admin.with_database(&name);
        Self {
            admin,
            name,
            target,
        }
    }

    /// The database, for `Store::open` and `ReadHandle::open`.
    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The same, as a URL another process can open: a test that starts a
    /// child process passes it on.
    pub fn url(&self) -> String {
        self.target.url()
    }

    /// A connection of its own to the database, for a test to look at what
    /// the store left or to break it on purpose.
    pub fn session(&self) -> Session {
        Session::open(&self.target)
    }
}

impl Default for TestDatabase {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        let admin = self.admin.clone();
        let target = self.target.clone();
        let drop = format!("DROP DATABASE IF EXISTS \"{}\" WITH (FORCE)", self.name);
        // A database a test leaves behind is not worth a second panic.
        on_a_thread(move || {
            let roles = log_roles(&target);
            if let Ok(mut client) = admin.connect() {
                let _ = client.batch_execute(&drop);
                // Roles belong to the cluster, not to the database.
                for role in roles {
                    let _ = client.batch_execute(&format!("DROP ROLE IF EXISTS \"{role}\""));
                }
            }
        });
    }
}

/// The roles that scope the activity log of the database `target` names, with
/// their grants in it removed so they can be dropped. Empty when the database
/// has none, or no log.
fn log_roles(target: &Target) -> Vec<String> {
    let Ok(mut client) = target.connect() else {
        return Vec::new();
    };
    let Ok(rows) = client.query(
        "SELECT rolname FROM pg_roles WHERE rolname LIKE botd_role_tag() || '\\_%'",
        &[],
    ) else {
        return Vec::new();
    };
    let roles: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    for role in &roles {
        let _ = client.batch_execute(&format!("DROP OWNED BY \"{role}\""));
    }
    roles
}

type Job = Box<dyn FnOnce(&mut Client) + Send>;

/// A connection that a thread of its own runs. Each call hands the thread
/// work and waits for the answer, so it behaves like a plain connection,
/// and a transaction opened with one call stays open until another ends it.
pub struct Session {
    jobs: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    /// Connects to `target`. Panics if it cannot.
    pub fn open(target: &Target) -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let target = target.clone();
        let (ready, connected) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut client = match target.connect() {
                Ok(client) => {
                    let _ = ready.send(Ok(()));
                    client
                }
                Err(e) => {
                    let _ = ready.send(Err(format!("cannot connect to {target}: {e}")));
                    return;
                }
            };
            for job in inbox {
                job(&mut client);
            }
        });
        connected
            .recv()
            .expect("the session thread ended")
            .unwrap_or_else(|e: String| panic!("{e}"));
        Self {
            jobs: Some(jobs),
            thread: Some(thread),
        }
    }

    /// Runs `f` on the connection and returns what it returns.
    pub fn run<T: Send + 'static>(&self, f: impl FnOnce(&mut Client) -> T + Send + 'static) -> T {
        let (done, answer) = mpsc::channel();
        let job: Job = Box::new(move |client| {
            let _ = done.send(f(client));
        });
        self.jobs
            .as_ref()
            .expect("the session is open")
            .send(job)
            .expect("the session thread ended");
        answer.recv().expect("the session's work panicked")
    }

    /// Runs statements separated by semicolons. Panics on an error.
    pub fn execute(&self, sql: &str) {
        let sql = sql.to_owned();
        self.run(move |client| {
            client
                .batch_execute(&sql)
                .unwrap_or_else(|e| panic!("{sql}: {}", explain(&e)));
        });
    }

    /// Runs statements and returns the error of the first that fails.
    pub fn try_execute(&self, sql: &str) -> Result<(), postgres::Error> {
        let sql = sql.to_owned();
        self.run(move |client| client.batch_execute(&sql))
    }

    /// The first column of every row of `sql`, as text, with `NULL` for null.
    pub fn column(&self, sql: &str) -> Vec<String> {
        let sql = sql.to_owned();
        self.run(move |client| {
            client
                .simple_query(&sql)
                .unwrap_or_else(|e| panic!("{sql}: {}", explain(&e)))
                .iter()
                .filter_map(|message| match message {
                    SimpleQueryMessage::Row(row) => Some(row.get(0).unwrap_or("NULL").to_owned()),
                    _ => None,
                })
                .collect()
        })
    }

    /// The one value of a query that returns one row and one column, as text.
    pub fn scalar(&self, sql: &str) -> String {
        let mut rows = self.column(sql);
        assert_eq!(rows.len(), 1, "{sql} returned {} rows", rows.len());
        rows.remove(0)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Runs `f` on a thread of its own and waits, which is where
/// [`Target::connect`] may run.
fn on_a_thread<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| scope.spawn(f).join().expect("the helper thread panicked"))
}

/// A superuser's database on the server every test database is made on.
fn admin_target() -> &'static Target {
    static ADMIN: OnceLock<Target> = OnceLock::new();
    ADMIN.get_or_init(|| {
        on_a_thread(|| match std::env::var(DATABASE_URL_VARIABLE) {
            Ok(url) => Target::from_url(&url)
                .unwrap_or_else(|e| panic!("{DATABASE_URL_VARIABLE} is not a database URL: {e}")),
            Err(_) => start_cluster(),
        })
    })
}

/// Starts a cluster that lives until this process ends.
fn start_cluster() -> Target {
    // The server stops when this process ends: the watchdog holds the read
    // end of a pipe whose write end the cluster keeps open until then, and a
    // static is never dropped.
    static CLUSTER: OnceLock<Cluster> = OnceLock::new();
    // The watchdog removes the directory when the server has stopped.
    let root = tempfile::Builder::new()
        .prefix("botd-t-")
        .tempdir()
        .unwrap_or_else(|e| panic!("cannot make a directory for the test cluster: {e}"))
        .keep();
    let cluster = Cluster::start(&ClusterSpec::throwaway(&root)).unwrap_or_else(|e| {
        let _ = std::fs::remove_dir_all(&root);
        panic!(
            "tests need a PostgreSQL server. {e}\n\
             Install PostgreSQL 16 or newer and run as a user other than root, or set \
             {DATABASE_URL_VARIABLE} to the URL of a superuser on a server that is running"
        )
    });
    CLUSTER.get_or_init(|| cluster).admin_target()
}

/// Whether this machine can start a managed cluster, for the tests of the
/// cluster itself and of a server that runs one. Call it first and return
/// when it says `false`: it has said why on stderr.
///
/// One policy for every such test. Where `CI` is set a machine that cannot
/// is a failure, because a skipped test there is a test nobody runs. Anywhere
/// else, as root (which `initdb` refuses, whatever
/// `BOTD_TEST_DATABASE_URL` names) or with no PostgreSQL 16 or newer to be
/// found, the test is skipped.
#[must_use]
pub fn require_postgres() -> bool {
    let why = if rustix::process::getuid().is_root() {
        "initdb refuses to run as root"
    } else if postgres_bin_dir().is_none() {
        "PostgreSQL 16 or newer is not installed where botd looks for it"
    } else {
        return true;
    };
    assert!(
        std::env::var_os("CI").is_none(),
        "CI needs a PostgreSQL it can start: {why}"
    );
    eprintln!("skipped: {why}");
    false
}

/// The directory of the PostgreSQL a cluster runs when nothing names one, for
/// a test that starts a `postgres` of its own.
#[must_use]
pub fn postgres_bin_dir() -> Option<PathBuf> {
    Cluster::found_bin_dir()
}

/// What a server error says, which `Display` for the client's error leaves out.
fn explain(e: &postgres::Error) -> String {
    e.as_db_error()
        .map_or_else(|| e.to_string(), ToString::to_string)
}

/// Who a test's daemon is: the daemon `test`, run by the account `owen`.
#[must_use]
pub fn identity() -> botd_domain::Identity {
    botd_domain::Identity::new(
        botd_domain::DaemonName::new("test").expect("a valid daemon name"),
        "owen",
    )
}

/// Who a test's commands are by: the person who runs the daemon, typing on
/// its local socket.
#[must_use]
pub fn origin() -> botd_domain::Origin {
    identity().local_origin()
}
