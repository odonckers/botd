//! `botd pair`, `botd host add` and `botd devices`: pairing a device with a
//! daemon over TCP, and seeing and revoking the devices paired with one.

use std::process::ExitCode;

use botd_client::domain::{ConfigChange, ConfigFile, DeviceName};
use botd_client::protocol::pairing::PairingUri;
use botd_client::protocol::{DeviceRole, PairingCode, Role};
use botd_client::{Credentials, pair};
use botd_config::value::Route as Configured;
use botd_config::{Config, Location, XdgPaths};
use clap::{Args, Subcommand, ValueEnum};

use crate::session::{Failed, fail, run};

#[derive(Args)]
pub struct Pair {
    /// What the device may do: `operator` (everything) or `observer` (read
    /// only). Defaults to `[server] default_device_role`.
    #[arg(long, value_enum)]
    role: Option<RoleArg>,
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
    /// Forget a device and close its connections. It must pair again.
    Revoke {
        /// The device's name, as `botd devices` lists it.
        device: String,
    },
}

/// `botd pair`: makes a one-time code and prints it with its pairing URI and
/// a QR code of the URI.
pub fn pair_device(args: &Pair, flags: &[String]) -> ExitCode {
    let role = args.role.map(|r| match r {
        RoleArg::Operator => DeviceRole::Operator,
        RoleArg::Observer => DeviceRole::Observer,
    });
    run(flags, async move |client| {
        let code = client
            .create_pairing_code(role, args.label.clone())
            .await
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
        println!("On the device, scan the code or run:\n\n  bot host add {server} '{text}'\n");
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
        let role = match code.role {
            DeviceRole::Operator => "operator",
            DeviceRole::Observer => "observer",
        };
        println!("code         {}", code.code);
        println!("fingerprint  {}", code.fingerprint);
        println!("role         {role}");
        println!("works        once, for 5 minutes");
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
    let role = if paired.role == Role::Observer {
        "an observer"
    } else {
        "an operator"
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

/// `botd devices`: lists the paired devices, or revokes one.
pub fn devices(args: Devices, flags: &[String]) -> ExitCode {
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
            let role = match d.role {
                DeviceRole::Operator => "operator",
                DeviceRole::Observer => "observer",
            };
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
