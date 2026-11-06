use super::*;
fn context_base(
    update: &Value,
    context: &Value,
    prefix: &str,
    id: &str,
    harness: Option<&Value>,
) -> Value {
    let mut b = json!({"event_id":event_id(prefix,Some(update)),"session_id":context["sessionId"],"source":source(context,harness),"occurred_at":context["occurredAt"]});
    copy_truthy(&mut b, "turn_id", context, "turnId");
    if !id.is_empty() {
        b["work_item_id"] = json!(id);
    }
    copy_truthy(&mut b, "parent_id", update, "toolCallId");
    b
}
fn usage(u: &Value) -> Value {
    let mut data = json!({});
    for (from, to) in [
        ("inputTokens", "input_tokens"),
        ("outputTokens", "output_tokens"),
        ("cachedReadTokens", "cache_read_input_tokens"),
        ("cachedWriteTokens", "cache_creation_input_tokens"),
        ("totalTokens", "total_tokens"),
    ] {
        copy(&mut data, to, u, from);
    }
    data
}
pub fn runtime_work_item_update(update: &Value, context: &Value) -> Result<Value> {
    let id = s(&update["id"]);
    let prefix = format!("runtime-work-item:{}:{id}", js(context.get("sessionId")));
    let b = context_base(update, context, &prefix, id, context.get("adapter"));
    let mut rows = vec![];
    if truthy(&update["previousId"]) && update["previousId"] != update["id"] {
        let mut previous = b.clone();
        previous["event_id"] = json!(event_id(
            &format!(
                "runtime-work-item-reidentified:{}:{}",
                js(context.get("sessionId")),
                js(update.get("previousId"))
            ),
            Some(update)
        ));
        rows.push(event(
            previous,
            "work_item.reidentified",
            json!({"previous_work_item_id":update["previousId"]}),
        )?);
    }
    let mut data = json!({});
    let kind = match s(&update["phase"]) {
        "classification" => {
            data["kind"] = update["kind"].clone();
            "work_item.classified"
        }
        "progress" => {
            copy(&mut data, "output", update, "progress");
            "work_item.progress"
        }
        _ => {
            data["kind"] = update["kind"].clone();
            data["missing_terminal"] = json!(false);
            copy_truthy(&mut data, "title", update, "title");
            match s(&update["status"]) {
                "running" => {
                    copy_truthy(&mut data, "command", update, "command");
                    copy(&mut data, "can_stop", update, "canStop");
                    "work_item.started"
                }
                "completed" => {
                    copy(&mut data, "result", update, "result");
                    "work_item.completed"
                }
                other => {
                    copy_truthy(&mut data, "error", update, "error");
                    copy_truthy(&mut data, "reason", update, "reason");
                    copy(&mut data, "result", update, "result");
                    if other == "killed" {
                        "work_item.killed"
                    } else {
                        "work_item.failed"
                    }
                }
            }
        }
    };
    rows.push(event(b, kind, data)?);
    Ok(json!(rows))
}
pub fn runtime_monitor_event(update: &Value, context: &Value) -> Result<Value> {
    let id = update["monitorId"].as_str().unwrap_or("unattributed");
    let mut b = context_base(
        update,
        context,
        &format!(
            "runtime-monitor-event:{}:{id}",
            js(context.get("sessionId"))
        ),
        "",
        context.get("adapter"),
    );
    copy_truthy(&mut b, "work_item_id", update, "monitorId");
    event(
        b,
        "monitor.event",
        json!({"description":update["description"],"text":update["text"]}),
    )
}
pub fn runtime_plan_update(update: &Value, context: &Value) -> Result<Value> {
    let b = context_base(
        update,
        context,
        &format!(
            "runtime-plan-update:{}:{}",
            js(context.get("sessionId")),
            js(update.get("planId"))
        ),
        "",
        context.get("adapter"),
    );
    event(
        b,
        "plan.updated",
        json!({"representation":"items","plan_id":update["planId"],"update_mode":update["updateMode"],"entries":update["entries"]}),
    )
}
pub fn native_agent_update(update: &Value, context: &Value) -> Result<Value> {
    let id = s(&update["childId"]);
    if id.is_empty() {
        return Ok(Value::Null);
    }
    let b = context_base(
        update,
        context,
        &format!("native-agent:{}:{id}", js(context.get("sessionId"))),
        id,
        update.get("provider"),
    );
    if truthy(&update["usage"]) {
        return event(b, "usage.updated", usage(&update["usage"]));
    }
    if truthy(&update["progress"]) {
        return event(
            b,
            "work_item.progress",
            json!({"output":update["progress"]}),
        );
    }
    let mut data = json!({"kind":"agent"});
    let kind = match s(&update["status"]) {
        "running" => {
            copy_truthy(&mut data, "title", update, "task");
            "work_item.started"
        }
        "complete" => {
            copy(&mut data, "result", update, "result");
            "work_item.completed"
        }
        "error" => {
            copy_truthy(&mut data, "error", update, "errorMessage");
            "work_item.failed"
        }
        "cancelled" => {
            data["reason"] = update
                .get("reason")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(json!("provider_cancelled"));
            copy_truthy(&mut data, "error", update, "errorMessage");
            "work_item.cancelled"
        }
        "unknown" => {
            data["missing_terminal"] = json!(true);
            data["reason"] = update
                .get("reason")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(json!("parent_turn_completed"));
            "work_item.missing_terminal"
        }
        _ => {
            let mut correlation = json!({"session_id":context["sessionId"],"work_item_id":id});
            copy_truthy(&mut correlation, "turn_id", context, "turnId");
            copy_truthy(&mut correlation, "parent_id", update, "toolCallId");
            return vendor(
                b,
                &update["provider"],
                "native_subagent",
                "update",
                update,
                correlation,
            );
        }
    };
    event(b, kind, data)
}
pub fn native_agent_reidentified(update: &Value, context: &Value) -> Result<Value> {
    let b = context_base(
        update,
        context,
        &format!(
            "native-agent-reidentified:{}:{}",
            js(context.get("sessionId")),
            js(update.get("previousChildId"))
        ),
        s(&update["childId"]),
        update.get("provider"),
    );
    event(
        b,
        "work_item.reidentified",
        json!({"previous_work_item_id":update["previousChildId"]}),
    )
}
pub fn native_agent_transcript(update: &Value, context: &Value) -> Result<Value> {
    let mut b = context_base(
        update,
        context,
        &format!(
            "native-transcript:{}:{}",
            js(context.get("sessionId")),
            js(context.get("childId"))
        ),
        s(&context["childId"]),
        update.get("provider"),
    );
    copy(&mut b, "parent_id", update, "parentToolUseId");
    if let Some(payload) = update.get("payload") {
        b["raw"] = raw(
            payload,
            context,
            update["kind"].as_str(),
            "nested_transcript",
            "adapter",
            "unknown",
        );
    }
    let mut data = json!({});
    let kind = match s(&update["kind"]) {
        "text" | "thought" if truthy(&update["text"]) => {
            data["text"] = update["text"].clone();
            copy_truthy(&mut data, "message_id", update, "messageId");
            if update["kind"] == "thought" {
                "agent.thinking"
            } else {
                "agent.message_chunk"
            }
        }
        "content" if truthy(&update["content"]) => {
            data["content"] = update["content"].clone();
            copy_truthy(&mut data, "message_id", update, "messageId");
            if update["contentChannel"] == "thought" {
                "agent.thinking"
            } else {
                "agent.message_chunk"
            }
        }
        "tool" if truthy(&update["toolCallId"]) => {
            data["tool_call_id"] = update["toolCallId"].clone();
            copy_truthy(&mut data, "tool_name", update, "toolName");
            copy(&mut data, "payload", update, "payload");
            "tool.progress"
        }
        "usage" if truthy(&update["usage"]) => {
            data = usage(&update["usage"]);
            "usage.updated"
        }
        _ => return Ok(Value::Null),
    };
    event(b, kind, data)
}
pub(super) fn background(message: &Value, options: &Value) -> Result<Value> {
    let mut b = json!({"event_id":format!("background-process:{}:{}:{}",js(message.get("session_id")),js(message.get("process_id")),js(message.get("seq"))),"source":{"kind":"openma","adapter":"acp-terminal"},"occurred_at":options["occurredAt"]});
    for (from, to) in [
        ("session_id", "session_id"),
        ("process_id", "work_item_id"),
        ("seq", "seq"),
    ] {
        copy(&mut b, to, message, from);
    }
    let result = json!({"exit_code":message["exit_code"],"signal":message["signal"]});
    let mut data = json!({});
    let kind = match s(&message["phase"]) {
        "started" => {
            let mut parts = vec![s(&message["command"]).to_owned()];
            parts.extend(
                message["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| truthy(v))
                    .map(|v| js(Some(v))),
            );
            let title = parts
                .iter()
                .filter(|s| !s.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            data = json!({"kind":"bash","title":if title.is_empty(){s(&message["process_id"]).into()}else{title},"can_stop":true});
            for key in ["command", "args", "cwd"] {
                copy_truthy(&mut data, key, message, key);
            }
            "work_item.started"
        }
        "output" => {
            data["output"] = message
                .get("output")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(json!(""));
            "work_item.output"
        }
        "completed" => {
            data["result"] = result;
            "work_item.completed"
        }
        "failed" => {
            data["result"] = result;
            data["error"] = message
                .get("error")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| {
                    if !message["exit_code"].is_null() {
                        json!(format!("Process exited with code {}", message["exit_code"]))
                    } else {
                        json!("Process failed")
                    }
                });
            "work_item.failed"
        }
        kind => {
            data["result"] = result;
            data["reason"] = message
                .get("reason")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(json!(if kind == "killed" {
                    "user_kill"
                } else {
                    "process_signal"
                }));
            if kind == "killed" {
                "work_item.killed"
            } else {
                "work_item.terminated"
            }
        }
    };
    event(b, kind, data)
}
pub(super) fn native_subagent(message: &Value, options: &Value) -> Result<Value> {
    let mut b = base(message, options, message.get("provider"));
    b["event_id"] = json!(event_id(
        &format!(
            "native-subagent:{}:{}",
            js(message.get("session_id")),
            js(message.get("child_id"))
        ),
        Some(message)
    ));
    b["work_item_id"] = message["child_id"].clone();
    copy_truthy(&mut b, "parent_id", message, "tool_call_id");
    let mut data = json!({"kind":"agent"});
    let kind = match s(&message["status"]) {
        "running" => {
            copy_truthy(&mut data, "title", message, "task");
            "work_item.started"
        }
        "complete" => {
            copy(&mut data, "result", message, "result");
            "work_item.completed"
        }
        "error" => {
            copy_truthy(&mut data, "error", message, "error_message");
            "work_item.failed"
        }
        "cancelled" => {
            data["reason"] = json!("provider_cancelled");
            "work_item.cancelled"
        }
        _ => {
            let mut correlation =
                json!({"session_id":message["session_id"],"work_item_id":message["child_id"]});
            copy_truthy(&mut correlation, "parent_id", message, "tool_call_id");
            return vendor(
                b,
                &message["provider"],
                "native_subagent",
                "update",
                message,
                correlation,
            );
        }
    };
    event(b, kind, data)
}
