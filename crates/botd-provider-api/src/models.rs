//! The models an API instance offers, from its own `/models` route.

use serde_json::Value;

use crate::Api;

/// One model the API lists.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Model {
    pub id: String,
}

/// The models in a `/models` reply. For Mistral only those whose
/// capabilities say they can call functions, because the loop is all tool
/// calls; for an OpenAI-compatible server every model, since its list says
/// nothing about it. `hidden` leaves ids out.
pub fn from_reply(api: Api, reply: &Value, hidden: &[String]) -> Vec<Model> {
    let mut models: Vec<Model> = reply
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| match api {
            Api::Mistral => m
                .get("capabilities")
                .and_then(|c| c.get("function_calling"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            Api::Openai => true,
        })
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .filter(|id| !hidden.iter().any(|h| h == id))
        .map(|id| Model { id: id.to_owned() })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup();
    models
}
