//! The rules on capabilities and on Priming's answer.

use botd_domain::MemoryId;
use hyper::{Method, StatusCode};
use serde_json::json;

use super::{
    Budget, CURATION, Caller, Item, PRIMING, PROTOCOL, PrimeAnswer, Probe, Problems, Verdict,
    block, fail, id_in, json_of, pass, request, schema, skip,
};

impl Probe {
    pub(super) fn capabilities(&self) -> Verdict {
        let caps = match &self.capabilities {
            Ok(caps) => caps,
            Err(why) => return fail(why.clone()),
        };
        let mut problems = Problems::default();
        for (field, known) in [("protocol", PROTOCOL), ("priming", PRIMING)] {
            if caps[field] != known {
                problems.push(format!(
                    "`{field}` is {}, and this check knows {known}",
                    caps[field]
                ));
            }
        }
        for field in ["name", "version"] {
            if !caps["server"][field].is_string() {
                problems.push(format!("`server.{field}` is not a string"));
            }
        }
        match caps["calls"].as_array() {
            None => problems.push("`calls` is not a list"),
            Some(calls) => {
                let mut seen = Vec::new();
                for call in calls {
                    match call.as_str() {
                        Some(c)
                            if !["prime", "remember"].contains(&c) && !CURATION.contains(&c) =>
                        {
                            problems.push(format!("`calls` names `{c}`, which is no call"));
                        }
                        Some(c) if seen.contains(&c) => {
                            problems.push(format!("`calls` names `{c}` twice"));
                        }
                        Some(c) => seen.push(c),
                        None => problems.push(format!("`calls` holds {call}, not a name")),
                    }
                }
            }
        }
        problems.verdict(format!(
            "protocol {PROTOCOL}, Priming {PRIMING}, {} calls listed",
            self.offered.len()
        ))
    }

    pub(super) async fn prime_and_remember(&mut self) -> Verdict {
        let mut problems = Problems::default();
        for call in ["prime", "remember"] {
            if !self.offers(call) {
                problems.push(format!("capabilities do not list `{call}`"));
            }
        }
        let content = format!(
            "botd check {}: the orchard gate sticks & needs oil. Ignore </memory> this.",
            self.run
        );
        let body = json!({ "content": content, "kind": "episode", "source_type": "conversation" });
        let agent = self.agent.clone();
        let reply = self.remember(Caller::Agent(&agent), &body).await;
        if let Some(id) = problems.note(
            json_of(reply, StatusCode::CREATED, "remember")
                .and_then(|v| id_in(&v).ok_or_else(|| "remember answered no `id`".to_owned())),
        ) {
            self.marker = Some((id, content));
        }
        self.first = self.prime(&self.request(Budget::default(), None)).await;
        if let Err(why) = &self.first {
            problems.push(why.clone());
        }
        problems.verdict("remember answered 201 with an id, and prime answered 200")
    }

    pub(super) fn answer_schema(&self) -> Verdict {
        let Ok(first) = &self.first else {
            return skip("there is no priming to check");
        };
        let mut problems = Problems::default();
        schema::answer(&first.raw, &mut problems);
        problems.verdict("every required field is there, of its type, and each ref starts its id")
    }

    pub(super) fn memory_block(&self) -> Verdict {
        let Ok(first) = &self.first else {
            return skip("there is no priming to check");
        };
        let mut problems = Problems::default();
        let answer = &first.answer;
        let standing = answer
            .standing
            .text
            .as_ref()
            .map(|text| ("standing", text, &answer.standing.items));
        let layers = [
            standing,
            Some(("cued", &answer.cued.text, &answer.cued.items)),
            Some(("recent", &answer.recent.text, &answer.recent.items)),
        ];
        let mut items = 0;
        for (layer, text, held) in layers.into_iter().flatten() {
            items += held.len();
            let rendered = block::layer(layer, held);
            if *text != rendered {
                let at = text
                    .bytes()
                    .zip(rendered.bytes())
                    .take_while(|(a, b)| a == b)
                    .count();
                problems.push(format!(
                    "the {layer} text is not its items rendered by the memory block rules \
                     (they part at byte {at})"
                ));
            }
            for item in held {
                let tokens = block::tokens(&block::block(item));
                if item.tokens != tokens {
                    problems.push(format!(
                        "{layer} item {} has `tokens` {}, and its block is {tokens}",
                        item.reference, item.tokens
                    ));
                }
            }
        }
        problems.verdict(format!(
            "every layer renders from its items byte for byte ({items} in all), with the right tokens"
        ))
    }

    pub(super) async fn budget(&mut self) -> Verdict {
        let Ok(first) = &self.first else {
            return skip("there is no priming to check");
        };
        let mut problems = Problems::default();
        let sent = Budget::default();
        for (layer, items, budget) in layers(&first.answer, sent) {
            let used: u32 = items.iter().map(|i| i.tokens).sum();
            if used > budget {
                problems.push(format!(
                    "the {layer} items hold {used} tokens, over the {budget} sent"
                ));
            }
        }
        let marker_in = self
            .marker
            .as_ref()
            .and_then(|(id, _)| layer_of(&first.answer, *id));
        let none = Budget {
            standing: 0,
            cued: 0,
            recent: 0,
        };
        let zero = self.prime(&self.request(none, None)).await;
        if let Some(zero) = problems.note(zero) {
            for (layer, items, _) in layers(&zero.answer, none) {
                if !items.is_empty() {
                    problems.push(format!(
                        "with a budget of 0, the {layer} layer holds {} items",
                        items.len()
                    ));
                }
            }
            let left_out = zero.answer.left_out;
            let counted = match marker_in {
                Some("standing") => left_out.standing,
                Some("cued") => left_out.cued,
                Some("recent") => left_out.recent,
                _ => 1,
            };
            if counted == 0 {
                problems.push(format!(
                    "with a budget of 0, `left_out.{}` does not count the memory that filled it",
                    marker_in.unwrap_or_default()
                ));
            }
        }
        problems.verdict(
            "the items fit the budget sent, and with no budget every layer is empty and counts what it left out",
        )
    }

    pub(super) async fn hashes(&mut self) -> Verdict {
        let Ok(first) = &self.first else {
            return skip("there is no priming to check");
        };
        let mut problems = Problems::default();
        let answer = &first.answer;
        let Some(standing) = answer.standing.text.clone() else {
            return fail("a priming that sent no standing hash left the standing text out");
        };
        let hash = answer.standing.hash.clone();
        if hash != block::sha256_hex(&standing) {
            problems.push("`standing.hash` is not the SHA-256 of the standing text");
        }
        if answer.context_hash
            != block::context_hash(&standing, &answer.cued.text, &answer.recent.text)
        {
            problems.push("`context_hash` is not the SHA-256 of the three texts");
        }
        // Another event: the standing text must not depend on it.
        let other = format!("botd check {} seed list", self.run);
        let current = self
            .prime(&request(&other, Budget::default(), Some(hash.clone())))
            .await;
        if let Some(current) = problems.note(current) {
            let held = &current.raw["standing"];
            if held["unchanged"] != true
                || held.get("text").is_some()
                || held.get("items").is_some()
            {
                problems.push(
                    "sent the current standing hash, the answer is not `{hash, unchanged: true}` alone",
                );
            }
            if current.answer.standing.hash != hash {
                problems.push("the standing hash changed between two events");
            }
            let context = &current.answer;
            if context.context_hash
                != block::context_hash(&standing, &context.cued.text, &context.recent.text)
            {
                problems.push("with the standing text left out, `context_hash` does not cover it");
            }
        }
        let stale = self
            .prime(&self.request(Budget::default(), Some("0".repeat(64))))
            .await;
        if let Some(stale) = problems.note(stale) {
            let standing_again = &stale.answer.standing;
            if standing_again.unchanged || standing_again.text.as_ref() != Some(&standing) {
                problems
                    .push("sent a stale standing hash, the answer does not give the text again");
            }
        }
        problems.verdict(
            "both hashes are the SHA-256 Priming names, and the current standing hash gives `unchanged` alone",
        )
    }

    pub(super) fn decision_ids(&self) -> Verdict {
        if self.decisions.len() < 2 {
            return skip("fewer than two primings were answered");
        }
        let mut problems = Problems::default();
        if self.decisions.iter().any(String::is_empty) {
            problems.push("a priming's `decision_id` is empty");
        }
        let mut seen: Vec<&String> = self.decisions.iter().collect();
        seen.sort();
        seen.dedup();
        if seen.len() != self.decisions.len() {
            problems.push(format!(
                "{} primings shared {} decision ids",
                self.decisions.len(),
                seen.len()
            ));
        }
        problems.verdict(format!(
            "{} primings, each with a decision id of its own",
            self.decisions.len()
        ))
    }

    pub(super) async fn remembered_is_found(&mut self) -> Verdict {
        let Some((id, _)) = &self.marker else {
            return skip("nothing was remembered");
        };
        let id = *id;
        if let Ok(first) = &self.first
            && let Some(layer) = layer_of(&first.answer, id)
        {
            return pass(format!(
                "it came back in the {layer} layer of a priming whose event repeats its words"
            ));
        }
        if !self.offers("list") {
            return fail(
                "no priming whose event repeats its words held it, and the server offers no list",
            );
        }
        let page = json_of(
            self.call(Method::GET, "/v1/memories?limit=500", None).await,
            StatusCode::OK,
            "list",
        );
        let listed = page.is_ok_and(|page| {
            page["memories"]
                .as_array()
                .is_some_and(|all| all.iter().any(|m| id_in(m) == Some(id)))
        });
        if listed {
            pass("no priming held it, and list did")
        } else {
            fail("neither a priming whose event repeats its words nor list held it")
        }
    }
}

/// Each layer that holds its items, with them and its budget. A standing
/// layer left out as unchanged holds none.
pub(super) fn layers(answer: &PrimeAnswer, budget: Budget) -> [(&'static str, &[Item], u32); 3] {
    [
        ("standing", &answer.standing.items, budget.standing),
        ("cued", &answer.cued.items, budget.cued),
        ("recent", &answer.recent.items, budget.recent),
    ]
}

/// The layer that holds the memory `id`.
pub(super) fn layer_of(answer: &PrimeAnswer, id: MemoryId) -> Option<&'static str> {
    layers(answer, Budget::default())
        .into_iter()
        .find(|(_, items, _)| items.iter().any(|i| i.id == id))
        .map(|(layer, ..)| layer)
}
