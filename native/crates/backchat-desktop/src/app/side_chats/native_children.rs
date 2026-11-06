use super::*;
use backchat_core::{
    native_agents as native,
    side_sessions::{avatar_id, moniker},
};
impl Backchat {
    fn native_child(
        &mut self,
        parent: &str,
        update: &Value,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let provider = update["provider"].as_str().unwrap_or("unknown");
        let tool = update["toolCallId"].as_str();
        let context = tool
            .and_then(|tool| {
                self.side_chats
                    .native_context
                    .get(&format!("{parent}:{tool}"))
            })
            .cloned()
            .unwrap_or(Value::Null);
        let child = update["childId"]
            .as_str()
            .or(context["childId"].as_str())
            .map(str::to_string)
            .or_else(|| tool.map(|tool| format!("{provider}:{tool}")))?;
        let old = self
            .side_chats
            .rows
            .values()
            .find(|r| {
                r.kind == "subagent"
                    && r.parent == parent
                    && (r.native["childId"] == child
                        || tool.is_some_and(|tool| r.native["toolCallId"] == tool))
            })
            .cloned();
        let previous = old.is_some();
        let mut row = old
            .or_else(|| self.parent_profile(parent))
            .or_else(|| self.side_chats.rows.get(parent).cloned())
            .unwrap_or_else(|| SideSession {
                parent: parent.into(),
                agent: self.selected_agent.clone(),
                cwd: self.cwd.display().to_string(),
                ..Default::default()
            });
        if !previous {
            row.id = format!("native-subagent-{}", Uuid::new_v4());
            row.parent = parent.into();
            row.kind = "subagent".into();
            row.fork = false;
            row.acp = String::new();
            row.native = json!({"avatarId":avatar_id(&child),"startedAt":chrono::Utc::now().timestamp_millis(),"status":"running"});
        }
        if !row.native.is_object() {
            row.native = json!({});
        }
        for (key, value) in update.as_object().into_iter().flatten() {
            if !value.is_null() {
                row.native[key] = value.clone();
            }
        }
        row.native["childId"] = json!(child);
        row.native["updatedAt"] = json!(chrono::Utc::now().timestamp_millis());
        let avatar = row.native["avatarId"].as_str().unwrap_or("1_01");
        row.title = row.native["nickname"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| moniker(avatar))
            .to_string();
        if let Some(thread) = row.native["childId"]
            .as_str()
            .filter(|s| !s.starts_with(&format!("{provider}:")))
        {
            row.acp = thread.into();
        }
        if let Some(tool) = tool {
            let mut c = context;
            if !c.is_object() {
                c = json!({});
            }
            for key in [
                "provider",
                "operation",
                "toolCallId",
                "childId",
                "task",
                "agentType",
                "asyncLaunched",
            ] {
                if let Some(v) = row.native.get(key) {
                    c[key] = v.clone();
                }
            }
            self.side_chats
                .native_context
                .insert(format!("{parent}:{tool}"), c);
        }
        let id = row.id.clone();
        let turn = format!("{id}:turn");
        let task = row.native["task"].as_str().unwrap_or("").to_string();
        let status = row.native["status"].as_str().unwrap_or("unknown");
        self.side_chats.turns.entry(id.clone()).or_insert_with(||vec![json!({"id":turn,"startedAt":row.native["startedAt"],"status":status,"promptText":task,"events":[]})]);
        if let Some(saved) = self
            .side_chats
            .turns
            .get_mut(&id)
            .and_then(|t| t.first_mut())
        {
            saved["status"] = json!(status);
            if !task.is_empty() {
                saved["promptText"] = json!(task);
            }
        }
        let chat = self.chats.entry(id.clone()).or_default();
        if !chat.messages.iter().any(|m| m.kind == "user") {
            begin_turn(chat, &turn, &task, json!({}));
        } else if !task.is_empty() {
            if let Some(user) = chat.messages.iter_mut().find(|m| m.kind == "user") {
                user.text = task.clone();
            }
        }
        chat.running = status == "running";
        chat.ready = !chat.running;
        chat.error = row.native["errorMessage"].as_str().map(str::to_string);
        let meta = chat.turn_meta.entry(turn.clone()).or_default();
        meta.status = status.into();
        meta.started = row.native["startedAt"]
            .as_i64()
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        if status != "running" {
            meta.ended = Some(
                row.native["updatedAt"]
                    .as_i64()
                    .unwrap_or_else(|| chrono::Utc::now().timestamp_millis()),
            );
        } else {
            meta.ended = None;
        }
        if let Some(text) = row.native["result"].as_str().filter(|s| !s.is_empty()) {
            let has_text = chat
                .messages
                .iter()
                .filter(|m| m.kind == "projection")
                .any(|m| {
                    m.detail["assistantText"]
                        .as_str()
                        .is_some_and(|t| !t.is_empty())
                });
            if !has_text && !self.side_chats.seeded_results.contains_key(&id) {
                project(
                    chat,
                    &turn,
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}),
                );
                self.side_chats
                    .seeded_results
                    .insert(id.clone(), text.into());
            }
        }
        if let Some(usage) = row.native.get("usage") {
            chat.usage = usage.clone();
        }
        let bucket = self.side_chats.buckets.entry(parent.into()).or_default();
        if !bucket.tabs.contains(&id) {
            bucket.tabs.push(id.clone());
            bucket.active = Some(id.clone());
        }
        self.side_chats.rows.insert(id.clone(), row);
        self.side_chats.scrolls.entry(id.clone()).or_default();
        if parent == self.active {
            self.side_chats.visible = true;
            self.right = false;
            self.browser_panel.visible = false;
        }
        cx.notify();
        Some(id)
    }
    fn native_view_for(&self, root: &str, child: &str) -> Option<String> {
        self.side_chats
            .rows
            .values()
            .find(|r| {
                r.kind == "subagent"
                    && r.native["childId"] == child
                    && self.native_root(&r.id) == root
            })
            .map(|r| r.id.clone())
    }
    fn native_root(&self, id: &str) -> String {
        let mut current = id.to_string();
        let mut seen = HashSet::new();
        while seen.insert(current.clone()) {
            let Some(row) = self
                .side_chats
                .rows
                .get(&current)
                .filter(|r| r.kind == "subagent")
            else {
                break;
            };
            current = row.parent.clone();
        }
        current
    }
    fn native_transcript(&mut self, parent: &str, u: &Value, cx: &mut Context<Self>) {
        let parent_tool = u["parentToolUseId"].as_str().unwrap_or("");
        let context = self
            .side_chats
            .native_context
            .get(&format!("{parent}:{parent_tool}"))
            .cloned()
            .unwrap_or(Value::Null);
        let mut lifecycle = json!({"provider":u["provider"],"toolCallId":parent_tool});
        for key in ["childId", "task", "agentType", "operation"] {
            if let Some(v) = u.get(key).or(context.get(key)) {
                lifecycle[key] = v.clone();
            }
        }
        let Some(id) = self.native_child(parent, &lifecycle, cx) else {
            return;
        };
        let turn = format!("{id}:turn");
        let payload = u.get("payload").cloned().unwrap_or(Value::Null);
        let update = payload.get("update").unwrap_or(&payload).clone();
        let text = update["content"]["text"].as_str().unwrap_or("");
        if let Some(seed) = self.side_chats.seeded_results.remove(&id) {
            if seed == text {
                return;
            }
            let chat = self.chats.entry(id.clone()).or_default();
            chat.projectors.remove(&turn);
            chat.projection_indices.remove(&turn);
            chat.messages
                .retain(|m| m.key != turn || m.kind != "projection");
        }
        let chat = self.chats.entry(id.clone()).or_default();
        project(chat, &turn, update.clone());
        self.record_side_turn(
            &id,
            update["sessionUpdate"].as_str().unwrap_or("update"),
            &update,
            chrono::Utc::now().timestamp_millis(),
        );
    }
    fn rfd_child_update(
        &mut self,
        root: &str,
        parent: &str,
        u: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(child) = u["sessionId"].as_str().filter(|id| !id.is_empty()) else {
            return true;
        };
        let root_acp = self
            .chats
            .get(root)
            .map(|c| c.session_id.as_str())
            .unwrap_or("");
        if child == root_acp {
            return true;
        }
        if let Some(old) = self.native_view_for(root, child) {
            if self
                .side_chats
                .rows
                .get(&old)
                .is_some_and(|r| r.parent != parent)
            {
                return true;
            }
        }
        let existing = self
            .native_view_for(root, child)
            .and_then(|id| self.side_chats.rows.get(&id).cloned());
        let mut association = existing
            .as_ref()
            .map(|r| r.native["association"].clone())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({"sessionId":child,"parentSessionId":parent}));
        for key in ["title", "description", "capabilities", "state", "_meta"] {
            if let Some(value) = u.get(key) {
                association[key] = value.clone();
            }
        }
        let state = &association["state"];
        let status = if state["state"] == "running" {
            "running"
        } else {
            match state["stopReason"].as_str() {
                Some("end_turn" | "max_tokens" | "max_turn_requests" | "refusal") => "complete",
                Some("cancelled") => "cancelled",
                Some("error") => "error",
                _ => "unknown",
            }
        };
        let provider = self
            .sessions
            .iter()
            .find(|s| s.id == root)
            .map(|s| {
                if s.agent_id.contains("dsh") {
                    "dsh"
                } else if s.agent_id.contains("claude") {
                    "claude"
                } else {
                    "unknown"
                }
            })
            .unwrap_or("unknown");
        let mut update = json!({"provider":provider,"childId":child,"toolCallId":existing.as_ref().and_then(|r|r.native["toolCallId"].as_str()).map(str::to_string).unwrap_or_else(||format!("rfd:{child}")),"status":status,"association":association});
        if let Some(title) = association["title"].as_str() {
            update["nickname"] = json!(title);
        }
        if let Some(description) = association["description"].as_str() {
            update["task"] = json!(description);
        }
        if let Some(id) = self.native_child(parent, &update, cx) {
            if let Some(row) = self.side_chats.rows.get_mut(&id) {
                row.native["association"] = association;
            }
        }
        true
    }
    pub(super) fn handle_native_update(
        &mut self,
        root: &str,
        params: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let u = params.get("update").unwrap_or(params);
        let wire = u
            .pointer("/_openma.acp.notification/session_id")
            .and_then(Value::as_str)
            .or(params["sessionId"].as_str());
        let parent = wire
            .and_then(|wire| self.native_view_for(root, wire))
            .unwrap_or_else(|| root.into());
        let kind = u["sessionUpdate"].as_str().unwrap_or("");
        if kind == "subagent_update" {
            return self.rfd_child_update(root, &parent, u, cx);
        }
        if parent != root {
            if matches!(kind, "session_message" | "session_message_chunk") {
                self.rfd_message(&parent, u, cx);
            } else {
                let turn = format!("{parent}:turn");
                let text = u["content"]["text"].as_str().unwrap_or("");
                if let Some(seed) = self.side_chats.seeded_results.remove(&parent) {
                    if seed == text {
                        return true;
                    }
                    let chat = self.chats.entry(parent.clone()).or_default();
                    chat.projectors.remove(&turn);
                    chat.projection_indices.remove(&turn);
                    chat.messages
                        .retain(|m| m.kind != "projection" || m.key != turn);
                }
                let chat = self.chats.entry(parent.clone()).or_default();
                project(chat, &turn, u.clone());
                self.record_side_turn(&parent, kind, u, chrono::Utc::now().timestamp_millis());
            }
            self.save_side_chats();
            return true;
        }
        let agent = self
            .sessions
            .iter()
            .find(|s| s.id == root)
            .map(|s| s.agent_id.to_lowercase())
            .or_else(|| {
                self.side_chats
                    .rows
                    .get(root)
                    .map(|r| r.agent.to_lowercase())
            })
            .unwrap_or_default();
        let claude = agent.contains("claude") || agent == "cc" || agent.starts_with("cc-");
        let codex = agent.contains("codex");
        let dsh = agent == "dsh-acp" || agent == "dsh";
        let mut lifecycle = if codex {
            native::detect_native_agent_raw_event(u)
        } else if dsh {
            native::dsh_native_agent_updates(u)
        } else {
            vec![]
        };
        lifecycle.extend(backchat_core::native_provider_events::detect(
            &agent, u, None, None,
        ));
        let transcript = if claude {
            native::detect_claude_code_native_agent_transcript(u)
        } else if dsh {
            native::dsh_native_agent_transcript(u)
        } else {
            vec![]
        };
        for t in &transcript {
            self.native_transcript(root, t, cx);
        }
        if !transcript.is_empty() {
            self.save_side_chats();
            return true;
        }
        if matches!(kind, "tool_call" | "tool_call_update") {
            let projector = self
                .side_chats
                .native_projectors
                .entry(root.into())
                .or_default();
            projector.apply(u.clone());
            let snapshot = projector.snapshot();
            if let Some(tool) = snapshot["tools"]
                .as_array()
                .and_then(|a| a.iter().find(|t| t["toolCallId"] == u["toolCallId"]))
            {
                let context = self.side_chats.native_context.get(&format!(
                    "{root}:{}",
                    tool["parentToolUseId"]
                        .as_str()
                        .or(tool["toolCallId"].as_str())
                        .unwrap_or("")
                ));
                let mut patch = u.clone();
                if let Some(meta) = u.get("_meta") {
                    patch["meta"] = meta.clone();
                }
                lifecycle.extend(backchat_core::native_provider_events::tool_updates(
                    &agent,
                    &patch,
                    context,
                    Some(tool),
                ));
                self.rfd_backfill(root, tool, cx);
            }
        }
        let changed = !lifecycle.is_empty();
        for update in lifecycle {
            self.native_child(root, &update, cx);
        }
        if changed {
            self.save_side_chats();
        }
        false
    }
    fn rfd_backfill(&mut self, parent: &str, tool: &Value, cx: &mut Context<Self>) {
        let name = tool["toolName"]
            .as_str()
            .or(tool["title"].as_str())
            .unwrap_or("")
            .to_lowercase();
        if !(name.contains("subagent")
            || name == "spawnagent"
            || name == "spawn_agent"
            || name.starts_with("spawn agent"))
        {
            return;
        }
        let Some(tool_id) = tool["toolCallId"].as_str() else {
            return;
        };
        let bound = self
            .side_chats
            .rows
            .values()
            .find(|r| {
                r.parent == parent && r.kind == "subagent" && r.native["toolCallId"] == tool_id
            })
            .cloned()
            .or_else(|| {
                self.side_chats
                    .rows
                    .values()
                    .find(|r| {
                        r.parent == parent
                            && r.kind == "subagent"
                            && r.native["toolCallId"].as_str().is_some_and(|s| {
                                s.starts_with("rfd:") || s.starts_with("subagent:")
                            })
                    })
                    .cloned()
            });
        let Some(row) = bound else { return };
        let task = ["prompt", "description", "message", "task"]
            .iter()
            .find_map(|key| {
                tool["rawInput"][*key]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
            })
            .map(str::trim);
        let mut update = json!({"provider":row.native["provider"],"childId":row.native["childId"],"toolCallId":tool_id});
        if let Some(task) = task {
            update["task"] = json!(task);
        }
        self.native_child(parent, &update, cx);
    }
    fn rfd_message(&mut self, id: &str, u: &Value, cx: &mut Context<Self>) {
        let Some(message) = u["messageId"].as_str() else {
            return;
        };
        let Some(row) = self.side_chats.rows.get_mut(id) else {
            return;
        };
        if !row.native["messages"].is_array() {
            row.native["messages"] = json!([]);
        }
        let messages = row.native["messages"].as_array_mut().unwrap();
        let index = messages
            .iter()
            .position(|m| m["messageId"] == message)
            .unwrap_or_else(|| {
                messages.push(json!({"messageId":message}));
                messages.len() - 1
            });
        let value = &mut messages[index];
        for key in ["senderSessionId", "recipientSessionId"] {
            if let Some(s) = u[key].as_str() {
                value[key] = json!(s)
            }
        }
        if u["sessionUpdate"] == "session_message_chunk" {
            if !value["content"].is_array() {
                value["content"] = json!([]);
            }
            value["content"]
                .as_array_mut()
                .unwrap()
                .push(u["content"].clone());
        } else {
            for key in ["content", "_meta"] {
                if let Some(v) = u.get(key) {
                    value[key] = v.clone();
                }
            }
        }
        let text = value["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect::<String>();
        let chat = self.chats.entry(id.into()).or_default();
        let turn = format!("{id}:turn");
        if let Some(user) = chat.messages.iter_mut().find(|m| m.kind == "user") {
            user.text = text.clone();
        } else {
            begin_turn(chat, &turn, &text, json!({}));
        }
        row.native["task"] = json!(text);
        cx.notify();
    }
    pub(super) fn settle_native_children(
        &mut self,
        parent: &str,
        turn: &str,
        cx: &mut Context<Self>,
    ) {
        let tools = self
            .side_chats
            .turns
            .get(parent)
            .and_then(|turns| turns.iter().find(|t| t["id"] == turn))
            .map(|t| {
                t["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e["payload"]["toolCallId"].as_str())
                    .map(str::to_string)
                    .collect::<HashSet<_>>()
            })
            .unwrap_or_default();
        let rows = self
            .side_chats
            .rows
            .values()
            .filter(|r| {
                r.parent == parent
                    && r.kind == "subagent"
                    && r.native["status"] == "running"
                    && r.native["toolCallId"]
                        .as_str()
                        .is_some_and(|t| tools.contains(t))
                    && matches!(r.native["provider"].as_str(), Some("claude" | "codex"))
            })
            .cloned()
            .collect::<Vec<_>>();
        for row in rows {
            self.native_child(parent,&json!({"provider":row.native["provider"],"toolCallId":row.native["toolCallId"],"childId":row.native["childId"],"status":"unknown"}),cx);
        }
    }
}
impl Backchat {
    pub(in crate::app) fn native_callback_owner(&self, id: &str) -> String {
        if self
            .side_chats
            .rows
            .get(id)
            .is_some_and(|r| r.kind == "subagent")
        {
            self.native_root(id)
        } else {
            id.into()
        }
    }
    pub(super) fn route_native_request(
        &mut self,
        root: &str,
        request: &Value,
        method: &str,
        params: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = params["sessionId"]
            .as_str()
            .and_then(|child| self.native_view_for(root, child))
        else {
            return false;
        };
        if let Some(result) = crate::composer_logic::auto_permission_reply(
            method,
            params,
            self.config["default"]["permission_mode"]
                .as_str()
                .unwrap_or("ask"),
        ) {
            self.command(Command::Reply {
                local_id: root.into(),
                request_id: request.clone(),
                result,
            });
            return true;
        }
        self.initialize_request(&id, request, method, params, cx);
        let chat = self.chats.entry(id).or_default();
        chat.requests.retain(|(key, _, _)| key != request);
        chat.requests
            .push((request.clone(), method.into(), params.clone()));
        cx.notify();
        true
    }
    pub(super) fn resolve_native_request(&mut self, root: &str, request: &Value) {
        let ids = self
            .side_chats
            .rows
            .values()
            .filter(|r| r.kind == "subagent" && self.native_root(&r.id) == root)
            .map(|r| r.id.clone())
            .collect::<Vec<_>>();
        for id in ids {
            if let Some(chat) = self.chats.get_mut(&id) {
                chat.requests.retain(|(key, _, _)| key != request);
            }
        }
    }
}
