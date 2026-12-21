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

#[test]
fn conditional_form_fixture_uses_only_projected_settings() {
    use botd_protocol::{BotSettingEdit, ErrorCode};
    let f: Value = serde_json::from_str(include_str!("fixtures/conditional-form-v1.json")).unwrap();
    for key in ["read", "save"] {
        let request: RequestBody = serde_json::from_value(f[key].clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), f[key]);
    }
    for key in ["snapshot", "saved"] {
        let response: ResponseBody = serde_json::from_value(f[key].clone()).unwrap();
        assert_eq!(serde_json::to_value(response).unwrap(), f[key]);
    }
    assert_eq!(
        serde_json::to_value(BotSettingEdit::ClearDescription).unwrap(),
        f["clear"]
    );
    for code in f["errors"].as_array().unwrap() {
        assert_ne!(
            serde_json::from_value::<ErrorCode>(code.clone()).unwrap(),
            ErrorCode::Unknown
        );
    }
    let mut mixed = f["save"].clone();
    mixed["edits"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"op":"set_access"}));
    assert!(serde_json::from_value::<RequestBody>(mixed).is_err());
}

#[test]
fn animation_control_distinguishes_unsupported_from_unset() {
    use botd_protocol::BotSettingEdit;
    let legacy: Value =
        serde_json::from_str(include_str!("fixtures/conditional-form-v1.json")).unwrap();
    let current: Value =
        serde_json::from_str(include_str!("fixtures/avatar-form-v1.json")).unwrap();
    for (fixture, supported) in [(&legacy, false), (&current, true)] {
        let snapshot: ResponseBody = serde_json::from_value(fixture["snapshot"].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&snapshot).unwrap(),
            fixture["snapshot"]
        );
        let ResponseBody::BotSettings { settings } = snapshot else {
            panic!("expected settings")
        };
        assert_eq!(settings.avatar.is_some(), supported);
        assert_eq!(settings.avatar.and_then(|v| v.value), None);
    }
    let save: RequestBody = serde_json::from_value(current["save"].clone()).unwrap();
    assert_eq!(serde_json::to_value(save).unwrap(), current["save"]);
    assert_eq!(
        serde_json::to_value(BotSettingEdit::ClearAvatar).unwrap(),
        current["clear"]
    );
}

#[test]
fn atomic_pair_requires_an_explicit_capability() {
    let atomic: Value = serde_json::from_str(include_str!("fixtures/atomic-form-v1.json")).unwrap();
    for (json, supported) in [
        (include_str!("fixtures/conditional-form-v1.json"), false),
        (include_str!("fixtures/avatar-form-v1.json"), false),
        (include_str!("fixtures/atomic-form-v1.json"), true),
    ] {
        let fixture: Value = serde_json::from_str(json).unwrap();
        let snapshot: ResponseBody = serde_json::from_value(fixture["snapshot"].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&snapshot).unwrap(),
            fixture["snapshot"]
        );
        let ResponseBody::BotSettings { settings } = snapshot else {
            panic!("expected bot settings")
        };
        assert_eq!(settings.atomic_description_avatar, supported);
    }
    for edits in [&atomic["save"]["edits"], &atomic["clear"]] {
        let mut body = atomic["save"].clone();
        body["edits"] = edits.clone();
        let request: RequestBody = serde_json::from_value(body.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), body);
    }
    let mut future = atomic["save"].clone();
    future["edits"][1]["op"] = "set_contact".into();
    assert!(serde_json::from_value::<RequestBody>(future).is_err());
}

#[test]
fn model_impact_examples_never_return_settings() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/model-impact-v1.json")).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let request: RequestBody = serde_json::from_value(case["request"].clone()).unwrap();
        let response: ResponseBody = serde_json::from_value(case["response"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), case["request"]);
        assert_eq!(serde_json::to_value(&response).unwrap(), case["response"]);
        let RequestBody::PreviewBotModel { bot, .. } = request else {
            panic!("expected preview")
        };
        let ResponseBody::BotModelImpact {
            bot: target,
            replace_thread,
        } = response
        else {
            panic!("expected impact")
        };
        assert_eq!(target, bot);
        assert_eq!(
            case["response"],
            serde_json::json!({"kind":"bot_model_impact","bot":bot,"replace_thread":replace_thread})
        );
    }
}
