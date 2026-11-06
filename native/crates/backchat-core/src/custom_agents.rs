//! Shared custom ACP agent compatibility port of patched @openma/common 0.11.1 custom-agents.js.
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}
fn nonempty(v: &Value) -> Option<&str> {
    v.as_str().map(trim).filter(|s| !s.is_empty())
}
fn string_array(v: &Value) -> bool {
    v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
}
fn string_record(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|a| a.values().all(Value::is_string))
}
pub fn validate(value: &Value) -> Result<Value> {
    if !value.is_object() {
        bail!("custom ACP agent must be an object")
    }
    let id = nonempty(&value["id"]).context("custom ACP agent id must be a non-empty string")?;
    let command = nonempty(&value["command"])
        .with_context(|| format!("custom ACP agent {id}: command must be a non-empty string"))?;
    let args = value.get("args").cloned().unwrap_or(json!([]));
    if !string_array(&args) {
        bail!("custom ACP agent {id}: args must be an array of strings")
    }
    if value.get("env").is_some_and(|v| !string_record(v)) {
        bail!("custom ACP agent {id}: env must be an object of strings")
    }
    if value.get("enabled").is_some_and(|v| !v.is_boolean()) {
        bail!("custom ACP agent {id}: enabled must be a boolean")
    }
    let mut out = json!({"id":id,"label":nonempty(&value["label"]).unwrap_or(id),"command":command,"args":args});
    for key in ["env", "enabled"] {
        if let Some(v) = value.get(key) {
            out[key] = v.clone();
        }
    }
    Ok(out)
}
pub fn normalize(value: &Value) -> Option<Value> {
    validate(value).ok()
}
pub fn normalize_many(value: &Value) -> Vec<Value> {
    let mut seen = HashSet::new();
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(normalize)
        .filter(|a| seen.insert(a["id"].as_str().unwrap().to_string()))
        .collect()
}
pub fn merge(lists: &[Vec<Value>]) -> Vec<Value> {
    let mut seen = HashSet::new();
    lists
        .iter()
        .flatten()
        .filter(|a| seen.insert(a["id"].clone()))
        .map(|a| {
            let mut out =
                json!({"id":a["id"],"label":a["label"],"command":a["command"],"args":a["args"]});
            for key in ["env", "enabled"] {
                if let Some(v) = a.get(key) {
                    out[key] = v.clone();
                }
            }
            out
        })
        .collect()
}
fn env_from_row(value: &Value) -> Option<Value> {
    if string_record(value) {
        return Some(value.clone());
    }
    let rows = value.as_array()?;
    let mut out = Map::new();
    for row in rows {
        if let Some(name) = nonempty(&row["name"]) {
            if row["value"].is_string() {
                out.insert(name.into(), row["value"].clone());
            }
        }
    }
    Some(Value::Object(out))
}
pub fn from_config_row(row: &Value) -> Option<Value> {
    let id = nonempty(&row["id"])?;
    let command = nonempty(&row["command_override"])?;
    let args = row.get("args_override").cloned().unwrap_or(json!([]));
    if !string_array(&args) {
        return None;
    }
    let mut out = json!({"id":id,"label":nonempty(&row["label_override"]).unwrap_or(id),"command":command,"args":args});
    if let Some(env) = env_from_row(&row["env"]) {
        out["env"] = env;
    }
    if row["enabled"].is_boolean() {
        out["enabled"] = row["enabled"].clone();
    }
    Some(out)
}
pub fn to_config_row(agent: &Value) -> Value {
    let mut row = json!({"id":agent["id"]});
    if let Some(enabled) = agent.get("enabled") {
        row["enabled"] = enabled.clone();
    }
    if agent["label"] != agent["id"] {
        row["label_override"] = agent["label"].clone();
    }
    row["command_override"] = agent["command"].clone();
    if agent["args"].as_array().is_some_and(|a| !a.is_empty()) {
        row["args_override"] = agent["args"].clone();
    }
    if let Some(env) = agent.get("env") {
        // JavaScript Object.entries emits canonical uint32 keys first.
        let mut entries: Vec<_> = env.as_object().into_iter().flatten().collect();
        let index = |key: &str| {
            key.parse::<u32>()
                .ok()
                .filter(|n| *n < u32::MAX && n.to_string() == key)
        };
        entries.sort_by_key(|(name, _)| index(name).map(|n| (0, n)).unwrap_or((1, 0)));
        row["env"] = json!(
            entries
                .into_iter()
                .map(|(name, value)| json!({"name":name,"value":value}))
                .collect::<Vec<_>>()
        );
    }
    row
}
pub fn from_config(config: &Value) -> Vec<Value> {
    let mut seen = HashSet::new();
    config["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(from_config_row)
        .filter(|a| seen.insert(a["id"].as_str().unwrap().to_owned()))
        .collect()
}
pub fn from_settings(settings: &Value) -> Vec<Value> {
    normalize_many(&settings["harnesses"])
        .into_iter()
        .map(|mut agent| {
            let name = agent["command"]
                .as_str()
                .unwrap()
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("")
                .to_lowercase();
            if ["npx", "npx.cmd", "npx.bat", "npx.exe"].contains(&name.as_str()) {
                agent["args"] = json!(
                    agent["args"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|s| **s != "--yes" && **s != "--prefer-offline")
                        .cloned()
                        .collect::<Vec<_>>()
                );
            }
            agent
        })
        .collect()
}
fn read_json(path: &Path) -> Value {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}
fn read_toml(path: &Path) -> Result<toml::Value> {
    Ok(toml::from_str(&fs::read_to_string(path)?)?)
}
pub fn read(root: &Path) -> Result<Vec<Value>> {
    let path = root.join("config.toml");
    let config = if path.exists() {
        serde_json::to_value(read_toml(&path)?)?
    } else {
        json!({})
    };
    Ok(merge(&[
        from_config(&config),
        from_settings(&read_json(&root.join("settings.json"))),
    ]))
}
pub fn leading_comments(raw: &str) -> String {
    let lines: Vec<_> = raw
        .split('\n')
        .take_while(|line| line.starts_with('#') || trim(line).is_empty())
        .collect();
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}
pub fn rewrite_rows(rows: &[Value], next: &[Value]) -> Vec<Value> {
    let by_id: HashMap<_, _> = next
        .iter()
        .filter_map(|a| a["id"].as_str().map(|id| (id, a)))
        .collect();
    let mut rewritten = HashSet::new();
    let mut out = vec![];
    for row in rows {
        let Some(id) = nonempty(&row["id"]) else {
            out.push(row.clone());
            continue;
        };
        if !row.is_object() {
            out.push(row.clone());
            continue;
        }
        let agent = if rewritten.insert(id.to_owned()) {
            by_id.get(id).copied()
        } else {
            None
        };
        let Some(agent) = agent else {
            let mut residual = row.clone();
            for key in ["command_override", "args_override", "label_override"] {
                residual.as_object_mut().unwrap().shift_remove(key);
            }
            if residual.as_object().unwrap().len() > 1 {
                out.push(residual);
            }
            continue;
        };
        let mut entry = to_config_row(agent);
        if entry.get("enabled").is_none() && row["enabled"].is_boolean() {
            entry["enabled"] = row["enabled"].clone();
        }
        if entry.get("env").is_none() {
            if let Some(env) = row.get("env") {
                entry["env"] = env.clone();
            }
        }
        out.push(entry);
    }
    for agent in next {
        if !rewritten.contains(agent["id"].as_str().unwrap()) {
            out.push(to_config_row(agent));
        }
    }
    out
}
fn write_atomic(path: &Path, body: &str) -> Result<()> {
    fs::create_dir_all(path.parent().context("Missing parent")?)?;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&temporary, body)?;
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&temporary);
            Err(e.into())
        }
    }
}
fn rewrite(
    root: &Path,
    mutate: impl FnOnce(Vec<Value>) -> Result<Vec<Value>>,
) -> Result<Vec<Value>> {
    let path = root.join("config.toml");
    let raw = if path.exists() {
        fs::read_to_string(&path)?
    } else {
        String::new()
    };
    let mut config = if raw.is_empty() {
        toml::Value::Table(Default::default())
    } else {
        read_toml(&path)?
    };
    let value = serde_json::to_value(&config)?;
    let settings = read_json(&root.join("settings.json"));
    let stored = merge(&[from_config(&value), from_settings(&settings)]);
    let next = mutate(stored)?;
    let rows = rewrite_rows(
        value["agents"].as_array().map(Vec::as_slice).unwrap_or(&[]),
        &next,
    );
    config
        .as_table_mut()
        .context("Config root must be a table")?
        .insert("agents".into(), toml::Value::try_from(&rows)?);
    write_atomic(
        &path,
        &format!(
            "{}{}\n",
            leading_comments(&raw),
            toml::to_string_pretty(&config)?
        ),
    )?;
    if settings["harnesses"].is_array() {
        let mut rest = settings;
        rest.as_object_mut().unwrap().shift_remove("harnesses");
        write_atomic(
            &root.join("settings.json"),
            &format!("{}\n", serde_json::to_string_pretty(&rest)?),
        )?;
    }
    Ok(next)
}
pub fn migrate_legacy(root: &Path) -> Result<bool> {
    if !read_json(&root.join("settings.json"))["harnesses"].is_array() {
        return Ok(false);
    }
    rewrite(root, Ok)?;
    Ok(true)
}
pub fn upsert(root: &Path, agent: &Value) -> Result<Vec<Value>> {
    let next = validate(agent)?;
    rewrite(root, |mut rows| {
        if let Some(row) = rows.iter_mut().find(|row| row["id"] == next["id"]) {
            *row = next;
        } else {
            rows.push(next);
        }
        Ok(rows)
    })
}
pub fn remove(root: &Path, id: &str) -> Result<Vec<Value>> {
    rewrite(root, |rows| {
        Ok(rows.into_iter().filter(|a| a["id"] != id).collect())
    })
}
