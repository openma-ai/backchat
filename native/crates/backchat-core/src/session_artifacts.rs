//! Source session-artifacts.ts and provider artifact rules from agent-runtime-adapters.ts.
use serde_json::{Value, json};
use std::collections::HashSet;
fn unique<T: Eq + std::hash::Hash + Clone>(v: Vec<T>) -> Vec<T> {
    let mut seen = HashSet::new();
    v.into_iter().filter(|s| seen.insert(s.clone())).collect()
}
fn source(uri: &str, label: Option<&str>) -> Option<Value> {
    let (kind, uri) = if uri.to_lowercase().starts_with("http://")
        || uri.to_lowercase().starts_with("https://")
    {
        ("web", uri.into())
    } else if uri.starts_with("file://") {
        let u = url::Url::parse(uri).ok()?;
        let path = decode_uri_path(u.path())?;
        ("file", path)
    } else if uri.starts_with('/') {
        ("file", uri.into())
    } else {
        return None;
    };
    let mut v = json!({"kind":kind,"uri":uri});
    if let Some(s) = label.filter(|s| !s.is_empty()) {
        v["label"] = json!(s)
    }
    Some(v)
}
pub fn content_sources(e: &Value) -> Vec<Value> {
    if !matches!(
        e["type"].as_str(),
        Some("user.message" | "agent.message" | "agent.message_chunk" | "agent.thinking")
    ) {
        return vec![];
    }
    let c = &e["data"]["content"];
    let uri = c["uri"].as_str().or(c["resource"]["uri"].as_str());
    let label = c["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(c["name"].as_str().filter(|s| !s.is_empty()));
    uri.and_then(|u| source(u, label)).into_iter().collect()
}
pub fn tool_sources(t: &Value) -> Vec<Value> {
    let mut out = vec![];
    for wrapper in t["content"].as_array().into_iter().flatten() {
        if wrapper["type"] != "content" {
            continue;
        }
        let c = &wrapper["content"];
        if let Some(uri) = c["uri"].as_str().or(c["resource"]["uri"].as_str()) {
            if let Some(v) = source(uri, c["title"].as_str().or(c["name"].as_str())) {
                out.push(v);
            }
        }
    }
    unique_sources(out)
}
fn unique_sources(v: Vec<Value>) -> Vec<Value> {
    let mut seen = HashSet::new();
    v.into_iter()
        .filter(|s| seen.insert(format!("{}:{}", s["kind"], s["uri"])))
        .collect()
}
pub fn dedupe(existing: &[Value], incoming: &[Value], max: usize, sources: bool) -> Vec<Value> {
    if incoming.is_empty() {
        return existing.to_vec();
    }
    let key = |v: &Value| {
        if sources {
            format!("{}:{}", v["kind"], v["uri"])
        } else {
            v.to_string()
        }
    };
    let mut out = incoming.to_vec();
    let mut seen = out.iter().map(&key).collect::<HashSet<_>>();
    for v in existing {
        if !seen.insert(key(v)) {
            continue;
        }
        out.push(v.clone());
        if out.len() >= max {
            break;
        }
    }
    out
}
pub fn file_paths(input: &Value) -> Vec<String> {
    let mut out = vec![];
    for key in [
        "path",
        "filePath",
        "file_path",
        "filepath",
        "file",
        "target_file",
        "filename",
    ] {
        if let Some(s) = input[key].as_str().filter(|s| !s.is_empty()) {
            out.push(s.into())
        }
    }
    for key in ["files", "edits", "paths"] {
        for item in input[key].as_array().into_iter().flatten() {
            out.extend(file_paths(item));
        }
    }
    out
}
pub fn output_files(tool: &Value) -> Vec<String> {
    let mut out = tool["locations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            v["path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    for block in tool["content"].as_array().into_iter().flatten() {
        if block["type"] == "content" {
            if let Some(u) = block["content"]["uri"]
                .as_str()
                .filter(|s| s.starts_with("file://"))
            {
                if let Some(v) = source(u, None) {
                    out.push(v["uri"].as_str().unwrap().into());
                }
            }
        }
    }
    unique(out)
}
pub fn deliverable(path: &str) -> bool {
    let clean = path.split(['?', '#']).next().unwrap_or(path);
    let name = clean.rsplit(['/', '\\']).next().unwrap_or(clean);
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e)
        .unwrap_or("")
        .to_lowercase();
    [
        "csv", "doc", "docx", "htm", "html", "odp", "ods", "odt", "pdf", "ppt", "pptx", "rtf",
        "tsv", "xls", "xlsx", "avif", "bmp", "gif", "heic", "ico", "jpeg", "jpg", "png", "svg",
        "tif", "tiff", "webp", "aac", "avi", "flac", "m4a", "m4v", "mkv", "mov", "mp3", "mp4",
        "ogg", "opus", "wav", "webm",
    ]
    .contains(&ext.as_str())
}
pub fn codex_citations(text: &str) -> Value {
    let directive = regex::Regex::new(r":{1,3}codex-file-citation\s*\{([^}]*)\}").unwrap();
    let attr = regex::Regex::new(r#"([a-zA-Z_][\w-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap();
    let (mut outputs, mut sources) = (vec![], vec![]);
    for m in directive.captures_iter(text) {
        let mut attrs = std::collections::HashMap::new();
        for a in attr.captures_iter(&m[1]) {
            attrs.insert(
                a[1].to_owned(),
                a.get(2).or(a.get(3)).unwrap().as_str().trim().to_owned(),
            );
        }
        let Some(path) = attrs.get("path").filter(|s| !s.is_empty()) else {
            continue;
        };
        let purpose = attrs.get("purpose").map(String::as_str).unwrap_or("");
        if purpose == "source" {
            sources.push(path.clone())
        } else if ["", "output"].contains(&purpose) && deliverable(path) {
            outputs.push(path.clone());
        }
    }
    json!({"outputs":unique(outputs),"sources":unique(sources)})
}
pub fn html_paths(input: &Value) -> Vec<String> {
    let texts = if let Some(s) = input["command"].as_str() {
        vec![s]
    } else {
        input["command"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    };
    let re = regex::Regex::new(r#"(?:^|\s)(/[^\s'"]+\.html?)"#).unwrap();
    let mut out = vec![];
    for text in texts {
        out.extend(
            re.captures_iter(text)
                .filter(|m| {
                    text[m.get(1).unwrap().end()..]
                        .chars()
                        .next()
                        .is_none_or(char::is_whitespace)
                })
                .map(|m| m[1].to_owned()),
        );
    }
    out
}
pub fn services(input: &Value) -> Vec<String> {
    let text = match input {
        Value::Null => return vec![],
        Value::String(s) => s.clone(),
        Value::Object(_) => {
            let direct = input
                .get("output")
                .filter(|v| !v.is_null())
                .or_else(|| input.get("stdout").filter(|v| !v.is_null()))
                .or(input.get("content"));
            direct
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| input.to_string())
        }
        _ => return vec![],
    };
    let re = regex::Regex::new(
        r#"\bhttps?://(?:localhost|127\.0\.0\.1|0\.0\.0\.0)(?::\d+)?(?:/[^\s)"'`<]*)?"#,
    )
    .unwrap();
    re.find_iter(&text)
        .map(|m| {
            m.as_str()
                .trim_end_matches(['.', ',', ')', ']', ';'])
                .into()
        })
        .collect()
}
fn external(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    if !s.to_lowercase().starts_with("http://") && !s.to_lowercase().starts_with("https://") {
        return None;
    }
    if url::Url::parse(s)
        .ok()
        .is_some_and(|u| matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "0.0.0.0")))
    {
        return None;
    }
    Some(s.into())
}
pub fn provider_tool(agent: &str, tool: &Value) -> Value {
    let mut files = vec![];
    let mut sources = tool_sources(tool);
    if tool["status"] == "completed" {
        let agent = agent.trim().to_lowercase();
        let name = tool["toolName"]
            .as_str()
            .or(tool["title"].as_str())
            .unwrap_or("")
            .trim()
            .rsplit(['.', '/', ':'])
            .next()
            .unwrap_or("")
            .to_lowercase()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>();
        let input = &tool["rawInput"];
        if agent.contains("codex") {
            if name == "imagegeneration" {
                if let Some(s) = tool["rawOutput"]["savedPath"]
                    .as_str()
                    .filter(|s| deliverable(s))
                {
                    files.push(s.into())
                }
            }
            if tool["kind"] == "search"
                && matches!(
                    input["action"]["type"].as_str(),
                    Some("openPage" | "findInPage")
                )
            {
                if let Some(uri) = external(&input["action"]["url"]) {
                    sources.push(json!({"kind":"web","uri":uri}));
                }
            }
        } else if agent.contains("claude")
            || agent == "cc"
            || agent.starts_with("cc-")
            || ["pi", "pi-acp"].contains(&agent.as_str())
        {
            let claude = agent.contains("claude") || agent == "cc" || agent.starts_with("cc-");
            if ["write", "edit"].contains(&name.as_str())
                || claude && ["multiedit", "notebookedit"].contains(&name.as_str())
            {
                files.extend(file_paths(input).into_iter().filter(|p| deliverable(p)));
            }
            if claude && name == "webfetch" {
                let candidates = [&input["url"], &input["uri"]]
                    .into_iter()
                    .chain(input["urls"].as_array().into_iter().flatten())
                    .chain(input["uris"].as_array().into_iter().flatten());
                for uri in candidates.filter_map(external) {
                    sources.push(json!({"kind":"web","uri":uri}));
                }
            }
        } else if ["opencode", "kilo"].contains(&agent.as_str()) {
            if tool["kind"] == "edit" {
                if let Some(path) = input["filePath"].as_str().filter(|s| deliverable(s)) {
                    files.push(path.into());
                }
            }
            if tool["kind"] == "fetch" {
                if let Some(uri) = external(&input["url"]) {
                    sources.push(json!({"kind":"web","uri":uri}));
                }
            }
        }
    }
    json!({"outputs":{"files":unique(files),"services":[]},"sources":unique_sources(sources)})
}
pub fn cursor_raw(e: &Value) -> Value {
    let mut files = vec![];
    let mut sources = vec![];
    if e["type"] == "acp.extension_request" && e["method"] == "cursor/generate_image" {
        if let Some(p) = e["params"]["filePath"]
            .as_str()
            .filter(|s| !s.is_empty() && deliverable(s))
        {
            files.push(p)
        }
        for p in e["params"]["referenceImagePaths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            sources.push(json!({"kind":"file","uri":p}));
        }
    }
    json!({"outputs":{"files":files,"services":[]},"sources":unique_sources(sources)})
}

fn decode_uri_path(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let h = (bytes[i + 1] as char).to_digit(16)?;
            let l = (bytes[i + 2] as char).to_digit(16)?;
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[derive(Default)]
struct SessionArtifacts {
    agent: String,
    seen: HashSet<String>,
    turns: std::collections::HashMap<String, crate::turn::TurnProjector>,
    last_turn: String,
}
#[derive(Default)]
pub struct ArtifactIndex {
    sessions: std::collections::HashMap<String, SessionArtifacts>,
}
impl SessionArtifacts {
    fn apply(&mut self, event: &Value) -> Value {
        let empty = || json!({"files":[],"services":[],"sources":[]});
        if let Some(id) = event["event_id"].as_str().filter(|s| !s.is_empty()) {
            if !self.seen.insert(id.into()) {
                return empty();
            }
        }
        let kind = event["type"].as_str().unwrap_or("");
        if let Some(turn) = event["turn_id"].as_str().filter(|s| !s.is_empty()) {
            self.last_turn = turn.into();
        }
        let mut sources = content_sources(event);
        let mut files = vec![];
        let mut service_urls = vec![];
        let raw = event
            .pointer("/raw/payload")
            .or_else(|| event.pointer("/data/payload"))
            .unwrap_or(event);
        let raw_artifacts = cursor_raw(raw);
        if self.agent.trim().eq_ignore_ascii_case("cursor")
            || self.agent.trim().eq_ignore_ascii_case("cursor-acp")
        {
            files.extend(
                raw_artifacts["outputs"]["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
            sources.extend(
                raw_artifacts["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
        let projector = self.turns.entry(self.last_turn.clone()).or_default();
        projector.apply(event.clone());
        if kind.starts_with("tool.")
            || event["sessionUpdate"] == "tool_call"
            || event["sessionUpdate"] == "tool_call_update"
        {
            let snapshot = projector.snapshot();
            let tool_id = event["data"]["tool_call_id"]
                .as_str()
                .or(event["data"]["toolCallId"].as_str())
                .or(event["parent_id"].as_str())
                .or(event["toolCallId"].as_str());
            if let Some(tool) = snapshot["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|t| tool_id.is_some_and(|id| t["toolCallId"] == id))
            {
                let found = provider_tool(&self.agent, tool);
                files.extend(
                    found["outputs"]["files"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .cloned(),
                );
                service_urls.extend(
                    found["outputs"]["services"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .cloned(),
                );
                sources.extend(found["sources"].as_array().into_iter().flatten().cloned());
            }
        }
        if matches!(kind, "turn.completed" | "session.complete")
            && self.agent.to_lowercase().contains("codex")
        {
            let snapshot = projector.snapshot();
            let found = codex_citations(snapshot["assistantText"].as_str().unwrap_or(""));
            files.extend(found["outputs"].as_array().into_iter().flatten().cloned());
            sources.extend(
                found["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|uri| json!({"kind":"file","uri":uri})),
            );
        }
        json!({"files":files,"services":service_urls,"sources":sources})
    }
}
impl ArtifactIndex {
    /// Feed once from the authoritative runtime persistence dispatcher, after the event was saved.
    /// Replayed event IDs are harmless. Existing workspace tab and extension fields are preserved.
    pub fn ingest(
        &mut self,
        store: &crate::storage::SessionStore,
        id: &str,
        event: &Value,
    ) -> anyhow::Result<Value> {
        if !self.sessions.contains_key(id) {
            let agent = store
                .get_session(id)?
                .map(|r| r.agent_id)
                .unwrap_or_default();
            let mut state = SessionArtifacts {
                agent,
                ..Default::default()
            };
            let history = store.load_history(id)?;
            let canonical = history.iter().any(|e| e.r#type == "openma_event");
            for row in history {
                let Ok(value) = serde_json::from_str::<Value>(&row.data) else {
                    continue;
                };
                if row.r#type == "openma_event" {
                    let delta = state.apply(&value);
                    if has_artifacts(&delta) {
                        store.merge_workspace_artifacts(id, &delta)?;
                    }
                } else if !canonical && row.r#type == "session_update" {
                    let v = value.get("update").unwrap_or(&value);
                    let delta = state.apply(v);
                    if has_artifacts(&delta) {
                        store.merge_workspace_artifacts(id, &delta)?;
                    }
                }
            }
            self.sessions.insert(id.into(), state);
        }
        let state = self.sessions.get_mut(id).unwrap();
        let delta = state.apply(event);
        if has_artifacts(&delta) {
            store.merge_workspace_artifacts(id, &delta)
        } else {
            store.workspace_artifacts(id)
        }
    }
    pub fn forget(&mut self, id: &str) {
        self.sessions.remove(id);
    }
}
fn has_artifacts(v: &Value) -> bool {
    ["files", "services", "sources"]
        .iter()
        .any(|key| v[*key].as_array().is_some_and(|a| !a.is_empty()))
}
