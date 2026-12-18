//! `bot bridge`: the far end of a bridge route. A client on another
//! machine runs it over SSH or any other command, and it copies bytes
//! between its standard input and output and this machine's local socket.

use std::process::ExitCode;

use botd_client::{Host, LOCAL, open_socket};
use botd_config::Location;
use clap::Args;

use crate::session::{autostart, fail};

#[derive(Args)]
pub struct Bridge {}

/// Connects to the local socket, starting a server when none runs and the
/// `local` host allows it, then copies bytes both ways until either side
/// closes. It reads and writes no frames itself.
pub fn bridge(_args: &Bridge, flags: &[String]) -> ExitCode {
    let (paths, config) = match crate::serve::load("bot", flags) {
        Ok((paths, effective)) => (paths, effective.config),
        Err(code) => return code,
    };
    let starts = Host::pick(&config, &paths, Some(LOCAL)).is_ok_and(|host| host.autostart);
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return fail(format!("starting the async runtime: {e}")).0,
    };
    let code = runtime.block_on(async {
        let socket = paths.path(Location::Socket);
        let started = if starts { autostart(&paths) } else { None };
        let stream = match open_socket(&socket, started.as_ref()).await {
            Ok(stream) => stream,
            Err(e) => {
                return fail(format!("no botd server at {}: {e}", socket.display())).0;
            }
        };
        let (mut from_server, mut to_server) = stream.into_split();
        let mut stdin = tokio::io::stdin();
        let mut stdout = tokio::io::stdout();
        // Either direction ending ends the bridge: the client hung up, or
        // the server closed the connection.
        tokio::select! {
            _ = tokio::io::copy(&mut stdin, &mut to_server) => {}
            _ = tokio::io::copy(&mut from_server, &mut stdout) => {}
        }
        ExitCode::SUCCESS
    });
    // A read of standard input may still be blocked on its thread, when the
    // server closed first. It must not keep the bridge running.
    runtime.shutdown_background();
    code
}
