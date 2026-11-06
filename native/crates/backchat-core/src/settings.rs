//! Config compatibility port of src/main/settings-store.ts.
//! Top-level patches replace sections, as in the original; agents reconcile
//! with concurrent edits by other clients of the shared ~/.oma store.
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

pub fn defaults() -> Value {
    json!({
        "default": {"workspace_path":"", "permission_mode":"ask", "prompt_queue_enabled":true},
        "appearance": {"light_theme_id":"backchat-light", "dark_theme_id":"backchat-dark", "theme":"system", "language":"system", "font_size":"md", "density":"default"},
        "agents":[], "mcp_servers":[]
    })
}
pub fn browser_defaults() -> Value {
    json!({
        "enabled":true, "web_link_target":"external", "local_link_target":"in_app", "annotation_screenshots":"always", "default_zoom":1,
        "download_path":"", "ask_before_download":false, "autofill_enabled":false
    })
}
fn object(value: &Value) -> Result<&Map<String, Value>> {
    value.as_object().context("expected an object")
}
fn text<'a>(value: &'a Value, key: &str, nonempty: bool) -> Result<&'a str> {
    let s = value[key]
        .as_str()
        .with_context(|| format!("{key}: expected a string"))?;
    if nonempty && s.is_empty() {
        bail!("{key}: must not be empty");
    }
    Ok(s)
}
fn strings(value: &Value) -> Result<()> {
    if !value
        .as_array()
        .is_some_and(|a| a.iter().all(Value::is_string))
    {
        bail!("expected string array");
    }
    Ok(())
}
fn pairs(value: &Value) -> Result<Value> {
    let a = value.as_array().context("expected name/value array")?;
    a.iter()
        .map(|v| Ok(json!({"name":text(v,"name",false)?,"value":text(v,"value",false)?})))
        .collect::<Result<Vec<_>>>()
        .map(Value::Array)
}
fn enum_field(value: &Value, key: &str, choices: &[&str]) -> Result<()> {
    if !choices.contains(&text(value, key, false)?) {
        bail!("{key}: invalid selection");
    }
    Ok(())
}
fn normalized_section(input: Option<&Value>, defaults: Value) -> Result<Value> {
    let Some(input) = input else {
        return Ok(defaults);
    };
    let input = object(input)?;
    let mut out = defaults;
    for (key, default) in out.as_object_mut().unwrap() {
        if let Some(v) = input.get(key) {
            if (default.is_string() && !v.is_string())
                || (default.is_boolean() && !v.is_boolean())
                || (default.is_number() && !v.is_number())
            {
                bail!("{key}: incorrect value type");
            }
            *default = v.clone();
        }
    }
    Ok(out)
}
pub fn normalize(input: &Value) -> Result<Value> {
    let input = object(input)?;
    let mut out = defaults();
    for key in ["default", "appearance"] {
        out[key] = normalized_section(input.get(key), out[key].clone())?;
    }
    enum_field(
        &out["default"],
        "permission_mode",
        &["ask", "auto", "read_only"],
    )?;
    let appearance = &out["appearance"];
    for (key, values) in [
        ("theme", &["system", "light", "dark"][..]),
        ("language", &["system", "en", "zh-CN"][..]),
        ("font_size", &["sm", "md", "lg"][..]),
        ("density", &["compact", "default", "roomy"][..]),
    ] {
        enum_field(appearance, key, values)?;
    }
    text(appearance, "light_theme_id", true)?;
    text(appearance, "dark_theme_id", true)?;
    if let Some(browser) = input.get("browser") {
        let browser = normalized_section(Some(browser), browser_defaults())?;
        for key in ["web_link_target", "local_link_target"] {
            enum_field(&browser, key, &["external", "in_app"])?;
        }
        enum_field(&browser, "annotation_screenshots", &["always", "never"])?;
        let zoom = browser["default_zoom"]
            .as_f64()
            .context("invalid default_zoom")?;
        if !(0.5..=2.).contains(&zoom) {
            bail!("default_zoom must be between 0.5 and 2");
        }
        out["browser"] = browser;
    }
    if let Some(agents) = input.get("agents") {
        out["agents"] = Value::Array(
            agents
                .as_array()
                .context("agents must be an array")?
                .iter()
                .map(normalize_agent)
                .collect::<Result<_>>()?,
        );
    }
    if let Some(servers) = input.get("mcp_servers") {
        out["mcp_servers"] = Value::Array(servers.as_array().context("mcp_servers must be an array")?.iter().map(|v| {
            let mut server = json!({"id":text(v,"id",true)?,"name":text(v,"name",true)?,"type":text(v,"type",false)?});
            match text(v,"type",false)? {
                "http" | "sse" => { let url = text(v,"url",false)?; url::Url::parse(url)?; server["url"] = json!(url); server["headers"] = pairs(v.get("headers").unwrap_or(&json!([])))?; }
                "stdio" => { server["command"] = json!(text(v,"command",true)?); server["args"] = v.get("args").cloned().unwrap_or(json!([])); strings(&server["args"])?; server["env"] = pairs(v.get("env").unwrap_or(&json!([])))?; }
                _ => bail!("unknown MCP transport"),
            }
            Ok(server)
        }).collect::<Result<_>>()?);
    }
    if let Some(telemetry) = input.get("telemetry") {
        if !object(telemetry)?.values().all(Value::is_string) {
            bail!("telemetry must contain strings");
        }
        out["telemetry"] = telemetry.clone();
    }
    Ok(out)
}
fn normalize_agent(v: &Value) -> Result<Value> {
    let mut agent =
        json!({"id":text(v,"id",true)?,"env":pairs(v.get("env").unwrap_or(&json!([])))?});
    if let Some(enabled) = v.get("enabled") {
        if !enabled.is_boolean() {
            bail!("enabled must be boolean");
        }
        agent["enabled"] = enabled.clone();
    }
    for key in ["label_override", "command_override"] {
        if let Some(value) = v.get(key) {
            if !value.is_string() {
                bail!("{key} must be a string");
            }
            agent[key] = value.clone();
        }
    }
    if let Some(args) = v.get("args_override") {
        strings(args)?;
        agent["args_override"] = args.clone();
    }
    Ok(agent)
}
fn read_config(path: &Path) -> Result<Value> {
    let input = fs::read_to_string(path)?;
    let value: toml::Value = toml::from_str(&input).with_context(|| {
        format!(
            "{} is not valid TOML; fix its syntax to load it",
            path.display()
        )
    })?;
    Ok(serde_json::to_value(value)?)
}
// Original settings changes are broadcast within the app, not watched from disk.
// Track only writes made by this process to preserve that distinction.
fn revisions() -> &'static Mutex<HashMap<PathBuf, u64>> {
    static REVISIONS: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();
    REVISIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct SettingsStore {
    path: PathBuf,
    current: Value,
    loaded: HashMap<String, Value>,
    revision: u64,
}
impl SettingsStore {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        if let Err(error) = crate::custom_agents::migrate_legacy(root) {
            eprintln!("! legacy agent migration failed: {error}");
        }
        let path = root.join("config.toml");
        let raw = if path.exists() {
            read_config(&path)?
        } else {
            defaults()
        };
        let mut current = normalize(&raw)?;
        let migration = !current["default"]["workspace_path"]
            .as_str()
            .unwrap_or("")
            .trim()
            .is_empty()
            || raw["default"].get("agent_id").is_some();
        if migration {
            current["default"]["workspace_path"] = json!("");
        }
        let revision = *revisions().lock().unwrap().entry(path.clone()).or_default();
        let mut store = Self {
            path,
            current,
            loaded: HashMap::new(),
            revision,
        };
        store.remember();
        if migration || !store.path.exists() {
            fs::create_dir_all(root)?;
            store.write()?;
        }
        Ok(store)
    }
    pub fn snapshot(&self) -> Value {
        let mut snapshot = self.current.clone();
        snapshot.as_object_mut().unwrap().remove("telemetry");
        snapshot
    }
    /// Receive settings written by another window in this process. External
    /// edits remain subject to original per-agent reconciliation on the next write.
    pub fn refresh(&mut self) -> Result<Option<Value>> {
        let revision = *revisions()
            .lock()
            .unwrap()
            .entry(self.path.clone())
            .or_default();
        if revision == self.revision {
            return Ok(None);
        }
        let next = normalize(&read_config(&self.path)?)?;
        self.current = next;
        self.remember();
        self.revision = revision;
        Ok(Some(self.snapshot()))
    }
    pub fn current(&self) -> &Value {
        &self.current
    }
    pub fn patch(&mut self, patch: Value) -> Result<Value> {
        let mut next = self.current.clone();
        next.as_object_mut()
            .unwrap()
            .extend(object(&patch)?.clone());
        self.set(next)
    }
    pub fn set(&mut self, next: Value) -> Result<Value> {
        let mut next = normalize(&next)?;
        let disk = read_config(&self.path).unwrap_or(json!({}));
        let disk_rows = disk["agents"].as_array().cloned().unwrap_or_default();
        let mut seen = HashSet::new();
        let disk_rows: Vec<_> = disk_rows
            .into_iter()
            .filter(|r| {
                r["id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty() && seen.insert(id.to_string()))
            })
            .collect();
        let mut consumed = HashSet::new();
        let mut merged = Vec::new();
        for row in next["agents"].as_array().unwrap() {
            let id = row["id"].as_str().unwrap();
            consumed.insert(id.to_string());
            let disk = disk_rows.iter().find(|r| r["id"] == id);
            if self.loaded.get(id) != Some(row) {
                merged.push(row.clone());
            } else if let Some(disk) = disk {
                merged.push(normalize_disk_agent(disk).unwrap_or_else(|| row.clone()));
            }
        }
        for row in disk_rows {
            let id = row["id"].as_str().unwrap();
            if !consumed.contains(id) && !self.loaded.contains_key(id) {
                if let Some(row) = normalize_disk_agent(&row) {
                    merged.push(row);
                }
            }
        }
        next["agents"] = Value::Array(merged);
        self.current = next;
        self.remember();
        self.write()?;
        if let Some(root) = self.path.parent() {
            crate::telemetry::apply_for_root(root, &self.current["telemetry"]);
        }
        Ok(self.snapshot())
    }
    fn remember(&mut self) {
        self.loaded = self.current["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].as_str().unwrap().into(), r.clone()))
            .collect();
    }
    fn write(&mut self) -> Result<()> {
        let header = "# backchat config\n# https://github.com/minimax/backchat\n#\n# Edit this file with the app closed for safest results. The app\n# rewrites this file on every settings change and drops comments.\n";
        let body = toml::to_string_pretty(&self.current)?;
        fs::write(&self.path, format!("{header}{body}\n"))?;
        let mut revisions = revisions().lock().unwrap();
        let revision = revisions.entry(self.path.clone()).or_default();
        *revision += 1;
        self.revision = *revision;
        Ok(())
    }
}
fn normalize_disk_agent(row: &Value) -> Option<Value> {
    let id = row["id"].as_str().filter(|id| !id.is_empty())?;
    let mut out = json!({"id":id,"env":[]});
    if row["enabled"].is_boolean() {
        out["enabled"] = row["enabled"].clone();
    }
    if let Some(command) = row["command_override"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        out["command_override"] = json!(command.trim());
        if let Some(label) = row["label_override"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.trim() != id)
        {
            out["label_override"] = json!(label.trim());
        }
        if row["args_override"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        {
            out["args_override"] = row["args_override"].clone();
        }
        out["env"] = match &row["env"] {
            Value::Object(env) => json!(
                env.iter()
                    .filter(|(_, v)| v.is_string())
                    .map(|(name, value)| json!({"name":name,"value":value}))
                    .collect::<Vec<_>>()
            ),
            Value::Array(_) => pairs(&row["env"]).unwrap_or(json!([])),
            _ => json!([]),
        };
    } else if row["env"].is_array() {
        out["env"] = pairs(&row["env"]).unwrap_or(json!([]));
    }
    Some(out)
}
pub fn storage_root() -> PathBuf {
    if std::env::var("BACKCHAT_TEST_HOOKS").as_deref() == Ok("1") {
        if let Some(home) = std::env::var_os("BACKCHAT_HOME").filter(|s| !s.is_empty()) {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".oma")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_agent_add_edit_remove_survives_appearance_patch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut a = SettingsStore::open(dir.path())?;
        a.patch(json!({"agents":[{"id":"one","command_override":"a"}]}))?;
        let mut b = SettingsStore::open(dir.path())?;
        b.patch(json!({"agents":[{"id":"two","command_override":"b"}]}))?;
        a.patch(json!({"appearance":{"theme":"dark"}}))?;
        assert_eq!(a.snapshot()["agents"][0]["id"], "two");
        assert_eq!(a.snapshot()["agents"].as_array().unwrap().len(), 1);
        assert_eq!(a.snapshot()["appearance"]["font_size"], "md");
        Ok(())
    }
    #[test]
    fn cross_window_refresh_keeps_external_edit_and_telemetry_contract() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut first = SettingsStore::open(dir.path())?;
        let mut second = SettingsStore::open(dir.path())?;
        assert_eq!(second.refresh()?, None);
        first.patch(json!({"appearance":{"theme":"dark"},"telemetry":{"PRIVATE":"secret"}}))?;
        let update = second.refresh()?.expect("another window changed settings");
        assert_eq!(update["appearance"]["theme"], "dark");
        assert!(update.get("telemetry").is_none());
        assert_eq!(second.refresh()?, None);
        fs::write(
            dir.path().join("config.toml"),
            "[appearance]\ntheme='light'\n",
        )?;
        assert_eq!(
            second.refresh()?,
            None,
            "external edits do not trigger original broadcast"
        );
        assert_eq!(second.snapshot()["appearance"]["theme"], "dark");
        Ok(())
    }
    #[test]
    fn invalid_toml_is_never_overwritten() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        fs::write(&path, "[[broken")?;
        assert!(SettingsStore::open(dir.path()).is_err());
        assert_eq!(fs::read_to_string(path)?, "[[broken");
        Ok(())
    }
    #[test]
    fn legacy_defaults_migrate_and_telemetry_stays_private() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("config.toml"),
            "[default]\nworkspace_path='/tmp/legacy'\nagent_id='claude-acp'\n[telemetry]\nOTEL_EXPORTER_OTLP_HEADERS='private'\n",
        )?;
        let store = SettingsStore::open(dir.path())?;
        assert_eq!(store.snapshot()["default"]["workspace_path"], "");
        assert!(store.snapshot().get("telemetry").is_none());
        assert_eq!(
            store.current()["telemetry"]["OTEL_EXPORTER_OTLP_HEADERS"],
            "private"
        );
        Ok(())
    }
}
