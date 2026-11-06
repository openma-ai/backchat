use super::*;
use crate::{runtime::Event, tool_outcome};
pub(super) fn id(v: &Value) -> String {
    v.as_str()
        .map(str::to_string)
        .unwrap_or_else(|| v.to_string())
}
fn put(out: &mut Value, k: &str, v: &Value) {
    if v.as_str().is_some_and(|s| !s.is_empty()) {
        out[k] = v.clone()
    }
}
pub(super) fn event(e: &Event) -> Vec<Value> {
    let Some(session) = e.local_id() else {
        return vec![];
    };
    let mut v = json!({"session_id":session,"timestamp":transcript::timestamp(chrono::Utc::now().timestamp_millis())});
    match e {
        Event::TurnComplete { turn_id, .. } => {
            v["type"] = json!("result");
            v["turn_id"] = json!(turn_id);
            v["status"] = json!("complete")
        }
        Event::Error { turn_id, error, .. } => {
            v["type"] = json!("result");
            if let Some(id) = turn_id {
                v["turn_id"] = json!(id)
            }
            v["status"] = json!("error");
            v["message"] = error
                .get("message")
                .cloned()
                .unwrap_or(json!(error.to_string()))
        }
        Event::CancelRequested { turn_id, .. } => {
            v["type"] = json!("result");
            if let Some(id) = turn_id {
                v["turn_id"] = json!(id)
            }
            v["status"] = json!("cancelled")
        }
        Event::Request {
            request_id,
            method,
            params,
            ..
        } if method == "session/request_permission" || method == "fs/write_text_file" => {
            v["type"] = json!("permission");
            v["request_id"] = json!(id(request_id));
            put(&mut v, "title", &params["toolCall"]["title"]);
            if params["options"].is_array() {
                v["options"] = params["options"].clone()
            }
        }
        Event::Update {
            turn_id, params, ..
        } => {
            let u = params.get("update").unwrap_or(params);
            if let Some(id) = turn_id {
                v["turn_id"] = json!(id)
            }
            match u["sessionUpdate"].as_str().unwrap_or("") {
                "agent_message_chunk" => {
                    let Some(text) = u["content"]["text"].as_str().filter(|s| !s.is_empty()) else {
                        return vec![];
                    };
                    v["type"] = json!("message_delta");
                    v["text"] = json!(text)
                }
                "tool_call" => {
                    v["type"] = json!("tool_call");
                    v["status"] = json!("start");
                    put(&mut v, "tool_call_id", &u["toolCallId"]);
                    put(&mut v, "title", &u["title"]);
                    put(&mut v, "kind", &u["kind"])
                }
                "tool_call_update"
                    if matches!(
                        u["status"].as_str(),
                        Some("completed" | "failed" | "cancelled")
                    ) =>
                {
                    v["type"] = json!("tool_call");
                    v["status"] = json!("end");
                    put(
                        &mut v,
                        "tool_call_id",
                        u.get("toolCallId").unwrap_or(&u["tool_call_id"]),
                    );
                    put(&mut v, "title", &u["title"]);
                    put(&mut v, "kind", &u["kind"]);
                    v["outcome"] = params["openma_event"]["data"]
                        .get("outcome")
                        .cloned()
                        .unwrap_or_else(|| {
                            json!(
                                tool_outcome::outcome(u).unwrap_or(tool_outcome::Outcome::Finished)
                            )
                        });
                }
                _ => return vec![],
            }
        }
        _ => return vec![],
    };
    vec![v]
}
