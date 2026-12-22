//! Run the abrupt-exit check in its own test binary. A child inherits other
//! threads' open registry locks between fork and exec, even with CLOEXEC.
//! That window can spuriously block a concurrent close-and-reopen test.
use botd_server::links::Registry;

#[path = "support/registry.rs"]
mod fixture;
use fixture::{authority, directory};

#[test]
fn a_separate_process_can_authenticate_and_revoke_before_abrupt_exit() {
    use std::io::{Read as _, Write as _};
    use std::process::{Command, Stdio};
    let local = authority("home", 1);
    let peer = authority("nas", 2);
    if std::env::var_os("BOTD_LINKS_CHILD").is_some() {
        let mut bytes = [0; 32];
        std::io::stdin().read_exact(&mut bytes).unwrap();
        let mut registry = Registry::open(std::path::Path::new("."), &local).unwrap();
        assert!(registry.authenticate(&peer, &bytes).is_some());
        registry
            .revoke(&peer, registry.version(&peer).unwrap())
            .unwrap();
        // Skip Rust destructors: returning from revoke must suffice.
        std::process::exit(42);
    }
    let dir = directory();
    let mut registry = Registry::open(dir.path(), &local).unwrap();
    let token = registry.enroll(&peer).unwrap();
    drop(registry);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .current_dir(dir.path())
        .args([
            "--exact",
            "a_separate_process_can_authenticate_and_revoke_before_abrupt_exit",
        ])
        .env("BOTD_LINKS_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(token.expose())
        .unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(42));
    let reopened = Registry::open(dir.path(), &local).unwrap();
    assert!(reopened.authenticate(&peer, token.expose()).is_none());
}
