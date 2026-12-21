//! Shared wire examples. Only an exact, human-addressable entry may resolve.
use botd_protocol::{RequestBody, ResponseBody};
use serde_json::Value;

#[test]
fn directory_examples_use_the_published_wire() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/contact-directory-v1.json")).unwrap();
    let cases = fixture["queries"].as_array().unwrap();
    for case in cases
        .iter()
        .chain(fixture["changes"][0]["then"].as_array().unwrap())
        .chain([
            &fixture["changes"][1]["then"],
            &fixture["internal"]["exact"],
        ])
    {
        let request: RequestBody = serde_json::from_value(case["request"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), case["request"]);
        let response: ResponseBody = serde_json::from_value(case["response"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&response).unwrap(), case["response"]);
        let ResponseBody::Contacts { entries } = response else {
            panic!("expected contacts")
        };
        match request {
            RequestBody::ListContacts => {
                for entry in entries {
                    assert_eq!(fixture["configured"][entry.name.as_str()], "public");
                }
            }
            RequestBody::ResolveContact { address } => {
                assert!(entries.len() <= 1);
                for entry in entries {
                    assert_eq!(entry.name.as_str(), address.name());
                    assert_eq!(address.daemon_name().as_str(), fixture["server"]);
                }
            }
            _ => panic!("expected a directory request"),
        }
    }
    assert_eq!(
        fixture["internal"]["exact"]["response"]["entries"],
        serde_json::json!([])
    );
    assert_ne!(
        cases[2]["response"]["entries"][0]["id"],
        fixture["changes"][1]["then"]["response"]["entries"][0]["id"]
    );
}

#[test]
fn editor_examples_round_trip_and_future_icons_fall_back() {
    use botd_protocol::{ContactAvatar, ContactEntry};
    let fixture: Value = serde_json::from_str(include_str!("fixtures/bot-editor-v1.json")).unwrap();
    for value in [&fixture["visible"]["request"], &fixture["write"]["request"]] {
        let request: RequestBody = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), *value);
    }
    for value in [&fixture["visible"]["response"], &fixture["write"]["repeat"]] {
        let response: ResponseBody = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(response).unwrap(), *value);
    }
    let mut entry = fixture["visible"]["response"]["entries"][0].clone();
    entry["avatar"] = "future".into();
    assert_eq!(
        serde_json::from_value::<ContactEntry>(entry.clone())
            .unwrap()
            .avatar,
        Some(ContactAvatar::Unknown)
    );
    entry["avatar"] = serde_json::json!({"url":"https://example.invalid"});
    assert!(serde_json::from_value::<ContactEntry>(entry).is_err());
}
