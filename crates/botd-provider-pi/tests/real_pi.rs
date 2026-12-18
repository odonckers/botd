//! botd's tools reach the real pi, and nothing else does. Runs only where
//! `BOTD_REAL_PI` names a pi executable (and `node` is installed), since it
//! needs the real program: `BOTD_REAL_PI=$(command -v pi) cargo test -p
//! botd-provider-pi --test real_pi`.
//!
//! `real_pi_tools.mjs` starts pi in RPC mode against a mock model and a mock
//! of botd's tool endpoint, with an `mcp.json` in pi's own folder and another
//! in a trusted project, both naming a server `botd` and one more server that
//! writes a marker when it starts. It requires that the extension reaches
//! only the endpoint it was written for, with the token, in two sessions, and
//! that no server of either file starts or is called.

use std::path::Path;
use std::process::Command;

fn run(control: bool) -> Option<(bool, String)> {
    let pi = std::env::var_os("BOTD_REAL_PI")?;
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut command = Command::new("node");
    command
        .arg(here.join("tests/real_pi_tools.mjs"))
        .arg(pi)
        .arg(here.join("src/tools_extension.mjs"));
    if control {
        command.env("BOTD_CONTROL", "1");
    }
    let out = command.output().expect("node runs");
    Some((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

#[test]
fn only_botds_endpoint_is_reached_whatever_an_mcp_json_names() {
    let Some((ok, said)) = run(false) else {
        eprintln!("skipped: BOTD_REAL_PI is not set");
        return;
    };
    assert!(ok, "{said}");
}

/// The check fails when pi's own MCP extension is loaded, so a pass above
/// means something.
#[test]
fn the_check_catches_pis_own_mcp_support() {
    let Some((ok, said)) = run(true) else {
        eprintln!("skipped: BOTD_REAL_PI is not set");
        return;
    };
    assert!(!ok && said.contains("STARTED"), "{said}");
}
