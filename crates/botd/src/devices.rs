//! `botd pair`, `botd host add` and `botd devices`: pairing a device with a
//! daemon over TCP, and seeing and revoking the devices paired with one.

mod proposals;

use std::process::ExitCode;

use botd_client::domain::{BotId, ConfigChange, ConfigFile, DeviceName, Timestamp};
use botd_client::protocol::pairing::PairingUri;
use botd_client::protocol::{DeviceRole, PairingCode, Role};
use botd_client::{Credentials, pair};
use botd_config::value::Route as Configured;
use botd_config::{Config, Location, XdgPaths};
use clap::{Args, Subcommand, ValueEnum};
use uuid::Uuid;

use crate::session::{Failed, fail, run};

#[derive(Args)]
pub struct Pair {
    /// Device access. Operators have full access, observers have read access,
    /// guests can only discover selected contacts. Defaults to the server's
    /// configured device role. Guests require an explicit role and scope.
    #[arg(long, value_enum)]
    role: Option<RoleArg>,
    /// Guest's independently verified person UUID (version 4 or 7).
    #[arg(
        long,
        value_name = "UUID",
        requires = "role",
        required_if_eq("role", "guest")
    )]
    person: Option<Uuid>,
    /// Stable bot UUID the guest may discover. Repeat for up to 64 bots.
    #[arg(
        long,
        value_name = "UUID",
        requires = "role",
        required_if_eq("role", "guest")
    )]
    bot: Vec<BotId>,
    /// Exclusive guest access deadline in Unix milliseconds.
    #[arg(
        long,
        value_name = "MS",
        requires = "role",
        required_if_eq("role", "guest")
    )]
    expires_at: Option<i64>,
    /// What to call the device, such as `owen's phone`. Defaults to the name
    /// the device gives.
    #[arg(long, value_name = "TEXT")]
    label: Option<String>,
    /// The `host:port` the device reaches the server at, such as the
    /// server's tailnet name. Defaults to the first address the server
    /// listens on, with this machine's host name in place of `0.0.0.0`.
    #[arg(long, value_name = "HOST:PORT")]
    address: Option<String>,
    /// Print the code as JSON, with its pairing URI, and no QR code.
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum RoleArg {
    Operator,
    Observer,
    Guest,
}

enum Invitation {
    Standard(Option<DeviceRole>),
    Guest(Uuid, Timestamp),
}

impl Pair {
    fn invitation(&self) -> Result<Invitation, &'static str> {
        match (self.role, self.person, self.bot.is_empty(), self.expires_at) {
            (Some(RoleArg::Guest), Some(person), false, Some(expires)) => {
                Ok(Invitation::Guest(person, Timestamp(expires)))
            }
            (Some(RoleArg::Operator), None, true, None) => {
                Ok(Invitation::Standard(Some(DeviceRole::Operator)))
            }
            (Some(RoleArg::Observer), None, true, None) => {
                Ok(Invitation::Standard(Some(DeviceRole::Observer)))
            }
            (None, None, true, None) => Ok(Invitation::Standard(None)),
            _ => Err(
                "guest invitations require --role guest, --person, --bot and --expires-at together",
            ),
        }
    }
}

fn role_name(role: DeviceRole) -> &'static str {
    match role {
        DeviceRole::Operator => "operator",
        DeviceRole::Observer => "observer",
        DeviceRole::Guest => "guest",
    }
}

#[derive(Subcommand)]
pub enum HostCommand {
    /// Add a daemon on another machine to `[hosts]` as `NAME`: pair with it
    /// over TCP from the pairing URI `botd pair` printed there, or reach it
    /// over SSH with `--ssh`.
    Add(HostAdd),
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("how").required(true).args(["uri", "ssh"])))]
pub struct HostAdd {
    /// The name of the host in `[hosts]`, as `botd --host NAME` takes it.
    name: String,
    /// The pairing URI, `botd-pair://<host>:<port>?code=…&fp=…`.
    uri: Option<String>,
    /// Reach the daemon with `ssh <SSH> botd bridge` in place of pairing.
    #[arg(long, value_name = "HOST")]
    ssh: Option<String>,
    /// What the daemon calls this device. Defaults to this machine's host
    /// name.
    #[arg(long, value_name = "NAME")]
    device: Option<String>,
}

#[derive(Args)]
pub struct Devices {
    #[command(subcommand)]
    command: Option<DevicesCommand>,
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
enum DevicesCommand {
    #[command(flatten)]
    Proposal(proposals::Command),
    /// Forget a device and close its connections. It must pair again.
    Revoke {
        /// The device's name, as `botd devices` lists it.
        device: String,
    },
}

/// `botd pair`: makes a one-time code and prints it with its pairing URI and
/// a QR code of the URI.
pub fn pair_device(args: &Pair, flags: &[String]) -> ExitCode {
    let invitation = match args.invitation() {
        Ok(invitation) => invitation,
        Err(message) => return fail(message).0,
    };
    run(flags, async move |client| {
        let code = match invitation {
            Invitation::Standard(role) => {
                client.create_pairing_code(role, args.label.clone()).await
            }
            Invitation::Guest(person, expires) => {
                client
                    .create_guest_code(person, args.bot.clone(), expires, args.label.clone())
                    .await
            }
        }
        .map_err(fail)?;
        let server = client.describe_server().await.map_err(fail)?.name;
        let uri = uri(&code, args.address.as_deref(), &server)?;
        if args.json {
            let mut value = serde_json::to_value(&code).map_err(fail)?;
            value["uri"] = uri.to_string().into();
            println!("{value:#}");
            return Ok(());
        }
        let text = uri.to_string();
        println!("On the device, scan the code or run:\n\n  botd host add {server} '{text}'\n");
        if let Ok(qr) = qrcode::QrCode::new(text.as_bytes()) {
            // Light modules drawn, dark ones left blank: right on the dark
            // background most terminals have.
            let drawn = qr
                .render::<qrcode::render::unicode::Dense1x2>()
                .dark_color(qrcode::render::unicode::Dense1x2::Light)
                .light_color(qrcode::render::unicode::Dense1x2::Dark)
                .quiet_zone(true)
                .build();
            println!("{drawn}\n");
        }
        let role = role_name(code.role);
        println!("code         {}", code.code);
        println!("fingerprint  {}", code.fingerprint);
        println!("role         {role}");
        if let Some(expires) = args.expires_at {
            println!("code expiry  {} (Unix ms)", code.expires_at.0);
            println!("access ends  {expires} (Unix ms)");
        } else {
            println!("works        once, for 5 minutes");
        }
        println!("\n{}", code.notice);
        Ok(())
    })
}

/// The pairing URI for `code`, at `address` or the server's first.
fn uri(code: &PairingCode, address: Option<&str>, server: &str) -> Result<PairingUri, Failed> {
    let address = if let Some(address) = address {
        address.to_owned()
    } else {
        let first = code
            .addresses
            .first()
            .ok_or_else(|| fail("the server listens on no address"))?;
        reachable(first)
    };
    if !address
        .rsplit_once(':')
        .is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok())
    {
        return Err(fail(format!("`{address}` is not a `host:port`")));
    }
    Ok(PairingUri {
        address,
        code: code.code.clone(),
        fingerprint: botd_client::protocol::pairing::Fingerprint::parse(&code.fingerprint),
        name: Some(server.to_owned()),
    })
}

/// A bound address another machine can use: one bound to every interface
/// takes this machine's host name.
fn reachable(bound: &str) -> String {
    match bound.parse::<std::net::SocketAddr>() {
        Ok(addr) if addr.ip().is_unspecified() => format!("{}:{}", host_name(), addr.port()),
        _ => bound.to_owned(),
    }
}

fn host_name() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

/// `botd host add`: pairs with the daemon the URI names, keeps what pairing
/// gave in the credentials file, and adds a TCP route to `[hosts.<name>]`.
pub fn host(command: HostCommand, flags: &[String]) -> ExitCode {
    let HostCommand::Add(args) = command;
    let (paths, config) = match crate::serve::load("botd", flags) {
        Ok((paths, effective)) => (paths, effective.config),
        Err(code) => return code,
    };
    if botd_config::value::Scalar::parse_str(&args.name)
        .map(|_: botd_config::value::NameRef| ())
        .is_err()
        || args.name.is_empty()
    {
        return fail(format!(
            "`{}` cannot name a host: use lowercase letters, digits and `-`",
            args.name
        ))
        .0;
    }
    if let Some(ssh) = &args.ssh {
        let route = format!(
            r#"{{ kind = "bridge", command = ["ssh", {}, "botd", "bridge"] }}"#,
            quoted(ssh)
        );
        let code = add_route(&paths, &config, &args.name, &route);
        if code == ExitCode::SUCCESS {
            println!("`botd --host {}` connects over `ssh {ssh}`.", args.name);
        }
        return code;
    }
    let uri = match PairingUri::parse(args.uri.as_deref().unwrap_or_default()) {
        Ok(uri) => uri,
        Err(e) => return fail(e).0,
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return fail(format!("starting the async runtime: {e}")).0,
    };
    let device = args.device.clone().unwrap_or_else(host_name);
    let client = format!("bot {}", env!("CARGO_PKG_VERSION"));
    let paired = match runtime.block_on(pair(
        &uri.address,
        &uri.code,
        uri.fingerprint,
        Some(&device),
        &client,
    )) {
        Ok(paired) => paired,
        Err(e) => return fail(e).0,
    };
    let credentials = Credentials::new(paths.path(Location::ClientCredentials));
    if let Err(e) = credentials.store(&args.name, &paired.credential) {
        return fail(format!("saving what pairing gave: {e}")).0;
    }
    let route = format!(r#"{{ kind = "tcp", address = {} }}"#, quoted(&uri.address));
    let code = add_route(&paths, &config, &args.name, &route);
    if code != ExitCode::SUCCESS {
        return code;
    }
    let role = match paired.role {
        Role::Operator => "an operator",
        Role::Observer => "an observer",
        Role::Guest => "a directory guest",
        Role::Agent | Role::Unknown => "an unrecognized device role",
    };
    println!(
        "Paired with {} as `{}`, {role}. `botd --host {}` connects over TCP.",
        paired.server, paired.credential.device, args.name
    );
    ExitCode::SUCCESS
}

/// Adds `new`, a route as TOML, to the host `name`, after the routes it
/// has, unless it has that one already.
fn add_route(paths: &XdgPaths, config: &Config, name: &str, new: &str) -> ExitCode {
    let mut routes: Vec<String> = Vec::new();
    for route in config
        .hosts
        .get(name)
        .map(|h| h.routes.as_slice())
        .unwrap_or_default()
    {
        routes.push(match route {
            Configured::Socket { path: None } => r#"{ kind = "socket" }"#.to_owned(),
            Configured::Socket { path: Some(path) } => {
                format!(r#"{{ kind = "socket", path = {} }}"#, quoted(path))
            }
            Configured::Bridge { command } => {
                let words: Vec<String> = command.iter().map(|w| quoted(w)).collect();
                format!(r#"{{ kind = "bridge", command = [{}] }}"#, words.join(", "))
            }
            Configured::Tcp { address } => {
                format!(
                    r#"{{ kind = "tcp", address = {} }}"#,
                    quoted(address.as_str())
                )
            }
        });
    }
    if routes.iter().any(|r| r == new) {
        return ExitCode::SUCCESS;
    }
    routes.push(new.to_owned());
    let change = ConfigChange::Set {
        file: ConfigFile::Settings,
        key: format!("hosts.{name}.routes"),
        value: format!("[{}]", routes.join(", ")),
    };
    crate::configure::make(paths, &change)
}

/// A TOML basic string: JSON's escapes are TOML's.
fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| format!("\"{text}\""))
}

impl Devices {
    /// Owner proposal operations never follow a configured host or bridge.
    pub fn local_proposal(&self) -> bool {
        matches!(
            &self.command,
            Some(DevicesCommand::Proposal(
                proposals::Command::GrantProposal { .. }
                    | proposals::Command::ReadProposal { .. }
                    | proposals::Command::RunProposal { .. }
                    | proposals::Command::ReleaseProposal { .. }
                    | proposals::Command::RevokeProposal { .. }
            ))
        )
    }
}

/// `botd devices`: lists the paired devices, or revokes one.
pub fn devices(args: Devices, flags: &[String]) -> ExitCode {
    if let Some(DevicesCommand::Proposal(command)) = args.command {
        return proposals::execute(command, flags);
    }
    run(flags, async move |client| {
        if let Some(DevicesCommand::Revoke { device }) = args.command {
            let device = DeviceName::new(&device).map_err(fail)?;
            let closed = client.revoke_device(device.clone()).await.map_err(fail)?;
            println!("Revoked {device}; closed {closed} of its connections.");
            return Ok(());
        }
        let devices = client.list_devices().await.map_err(fail)?;
        if args.json {
            println!("{:#}", serde_json::to_value(&devices).map_err(fail)?);
            return Ok(());
        }
        if devices.is_empty() {
            eprintln!("No device is paired. `botd pair` makes a code to pair one.");
        }
        for d in devices {
            let role = role_name(d.role);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            let seen = d.last_seen.map_or_else(
                || "never".to_owned(),
                |t| format!("{} ago", crate::time::age(now - t.0)),
            );
            println!(
                "{}  {role}  {}  last seen {seen}  {} open",
                d.device, d.member, d.connections
            );
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command};
    use clap::Parser as _;

    #[test]
    fn guest_options_never_fall_back_to_the_default_or_an_explicit_broader_role() {
        let args = [
            "botd",
            "pair",
            "--role",
            "guest",
            "--person",
            "98f7c814-7286-4136-a4c0-01657d56643d",
            "--bot",
            "34d72505-d9b9-4e67-baac-b13a69540a1f",
            "--expires-at",
            "4000000000000",
        ];
        let parse = |argv: Vec<&str>| {
            let Command::Pair(pair) = Cli::try_parse_from(argv).ok()?.command else {
                return None;
            };
            pair.invitation().ok()
        };
        assert!(matches!(
            parse(args.to_vec()),
            Some(Invitation::Guest(_, _))
        ));
        for i in (2..args.len()).step_by(2) {
            assert!(parse(args[..i].iter().chain(&args[i + 2..]).copied().collect()).is_none());
        }
        for role in ["observer", "operator"] {
            let mut broader = args;
            broader[3] = role;
            assert!(parse(broader.to_vec()).is_none());
        }
        assert!(matches!(
            parse(vec!["botd", "pair"]),
            Some(Invitation::Standard(None))
        ));
    }
}
