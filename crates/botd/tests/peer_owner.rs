//! Agent commands cannot switch to an offline owner operation.
use std::process::Command;

#[test]
fn agent_is_refused_before_profile_access() {
    let dir = tempfile::tempdir().unwrap();
    let receiver_key = "ab".repeat(32);
    let sender_key = "cd".repeat(32);
    for args in [
        &[
            "peer-admin",
            "init",
            ".",
            "--name",
            "example",
            "--role",
            "sender",
        ][..],
        &["peer-send", ".", "00000000-0000-0000-0000-000000000001"],
        &[
            "peer-revoke",
            "--receiver-name",
            "nas",
            "--receiver-issuer",
            "00000000-0000-0000-0000-000000000001",
            "--receiver-key",
            &receiver_key,
            "--sender-name",
            "mac",
            "--sender-issuer",
            "00000000-0000-0000-0000-000000000002",
            "--sender-key",
            &sender_key,
            "--enrollment",
            "00000000-0000-0000-0000-000000000003",
            "--revision",
            "7",
        ],
        &["serve", "--peer-receiver", "."],
        &["serve", "--peer-sender", "."],
        &[
            "peer-dispatch",
            "00000000-0000-0000-0000-000000000001",
            "00000000-0000-0000-0000-000000000002",
        ],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_botd"))
            .current_dir(dir.path())
            .arg(args[0])
            .args(&args[1..])
            .env("HOME", dir.path())
            .env(botd_engine::AGENT_MARKER, "1")
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(
            String::from_utf8(result.stderr)
                .unwrap()
                .contains("outside an agent process")
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
