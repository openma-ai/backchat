//! Registry/discovery port from packages/acp/src/{known-agents,registry,registry-fetch}.ts.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentInfo {
    pub id: String,
    pub label: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub installed: bool,
    pub enabled: bool,
    pub featured: bool,
    pub custom: bool,
    pub icon: Option<String>,
    pub install_hint: Option<String>,
    pub homepage: Option<String>,
    pub registry_distribution: Value,
}
fn str_field(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().into()
}
fn string_array(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}
fn string_map(v: &Value) -> HashMap<String, String> {
    if let Some(a) = v.as_array() {
        a.iter()
            .filter_map(|e| Some((e["name"].as_str()?.into(), e["value"].as_str()?.into())))
            .collect()
    } else {
        v.as_object()
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.into())))
                    .collect()
            })
            .unwrap_or_default()
    }
}
pub fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}
fn resolve(command: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let path = Path::new(command);
    if path.is_absolute() {
        return executable(path).then(|| path.to_path_buf());
    }
    dirs.iter().map(|d| d.join(command)).find(|p| executable(p))
}
pub fn system_bin_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<_> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from));
    }
    dirs.extend(["/usr/bin", "/bin"].map(PathBuf::from));
    if let Some(p) = std::env::var_os("PNPM_HOME") {
        dirs.push(p.into());
    }
    if let Some(p) = std::env::var_os("VOLTA_HOME") {
        dirs.push(PathBuf::from(p).join("bin"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        for p in [
            ".volta/bin",
            ".asdf/shims",
            ".local/share/mise/shims",
            ".mise/shims",
            ".local/bin",
            "Library/pnpm",
            ".bun/bin",
        ] {
            dirs.push(home.join(p));
        }
        for (env, default, versions, suffix) in [
            ("NVM_DIR", ".nvm", "versions/node", "bin"),
            ("FNM_DIR", ".fnm", "node-versions", "installation/bin"),
        ] {
            let root = std::env::var_os(env)
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(default))
                .join(versions);
            if let Ok(entries) = fs::read_dir(root) {
                for e in entries.flatten() {
                    if e.path().is_dir() {
                        dirs.push(e.path().join(suffix));
                    }
                }
            }
        }
    }
    let mut seen = HashSet::new();
    dirs.retain(|p| seen.insert(p.clone()));
    dirs
}
fn platform_key() -> String {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        std::env::consts::OS
    };
    format!("{os}-{}", std::env::consts::ARCH)
}
fn map_official(o: &Value) -> Option<Value> {
    let id = o["id"].as_str()?;
    let dist = &o["distribution"];
    let selected = dist["binary"]
        .get(platform_key())
        .or_else(|| dist.get("npx"))
        .or_else(|| dist.get("uvx"))?;
    let mut mapped = json!({"id":id,"label":o["name"],"spec":{"command":format!("openma-acp-{id}")},"registryId":id,"registryDistribution":dist,"installSource":"registry"});
    for key in ["args", "env"] {
        if let Some(v) = selected.get(key) {
            mapped["spec"][key] = v.clone();
        }
    }
    for key in ["icon", "version"] {
        if let Some(v) = o.get(key) {
            mapped[key] = v.clone();
        }
    }
    mapped["homepage"] = o
        .get("website")
        .or_else(|| o.get("repository"))
        .cloned()
        .unwrap_or(Value::Null);
    Some(mapped)
}
pub fn registry_entries(root: &Path) -> Vec<Value> {
    let overlay: Vec<Value> =
        serde_json::from_str(include_str!("agent-overlay.json")).expect("checked-in overlay");
    let cached: Value = fs::read(root.join("registry-cache.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for official in cached["data"]["agents"].as_array().into_iter().flatten() {
        if let Some(mut mapped) = map_official(official) {
            if let Some(o) = overlay.iter().find(|o| o["id"] == mapped["id"]) {
                for key in [
                    "label",
                    "spec",
                    "installHint",
                    "homepage",
                    "featured",
                    "systemPath",
                    "systemCommand",
                    "wraps",
                    "install",
                    "registryId",
                    "registryDistribution",
                    "installSource",
                    "downloadUrl",
                    "downloadKind",
                    "configOptions",
                ] {
                    if let Some(value) = o.get(key) {
                        mapped[key] = value.clone();
                    }
                }
                if let Some(version) = o.get("version") {
                    mapped["version"] = version.clone();
                } else if o.get("registryDistribution").is_some() {
                    mapped.as_object_mut().unwrap().remove("version");
                }
                if mapped.get("icon").is_none() {
                    if let Some(icon) = o.get("icon") {
                        mapped["icon"] = icon.clone();
                    }
                }
            }
            seen.insert(str_field(&mapped, "id"));
            entries.push(mapped);
        }
    }
    for o in overlay {
        if !seen.contains(&str_field(&o, "id")) {
            entries.push(o);
        }
    }
    entries
}
pub fn refresh_registry(root: &Path) -> Result<Value> {
    refresh_registry_inner(root, false)
}
pub fn refresh_registry_force(root: &Path) -> Result<Value> {
    refresh_registry_inner(root, true)
}
fn refresh_registry_inner(root: &Path, force: bool) -> Result<Value> {
    let cache_path = root.join("registry-cache.json");
    let cached: Option<Value> = fs::read(&cache_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    if let Some(cache) = &cached {
        if !force
            && chrono::Utc::now().timestamp_millis() - cache["fetchedAt"].as_i64().unwrap_or(0)
                < 3_600_000
            && cache["data"]["agents"].is_array()
        {
            return Ok(cache["data"].clone());
        }
    }
    let result = (|| -> Result<Value> {
        let data: Value = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()?
            .get("https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json")
            .send()?
            .error_for_status()?
            .json()?;
        anyhow::ensure!(
            data["agents"].is_array(),
            "registry JSON malformed (no .agents array)"
        );
        fs::create_dir_all(root)?;
        let _ = fs::write(
            &cache_path,
            serde_json::to_vec_pretty(
                &json!({"fetchedAt":chrono::Utc::now().timestamp_millis(),"data":data}),
            )?,
        );
        Ok(data)
    })();
    result.or_else(|error| {
        cached
            .filter(|c| c["data"]["agents"].is_array())
            .map(|c| c["data"].clone())
            .ok_or(error)
    })
}
pub fn discover_agents(root: &Path, settings: &Value) -> Vec<AgentInfo> {
    let mut entries = registry_entries(root);
    let overrides = settings["agents"].as_array().cloned().unwrap_or_default();
    for row in &overrides {
        if !entries.iter().any(|e| e["id"] == row["id"])
            && row["command_override"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
        {
            entries.push(json!({"id":row["id"],"label":row["id"],"spec":{"command":row["command_override"]},"custom":true,"systemPath":true}));
        }
    }
    let mut managed = vec![root.join("acp/bin")];
    managed.extend(std::env::split_paths(
        &std::env::var_os("OPENMA_ACP_BIN_DIR").unwrap_or_default(),
    ));
    let system = system_bin_dirs();
    entries
        .into_iter()
        .map(|entry| {
            let id = str_field(&entry, "id");
            let row = overrides
                .iter()
                .find(|r| r["id"] == id)
                .cloned()
                .unwrap_or(Value::Null);
            let custom_command = row["command_override"].as_str().filter(|s| !s.is_empty());
            let command = custom_command
                .unwrap_or_else(|| entry["spec"]["command"].as_str().unwrap_or_default());
            let base_args = string_array(&entry["spec"]["args"]);
            let custom_args = row.get("args_override").map(string_array);
            let mut args = custom_args.clone().unwrap_or_else(|| base_args.clone());
            let mut resolved = resolve(command, &managed);
            if resolved.is_some()
                && entry["installSource"] == "registry"
                && !(custom_args
                    .as_ref()
                    .is_some_and(|a| !a.is_empty() && a != &base_args))
            {
                args.clear();
            }
            if resolved.is_none()
                && (custom_command.is_some()
                    || entry["systemPath"] == true
                    || entry["systemCommand"].is_string()
                    || entry["installSource"] != "registry")
            {
                resolved = custom_command
                    .and_then(|c| resolve(c, &system))
                    .or_else(|| {
                        entry["systemCommand"]
                            .as_str()
                            .and_then(|c| resolve(c, &system))
                    });
                if resolved.is_none() && !command.starts_with("openma-acp-") {
                    resolved = resolve(command, &system);
                }
            }
            let mut env = string_map(&entry["spec"]["env"]);
            env.extend(string_map(&row["env"]));
            let installed = resolved.is_some();
            AgentInfo {
                id,
                label: row["label_override"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| entry["label"].as_str().unwrap_or_default())
                    .into(),
                command: resolved
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| command.into()),
                args,
                env,
                installed,
                enabled: row["enabled"].as_bool().unwrap_or(true),
                featured: entry["featured"] == true,
                custom: entry["custom"] == true,
                icon: entry["icon"].as_str().map(String::from),
                install_hint: entry["installHint"].as_str().map(String::from),
                homepage: entry["homepage"].as_str().map(String::from),
                registry_distribution: entry["registryDistribution"].clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    #[test]
    fn managed_registry_args_are_not_duplicated_and_custom_agent_is_detected() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::create_dir_all(dir.path().join("acp/bin"))?;
        let shim = dir.path().join("acp/bin/openma-acp-gemini");
        fs::write(&shim, "#!/bin/sh\nexit 0\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&shim, fs::Permissions::from_mode(0o755))?;
        }
        let agents = discover_agents(
            dir.path(),
            &json!({"agents":[{"id":"custom","command_override":"/bin/echo","args_override":["hello"],"env":[{"name":"X","value":"1"}]}]}),
        );
        let gemini = agents
            .iter()
            .find(|a| a.id == "gemini")
            .context("gemini missing")?;
        assert!(gemini.installed);
        assert!(gemini.args.is_empty());
        let custom = agents
            .iter()
            .find(|a| a.id == "custom")
            .context("custom missing")?;
        assert!(custom.installed);
        assert_eq!(custom.args, ["hello"]);
        assert_eq!(custom.env["X"], "1");
        Ok(())
    }
}
