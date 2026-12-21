//! This fixture describes the build's controls, never the contents of a bot file.
use botd_config::{FileKind, describe};
use serde_json::{Value, json};

#[test]
fn conditional_form_coverage_tracks_the_configuration_schema() {
    let schema: Value = serde_json::from_str(&describe::json_schema(FileKind::Bot)).unwrap();
    let mut fields = serde_json::Map::new();
    for (path, def) in FileKind::Bot.schema().keys() {
        let field = path
            .split('.')
            .fold(&schema, |node, key| &node["properties"][key]);
        assert!(field.is_object(), "{path}");
        let exposure = if def.kind.holds_secrets() || def.names_credential {
            "hidden"
        } else {
            match path.as_str() {
                "id" => "identity",
                "description" => "conditional",
                "avatar" => "conditional_if_offered",
                _ => "unsupported",
            }
        };
        let mut entry = json!({"control":exposure});
        for key in ["type", "default", "enum", "writeOnly", "x-botd-applies"] {
            if let Some(value) = field.get(key) {
                entry[key] = value.clone();
            }
        }
        fields.insert(path, entry);
    }
    let expected: Value = serde_json::from_str(include_str!("fixtures/form-fields.json")).unwrap();
    assert_eq!(Value::Object(fields), expected);
}
