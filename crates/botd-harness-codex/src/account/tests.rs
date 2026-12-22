use super::*;

#[test]
fn requests_only_local_status() {
    assert_eq!(
        request(8),
        json!({"id":8,"method":"account/read","params":{"refreshToken":false}})
    );
}

#[test]
fn status_drops_identity_and_distinguishes_disabled_auth() {
    for (required, account, expected) in [
        (true, json!(null), Status::SignedOut),
        (false, json!(null), Status::NotRequired),
        (
            true,
            json!({"type":"chatgpt","email":"hidden@example.invalid","workspaceName":"private","planType":"pro"}),
            Status::ChatGpt,
        ),
        (true, json!({"type":"apiKey"}), Status::ApiKey),
        (true, json!({"type":"gcp"}), Status::Unsupported),
    ] {
        let reply = json!({"id":8,"result":{"account":account,"userId":"private","requiresOpenaiAuth":required}});
        assert_eq!(status(&reply.to_string(), 8).unwrap(), expected);
    }
    assert_eq!(
        status(r#"{"id":8,"result":{"requiresOpenaiAuth":true}}"#, 8).unwrap(),
        Status::SignedOut
    );
}

#[test]
fn ambiguous_or_mismatched_replies_never_expose_details() {
    for reply in [
        r#"{"id":8,"error":{"message":"private"}}"#,
        r#"{"id":8,"error":"private","result":{"requiresOpenaiAuth":true}}"#,
        r#"{"id":7,"result":{"requiresOpenaiAuth":true}}"#,
        r#"{"id":8,"id":8,"result":{"requiresOpenaiAuth":true}}"#,
        r#"{"id":8,"result":{"account":{"type":"apiKey"}}}"#,
        r#"{"id":8,"result":{"requiresOpenaiAuth":true,"requiresOpenaiAuth":false}}"#,
        r#"{"id":8,"result":{"requiresOpenaiAuth":true,"account":{"type":"private","type":"chatgpt"}}}"#,
        r#"{"id":8,"result":{"requiresOpenaiAuth":true,"account":["chatgpt"]}}"#,
        r#"{"id":8,"result":[true,null]}"#,
        r#"[8,{"requiresOpenaiAuth":true}]"#,
    ] {
        let error = status(reply, 8).unwrap_err();
        assert!(!format!("{error:?}").contains("private"));
    }
}
