//! The rules on who may call, on bad bodies, and on the curation calls.

use botd_domain::MemoryId;
use hyper::{Method, StatusCode};
use serde_json::{Value, json};

use super::{
    Budget, CURATION, Caller, Cleanup, Probe, Problems, Verdict, Written, id_in, json_of, refusal,
    skip,
};

impl Probe {
    pub(super) async fn agent_required(&self) -> Verdict {
        let body = serde_json::to_vec(&self.request(Budget::default(), None))
            .expect("a request serializes");
        let mut problems = Problems::default();
        let long = "a".repeat(65);
        let tries: Vec<(Caller<'_>, &str, StatusCode, &str)> = if self.over_tcp() {
            vec![
                (
                    Caller::Nobody,
                    "no token",
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                ),
                (
                    Caller::Raw("botd-check-not-a-token"),
                    "an unknown token",
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                ),
            ]
        } else {
            vec![
                (
                    Caller::Nobody,
                    "no Memory-Agent",
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                ),
                (
                    Caller::Raw("Not An Agent"),
                    "Memory-Agent `Not An Agent`",
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                ),
                (
                    Caller::Raw(&long),
                    "a Memory-Agent of 65 characters",
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                ),
            ]
        };
        for (caller, what, status, code) in &tries {
            let reply = self
                .send(*caller, Method::POST, "/v1/prime", Some(body.clone()))
                .await;
            problems.note(refusal(reply, *status, code, &format!("prime with {what}")));
        }
        let named: Vec<&str> = tries.iter().map(|t| t.1).collect();
        problems.verdict(format!("refused prime with {}", named.join(", ")))
    }

    pub(super) async fn person_refused(&mut self) -> Verdict {
        if self.over_tcp() {
            return skip(
                "over TCP the person signs in with a token of their own, which this check does not hold",
            );
        }
        let mut problems = Problems::default();
        let person = Caller::Raw("person");
        let body = serde_json::to_vec(&self.request(Budget::default(), None))
            .expect("a request serializes");
        let reply = self
            .send(person, Method::POST, "/v1/prime", Some(body))
            .await;
        problems.note(refusal(
            reply,
            StatusCode::FORBIDDEN,
            "forbidden",
            "prime as the person",
        ));
        let body = json!({
            "content": format!("botd check {}: written as the person by a server that should have refused it", self.run),
            "kind": "fact",
        });
        let reply = self.remember(person, &body).await;
        problems.note(refusal(
            reply,
            StatusCode::FORBIDDEN,
            "forbidden",
            "remember as the person",
        ));
        problems.verdict("prime and remember as the person answered 403")
    }

    pub(super) async fn bad_body(&mut self) -> Verdict {
        let mut problems = Problems::default();
        let text = format!("botd check {} bad body", self.run);
        let primes: [(&str, Vec<u8>); 3] = [
            ("prime with a body that is not JSON", b"{".to_vec()),
            (
                "prime with an empty event",
                json!({ "event": { "text": "" } }).to_string().into_bytes(),
            ),
            (
                "prime with a budget over 20,000",
                json!({ "event": { "text": text }, "budget": { "cued": 20_001 } })
                    .to_string()
                    .into_bytes(),
            ),
        ];
        for (what, body) in primes {
            let reply = self
                .send(
                    Caller::Agent(&self.agent),
                    Method::POST,
                    "/v1/prime",
                    Some(body),
                )
                .await;
            problems.note(refusal(reply, StatusCode::BAD_REQUEST, "bad_request", what));
        }
        let remembers = [
            (
                "remember with an unknown kind",
                json!({ "content": text, "kind": "mood" }),
            ),
            (
                "remember with a null in its payload",
                json!({ "content": text, "kind": "fact", "payload": { "note": null } }),
            ),
            (
                "remember with an unknown source type",
                json!({ "content": text, "kind": "fact", "source_type": "rumour" }),
            ),
        ];
        let agent = self.agent.clone();
        for (what, body) in &remembers {
            let reply = self.remember(Caller::Agent(&agent), body).await;
            problems.note(refusal(reply, StatusCode::BAD_REQUEST, "bad_request", what));
        }
        problems.verdict("6 bad bodies answered 400 with the protocol's error body")
    }

    pub(super) async fn listed_calls(&mut self) -> Verdict {
        if self.capabilities.is_err() {
            return skip("the capabilities did not say which calls are offered");
        }
        let listed: Vec<&str> = CURATION.into_iter().filter(|c| self.offers(c)).collect();
        if listed.is_empty() {
            return skip("the server offers no curation call");
        }
        let mut problems = Problems::default();
        for call in &listed {
            if let Err(why) = self.curate(call).await {
                problems.push(format!("{call}: {why}"));
            }
        }
        problems.verdict(format!(
            "{} answer good input and refuse bad input",
            listed.join(", ")
        ))
    }

    /// Tries one curation call the server lists, with good input and bad.
    pub(super) async fn curate(&mut self, call: &str) -> Result<(), String> {
        let marker = self
            .marker
            .as_ref()
            .map(|(id, _)| format!("/v1/memories/{id}"))
            .ok_or("there is no remembered memory to try it on");
        match call {
            "list" => self.try_list().await,
            "read" => self.try_read(&marker?).await,
            "edit" => self.try_edit(&marker?).await,
            "pin" => self.try_pin(&marker?).await,
            "forget" => self.try_forget().await,
            "export" => self.try_export().await,
            "import" => self.try_import().await,
            _ => unreachable!("only curation calls are tried"),
        }
    }

    async fn try_list(&mut self) -> Result<(), String> {
        let page = json_of(
            self.call(Method::GET, "/v1/memories?limit=500", None).await,
            StatusCode::OK,
            "list",
        )?;
        if !page["memories"].is_array() || !(page["next"].is_null() || page["next"].is_string()) {
            return Err("its answer is not `{memories, next}`".to_owned());
        }
        let bad = self.call(Method::GET, "/v1/memories?limit=0", None).await;
        refusal(
            bad,
            StatusCode::BAD_REQUEST,
            "bad_request",
            "list with limit 0",
        )
    }

    async fn try_read(&mut self, path: &str) -> Result<(), String> {
        let unknown = unknown();
        let memory = json_of(
            self.call(Method::GET, path, None).await,
            StatusCode::OK,
            "read",
        )?;
        memory_object(&memory, self.agent.as_str())?;
        let bad = self.call(Method::GET, &unknown, None).await;
        refusal(
            bad,
            StatusCode::NOT_FOUND,
            "not_found",
            "read of an unknown id",
        )
    }

    async fn try_edit(&mut self, path: &str) -> Result<(), String> {
        let content = format!("botd check {}: edited", self.run);
        let change = json!({ "content": content });
        let memory = json_of(
            self.call(Method::PATCH, path, Some(&change)).await,
            StatusCode::OK,
            "edit",
        )?;
        memory_object(&memory, self.agent.as_str())?;
        if memory["content"] != content.as_str() {
            return Err("the edited memory does not hold the new text".to_owned());
        }
        let bad = self
            .call(Method::PATCH, path, Some(&json!({ "kind": "mood" })))
            .await;
        refusal(
            bad,
            StatusCode::BAD_REQUEST,
            "bad_request",
            "edit to an unknown kind",
        )
    }

    async fn try_pin(&mut self, path: &str) -> Result<(), String> {
        let unknown = unknown();
        let pin = format!("{path}/pin");
        for (method, twice, pinned) in [
            (Method::PUT, "", true),
            (Method::PUT, " again", true),
            (Method::DELETE, "", false),
            (Method::DELETE, " again", false),
        ] {
            let what = format!("{method} pin{twice}");
            let memory = json_of(self.call(method, &pin, None).await, StatusCode::OK, &what)?;
            if memory["pinned"] != pinned {
                return Err(format!("after {what}, `pinned` is {}", memory["pinned"]));
            }
        }
        let bad = self
            .call(Method::PUT, &format!("{unknown}/pin"), None)
            .await;
        refusal(
            bad,
            StatusCode::NOT_FOUND,
            "not_found",
            "pin of an unknown id",
        )
    }

    async fn try_forget(&mut self) -> Result<(), String> {
        let unknown = unknown();
        let body =
            json!({ "content": format!("botd check {}: to forget", self.run), "kind": "fact" });
        let agent = self.agent.clone();
        let made = self.remember(Caller::Agent(&agent), &body).await;
        let id = json_of(made, StatusCode::CREATED, "remember")
            .and_then(|v| id_in(&v).ok_or_else(|| "remember answered no `id`".to_owned()))?;
        let path = format!("/v1/memories/{id}");
        let forgot = self.call(Method::DELETE, &path, None).await?;
        if forgot.status != StatusCode::NO_CONTENT {
            return Err(format!(
                "forget answered {}, not 204",
                forgot.status.as_u16()
            ));
        }
        self.wrote.retain(|w| w.id != id);
        if self.offers("read") {
            let gone = self.call(Method::GET, &path, None).await;
            refusal(
                gone,
                StatusCode::NOT_FOUND,
                "not_found",
                "read of a forgotten memory",
            )?;
        }
        let bad = self.call(Method::DELETE, &unknown, None).await;
        refusal(
            bad,
            StatusCode::NOT_FOUND,
            "not_found",
            "forget of an unknown id",
        )
    }

    async fn try_export(&mut self) -> Result<(), String> {
        let export = json_of(
            self.call(Method::GET, "/v1/export", None).await,
            StatusCode::OK,
            "export",
        )?;
        let files = export["files"]
            .as_array()
            .ok_or("its answer has no `files` list")?;
        if files
            .iter()
            .any(|f| !f["path"].is_string() || !f["content"].is_string())
        {
            return Err("a file is not `{path, content}`".to_owned());
        }
        Ok(())
    }

    async fn try_import(&mut self) -> Result<(), String> {
        let id = MemoryId::from_uuid(uuid::Uuid::new_v4());
        let content = format!(
            "+++\nid = \"{id}\"\nkind = \"fact\"\n+++\nbotd check {}: imported\n",
            self.run
        );
        let body = json!({ "files": [{ "path": format!("botd-check-{}.md", self.run), "content": content }] });
        let answer = self.call(Method::POST, "/v1/import", Some(&body)).await;
        let imported = json_of(answer, StatusCode::OK, "import");
        if imported.as_ref().is_ok_and(|v| v["imported"] != 0) {
            self.wrote.push(Written { id, person: false });
        }
        let imported = imported?;
        if imported["imported"] != 1 || imported["refused"].as_array().is_none_or(|r| !r.is_empty())
        {
            return Err(format!("one good file gave {imported}"));
        }
        let bad = self
            .call(
                Method::POST,
                "/v1/import",
                Some(&json!({ "files": "none" })),
            )
            .await;
        refusal(
            bad,
            StatusCode::BAD_REQUEST,
            "bad_request",
            "import of a body with no file list",
        )
    }

    pub(super) async fn unlisted_calls(&self) -> Verdict {
        if self.capabilities.is_err() {
            return skip("the capabilities did not say which calls are offered");
        }
        let unlisted: Vec<&str> = CURATION.into_iter().filter(|c| !self.offers(c)).collect();
        if unlisted.is_empty() {
            return skip("the server lists every curation call");
        }
        let mut problems = Problems::default();
        // Each is harmless if a server takes it after all: an unknown id, or
        // an import of no files.
        let unknown = format!("/v1/memories/{}", uuid::Uuid::new_v4());
        for call in &unlisted {
            let (method, path, body) = match *call {
                "list" => (Method::GET, "/v1/memories".to_owned(), None),
                "read" => (Method::GET, unknown.clone(), None),
                "edit" => (
                    Method::PATCH,
                    unknown.clone(),
                    Some(json!({ "content": "botd check" })),
                ),
                "pin" => (Method::PUT, format!("{unknown}/pin"), None),
                "forget" => (Method::DELETE, unknown.clone(), None),
                "export" => (Method::GET, "/v1/export".to_owned(), None),
                "import" => (
                    Method::POST,
                    "/v1/import".to_owned(),
                    Some(json!({ "files": [] })),
                ),
                _ => unreachable!("only curation calls are tried"),
            };
            let reply = self.call(method, &path, body.as_ref()).await;
            problems.note(refusal(
                reply,
                StatusCode::NOT_IMPLEMENTED,
                "unsupported",
                call,
            ));
        }
        problems.verdict(format!("{} answered 501", unlisted.join(", ")))
    }

    /// Forgets every memory the check wrote, where the server offers
    /// `forget`.
    pub(super) async fn clean_up(&mut self) -> Cleanup {
        if self.wrote.is_empty() {
            return Cleanup::Nothing;
        }
        if !self.offers("forget") {
            return Cleanup::Left {
                ids: self.wrote.iter().map(|w| w.id).collect(),
                why: "the server does not offer forget".to_owned(),
            };
        }
        let count = self.wrote.len();
        let mut left = Vec::new();
        let mut why = String::new();
        for written in std::mem::take(&mut self.wrote) {
            let mind = if written.person { "?mind=person" } else { "" };
            let path = format!("/v1/memories/{}{mind}", written.id);
            match self.call(Method::DELETE, &path, None).await {
                Ok(reply) if reply.status == StatusCode::NO_CONTENT => {}
                answer => {
                    why = match answer {
                        Ok(reply) => format!("forget answered {}", reply.status.as_u16()),
                        Err(e) => e,
                    };
                    left.push(written.id);
                }
            }
        }
        if left.is_empty() {
            Cleanup::Forgot { count }
        } else {
            Cleanup::Left { ids: left, why }
        }
    }
}

/// The path of a memory no mind holds.
fn unknown() -> String {
    format!("/v1/memories/{}", uuid::Uuid::new_v4())
}

/// Whether `memory` is a memory object in `mind`.
fn memory_object(memory: &Value, mind: &str) -> Result<(), String> {
    for field in [
        "id",
        "kind",
        "content",
        "recorded_at",
        "updated_at",
        "written_by",
        "source_type",
    ] {
        if !memory[field].is_string() {
            return Err(format!("the memory object's `{field}` is not a string"));
        }
    }
    if !memory["pinned"].is_boolean() {
        return Err("the memory object's `pinned` is not true or false".to_owned());
    }
    if memory["mind"] != mind {
        return Err(format!(
            "the memory object's `mind` is {}, not {mind}",
            memory["mind"]
        ));
    }
    Ok(())
}
