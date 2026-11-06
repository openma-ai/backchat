use super::*;
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path as RoutePath, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
impl ProjectWork {
    pub(super) async fn start_mcp(self: &Arc<Self>) -> Result<()> {
        if !self.origin.lock().unwrap().is_empty() {
            return Ok(());
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        *self.origin.lock().unwrap() = format!("http://{}", listener.local_addr()?);
        let router = Router::new()
            .route("/{session}", post(handle))
            .layer(DefaultBodyLimit::max(128000))
            .with_state(Arc::downgrade(self));
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(())
    }
    pub fn descriptor(&self, local: &str) -> Option<Value> {
        let origin = self.origin.lock().unwrap().clone();
        if origin.is_empty() {
            return None;
        }
        let bindings = self.bindings.lock().unwrap();
        let binding = bindings.get(local)?;
        Some(
            json!({"type":"http","name":"Project","url":format!("{origin}/{}",encode(local)),"headers":[{"name":"Authorization","value":format!("Bearer {}",binding.token)}]}),
        )
    }
    async fn tool(&self, binding: &AgentBinding, name: &str, args: &Value) -> Result<Value> {
        ensure!(args.is_object(), "Tool arguments must be an object");
        let project = &binding.project;
        let thread = &binding.thread;
        match name {
            "get_goal" => {
                strict(args, &[])?;
                Ok(json!({"goal":self.store.lock().unwrap().by_key("goal",thread)?}))
            }
            "create_goal" => {
                strict(args, &["objective", "tokenBudget"])?;
                let mut input = args.clone();
                input["projectId"] = json!(project);
                input["workThreadId"] = json!(thread);
                Ok(json!({"goal":self.set_goal(&input,true,true)?}))
            }
            "update_goal" => {
                strict(args, &["status", "reason"])?;
                ensure!(
                    matches!(args["status"].as_str(), Some("complete" | "blocked")),
                    "Models may only mark goals complete or blocked"
                );
                let mut input = args.clone();
                input["projectId"] = json!(project);
                input["workThreadId"] = json!(thread);
                Ok(json!({"goal":self.set_goal(&input,true,false)?}))
            }
            "project.status" => {
                ensure!(
                    binding.role == "coordinator",
                    "Tool is not available to worker sessions"
                );
                strict(args, &["workerId", "limit"])?;
                let view = self.local_view(project)?;
                project_status(&view, args)
            }
            "project.delegate" | "project.steer" | "project.cancel" | "project.complete" => {
                ensure!(
                    binding.role == "coordinator",
                    "Tool is not available to worker sessions"
                );
                let (kind, key, fields) = match name {
                    "project.delegate" => ("delegate", "task", vec!["workerId", "task"]),
                    "project.steer" => ("steer", "instruction", vec!["workerId", "instruction"]),
                    "project.cancel" => ("cancel", "reason", vec!["workerId", "reason"]),
                    _ => ("complete", "summary", vec!["summary"]),
                };
                strict(args, &fields)?;
                let command = uuid::Uuid::new_v4().to_string();
                let text = args[key].as_str().unwrap_or_default();
                if kind != "cancel" {
                    ensure!(!text.trim().is_empty(), "{key} must not be empty");
                }
                let mut input = json!({"projectId":project,"commandId":command,"type":kind,"text":if kind=="cancel"&&text.trim().is_empty(){"Cancel worker"}else{text}});
                if kind != "complete" {
                    input["workerId"] = json!(
                        args["workerId"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .context("workerId must not be empty")?
                    );
                }
                if let Some(run) = &binding.run {
                    input["runId"] = json!(run)
                }
                self.submit_local(input)?;
                Ok(
                    json!({"commandId":format!("{project}:{command}"),"idempotencyKey":format!("project-command:{project}:{command}"),"status":"accepted"}),
                )
            }
            _ => bail!("Unknown tool: {name}"),
        }
    }
}
async fn handle(
    State(weak): State<std::sync::Weak<ProjectWork>>,
    RoutePath(session): RoutePath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(service) = weak.upgrade() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let binding = service.bindings.lock().unwrap().get(&session).cloned();
    let Some(binding) = binding else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if headers.get("authorization").and_then(|v| v.to_str().ok())
        != Some(format!("Bearer {}", binding.token).as_str())
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(origin) = headers.get("origin") {
        let valid = origin
            .to_str()
            .ok()
            .and_then(|s| url::Url::parse(s).ok())
            .is_some_and(|u| {
                matches!(
                    u.host_str(),
                    Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
                )
            });
        if !valid {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    if headers
        .get("mcp-session-id")
        .is_some_and(|h| h.to_str().ok() != Some(session.as_str()))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let value: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return (
            StatusCode::BAD_REQUEST,
            axum::Json(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        )
            .into_response(),
    };
    if value.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let id = value["id"].clone();
    let method = value["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => {
            let version = value["params"]["protocolVersion"]
                .as_str()
                .unwrap_or("2025-11-25");
            let version =
                if ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"].contains(&version) {
                    version
                } else {
                    "2025-11-25"
                };
            Ok(
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"openmatter-project-control","version":"0.1.0"},"instructions":super::goals::INSTRUCTIONS}),
            )
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools":tool_descriptors(binding.role=="coordinator")})),
        "tools/call" => {
            let name = value["params"]["name"].as_str().unwrap_or_default();
            match service
                .tool(
                    &binding,
                    name,
                    value["params"].get("arguments").unwrap_or(&json!({})),
                )
                .await
            {
                Ok(result) => Ok(
                    json!({"content":[{"type":"text","text":if result.get("commandId").is_some(){format!("Project command accepted: {}",result["commandId"].as_str().unwrap_or_default())}else{result.to_string()}}],"structuredContent":result}),
                ),
                Err(error) => {
                    Ok(json!({"isError":true,"content":[{"type":"text","text":error.to_string()}]}))
                }
            }
        }
        _ => Err(json!({"code":-32601,"message":"Method not found"})),
    };
    let response = match result {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
    };
    let mut response = axum::Json(response).into_response();
    response
        .headers_mut()
        .insert("mcp-session-id", session.parse().unwrap());
    response
}
fn strict(args: &Value, keys: &[&str]) -> Result<()> {
    ensure!(
        args.as_object()
            .is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str()))),
        "Unexpected tool argument"
    );
    Ok(())
}
fn tool_descriptors(coordinator: bool) -> Vec<Value> {
    let mut tools = vec![
        tool(
            "get_goal",
            "Read the current OpenMatter goal and usage for this WorkThread.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "create_goal",
            "Create a goal only when explicitly requested. Ordinary tasks do not imply goal creation.",
            json!({"objective":{"type":"string","minLength":1},"tokenBudget":{"type":"integer","minimum":1}}),
            &["objective"],
            false,
        ),
        tool(
            "update_goal",
            "Mark the WorkThread goal complete only when verified, or blocked after three consecutive goal turns. Host controls pause and resume.",
            json!({"status":{"type":"string","enum":["complete","blocked"]},"reason":{"type":"string","minLength":1}}),
            &["status"],
            false,
        ),
    ];
    if coordinator {
        tools.extend([tool("project.status","Read bounded project execution facts; completed turns still require review.",json!({"workerId":{"type":"string","minLength":1},"limit":{"type":"integer","minimum":1,"maximum":30,"default":10}}),&[],true),tool("project.delegate","Queue work for a named worker. The receipt is queued, not completed.",json!({"workerId":{"type":"string","minLength":1},"task":{"type":"string","minLength":1}}),&["workerId","task"],false),tool("project.steer","Queue new instructions for a known worker.",json!({"workerId":{"type":"string","minLength":1},"instruction":{"type":"string","minLength":1}}),&["workerId","instruction"],false),tool("project.cancel","Request cancellation of a named worker.",json!({"workerId":{"type":"string","minLength":1},"reason":{"type":"string"}}),&["workerId"],false),tool("project.complete","Complete this project only after reviewing supplied worker results.",json!({"summary":{"type":"string","minLength":1}}),&["summary"],false)]);
    }
    tools
}
fn tool(name: &str, description: &str, properties: Value, required: &[&str], read: bool) -> Value {
    json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},"annotations":{"readOnlyHint":read,"destructiveHint":false,"idempotentHint":read||name=="update_goal","openWorldHint":false}})
}
pub fn project_status(view: &Value, query: &Value) -> Result<Value> {
    let mut rows = vec![];
    let mut threads = HashMap::new();
    for session in view["facts"]["sessions"].as_array().into_iter().flatten() {
        threads.insert(
            session["workThreadId"].as_str().unwrap_or_default(),
            session,
        );
    }
    for (thread, session) in threads {
        let context = view["facts"]["contexts"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .find(|c| c["workThreadId"] == thread);
        let association = context
            .and_then(|c| c["items"].as_array())
            .and_then(|a| a.iter().find(|i| i["kind"] == "coordinator-association"))
            .map(|i| &i["value"]);
        let Some(association) = association else {
            continue;
        };
        if let Some(worker) = query.get("workerId") {
            if association["workerId"] != *worker {
                continue;
            }
        }
        let mut row = json!({"workThreadId":thread,"role":association["role"],"session":{"id":session["id"],"agentId":session["agentId"],"state":session["state"],"generation":session["generation"],"lastUsedAt":session["lastUsedAt"]}});
        for key in ["workerId", "runId"] {
            if let Some(v) = association.get(key) {
                row[key] = v.clone()
            }
        }
        if let Some(turn) = view["facts"]["turns"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .find(|t| t["sessionId"] == session["id"])
        {
            let mut t =
                json!({"id":turn["id"],"state":turn["state"],"createdAt":turn["createdAt"]});
            if let Some(at) = turn.get("completedAt") {
                t["completedAt"] = at.clone()
            }
            let output = view["facts"]["agentEvents"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|e| {
                    e["turn_id"] == turn["id"]
                        && matches!(
                            e["type"].as_str(),
                            Some("agent.message" | "agent.message_chunk")
                        )
                })
                .filter_map(|e| e["data"]["text"].as_str())
                .collect::<String>();
            if !output.is_empty() {
                t["summary"] = json!(output.chars().take(2000).collect::<String>());
                if output.chars().count() > 2000 {
                    t["summaryTruncated"] = json!(true)
                }
            }
            row["turn"] = t;
        }
        if let Some(goal) = view["facts"]["goals"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|g| g["workThreadId"] == thread)
        {
            let mut outcome = goal.clone();
            for key in ["scopeId", "workThreadId", "createdAt", "updatedAt"] {
                outcome.as_object_mut().unwrap().remove(key);
            }
            row["outcome"] = outcome;
        }
        rows.push(row);
    }
    rows.sort_by(|a, b| {
        b["session"]["lastUsedAt"]
            .as_str()
            .cmp(&a["session"]["lastUsedAt"].as_str())
            .then_with(|| a["workThreadId"].as_str().cmp(&b["workThreadId"].as_str()))
    });
    let total = rows.len();
    let limit = query["limit"].as_u64().unwrap_or(10).clamp(1, 30) as usize;
    rows.truncate(limit);
    Ok(
        json!({"project":{"id":view["project"]["id"],"name":view["project"]["name"].as_str().unwrap_or_default().chars().take(2000).collect::<String>()},"pending":view["pending"],"error":view["error"],"threads":rows,"totalThreads":total,"truncated":total>limit}),
    )
}
