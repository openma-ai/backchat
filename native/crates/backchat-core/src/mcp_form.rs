//! Form-state transformations from settings/McpServers.tsx.
use serde_json::{Value, json};
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}
pub fn initial(server: Option<&Value>) -> Value {
    let Some(server) = server else {
        return json!({"type":"http","name":"","url":"","command":"","argsText":"","pairs":[]});
    };
    let stdio = server["type"] == "stdio";
    let pairs:Vec<_>=server[if stdio{"env"}else{"headers"}].as_array().into_iter().flatten().enumerate().map(|(i,p)|{let name=text(p,"name").to_lowercase();let secret=if stdio{["key","token","secret","password"].iter().any(|p|name.contains(p))}else{["authorization","token","key","secret"].iter().any(|p|name.contains(p))};json!({"id":format!("{}-{i}",if stdio{"e"}else{"h"}),"name":p["name"],"value":p["value"],"secret":secret})}).collect();
    json!({"type":server["type"],"name":server["name"],"url":if stdio{""}else{text(server,"url")},"command":if stdio{text(server,"command")}else{""},"argsText":if stdio{server["args"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")}else{String::new()},"pairs":pairs})
}
pub fn valid(form: &Value) -> bool {
    !text(form, "name").is_empty()
        && !text(
            form,
            if form["type"] == "stdio" {
                "command"
            } else {
                "url"
            },
        )
        .is_empty()
}
pub fn build(form: &Value, original_id: Option<&str>, random_suffix: &str) -> Option<Value> {
    if !valid(form) {
        return None;
    }
    let name = text(form, "name");
    let mut normalized = String::new();
    let mut whitespace = false;
    for c in name.to_lowercase().chars() {
        if c.is_whitespace() || c == '\u{feff}' {
            if !whitespace {
                normalized.push('-');
            }
            whitespace = true;
        } else {
            normalized.push(c);
            whitespace = false;
        }
    }
    let id = original_id
        .map(str::to_owned)
        .unwrap_or_else(|| format!("mcp-{normalized}-{random_suffix}"));
    let pairs: Vec<_> = form["pairs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| !trim(text(p, "name")).is_empty())
        .map(|p| json!({"name":trim(text(p,"name")),"value":p["value"]}))
        .collect();
    let mut out = json!({"id":id,"type":form["type"],"name":trim(name)});
    if form["type"] == "stdio" {
        out["command"] = json!(trim(text(form, "command")));
        out["args"] = json!(
            text(form, "argsText")
                .split('\n')
                .map(trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        );
        out["env"] = json!(pairs);
    } else {
        out["url"] = json!(trim(text(form, "url")));
        out["headers"] = json!(pairs);
    }
    Some(out)
}
