//! Pure composer rules ported from session-config-options.ts,
//! composer-slash-commands.ts and composer-slash-input-hint.ts.
use serde_json::{Value, json};
pub fn normalize_options(v: &Value) -> Vec<Value> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|v| {
            let named = ["id", "name"]
                .iter()
                .all(|k| v[*k].as_str().is_some_and(|s| !s.trim().is_empty()));
            named
                && match v["type"].as_str() {
                    Some("boolean") => v["currentValue"].is_boolean(),
                    Some("select") => {
                        v["currentValue"].is_string()
                            && v["options"]
                                .as_array()
                                .is_some_and(|a| a.iter().all(valid_select_entry))
                    }
                    _ => false,
                }
        })
        .cloned()
        .collect()
}
fn valid_select_entry(v: &Value) -> bool {
    if let Some(group) = v["options"].as_array() {
        v["group"].is_string() && v["name"].is_string() && group.iter().all(valid_select_value)
    } else {
        valid_select_value(v)
    }
}
fn valid_select_value(v: &Value) -> bool {
    v["value"].is_string() && v["name"].is_string()
}
pub fn response_options(response: &Value) -> Vec<Value> {
    let options = normalize_options(&response["configOptions"]);
    if !options.is_empty() {
        return options;
    }
    let modes = &response["modes"];
    let Some(current) = modes["currentModeId"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    else {
        return vec![];
    };
    let values = modes["availableModes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let id = v["id"].as_str()?.trim();
            let name = v["name"].as_str()?.trim();
            if id.is_empty() || name.is_empty() {
                return None;
            }
            Some(json!({"value":id,"name":name,"description":v["description"]}))
        })
        .collect::<Vec<_>>();
    if values.is_empty() {
        vec![]
    } else {
        vec![
            json!({"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":current,"options":values,"_nativeLegacyMode":true}),
        ]
    }
}
pub fn normalize_commands(v: &Value) -> Vec<Value> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let name = v["name"].as_str()?.trim();
            if name.is_empty() || is_auth(name) {
                return None;
            }
            let mut command = v.clone();
            command["name"] = json!(name);
            Some(command)
        })
        .collect()
}
fn is_auth(name: &str) -> bool {
    matches!(
        name.trim().trim_start_matches('/').to_lowercase().as_str(),
        "login" | "logout"
    )
}
pub fn host_plan() -> Value {
    json!({"name":"plan","description":"Enter plan mode for this session","kind":"session-state","metadata":{"commandAction":{"kind":"setConfigOption","configId":"collaboration_mode","value":"plan","resetValue":"default"}}})
}
pub fn with_host_commands(
    mut commands: Vec<Value>,
    options: &[Value],
    agent: &str,
    assume_plan: bool,
) -> Vec<Value> {
    if agent == "codex-acp"
        && (assume_plan
            || options
                .iter()
                .any(|o| o["id"] == "collaboration_mode" && o["type"] == "select"))
    {
        if let Some(existing) = commands.iter_mut().find(|c| c["name"] == "plan") {
            if config_action(existing).is_none() {
                let description = existing["description"].clone();
                *existing = host_plan();
                if description.as_str().is_some_and(|s| !s.is_empty()) {
                    existing["description"] = description;
                }
            }
        } else {
            commands.insert(0, host_plan());
        }
    }
    commands.retain(|c| !is_auth(c["name"].as_str().unwrap_or("")));
    commands
}
pub fn config_action(command: &Value) -> Option<(String, Value)> {
    for field in ["metadata", "_meta"] {
        let a = &command[field]["commandAction"];
        if a["kind"] == "setConfigOption" {
            if let Some(id) = a["configId"].as_str().filter(|s| !s.is_empty()) {
                if a["value"].is_string() || a["value"].is_boolean() {
                    return Some((id.into(), a["value"].clone()));
                }
            }
        }
    }
    None
}
pub fn host_action(command: &Value, agent: &str) -> Option<(String, Value)> {
    config_action(command).or_else(|| {
        (agent == "codex-acp" && command["name"] == "plan" && command.get("input").is_none())
            .then(|| ("collaboration_mode".into(), json!("plan")))
    })
}
pub fn slash_query(text: &str) -> Option<&str> {
    text.strip_prefix('/')
        .filter(|s| !s.chars().any(char::is_whitespace))
}
pub fn matches(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    let query = query.to_lowercase();
    if name.contains(&query) {
        return true;
    }
    let mut chars = name.chars();
    query.chars().all(|q| chars.any(|c| c == q))
}
pub fn is_skill(command: &Value) -> bool {
    let name = command["name"].as_str().unwrap_or("").to_lowercase();
    if name.starts_with("skill:") || name.starts_with("skill/") || name.starts_with('$') {
        return true;
    }
    for source in [command, &command["metadata"]] {
        for key in ["kind", "type", "category", "source"] {
            if source[key]
                .as_str()
                .is_some_and(|v| matches!(v.to_lowercase().as_str(), "skill" | "skills"))
            {
                return true;
            }
        }
    }
    let d = command["description"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let d = d.strip_prefix('[').unwrap_or(&d);
    d.strip_prefix("skill")
        .and_then(|v| v.chars().next())
        .is_some_and(|c| matches!(c, ':' | ']' | '-') || c.is_whitespace())
}
pub fn visible_commands(commands: &[Value], query: &str) -> Vec<Value> {
    let query = query.trim().to_lowercase();
    let filtered = commands
        .iter()
        .filter(|c| matches(c["name"].as_str().unwrap_or(""), &query));
    let mut normal = vec![];
    let mut skills = vec![];
    for c in filtered {
        if is_skill(c) {
            if !query.is_empty() || skills.len() < 5 {
                skills.push(c.clone())
            }
        } else {
            normal.push(c.clone())
        }
    }
    normal.extend(skills);
    normal
}
pub fn hint<'a>(text: &str, commands: &'a [Value]) -> Option<&'a str> {
    let text = text.trim_end_matches([' ', '\t']);
    let name = text.strip_prefix('/')?;
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        return None;
    }
    let c = commands.iter().find(|c| c["name"] == name)?;
    if config_action(c).is_some() {
        return None;
    }
    c["input"]["hint"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_state_commands_keep_transport_distinction() {
        assert!(host_action(&json!({"name":"plan"}), "codex-acp").is_some());
        assert!(
            host_action(&json!({"name":"plan","input":{"hint":"what"}}), "codex-acp").is_none()
        );
        assert!(host_action(&json!({"name":"plan"}), "claude-acp").is_none());
        assert!(config_action(&json!({"_meta":{"commandAction":{"kind":"prefixPrompt","configId":"mode","value":"plan"}}})).is_none());
    }
    #[test]
    fn slash_rules_preserve_exact_command_and_skill_order() {
        assert_eq!(slash_query("/"), Some(""));
        assert_eq!(slash_query(" /review"), None);
        assert_eq!(slash_query("/review "), None);
        assert!(matches("review-branch", "rvbr"));
        assert!(!matches("review-branch", "zz"));
        let c = normalize_commands(
            &json!([{"name":"login"},{"name":"review","input":{"hint":" optional instructions "}},{"name":"skill:debug"}]),
        );
        assert_eq!(c.len(), 2);
        assert_eq!(hint("/review ", &c), Some("optional instructions"));
        assert_eq!(hint("/Review", &c), None);
        assert!(is_skill(&c[1]));
    }
    #[test]
    fn native_config_precedes_legacy_modes() {
        let mut r =
            json!({"modes":{"currentModeId":"ask","availableModes":[{"id":"ask","name":"Ask"}]}});
        assert_eq!(response_options(&r)[0]["_nativeLegacyMode"], true);
        r["configOptions"] =
            json!([{"id":"permission","name":"Permission","type":"boolean","currentValue":false}]);
        assert_eq!(response_options(&r)[0]["id"], "permission");
    }
}

pub fn chat_label(text: &str, local_hm: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return format!("Chat · {local_hm}");
    }
    let line = text.split(['\n', '\r']).next().unwrap_or("");
    let units = line.encode_utf16().collect::<Vec<_>>();
    if units.len() <= 40 {
        line.into()
    } else {
        format!("{}…", String::from_utf16_lossy(&units[..39]).trim_end())
    }
}

pub fn flat_values(option: &Value) -> Vec<Value> {
    option["options"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|item| {
            if let Some(group) = item["options"].as_array() {
                group
                    .iter()
                    .cloned()
                    .map(|mut i| {
                        i["groupName"] = item["name"].clone();
                        i
                    })
                    .collect()
            } else {
                vec![item.clone()]
            }
        })
        .collect()
}
pub fn permission_option(options: &[Value]) -> Option<&Value> {
    let candidates = options
        .iter()
        .filter(|o| {
            o["type"] == "select"
                && o["id"] != "collaboration_mode"
                && (o["id"] == "mode" || o["category"] == "mode")
        })
        .collect::<Vec<_>>();
    candidates
        .iter()
        .find(|o| o["id"] == "mode")
        .copied()
        .or_else(|| {
            candidates
                .iter()
                .find(|o| {
                    flat_values(o)
                        .iter()
                        .any(|v| v["value"] != "default" && v["value"] != "plan")
                })
                .copied()
        })
        .or_else(|| candidates.first().copied())
}
pub fn fast_option(option: &Value) -> bool {
    let id = option["id"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_lowercase()
        .replace('_', "-");
    let name = option["name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect::<String>();
    matches!(id.as_str(), "fast" | "fast-mode") || name == "fastmode"
}
fn category(option: &Value) -> &str {
    match option["category"].as_str() {
        Some("model") => "model",
        Some("mode") => "mode",
        Some("thought_level") => "thought_level",
        Some("model_config") => "model_config",
        _ => "custom",
    }
}
pub fn inline_options(options: &[Value]) -> Vec<Value> {
    options
        .iter()
        .filter(|o| category(o) == "custom" && o["id"] != "collaboration_mode" && !fast_option(o))
        .cloned()
        .collect()
}
pub fn run_options(options: &[Value]) -> Vec<Value> {
    ["model", "thought_level", "model_config", "custom"]
        .into_iter()
        .flat_map(|category_id| {
            options.iter().filter(move |o| {
                category(o) == category_id && (category_id != "custom" || fast_option(o))
            })
        })
        .cloned()
        .collect()
}
pub fn option_hint(option: &Value, item: &Value) -> Option<String> {
    let description = item["description"].as_str().unwrap_or("").trim();
    if !description.is_empty()
        && !description.eq_ignore_ascii_case(item["name"].as_str().unwrap_or("").trim())
        && !description.eq_ignore_ascii_case(option["name"].as_str().unwrap_or("").trim())
    {
        Some(description.into())
    } else if option["category"] == "model" {
        item["groupName"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    } else {
        None
    }
}

/// BrokerModal.tsx autoPickPermission: explicit global setting only, never elicitation.
pub fn auto_permission_reply(method: &str, params: &Value, mode: &str) -> Option<Value> {
    if mode == "ask" {
        return None;
    }
    if method == "fs/write_text_file" {
        return matches!(mode, "auto" | "read_only").then(|| json!({"approved":mode=="auto"}));
    }
    if method != "session/request_permission" || !matches!(mode, "auto" | "read_only") {
        return None;
    }
    let wanted = if mode == "auto" {
        "allow_once"
    } else {
        "reject_once"
    };
    let prefix = if mode == "auto" { "allow_" } else { "reject_" };
    let values = params["options"].as_array()?;
    let option = values.iter().find(|o| o["kind"] == wanted).or_else(|| {
        values
            .iter()
            .find(|o| o["kind"].as_str().is_some_and(|s| s.starts_with(prefix)))
    })?;
    Some(json!({"outcome":{"outcome":"selected","optionId":option["optionId"]}}))
}

/// Renderer suppresses annotation-only text because it renders the annotation strip;
/// the host persistence intentionally derives a searchable label for the same send.
pub fn prompt_display_text(
    text: &str,
    attachments: &[Value],
    annotations: usize,
    references: usize,
    persisted: bool,
) -> String {
    if !text.trim().is_empty() {
        return text.into();
    }
    if attachments.is_empty() {
        if annotations > 0 {
            return if persisted {
                format!(
                    "[{annotations} annotation{}]",
                    if annotations == 1 { "" } else { "s" }
                )
            } else {
                String::new()
            };
        }
        if references > 0 {
            return format!(
                "[{references} referenced session{}]",
                if references == 1 { "" } else { "s" }
            );
        }
        return text.into();
    }
    if attachments.len() == 1 {
        return format!(
            "[Attached {}: {}]",
            attachments[0]["kind"].as_str().unwrap_or("file"),
            attachments[0]["name"].as_str().unwrap_or("")
        );
    }
    format!(
        "[Attached {} files: {}]",
        attachments.len(),
        attachments
            .iter()
            .map(|a| a["name"].as_str().unwrap_or(""))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

#[cfg(test)]
mod display_tests {
    use super::*;
    #[test]
    fn original_renderer_and_host_display_labels() {
        let rows: Vec<Value> =
            serde_json::from_str(include_str!("assets/prompt-display-oracle.json")).unwrap();
        assert_eq!(rows.len(), 162);
        for (i, v) in rows.iter().enumerate() {
            assert_eq!(
                prompt_display_text(
                    v["text"].as_str().unwrap(),
                    v["attachments"].as_array().unwrap(),
                    v["annotations"].as_u64().unwrap() as usize,
                    v["references"].as_u64().unwrap() as usize,
                    v["persisted"].as_bool().unwrap()
                ),
                v["expected"].as_str().unwrap(),
                "case {i}"
            );
        }
    }
}

pub fn visible_prompt_text(text: &str, detail: &Value) -> String {
    let attachments = detail["attachments"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let annotations = detail["annotations"].as_array().map(Vec::len).unwrap_or(0);
    let trimmed = text.trim();
    let annotation_placeholder = annotations > 0
        && trimmed
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .is_some_and(|s| {
                let Some((count, label)) = s.split_once(' ') else {
                    return false;
                };
                !count.is_empty()
                    && count.chars().all(|c| c.is_ascii_digit())
                    && matches!(label, "annotation" | "annotations")
            });
    if annotation_placeholder
        || !attachments.is_empty() && text == prompt_display_text("", &attachments, 0, 0, false)
    {
        String::new()
    } else {
        text.into()
    }
}
