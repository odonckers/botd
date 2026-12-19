//! Where the model is: a provider's API, its key, and the requests sent to
//! it.

use std::fmt;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::conversation::Message;
use crate::models::{self, Model};
use crate::turn::Stop;
use crate::wire;

/// How many times a call is repeated when the server is busy.
const RETRIES: u32 = 2;

/// The wire format a provider's API speaks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Api {
    /// Mistral's chat completions API.
    Mistral,
    /// Any OpenAI-compatible chat completions server.
    Openai,
}

impl Api {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mistral => "mistral",
            Self::Openai => "openai",
        }
    }
}

/// An API key. It prints as nothing, so no log line can carry it.
#[derive(Clone)]
pub struct Key(String);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(<redacted>)")
    }
}

impl Key {
    /// A key, or `None` for an empty one.
    pub fn new(key: String) -> Option<Self> {
        (!key.is_empty()).then_some(Self(key))
    }

    /// The key itself, for a caller that must keep it out of what its
    /// tools see.
    pub fn secret(&self) -> &str {
        &self.0
    }

    /// The header value, marked sensitive so the HTTP stack keeps it out of
    /// its own logs too.
    fn header(&self) -> Result<HeaderValue, String> {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", self.0))
            .map_err(|_| "the API key is not a valid header value".to_owned())?;
        value.set_sensitive(true);
        Ok(value)
    }
}

/// A model provider: its wire format, where it takes requests, its key, and
/// the HTTP client that reaches it. The key goes only on requests to
/// `base_url`.
#[derive(Clone, Debug)]
pub struct Provider {
    api: Api,
    base_url: String,
    key: Option<Key>,
    client: reqwest::Client,
}

impl Provider {
    /// A provider at `base_url`, such as `https://api.mistral.ai/v1`,
    /// reached with `client`. The caller builds the client, so its proxy,
    /// timeouts and user agent are the caller's.
    pub fn new(api: Api, base_url: String, key: Option<Key>, client: reqwest::Client) -> Self {
        Self {
            api,
            base_url,
            key,
            client,
        }
    }

    pub fn api(&self) -> Api {
        self.api
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn key(&self) -> Option<&Key> {
        self.key.as_ref()
    }

    fn url(&self, route: &str) -> String {
        format!("{}/{route}", self.base_url.trim_end_matches('/'))
    }

    fn authorized(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::RequestBuilder, String> {
        match &self.key {
            Some(key) => Ok(request.header(AUTHORIZATION, key.header()?)),
            None => Ok(request),
        }
    }

    /// A POST to the model's API, with the key.
    fn post(&self, route: &str) -> Result<reqwest::RequestBuilder, String> {
        self.authorized(self.client.post(self.url(route)))
    }

    /// The models the API lists, less `hidden`.
    pub async fn models(&self, hidden: &[String]) -> Result<Vec<Model>, String> {
        let request = self.authorized(self.client.get(self.url("models")))?;
        let response = request
            .send()
            .await
            .map_err(|e| format!("listing models: {}", e.without_url()))?;
        if !response.status().is_success() {
            return Err(format!(
                "listing models: the server answered {}",
                response.status()
            ));
        }
        let body: Value = response
            .json()
            .await
            .map_err(|e| format!("listing models: {}", e.without_url()))?;
        Ok(models::from_reply(self.api, &body, hidden))
    }

    /// Sends a streamed request, repeating it a couple of times when the
    /// server is busy. Gives the server's own words when it refuses.
    pub(crate) async fn send(
        &self,
        body: &Value,
        cancel: &CancellationToken,
    ) -> Result<reqwest::Response, Stop> {
        let mut attempt = 0;
        loop {
            let request = self
                .post("chat/completions")
                .map_err(Stop::Failed)?
                .json(body);
            let sent = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(Stop::Interrupted),
                sent = request.send() => sent,
            };
            let retry = match sent {
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) => {
                    let status = response.status();
                    if matches!(status.as_u16(), 429 | 502 | 503 | 504) && attempt < RETRIES {
                        true
                    } else {
                        return Err(Stop::Failed(refusal(
                            status,
                            &response.text().await.unwrap_or_default(),
                        )));
                    }
                }
                Err(e) if attempt < RETRIES && (e.is_connect() || e.is_timeout()) => true,
                Err(e) => {
                    return Err(Stop::Failed(format!(
                        "the model's API at {} did not answer: {}",
                        self.base_url,
                        e.without_url()
                    )));
                }
            };
            debug_assert!(retry);
            attempt += 1;
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(Stop::Interrupted),
                () = tokio::time::sleep(Duration::from_secs(u64::from(attempt) * 2)) => {}
            }
        }
    }

    /// One model call with no tools and no stream, as compacting a
    /// conversation makes. Returns the reply's text, which may be empty.
    pub async fn complete(
        &self,
        model: &str,
        system: &str,
        messages: &[Message],
    ) -> Result<String, String> {
        let body = wire::request_body(self.api, model, system, messages, &[], false);
        let response = self
            .post("chat/completions")?
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                format!(
                    "the model's API at {} did not answer: {}",
                    self.base_url,
                    e.without_url()
                )
            })?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if !status.is_success() {
            return Err(refusal(status, &text));
        }
        let parsed: Value =
            serde_json::from_str(&text).map_err(|e| format!("unreadable reply: {e}"))?;
        Ok(wire::text_of_completion(&parsed).unwrap_or_default())
    }
}

/// The server's own words for a refusal, or the status when it gave none.
fn refusal(status: reqwest::StatusCode, body: &str) -> String {
    let message = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        let error = v.get("error").unwrap_or(&v);
        error
            .get("message")
            .or_else(|| v.get("message"))
            .or_else(|| v.get("detail"))
            .map(|m| m.as_str().map_or_else(|| m.to_string(), str::to_owned))
    });
    let message = message.unwrap_or_else(|| body.chars().take(300).collect());
    let hint = if matches!(status.as_u16(), 401 | 403) {
        ". Check the profile's API key"
    } else {
        ""
    };
    format!(
        "the model's API answered {status}: {}{hint}",
        message.trim()
    )
}
