//! Explicit, single-route receiver. The host owns enrollment and live policy.
mod workers;
use super::{Binding, Endpoint, Registry, Remote, refused};
use crate::links::{PeerReviews, Version};
use botd_domain::federation::Policy;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use uuid::Uuid;
pub use workers::WorkerDesk;

/// Local operator diagnostics contain no request text, keys or transport errors.
#[derive(Debug)]
pub enum ReceiptEvent {
    ConnectionRefused,
    AdmissionRefused(botd_engine::PeerError),
    Staged(botd_domain::TaskId),
    Withheld(botd_engine::PeerError),
    ReviewRefused(botd_engine::PeerError),
    ReplyInterrupted,
}

const CAPACITY: usize = 16;

struct Route {
    endpoint: Endpoint,
    sender: Remote,
    links: Arc<Mutex<Registry>>,
    policy: Arc<Mutex<Policy>>,
    desk: PeerReviews,
    generation: Uuid,
    live: OnceLock<Weak<()>>,
}

impl Route {
    async fn handle(
        &self,
        socket: TcpStream,
        live: Weak<()>,
        audit: &impl Fn(ReceiptEvent),
    ) -> Result<(), ReceiptEvent> {
        let mut incoming = self
            .endpoint
            .receive_handoff(
                socket,
                &self.sender,
                self.links.clone(),
                self.policy.clone(),
            )
            .await
            .map_err(|_| ReceiptEvent::ConnectionRefused)?;
        incoming
            .bind_listener(self.generation, live)
            .map_err(|_| ReceiptEvent::ConnectionRefused)?;
        if incoming.review_only() {
            audit(match self.desk.restage(incoming).await {
                Ok(task) => ReceiptEvent::Staged(task),
                Err(error) => ReceiptEvent::ReviewRefused(error),
            });
            return Ok(());
        }
        let admission = self
            .desk
            .admit(incoming)
            .await
            .map_err(ReceiptEvent::AdmissionRefused)?;
        audit(match admission.staged {
            Ok(task) => ReceiptEvent::Staged(task),
            Err(error) => ReceiptEvent::Withheld(error),
        });
        admission
            .reply
            .send()
            .await
            .map_err(|_| ReceiptEvent::ReplyInterrupted)
    }

    fn retire(&self) -> io::Result<()> {
        // Serialize with final writer and disclosure checks. A pending writer
        // may outlive its async handler. Never replace a newer policy.
        let mut policy = self.policy.lock().map_err(|_| refused())?;
        if policy.generation == self.generation {
            policy.generation = Uuid::now_v7();
        }
        Ok(())
    }
}

/// One dedicated local listener, review desk and receiver policy.
/// Stop and join the old listener before reusing its desk or replacing policy.
pub struct Ingress {
    listener: TcpListener,
    route: Arc<Route>,
}

impl Ingress {
    /// Require a previously enrolled sender. No network-driven enrollment.
    pub async fn bind(
        addr: SocketAddr,
        endpoint: Endpoint,
        sender: Remote,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
        desk: PeerReviews,
    ) -> io::Result<Self> {
        let generation = {
            let registry = links.try_lock().map_err(|_| refused())?;
            let current = policy.try_lock().map_err(|_| refused())?;
            let version = Version {
                enrollment: current.enrollment,
                revision: current.revision,
            };
            if !addr.ip().is_loopback()
                || current.generation.is_nil()
                || current.route.from != sender.authority
                || current.route.to != endpoint.local.authority
                || registry.state.local != Binding::from(&current.route.to)
                || !desk.accepts(&registry.state.local)
                || registry.version(&sender.authority) != Some(version)
            {
                tracing::warn!("peer listener binding refused");
                return Err(refused());
            }
            current.generation
        };
        let listener = TcpListener::bind(addr).await?;
        let route = Arc::new(Route {
            endpoint,
            sender,
            links,
            policy,
            desk,
            generation,
            live: OnceLock::new(),
        });
        Ok(Self { listener, route })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Dropping the stop sender also requests shutdown. A cancelled run
    /// drops the sole strong lease, invalidating any detached store jobs.
    pub async fn run(self, stop: oneshot::Receiver<()>) -> io::Result<()> {
        self.run_with_audit(stop, |event| tracing::info!(?event, "peer receiver"))
            .await
    }

    /// Report only to a trusted host. The callback must not block.
    pub async fn run_with_audit(
        self,
        mut stop: oneshot::Receiver<()>,
        audit: impl Fn(ReceiptEvent) + Send + Sync + 'static,
    ) -> io::Result<()> {
        let Self { listener, route } = self;
        let audit = Arc::new(audit);
        let mut workers = JoinSet::new();
        let live = Arc::new(());
        route
            .live
            .set(Arc::downgrade(&live))
            .map_err(|_| refused())?;
        let result = loop {
            tokio::select! {
                biased;
                _ = &mut stop => break Ok(()),
                result = workers.join_next(), if !workers.is_empty() => match result {
                    Some(Ok(Ok(()))) => (),
                    Some(Ok(Err(event))) => audit(event),
                    _ => break Err(io::Error::other("peer receiver stopped unexpectedly")),
                },
                connection = listener.accept(), if workers.len() < CAPACITY => {
                    let (socket, _) = match connection {
                        Ok(pair) => pair,
                        Err(error) => break Err(error),
                    };
                    let route = route.clone();
                    let lease = Arc::downgrade(&live);
                    let report = audit.clone();
                    workers.spawn(async move { route.handle(socket, lease, &*report).await });
                }
            }
        };
        drop(listener);
        drop(live);
        workers.shutdown().await;
        let retiring = route.clone();
        tokio::task::spawn_blocking(move || retiring.retire())
            .await
            .map_err(io::Error::other)??;
        route
            .desk
            .invalidate()
            .map_err(|_| io::Error::other("peer reviews busy at shutdown"))?;
        result
    }
}
