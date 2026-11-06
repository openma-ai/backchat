//! Source session-event-enricher.ts: one process owner sequences before persistence/fanout.
use super::*;
use std::collections::HashMap;
#[derive(Default)]
pub struct EventEnricher {
    harnesses: HashMap<String, Value>,
    sequences: HashMap<String, u64>,
    decisions: HashMap<(String, String), Value>,
}
impl EventEnricher {
    pub fn remember_permission(&mut self, session: &str, tool: &str, decision: Value) {
        if !tool.is_empty() {
            self.decisions
                .insert((session.into(), tool.into()), decision);
        }
    }
    pub fn has_sequence(&self, session: &str) -> bool {
        self.sequences.contains_key(session)
    }
    pub fn enrich(&mut self, message: &Value, now: &str, seed: u64) -> Result<Value> {
        let session = s(&message["session_id"]);
        let previous = self.sequences.get(session).copied().unwrap_or(seed);
        let attached = message.get("openma_event").filter(|v| truthy(v));
        let attached_seq = attached
            .and_then(|v| v["seq"].as_u64())
            .filter(|n| *n <= 9007199254740991)
            .unwrap_or(0);
        let sequence = (previous + 1).max(attached_seq);
        self.sequences.insert(session.into(), sequence);
        if message["type"] == "session.ready" {
            if let Some(agent) = message.get("agent_id") {
                self.harnesses.insert(session.into(), agent.clone());
            }
        }
        let mut options = json!({"occurredAt":now,"adapter":"acp"});
        if let Some(harness) = self.harnesses.get(session) {
            options["harness"] = harness.clone();
        }
        let mut message = if attached.is_some() {
            message.clone()
        } else {
            attach_openma_event(message, &options)?
        };
        if message["openma_event"].is_object() {
            let event = &mut message["openma_event"];
            if attached.is_none() {
                event["event_id"] = json!(format!("{}:seq:{sequence}", s(&event["event_id"])));
            }
            event["seq"] = json!(sequence);
            if matches!(
                s(&event["type"]),
                "tool.completed" | "tool.failed" | "tool.cancelled"
            ) {
                let data = &event["data"];
                if let Some(decision) = self
                    .decisions
                    .get(&(session.into(), s(&data["tool_call_id"]).into()))
                {
                    let mut projected = json!({"status":data.get("status").filter(|v|v.is_string()).cloned().unwrap_or(json!(if event["type"]=="tool.cancelled"{"cancelled"}else{"completed"})),"permission_outcome":decision["outcome"],"option_kind":decision["optionKind"],"option_id":decision["optionId"]});
                    for (from, to) in [
                        ("raw_output", "rawOutput"),
                        ("content", "content"),
                        ("error", "error"),
                    ] {
                        copy(&mut projected, to, data, from);
                    }
                    if let Some(outcome) = crate::tool_outcome::outcome(&projected).filter(|o| {
                        !matches!(
                            o,
                            crate::tool_outcome::Outcome::Ok
                                | crate::tool_outcome::Outcome::Finished
                        )
                    }) {
                        let cancelled = outcome == crate::tool_outcome::Outcome::Cancelled;
                        event["type"] = json!(if cancelled {
                            "tool.cancelled"
                        } else {
                            "tool.failed"
                        });
                        event["data"]["outcome"] = json!(outcome);
                        event["data"]["status"] =
                            json!(if cancelled { "cancelled" } else { "failed" });
                        if outcome == crate::tool_outcome::Outcome::Denied
                            && event["data"]["reason"].is_null()
                        {
                            event["data"]["reason"] = json!("denied");
                        }
                    }
                }
            }
        }
        if message["type"] == "session.disposed" {
            self.harnesses.remove(session);
            self.sequences.remove(session);
        }
        Ok(message)
    }
}
pub fn should_persist(event: &Value) -> bool {
    match s(&event["type"]) {
        "session.started" | "turn.queued" => false,
        "command_catalog.updated"
        | "config.updated"
        | "capability.updated"
        | "session.running"
        | "session.idle"
        | "usage.updated"
        | "raw.event"
        | "vendor.event" => nonempty(&event["turn_id"]).is_some(),
        _ => true,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_enricher_sequence_and_policy() {
        let rows: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../fixtures/event-enricher-oracle.json"
        ))
        .unwrap();
        let mut instances = HashMap::<u64, EventEnricher>::new();
        for (index, row) in rows.iter().enumerate() {
            if row["name"] == "shouldPersist" {
                assert_eq!(json!(should_persist(&row["event"])), row["result"]);
                continue;
            }
            let e = instances
                .entry(row["instance"].as_u64().unwrap())
                .or_default();
            if row["decision"].is_object() {
                e.remember_permission(
                    s(&row["message"]["session_id"]),
                    s(&row["result"]["openma_event"]["data"]["tool_call_id"]),
                    row["decision"].clone(),
                );
            }
            let actual = e
                .enrich(
                    &row["message"],
                    s(&row["now"]),
                    row["seed"].as_u64().unwrap_or(0),
                )
                .unwrap();
            assert_eq!(actual, row["result"], "enricher case {index}");
        }
    }
}
