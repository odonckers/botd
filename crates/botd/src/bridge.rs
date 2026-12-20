//! `botd bridge`: the far end of a bridge route. A client on another
//! machine runs it over SSH or any other command, and it copies bytes
//! between its standard input and output and this machine's local socket.

use std::process::ExitCode;

use botd_client::{Host, LOCAL, Route, open_socket};
use botd_config::Location;
use clap::Args;

use crate::session::{autostart, fail};

#[derive(Args)]
pub struct Bridge {}

/// Connects to the local socket, starting a server when none runs and the
/// `local` host allows it, then copies bytes both ways until either side
/// closes. It reads and writes no frames itself.
pub fn bridge(_args: &Bridge, flags: &[String]) -> ExitCode {
    let (paths, config) = match crate::serve::load("botd", flags) {
        Ok((paths, effective)) => (paths, effective.config),
        Err(code) => return code,
    };
    // The `local` host's first socket route, which may name its own path.
    let local = Host::pick(&config, &paths, Some(LOCAL)).ok();
    let socket = local
        .as_ref()
        .and_then(|host| {
            host.routes.iter().find_map(|route| match route {
                Route::Socket(path) => Some(path.clone()),
                Route::Bridge(_) | Route::Tcp(_) => None,
            })
        })
        .unwrap_or_else(|| paths.path(Location::Socket));
    let starts = local.is_some_and(|host| host.autostart);
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return fail(format!("starting the async runtime: {e}")).0,
    };
    let code = runtime.block_on(async {
        let started = if starts {
            autostart(&paths, &config, &socket)
        } else {
            None
        };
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
        let ended = tokio::select! {
            ended = tokio::io::copy(&mut stdin, &mut to_server) => ended,
            ended = tokio::io::copy(&mut from_server, &mut stdout) => ended,
        };
        match ended {
            Ok(_) => ExitCode::SUCCESS,
            Err(e) => fail(format!("the bridge broke: {e}")).0,
        }
    });
    // A read of standard input may still be blocked on its thread, when the
    // server closed first. It must not keep the bridge running.
    runtime.shutdown_background();
    code
}
