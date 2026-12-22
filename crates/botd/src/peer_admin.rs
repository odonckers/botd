//! Local peer administration. All trust inputs come from the operator.

use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write as _};
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::process::ExitCode;

use crate::session::{Failed, fail};
use botd_client::domain::{DaemonName, federation::Authority};
use botd_client::{Client, CommandError, ConnectOptions, Route};
use botd_server::links::{Version, enrollment, profile::GrantChange};
use clap::{Args, Subcommand, ValueEnum};
use rustix::termios::{QueueSelector, tcflush};
use uuid::Uuid;

#[derive(Subcommand)]
pub enum Command {
    /// Create a new local identity. This grants no access.
    Init {
        /// Existing empty owner-only directory with mode 0700.
        directory: PathBuf,
        /// Local daemon name.
        #[arg(long)]
        name: DaemonName,
        /// Create a dedicated sender or receiver identity.
        #[arg(long, value_enum)]
        role: Role,
    },
    /// Enroll an independently verified sender with no grants.
    Enroll {
        #[command(flatten)]
        pair: Pair,
        /// Sender's public DER certificate.
        #[arg(long, value_name = "FILE")]
        sender_cert: PathBuf,
    },
    /// Replace all link grants with the reviewed contents of private grants.json.
    Grants(Current),
    /// Revoke this exact enrollment and its grants.
    Revoke(Current),
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Role {
    Sender,
    Receiver,
}

#[derive(Args)]
pub struct Pair {
    /// Private receiver directory on this machine.
    directory: PathBuf,
    #[command(flatten)]
    identities: Identities,
}

#[derive(Args)]
struct Identities {
    /// Independently verified receiver name.
    #[arg(long)]
    receiver_name: DaemonName,
    /// Receiver issuer from a trusted record.
    #[arg(long, value_name = "UUID", value_parser = identifier)]
    receiver_issuer: Uuid,
    /// Receiver SPKI SHA-256 pin, 64 hexadecimal digits.
    #[arg(long, value_name = "SHA256", value_parser = pin)]
    receiver_key: [u8; 32],
    /// Independently verified sender name.
    #[arg(long)]
    sender_name: DaemonName,
    /// Sender issuer from a trusted record.
    #[arg(long, value_name = "UUID", value_parser = identifier)]
    sender_issuer: Uuid,
    /// Sender SPKI SHA-256 pin, 64 hexadecimal digits.
    #[arg(long, value_name = "SHA256", value_parser = pin)]
    sender_key: [u8; 32],
}

#[derive(Args)]
pub struct Current {
    #[command(flatten)]
    pair: Pair,
    #[command(flatten)]
    version: ReviewedVersion,
}

/// A live receiver enrollment identified without reading the offline files.
#[derive(Args)]
pub struct Live {
    #[command(flatten)]
    identities: Identities,
    #[command(flatten)]
    version: ReviewedVersion,
}

#[derive(Args)]
struct ReviewedVersion {
    /// Exact current enrollment UUID.
    #[arg(long, value_name = "UUID", value_parser = identifier)]
    enrollment: Uuid,
    /// Exact current grant revision.
    #[arg(long)]
    revision: NonZeroU64,
}

fn identifier(text: &str) -> Result<Uuid, &'static str> {
    Uuid::parse_str(text)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or("expected a full, non-nil UUID")
}

fn pin(text: &str) -> Result<[u8; 32], &'static str> {
    let error = "expected a nonzero 64-digit hexadecimal SHA-256 fingerprint";
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(error);
    }
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(|_| error)?;
    }
    if bytes == [0; 32] {
        return Err(error);
    }
    Ok(bytes)
}

fn identity(authority: &Authority) -> String {
    let mut details = format!(
        "{}\n  Issuer: {}\n  SPKI SHA-256: ",
        authority.name, authority.issuer
    );
    for byte in authority.key_fingerprint {
        write!(details, "{byte:02x}").unwrap();
    }
    details
}

impl Identities {
    fn authorities(&self) -> (Authority, Authority) {
        (
            Authority {
                name: self.receiver_name.clone(),
                issuer: self.receiver_issuer,
                key_fingerprint: self.receiver_key,
            },
            Authority {
                name: self.sender_name.clone(),
                issuer: self.sender_issuer,
                key_fingerprint: self.sender_key,
            },
        )
    }
}

impl Pair {
    fn details(&self, receiver: &Authority, sender: &Authority) -> String {
        format!(
            "Verify both identities against independent records.\nDirectory: {}\nReceiver: {}\nSender: {}",
            self.directory.as_os_str().as_encoded_bytes().escape_ascii(),
            identity(receiver),
            identity(sender)
        )
    }
}

/// Show the entire review before accepting one exact line. Callers must
/// escape any untrusted fields in the review and supply a fixed action.
pub(crate) fn confirm(action: &str, details: &str) -> io::Result<()> {
    let input = io::stdin();
    let output = io::stdout();
    if !input.is_terminal()
        || !output.is_terminal()
        || rustix::fs::fstat(&input)?.st_rdev != rustix::fs::fstat(&output)?.st_rdev
    {
        return Err(io::Error::other(
            "input and output must share a trusted terminal",
        ));
    }
    let mut out = output.lock();
    writeln!(out, "{details}")?;
    out.flush()?;
    tcflush(&input, QueueSelector::IFlush)?;
    write!(out, "Type {action} to confirm or press Enter to cancel: ")?;
    out.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    if line.strip_suffix('\n') != Some(action) {
        return Err(io::Error::other("cancelled"));
    }
    Ok(())
}

fn report(version: Version) {
    println!(
        "Enrollment: {}\nRevision: {}",
        version.enrollment, version.revision
    );
}

/// Apply only the requested local operation. Avoid forwarding storage errors
/// that may contain private file contents to the terminal.
pub fn run(command: Command) -> ExitCode {
    if let Err(code) = require_owner() {
        return code;
    }
    match execute(command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => crate::session::fail(error).0,
    }
}

fn execute(command: Command) -> io::Result<()> {
    match command {
        Command::Init {
            directory,
            name,
            role,
        } => {
            let (role, certificate) = match role {
                Role::Sender => (enrollment::Role::Sender, "sender.der"),
                Role::Receiver => (enrollment::Role::Receiver, "receiver.der"),
            };
            let local = enrollment::initialize(&directory, name, role).map_err(|_| {
                io::Error::other(
                    "could not initialize the peer identity. Check the directory and name.",
                )
            })?;
            println!(
                "Created identity: {}\nNo access granted. Share only the public {certificate} and verify the identity independently. Keep the private key local.",
                identity(&local)
            );
        }
        Command::Enroll { pair, sender_cert } => {
            let (receiver, sender) = pair.identities.authorities();
            let details = pair.details(&receiver, &sender);
            confirm(
                "enroll",
                &format!(
                    "{details}\nSender certificate: {}\nEnroll with no grants and create a private transfer token.",
                    sender_cert.as_os_str().as_encoded_bytes().escape_ascii()
                ),
            )?;
            let version = enrollment::enroll(&pair.directory, &receiver, &sender, &sender_cert)
                .map_err(|_| io::Error::other("enrollment unconfirmed. Keep the receiver offline and check the registry before proceeding."))?;
            report(version);
            println!(
                "No grants. Send transfer.token and receiver.der to the verified sender through a separate authenticated, confidential channel. Keep transfer.token private."
            );
        }
        Command::Grants(current) => change(current, true)?,
        Command::Revoke(current) => change(current, false)?,
    }
    Ok(())
}

fn change(current: Current, grants: bool) -> io::Result<()> {
    let Current {
        pair,
        version: ReviewedVersion {
            enrollment,
            revision,
        },
    } = current;
    let (receiver, sender) = pair.identities.authorities();
    let version = Version {
        enrollment,
        revision,
    };
    let details = format!(
        "{}\nEnrollment: {enrollment}\nRevision: {revision}",
        pair.details(&receiver, &sender)
    );
    if grants {
        let change = GrantChange::open(&pair.directory, &receiver, &sender, version)
            .map_err(|_| io::Error::other("could not open this enrollment and its private grants.json. Check both identities and the version."))?;
        confirm(
            "grants",
            &format!(
                "{details}\nReplace ALL link grants with these {} entries (expiry in Unix milliseconds):\n{:#?}",
                change.entries().len(),
                change.entries()
            ),
        )?;
        report(change.apply().map_err(|_| {
            io::Error::other(
                "grant replacement unconfirmed. Keep the receiver offline until verified.",
            )
        })?);
    } else {
        confirm(
            "revoke",
            &format!("{details}\nRevoke this enrollment and all its link grants."),
        )?;
        enrollment::revoke(&pair.directory, &receiver, &sender, version).map_err(|_| {
            io::Error::other("revocation unconfirmed. Keep the receiver offline until verified.")
        })?;
        println!("Revoked enrollment {enrollment} at revision {revision}.");
    }
    Ok(())
}

/// Use only the current daemon socket, with no bridging, host selection or autostart.
pub(crate) fn local_operator(
    operation: impl AsyncFnOnce(Client) -> Result<(), Failed>,
) -> ExitCode {
    if let Err(code) = require_owner() {
        return code;
    }
    let input = io::stdin();
    let output = io::stdout();
    if !input.is_terminal()
        || !output.is_terminal()
        || !matches!((rustix::fs::fstat(input), rustix::fs::fstat(output)), (Ok(a), Ok(b)) if a.st_rdev == b.st_rdev)
    {
        return fail("this operation requires input and output on the same trusted terminal").0;
    }
    local_socket(operation)
}

/// Connect only to the already running local daemon, including for JSON commands.
pub(crate) fn local_socket(operation: impl AsyncFnOnce(Client) -> Result<(), Failed>) -> ExitCode {
    let paths = match crate::serve::paths("botd") {
        Ok(paths) => paths,
        Err(code) => return code,
    };
    let options = ConnectOptions {
        routes: vec![Route::Socket(paths.path(botd_config::Location::Socket))],
        name: format!("botd {}", env!("CARGO_PKG_VERSION")),
        autostart: None,
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return fail("cannot start the local client").0;
    };
    match runtime.block_on(async {
        let client = Client::connect(options)
            .await
            .map_err(|_| fail("cannot connect to the running local daemon"))?;
        operation(client).await
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => error.0,
    }
}

/// Remove the exact live enrollment after local confirmation.
pub fn revoke_live(args: &Live) -> ExitCode {
    local_operator(async move |client| {
        let (receiver, sender) = args.identities.authorities();
        let ReviewedVersion {
            enrollment,
            revision,
        } = args.version;
        let pending = client
            .prepare_peer_revocation(&receiver, &sender, enrollment, revision)
            .map_err(|_| fail("cannot prepare this revocation on the local receiver"))?;
        let details = format!(
            "Verify both identities against independent records.\nReceiver: {}\nSender: {}\nEnrollment: {enrollment}\nRevision: {revision}\nRevoke this live enrollment and all its link grants. Committed history remains.",
            identity(&receiver),
            identity(&sender)
        );
        tokio::task::spawn_blocking(move || confirm("revoke", &details))
            .await
            .map_err(|_| fail("confirmation interrupted. Nothing sent."))?
            .map_err(fail)?;
        pending.revoke().await.map_err(|error| match error {
            CommandError::NotConnected => fail("connection changed. Nothing sent."),
            CommandError::Server {code: botd_client::protocol::ErrorCode::Forbidden, ..} =>
                fail("revocation refused. Verify the live receiver and exact enrollment."),
            _ => fail("revocation unconfirmed. Keep the receiver isolated until its enrollment is verified."),
        })?;
        println!("Revoked enrollment {enrollment} at revision {revision}.");
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser as _;

    #[test]
    fn peer_admin_requires_both_complete_identities_and_the_reviewed_version() {
        let key = "AB".repeat(32);
        let sender_key = "cd".repeat(32);
        let mut args: [&str; 20] = [
            "botd",
            "peer-admin",
            "grants",
            "receiver",
            "--receiver-name",
            "nas",
            "--receiver-issuer",
            "00000000-0000-0000-0000-000000000001",
            "--receiver-key",
            &key,
            "--sender-name",
            "mac",
            "--sender-issuer",
            "00000000-0000-0000-0000-000000000002",
            "--sender-key",
            &sender_key,
            "--enrollment",
            "00000000-0000-0000-0000-000000000003",
            "--revision",
            "2",
        ];
        for action in ["grants", "revoke"] {
            args[2] = action;
            assert!(Cli::try_parse_from(args).is_ok());
            for i in (4..args.len()).step_by(2) {
                assert!(
                    Cli::try_parse_from(args[..i].iter().chain(&args[i + 2..]).copied()).is_err()
                );
            }
            let mut bad = args;
            bad[19] = "0";
            assert!(Cli::try_parse_from(bad).is_err());
        }
        let live = ["botd", "peer-revoke"]
            .into_iter()
            .chain(args[4..].iter().copied())
            .collect::<Vec<_>>();
        assert!(Cli::try_parse_from(&live).is_ok());
        for i in (2..live.len()).step_by(2) {
            assert!(Cli::try_parse_from(live[..i].iter().chain(&live[i + 2..]).copied()).is_err());
        }
        for forbidden in ["receiver", "--yes", "revoke"] {
            assert!(Cli::try_parse_from(live.iter().copied().chain([forbidden])).is_err());
        }
        args[2] = "enroll";
        assert!(Cli::try_parse_from(&args[..16]).is_err());
        assert!(
            Cli::try_parse_from(
                args[..16]
                    .iter()
                    .copied()
                    .chain(["--sender-cert", "sender.der"])
            )
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "botd",
                "peer-admin",
                "init",
                "sender",
                "--name",
                "mac",
                "--role",
                "sender"
            ])
            .is_ok()
        );
    }

    #[test]
    fn only_full_pins_and_uuids_are_accepted_and_shown() {
        for text in [
            "00".repeat(32),
            "1".repeat(63),
            "1".repeat(65),
            "é".repeat(32),
        ] {
            assert!(pin(&text).is_err());
        }
        assert!(identifier("00000000-0000-0000-0000-000000000000").is_err());
        assert!(identifier("abc123").is_err());
        let issuer = Uuid::from_u128(3);
        let printed = identity(&Authority {
            name: "mac".parse().unwrap(),
            issuer,
            key_fingerprint: pin(&"AB".repeat(32)).unwrap(),
        });
        assert!(printed.contains("mac"));
        assert!(printed.contains(&issuer.to_string()));
        assert!(printed.contains(&"ab".repeat(32)));
    }
}

/// Match the offline configuration boundary even when no daemon answers.
pub(crate) fn require_owner() -> Result<(), ExitCode> {
    if std::env::var_os(botd_engine::AGENT_MARKER).is_some()
        || botd_engine::runs_under_agent(std::process::id().cast_signed())
    {
        return Err(crate::session::fail(
            "Peer administration and dispatch require a local owner outside an agent process.",
        )
        .0);
    }
    Ok(())
}
