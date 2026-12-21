use botd_protocol::discovery::{Scope, receive};
use serde_json::{Value, json};

#[test]
fn shared_candidates() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/contacts-v1.json")).unwrap();
    let now = fixture["now"].as_u64().unwrap();
    let enabled = Scope::Private("fixture");
    for row in fixture["daemons"].as_array().unwrap() {
        let endpoint = row["configured"].as_str().unwrap();
        let scope = if row["announcement"].is_null() {
            Scope::default()
        } else {
            enabled
        };
        let bytes = scope.offer(endpoint, now, now + 60_000);
        if row["authenticated"]["server"] == "quiet" {
            assert!(bytes.is_none());
            continue;
        }
        let bytes = bytes.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            row["announcement"]
        );
        let hint = receive(&bytes, now).unwrap();
        assert_eq!(hint.endpoint(), endpoint);
        assert!(hint.valid_at(now + 59_999));
        assert!(!hint.valid_at(now + 60_000));
        assert!(receive(&bytes, now + 60_000).is_none());
        assert!(receive(&bytes, now - 60_001).is_none());
    }
    assert!(
        Scope::Private(" ")
            .offer("a.example:1", now, now + 1)
            .is_none()
    );
}

#[test]
fn reject_untrusted_extensions_and_malformed_endpoints() {
    for endpoint in [
        "user@a.example:1",
        "a.example:1/path",
        "a.example:01",
        "a.example:65536",
        "a.example:0",
        "bad..example:1",
        "a.-example:1",
        "127.0.0.1:1",
        "A.example:1",
        "a.example:+1",
    ] {
        let bytes = json!({"v":1,"endpoint":endpoint,"expires_at":101}).to_string();
        assert!(receive(bytes.as_bytes(), 100).is_none(), "{endpoint}");
        assert!(
            Scope::Private("fixture")
                .offer(endpoint, 100, 101)
                .is_none()
        );
    }
    let good = r#"{"v":1,"endpoint":"a.example:65535","expires_at":120000}"#;
    assert!(receive(good.as_bytes(), 0).is_some());
    for bad in [
        String::from(r#"[1,"a.example:1",100]"#),
        good.replace("1,", "2,"),
        good.replace("1,", r#"1,"v":1,"#),
        good.replace("1,", r#"1,"role":"operator","#),
        format!("{good}{}", " ".repeat(512)),
        format!("{good}[]"),
    ] {
        assert!(receive(bad.as_bytes(), 0).is_none());
    }
}

#[test]
fn shared_authenticated_expectations() {
    use botd_protocol::{Role, pairing::Fingerprint};
    let fixture: Value = serde_json::from_str(include_str!("fixtures/contacts-v1.json")).unwrap();
    let rows = fixture["daemons"].as_array().unwrap();
    let find = |name: &Value| {
        let row = rows
            .iter()
            .find(|r| r["authenticated"]["server"] == *name)
            .unwrap();
        let auth = &row["authenticated"];
        let pin = Fingerprint::parse(auth["fingerprint"].as_str().unwrap()).unwrap();
        let role: Role = serde_json::from_value(auth["role"].clone()).unwrap();
        assert_eq!(row["may_send"], role == Role::Operator);
        assert_eq!(row["address"], format!("chief@{}", name.as_str().unwrap()));
        (pin, auth["bot"].clone(), role)
    };
    for check in fixture["checks"].as_array().unwrap() {
        let (pin, bot, _) = find(&check["saved"]);
        let (actual, id, role) = find(&check["connected"]);
        assert_eq!(bot, id);
        let result = if pin != actual {
            "wrong_daemon"
        } else if role != Role::Operator {
            "forbidden"
        } else {
            "resolve"
        };
        assert_eq!(result, check["expect"]);
    }
}

#[test]
fn sdk_discovery_vectors() {
    // botd-sdk e40359d3, testing/contacts/discovery.json. Preserve the raw
    // strings so duplicate keys, numeric types and byte limits are tested.
    #[derive(serde::Deserialize)]
    struct Cases {
        now: u64,
        valid: Vec<String>,
        invalid: Vec<String>,
    }
    let cases: Cases = serde_json::from_str(include_str!("fixtures/discovery.json")).unwrap();
    assert_eq!((cases.valid.len(), cases.invalid.len()), (4, 32));
    for (i, data) in cases.valid.iter().enumerate() {
        let hint = receive(data.as_bytes(), cases.now).unwrap_or_else(|| panic!("valid {i}"));
        let record: Value = serde_json::from_str(data).unwrap();
        assert_eq!(hint.endpoint(), record["endpoint"]);
        assert_eq!(hint.expires_at(), record["expires_at"]);
        assert!(!hint.valid_at(hint.expires_at()));
    }
    for (i, data) in cases.invalid.iter().enumerate() {
        assert!(receive(data.as_bytes(), cases.now).is_none(), "invalid {i}");
    }
}
