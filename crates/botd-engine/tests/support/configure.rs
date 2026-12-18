//! What the tests of `configure` share: a team whose bots may write the
//! files under a folder of their own, and a change as an agent sends it.

#![allow(dead_code, reason = "each test binary uses part of the support")]

use std::path::{Path, PathBuf};

use botd_domain::ConfigChange;
use botd_engine::{Engine, ToolError};
use serde_json::{Value, json};

use super::Env;
use super::team::team_with;

pub fn config_dir(root: &Path) -> PathBuf {
    root.join("config").join("botd")
}

pub fn bot_file(root: &Path, name: &str) -> String {
    std::fs::read_to_string(config_dir(root).join("bots").join(format!("{name}.toml"))).unwrap()
}

pub async fn team(
    env: &Env,
    root: &Path,
    tables: [&str; 3],
) -> (Engine, [botd_domain::ThreadId; 3]) {
    let dir = config_dir(root);
    team_with(env, root, tables, move |config| {
        config.config_dir = Some(dir);
    })
    .await
}

pub fn set(file: &Value, key: &str, value: &str) -> Value {
    let mut change = json!({"change": "set", "key": key, "value": value});
    change
        .as_object_mut()
        .unwrap()
        .extend(file.as_object().unwrap().clone());
    change
}

pub fn settings() -> Value {
    json!({"file": "settings"})
}

pub fn bot(name: &str) -> Value {
    json!({"file": "bot", "name": name})
}

pub async fn configure(
    engine: &Engine,
    thread: botd_domain::ThreadId,
    change: Value,
) -> Result<Value, ToolError> {
    super::standing::in_turn(engine, thread).await;
    let change: ConfigChange = serde_json::from_value(change).unwrap();
    let outcome = engine.configure_for_agent(thread, change).await?;
    Ok(serde_json::to_value(outcome).unwrap())
}
