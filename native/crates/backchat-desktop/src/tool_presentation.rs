//! Direct port of lib/chat-tool-presentation.ts; no provider-name heuristics.
use serde_json::Value;
use std::sync::OnceLock;
pub fn translate(key: &str, zh: bool) -> String {
    static DATA: OnceLock<Value> = OnceLock::new();
    let data =
        DATA.get_or_init(|| serde_json::from_str(include_str!("assets/locales.json")).unwrap());
    data[if zh { "zhCN" } else { "en" }][key]
        .as_str()
        .or(data["en"][key].as_str())
        .unwrap_or(key)
        .into()
}
pub fn short_path(path: &str) -> String {
    let parts = path
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if parts.len() <= 2 {
        path.into()
    } else {
        format!("…/{}", parts[parts.len() - 2..].join("/"))
    }
}
pub fn denied(tool: &Value) -> bool {
    tool["status"] == "denied"
        || tool["meta"]["permissionOutcome"] == "denied"
        || tool["meta"]["permission_outcome"] == "denied"
}
pub fn skill(tool: &Value) -> Option<String> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"(?i)/skills/(?:\.system/)?([^/]+)/SKILL\.md(?:$|[?#])").unwrap()
    });
    let locations = tool["locations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["path"].as_str());
    let args = tool["rawInput"]["command"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    locations
        .chain(args)
        .find_map(|s| re.captures(s).map(|c| c[1].into()))
}
pub fn target(tool: &Value) -> String {
    if let Some(skill) = skill(tool) {
        return capitalize(&skill);
    }
    if matches!(tool["kind"].as_str(), Some("execute" | "terminal")) {
        let command = &tool["rawInput"]["command"];
        let text = if let Some(s) = command.as_str() {
            s.into()
        } else {
            let args = command
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>();
            args.iter()
                .position(|a| matches!(*a, "-lc" | "-c"))
                .and_then(|i| args.get(i + 1))
                .map(|s| s.to_string())
                .unwrap_or_else(|| args.join(" "))
        };
        if !text.trim().is_empty() {
            return text.trim().into();
        }
    }
    if let Some(s) = tool["title"].as_str().filter(|s| !s.is_empty()) {
        return s.into();
    }
    if let Some(s) = tool["locations"][0]["path"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        return short_path(s);
    }
    for block in tool["content"].as_array().into_iter().flatten() {
        if block["type"] == "diff" {
            if let Some(s) = block["path"].as_str().filter(|s| !s.is_empty()) {
                return short_path(s);
            }
        }
        if block["type"] == "content" && block["content"]["type"] == "text" {
            if let Some(s) = block["content"]["text"].as_str().filter(|s| !s.is_empty()) {
                return s.lines().next().unwrap_or("").trim().into();
            }
        }
    }
    String::new()
}
pub fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}
pub fn kind(tool: &Value) -> &str {
    match tool["kind"].as_str().unwrap_or("") {
        k @ ("read" | "edit" | "delete" | "move" | "execute" | "fetch" | "think" | "list") => k,
        "search" | "grep" => "search",
        "terminal" => "execute",
        "web" => "fetch",
        "tree" => "list",
        "switch_mode" => "switchMode",
        _ => "other",
    }
}
pub fn verb(tool: &Value) -> String {
    if denied(tool) {
        return "tool.notRun".into();
    }
    if tool["status"] == "cancelled" {
        return "tool.interrupted".into();
    }
    let live = matches!(
        tool["status"].as_str(),
        None | Some("pending" | "in_progress")
    );
    let k = if skill(tool).is_some() {
        "read"
    } else {
        kind(tool)
    };
    let v = match (k, live) {
        ("read", true) => "reading",
        ("read", false) => "read",
        ("edit", true) => "editing",
        ("edit", false) => "edited",
        ("delete", true) => "deleting",
        ("delete", false) => "deleted",
        ("move", true) => "moving",
        ("move", false) => "moved",
        ("search", true) => "searching",
        ("search", false) => "searched",
        ("execute", true) => "running",
        ("execute", false) => "ran",
        ("fetch", true) => "fetching",
        ("fetch", false) => "fetched",
        ("think", true) => "thinking",
        ("think", false) => "thought",
        ("list", true) => "listing",
        ("list", false) => "listed",
        ("switchMode", _) => "switchMode",
        (_, true) => "calling",
        (_, false) => "called",
    };
    format!("tool.{v}")
}
pub fn summary(tools: &[Value]) -> Vec<String> {
    let mut counts: Vec<(&str, usize)> = vec![];
    for tool in tools {
        let k = kind(tool);
        if let Some((_, count)) = counts.iter_mut().find(|(key, _)| *key == k) {
            *count += 1
        } else {
            counts.push((k, 1))
        }
    }
    counts
        .into_iter()
        .map(|(k, c)| format!("toolSummary.{k}.{}", if c == 1 { "one" } else { "many" }))
        .collect()
}
pub fn running(tool: &Value) -> bool {
    matches!(
        tool["status"].as_str(),
        None | Some("pending" | "in_progress")
    )
}
pub fn signature(tool: &Value) -> String {
    format!(
        "{}:{}",
        tool["kind"].as_str().unwrap_or(""),
        skill(tool)
            .map(|s| format!("skill:{}", s.to_lowercase()))
            .unwrap_or_else(|| target(tool))
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_230_original_tool_cases() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("assets/tool-ui-oracle.json")).unwrap();
        assert_eq!(cases.len(), 230);
        for (i, c) in cases.iter().enumerate() {
            let t = &c["tool"];
            assert_eq!(verb(t), c["verb"], "case {i}");
            assert_eq!(target(t), c["target"], "case {i}");
            assert_eq!(
                serde_json::json!(summary(&if i < 224 {
                    vec![t.clone(), t.clone()]
                } else {
                    vec![t.clone()]
                })),
                c["summary"],
                "case {i}"
            );
        }
    }
}
