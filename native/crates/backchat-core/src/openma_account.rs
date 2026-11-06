//! OpenMA v2 account file, scoped connections and browser handoff.
//! Tokens remain private to this module and are never included in account state.
use crate::openma_store::OpenmaScope;
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::HashSet,
    fs,
    future::Future,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::watch,
};
use url::Url;

pub const DEFAULT_ORIGIN: &str = "https://app.openma.ai";
pub const DIRECT_PROVIDERS: [&str; 3] = ["claude-managed", "openai-agents", "cursor-cloud"];
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenmaConnection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_manage_runtimes: Option<bool>,
    pub base_url: String,
    pub workspace_id: String,
    pub api_key: String,
    pub user_id: String,
}
impl OpenmaConnection {
    pub fn scope(&self) -> OpenmaScope {
        OpenmaScope {
            base_url: self.base_url.clone(),
            workspace_id: self.workspace_id.clone(),
            user_id: self.user_id.clone(),
        }
    }
}
struct AccountInner {
    credentials: Option<Value>,
    expired: HashSet<String>,
    generation: u64,
    pending: bool,
}
pub struct OpenmaAccount {
    directory: PathBuf,
    inner: Mutex<AccountInner>,
    changed: watch::Sender<Value>,
    generation: watch::Sender<u64>,
    client: reqwest::Client,
}
fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
pub fn openma_base_url(value: &str) -> Result<String> {
    let mut url = Url::parse(if value.is_empty() {
        DEFAULT_ORIGIN
    } else {
        value
    })?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        bail!("Enter an OpenMA HTTP(S) server address without credentials or query parameters")
    }
    if matches!(
        url.origin().ascii_serialization().as_str(),
        "https://openma.ai" | "https://openma.dev" | "https://app.openma.dev"
    ) {
        url.set_host(Some("app.openma.ai"))?;
    }
    Ok(url
        .as_str()
        .strip_suffix('/')
        .unwrap_or(url.as_str())
        .into())
}
pub fn credential_identity(base_url: &str, api_key: &str) -> Result<String> {
    let params = scrypt::Params::new(14, 8, 1, 12)
        .map_err(|_| anyhow!("Could not derive credential identity"))?;
    let mut bytes = [0u8; 12];
    scrypt::scrypt(api_key.as_bytes(), base_url.as_bytes(), &params, &mut bytes)
        .map_err(|_| anyhow!("Could not derive credential identity"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn direct_tenants(c: Option<&Value>) -> Map<String, Value> {
    c.and_then(|c| c["tenants"].as_object())
        .map(|t| {
            t.iter()
                .filter(|(_, t)| t["provider"].as_str().is_some())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default()
}
fn state_locked(inner: &AccountInner) -> Value {
    let c = inner.credentials.as_ref();
    let active = c.and_then(|c| c["active_tenant_id"].as_str());
    let tenant = c.and_then(|c| active.map(|id| &c["tenants"][id]));
    let status = if inner.pending {
        "signing_in"
    } else if c.is_none() {
        "signed_out"
    } else if active.is_some_and(|id| inner.expired.contains(id)) {
        "expired"
    } else {
        "signed_in"
    };
    let workspaces:Vec<Value>=c.and_then(|c|c["tenants"].as_object()).map(|t|t.iter().map(|(id,t)|{let mut w=json!({"id":id,"name":t["name"],"role":t["role"],"expired":inner.expired.contains(id)});if t["provider"].as_str().is_some(){w["provider"]=t["provider"].clone();w["baseUrl"]=t["base_url"].clone();w["userId"]=t["user_id"].clone();}w}).collect()).unwrap_or_default();
    let mut v = json!({"status":status,"baseUrl":c.map(|c|&c["base_url"]).cloned().unwrap_or(json!(DEFAULT_ORIGIN)),"user":c.map(|c|c["user"].clone()),"workspaces":workspaces,"activeWorkspaceId":active});
    if let Some(t) = tenant {
        if let Some(p) = t["provider"].as_str() {
            v["provider"] = json!(p);
        }
        if t["can_manage_runtimes"] == false {
            v["canManageRuntimes"] = json!(false);
        }
    }
    v
}
impl OpenmaAccount {
    /// `directory` is the original backchat/openma directory, not a user home.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self> {
        let (changed, _) = watch::channel(Value::Null);
        let (generation, _) = watch::channel(0);
        let account = Self {
            directory: directory.as_ref().to_path_buf(),
            inner: Mutex::new(AccountInner {
                credentials: None,
                expired: HashSet::new(),
                generation: 0,
                pending: false,
            }),
            changed,
            generation,
            client: reqwest::Client::builder().build()?,
        };
        account.restore()?;
        Ok(account)
    }
    pub fn state(&self) -> Value {
        state_locked(&self.inner.lock().unwrap())
    }
    pub fn subscribe(&self) -> watch::Receiver<Value> {
        self.changed.subscribe()
    }
    fn notify(&self, inner: &AccountInner) {
        self.changed.send_replace(state_locked(inner));
    }
    fn persist(&self, c: Option<&Value>) -> Result<()> {
        let path = self.directory.join("account.json");
        let Some(c) = c else {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            return Ok(());
        };
        fs::create_dir_all(&self.directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700))?;
        }
        let temporary = self.directory.join("account.json.tmp");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write;
        let mut file = options.open(&temporary)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(serde_json::to_string(c)?.as_bytes())?;
        fs::rename(&temporary, &path)?;
        Ok(())
    }
    pub fn restore(&self) -> Result<()> {
        let data = match fs::read_to_string(self.directory.join("account.json")) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => bail!("Could not read the saved OpenMA account"),
        };
        let Ok(mut c) = serde_json::from_str::<Value>(&data) else {
            return Ok(());
        };
        if c["version"] != 2 || string(&c["user"], "id").is_empty() || !c["tenants"].is_object() {
            return Ok(());
        }
        for t in c["tenants"].as_object().unwrap().values() {
            if string(t, "token").is_empty() || !t["key_id"].is_string() {
                return Ok(());
            }
            if let Some(p) = t["provider"].as_str() {
                if !DIRECT_PROVIDERS.contains(&p)
                    || string(t, "base_url").is_empty()
                    || string(t, "user_id").is_empty()
                {
                    return Ok(());
                }
            }
        }
        c["base_url"] = json!(
            openma_base_url(string(&c, "base_url"))
                .map_err(|_| anyhow!("Could not read the saved OpenMA account"))?
        );
        if !c["active_tenant_id"]
            .as_str()
            .is_some_and(|id| c["tenants"].get(id).is_some())
        {
            c["active_tenant_id"] = Value::Null;
        }
        let mut inner = self.inner.lock().unwrap();
        inner.credentials = Some(c);
        self.notify(&inner);
        Ok(())
    }
    fn cancel_locked(&self, inner: &mut AccountInner) {
        inner.generation += 1;
        inner.pending = false;
        self.generation.send_replace(inner.generation);
        self.notify(inner);
    }
    pub fn cancel_login(&self) -> Value {
        let mut inner = self.inner.lock().unwrap();
        self.cancel_locked(&mut inner);
        state_locked(&inner)
    }
    fn start_pending(&self) -> (u64, watch::Receiver<u64>) {
        let mut inner = self.inner.lock().unwrap();
        self.cancel_locked(&mut inner);
        inner.generation += 1;
        inner.pending = true;
        self.generation.send_replace(inner.generation);
        self.notify(&inner);
        (inner.generation, self.generation.subscribe())
    }
    fn finish_pending(&self, generation: u64) {
        let mut inner = self.inner.lock().unwrap();
        if inner.generation == generation {
            inner.pending = false;
            self.notify(&inner);
        }
    }
    pub async fn connect(&self, input: &Value) -> Result<Value> {
        let provider = string(input, "provider");
        let raw = string(input, "apiKey");
        let name = input.get("name");
        if !(provider == "openma" || DIRECT_PROVIDERS.contains(&provider))
            || raw.trim().is_empty()
            || raw.encode_utf16().count() > 16384
            || name.is_some_and(|n| n.as_str().is_none_or(|s| s.encode_utf16().count() > 200))
            || string(input, "baseUrl").trim().is_empty()
        {
            bail!("Enter a provider, server address and API key")
        }
        if provider == "openma" {
            return self.connect_openma_key(input).await;
        }
        let base = openma_base_url(string(input, "baseUrl").trim())?;
        let name = string(input, "name").trim();
        let name = if name.is_empty() {
            Url::parse(&base)?.host_str().unwrap_or("").to_string()
        } else {
            name.into()
        };
        self.cancel_login();
        let generation = self.inner.lock().unwrap().generation;
        let digest = credential_identity(&base, raw.trim())?;
        let id = format!("direct:{provider}:{digest}");
        let mut inner = self.inner.lock().unwrap();
        if generation != inner.generation {
            bail!("Connection cancelled")
        }
        let prior = inner.credentials.as_ref();
        let mut tenants = prior
            .and_then(|c| c["tenants"].as_object())
            .cloned()
            .unwrap_or_default();
        tenants.insert(id.clone(),json!({"name":name,"role":"api","token":raw.trim(),"key_id":id,"created_at":now(),"provider":provider,"base_url":base,"user_id":id}));
        let c = json!({"version":2,"base_url":prior.map(|c|c["base_url"].clone()).unwrap_or(json!(DEFAULT_ORIGIN)),"user":prior.map(|c|c["user"].clone()).unwrap_or(json!({"id":id,"email":"","name":name})),"active_tenant_id":id,"tenants":tenants});
        self.persist(Some(&c))?;
        inner.credentials = Some(c);
        inner.expired.remove(&id);
        self.notify(&inner);
        Ok(state_locked(&inner))
    }
    async fn connect_openma_key(&self, input: &Value) -> Result<Value> {
        let base = openma_base_url(string(input, "baseUrl").trim())?;
        let base = base.strip_suffix("/v1").unwrap_or(&base).to_string();
        let key = string(input, "apiKey").trim();
        let (generation, mut cancelled) = self.start_pending();
        let work = async {
            let response = self
                .client
                .get(format!("{base}/v1/oma/me"))
                .header("x-api-key", key)
                .timeout(Duration::from_secs(30))
                .send()
                .await
                .map_err(|_| anyhow!("OpenMA connection interrupted"))?;
            let status = response.status();
            if !status.is_success() {
                bail!("OpenMA connection failed ({})", status.as_u16())
            }
            let me: Value = response
                .json()
                .await
                .map_err(|_| anyhow!("OpenMA returned an invalid identity"))?;
            let tenant_id = string(&me["tenant"], "id");
            if tenant_id.is_empty()
                || (!me["user"].is_null() && string(&me["user"], "id").is_empty())
            {
                bail!("OpenMA returned an invalid identity")
            }
            let digest = credential_identity(&base, key)?;
            let name = string(input, "name").trim();
            let me_user = &me["user"];
            let hostname = Url::parse(&base)?.host_str().unwrap_or("").to_owned();
            let user = if !me_user.is_null() {
                json!({"id":me_user["id"],"email":me_user.get("email").cloned().unwrap_or(json!("")),"name":me_user["name"]})
            } else {
                json!({"id":format!("openma-key:{digest}"),"email":"","name":if !name.is_empty(){name}else if !string(&me["tenant"],"name").is_empty(){string(&me["tenant"],"name")}else{&hostname}})
            };
            let membership = me["tenants"]
                .as_array()
                .and_then(|a| a.iter().find(|t| t["id"] == tenant_id));
            let mut inner = self.inner.lock().unwrap();
            if generation != inner.generation {
                bail!("Connection cancelled")
            }
            let prior = inner.credentials.as_ref();
            let mut tenants =
                if prior.is_some_and(|p| p["base_url"] == base && p["user"]["id"] == user["id"]) {
                    prior.unwrap()["tenants"]
                        .as_object()
                        .cloned()
                        .unwrap_or_default()
                } else {
                    direct_tenants(prior)
                };
            let display = if !name.is_empty() {
                name
            } else if let Some(n) = membership
                .and_then(|m| m["name"].as_str())
                .filter(|n| !n.is_empty())
            {
                n
            } else if !string(&me["tenant"], "name").is_empty() {
                string(&me["tenant"], "name")
            } else {
                tenant_id
            };
            tenants.insert(tenant_id.into(),json!({"token":key,"key_id":format!("api:{digest}"),"name":display,"role":membership.and_then(|m|m.get("role")).cloned().unwrap_or(json!("member")),"created_at":now(),"auth_method":"api_key","can_manage_runtimes":!me_user.is_null()}));
            let c = json!({"version":2,"base_url":base,"user":user,"tenants":tenants,"active_tenant_id":tenant_id});
            self.persist(Some(&c))?;
            inner.credentials = Some(c);
            inner.expired.remove(tenant_id);
            Ok(())
        };
        let result = tokio::select! {biased;_ = cancelled.changed()=>Err(anyhow!("Connection cancelled")),result=work=>result};
        self.finish_pending(generation);
        result?;
        Ok(self.state())
    }
    pub fn remove_direct(&self, id: &str) -> Result<Value> {
        let mut inner = self.inner.lock().unwrap();
        let c = inner
            .credentials
            .as_ref()
            .context("Unknown direct connection")?;
        if c["tenants"][id]["provider"].as_str().is_none() {
            bail!("Unknown direct connection")
        };
        let mut c = c.clone();
        self.cancel_locked(&mut inner);
        let tenants = c["tenants"].as_object_mut().unwrap();
        tenants.shift_remove(id);
        let first = tenants.keys().next().cloned();
        if c["active_tenant_id"] == id {
            c["active_tenant_id"] = json!(first);
        }
        inner.credentials = first.map(|_| c);
        inner.expired.remove(id);
        self.notify(&inner);
        self.persist(inner.credentials.as_ref())?;
        Ok(state_locked(&inner))
    }
    pub fn logout(&self) -> Result<Value> {
        let mut inner = self.inner.lock().unwrap();
        self.cancel_locked(&mut inner);
        let direct = direct_tenants(inner.credentials.as_ref());
        inner.credentials=direct.keys().next().map(|first|json!({"version":2,"base_url":DEFAULT_ORIGIN,"tenants":direct,"active_tenant_id":first,"user":{"id":direct[first]["user_id"],"name":direct[first]["name"],"email":""}}));
        inner.expired.retain(|id| direct.contains_key(id));
        self.notify(&inner);
        self.persist(inner.credentials.as_ref())?;
        Ok(state_locked(&inner))
    }
    pub fn select_workspace(&self, id: &str) -> Result<Value> {
        let mut inner = self.inner.lock().unwrap();
        let c = inner.credentials.as_mut().context("Unknown workspace")?;
        if c["tenants"].get(id).is_none() {
            bail!("Unknown workspace")
        };
        c["active_tenant_id"] = json!(id);
        self.notify(&inner);
        self.persist(inner.credentials.as_ref())?;
        Ok(state_locked(&inner))
    }
    fn connection_locked(
        inner: &AccountInner,
        scope: Option<&OpenmaScope>,
    ) -> Result<OpenmaConnection> {
        let c = inner
            .credentials
            .as_ref()
            .context("OpenMA login required")?;
        if inner.pending {
            bail!("OpenMA login required")
        };
        let id = scope
            .map(|s| s.workspace_id.as_str())
            .or_else(|| c["active_tenant_id"].as_str())
            .context("Choose an OpenMA workspace")?;
        let t = c["tenants"].get(id).context("Unknown OpenMA workspace")?;
        let base = t["base_url"].as_str().unwrap_or(string(c, "base_url"));
        let user = t["user_id"].as_str().unwrap_or(string(&c["user"], "id"));
        if scope.is_some_and(|s| s.base_url != base || s.user_id != user) {
            bail!("OpenMA account changed")
        };
        if inner.expired.contains(id) {
            bail!("OpenMA login required for this workspace")
        };
        Ok(OpenmaConnection {
            provider: t["provider"].as_str().map(str::to_owned),
            auth_method: t["auth_method"].as_str().map(str::to_owned),
            can_manage_runtimes: (t["can_manage_runtimes"] == false).then_some(false),
            base_url: base.into(),
            workspace_id: id.into(),
            api_key: string(t, "token").into(),
            user_id: user.into(),
        })
    }
    pub fn connection(&self, scope: Option<&OpenmaScope>) -> Result<OpenmaConnection> {
        Self::connection_locked(&self.inner.lock().unwrap(), scope)
    }
    pub fn connections(&self) -> Vec<OpenmaConnection> {
        let inner = self.inner.lock().unwrap();
        if inner.pending {
            return vec![];
        };
        inner
            .credentials
            .as_ref()
            .and_then(|c| c["tenants"].as_object().map(|t| (c, t)))
            .map(|(c, t)| {
                t.iter()
                    .filter(|(id, _)| !inner.expired.contains(*id))
                    .filter_map(|(id, t)| {
                        Self::connection_locked(
                            &inner,
                            Some(&OpenmaScope {
                                workspace_id: id.clone(),
                                base_url: t["base_url"]
                                    .as_str()
                                    .unwrap_or(string(c, "base_url"))
                                    .into(),
                                user_id: t["user_id"]
                                    .as_str()
                                    .unwrap_or(string(&c["user"], "id"))
                                    .into(),
                            }),
                        )
                        .ok()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn assert_connection(&self, connection: &OpenmaConnection) -> Result<()> {
        if self.connection(Some(&connection.scope()))?.api_key != connection.api_key {
            bail!("OpenMA credentials changed")
        };
        Ok(())
    }
    pub fn invalidate(&self, connection: &OpenmaConnection) {
        let mut inner = self.inner.lock().unwrap();
        if inner.credentials.as_ref().is_some_and(|c| {
            let t = &c["tenants"][&connection.workspace_id];
            t["base_url"].as_str().unwrap_or(string(c, "base_url")) == connection.base_url
                && t["token"] == connection.api_key
        }) {
            inner.expired.insert(connection.workspace_id.clone());
            self.notify(&inner);
        }
    }
    pub async fn login<F, Fut>(&self, server: &str, open_url: F) -> Result<Value>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let base = openma_base_url(server)?;
        let (generation, mut cancelled) = self.start_pending();
        let work = async {
            let callback = browser_handoff(
                &base,
                "/cli/login",
                "callback",
                Duration::from_secs(300),
                open_url,
            )
            .await?;
            let authorization = parse_callback_tokens(&callback)?;
            self.verify_login(&base, generation, &authorization).await
        };
        let result = tokio::select! {biased;_=cancelled.changed()=>Err(anyhow!("Login cancelled")),result=work=>result};
        self.finish_pending(generation);
        result?;
        Ok(self.state())
    }
    /// Verify the public browser callback before accepting credentials.
    async fn verify_login(&self, base: &str, generation: u64, authorization: &Value) -> Result<()> {
        let mut tenants = Map::new();
        let mut user: Option<Value> = None;
        for t in authorization["tokens"]
            .as_array()
            .context("Incomplete login callback")?
        {
            let response = self
                .client
                .get(format!("{base}/v1/oma/me"))
                .header("x-api-key", string(t, "token"))
                .send()
                .await
                .map_err(|_| anyhow!("OpenMA connection interrupted"))?;
            if !response.status().is_success() {
                bail!(
                    "OpenMA login verification failed ({})",
                    response.status().as_u16()
                )
            };
            let me: Value = response
                .json()
                .await
                .map_err(|_| anyhow!("OpenMA returned an invalid identity"))?;
            if string(&me["user"], "id").is_empty()
                || me["tenant"]["id"] != t["tenant_id"]
                || user.as_ref().is_some_and(|u| u["id"] != me["user"]["id"])
                || (!string(authorization, "user").is_empty()
                    && authorization["user"] != me["user"]["id"])
            {
                bail!("Login workspace or account identity mismatch")
            }
            let member = me["tenants"]
                .as_array()
                .and_then(|a| a.iter().find(|m| m["id"] == t["tenant_id"]))
                .context("Login workspace membership missing")?;
            let mut u = json!({"id":me["user"]["id"],"name":me["user"]["name"]});
            if let Some(email) = me["user"].get("email") {
                u["email"] = email.clone();
            }
            user = Some(u);
            tenants.insert(string(t,"tenant_id").into(),json!({"name":member["name"],"role":member["role"],"token":t["token"],"key_id":t["key_id"],"created_at":now()}));
        }
        let user = user.context("No authorized workspace")?;
        if tenants.is_empty() {
            bail!("No authorized workspace")
        };
        let mut inner = self.inner.lock().unwrap();
        if inner.generation != generation {
            bail!("Login cancelled")
        };
        let prior = inner.credentials.as_ref();
        let previous = prior
            .filter(|p| p["base_url"] == base && p["user"]["id"] == user["id"])
            .and_then(|p| p["active_tenant_id"].as_str());
        let active = previous
            .filter(|id| tenants.contains_key(*id))
            .map(str::to_owned)
            .or_else(|| (tenants.len() == 1).then(|| tenants.keys().next().unwrap().clone()));
        let mut merged = direct_tenants(prior);
        merged.extend(tenants);
        let c = json!({"version":2,"base_url":base,"user":user,"tenants":merged,"active_tenant_id":active});
        self.persist(Some(&c))?;
        inner.credentials = Some(c);
        inner.expired.clear();
        Ok(())
    }
}
pub fn parse_callback_tokens(url: &Url) -> Result<Value> {
    let params: std::collections::HashMap<String, String> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let tokens = if let Some(encoded) = params.get("tokens") {
        let raw = general_purpose::STANDARD
            .decode(encoded)
            .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(encoded))
            .or_else(|_| general_purpose::URL_SAFE_NO_PAD.decode(encoded))
            .map_err(|_| anyhow!("Invalid login callback payload"))?;
        serde_json::from_slice::<Value>(&raw)
            .map_err(|_| anyhow!("Invalid login callback payload"))?
    } else {
        json!([{"tenant_id":params.get("tenant"),"tenant_name":"","role":"","token":params.get("token"),"key_id":params.get("key_id")}])
    };
    let array = tokens.as_array().context("Incomplete login callback")?;
    let mut seen = HashSet::new();
    if array.is_empty()
        || array.len() > 100
        || array.iter().any(|t| {
            ["tenant_id", "token", "key_id"]
                .iter()
                .any(|k| string(t, k).is_empty())
                || !seen.insert(string(t, "tenant_id"))
        })
    {
        bail!("Incomplete login callback")
    };
    Ok(json!({"tokens":tokens,"user":params.get("user").cloned().unwrap_or_default()}))
}

/// Bind loopback before opening the browser, and return only a state-matched callback.
pub async fn browser_handoff<F, Fut>(
    base: &str,
    route: &str,
    callback_param: &str,
    timeout: Duration,
    open_url: F,
) -> Result<Url>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| anyhow!("Could not start the login callback listener"))?;
    use scrypt::password_hash::rand_core::RngCore;
    let mut nonce = [0u8; 24];
    scrypt::password_hash::rand_core::OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| anyhow!("Could not create login state"))?;
    let state: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    let mut url = Url::parse(&format!("{}{}", openma_base_url(base)?, route))?;
    let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| {
        let mut bytes = [0u8; 256];
        unsafe {
            libc::gethostname(bytes.as_mut_ptr().cast(), bytes.len());
        }
        String::from_utf8_lossy(&bytes[..bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len())])
            .into()
    });
    url.query_pairs_mut()
        .append_pair(
            callback_param,
            &format!(
                "http://127.0.0.1:{}/callback",
                listener.local_addr()?.port()
            ),
        )
        .append_pair("state", &state)
        .append_pair("hostname", &hostname);
    let work = async {
        open_url(url.into())
            .await
            .map_err(|_| anyhow!("Could not open the login browser"))?;
        loop {
            let (mut stream, _) = listener.accept().await?;
            let mut data = Vec::new();
            let mut chunk = [0u8; 4096];
            while !data.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut chunk).await?;
                if n == 0 {
                    break;
                };
                data.extend_from_slice(&chunk[..n]);
                if data.len() > 128 * 1024 {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&data);
            let mut words = request.lines().next().unwrap_or("").split_whitespace();
            let method = words.next().unwrap_or("");
            let path = words.next().unwrap_or("/");
            let callback = Url::parse(&format!("http://127.0.0.1{path}"));
            if method != "GET"
                || callback.as_ref().is_ok_and(|u| u.path() != "/callback")
                || data.len() > 128 * 1024
            {
                stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await?;
                continue;
            }
            let callback = callback?;
            let params: std::collections::HashMap<_, _> = callback.query_pairs().collect();
            let error = if params.get("state").map(|s| s.as_ref()) != Some(state.as_str()) {
                Some("Login state mismatch".to_string())
            } else if params.contains_key("error") {
                Some("Login cancelled".to_string())
            } else if route == "/cli/login" {
                parse_callback_tokens(&callback)
                    .err()
                    .map(|e| e.to_string())
            } else if route == "/connect-runtime"
                && !params.get("code").is_some_and(|s| !s.is_empty())
            {
                Some("Runner authorization code missing".to_string())
            } else {
                None
            };
            let (status, body) = if error.is_none() {
                (
                    "200 OK",
                    "Signed in. You can close this tab and return to Backchat.",
                )
            } else {
                (
                    "400 Bad Request",
                    "Login failed. Return to Backchat and try again.",
                )
            };
            stream.write_all(format!("HTTP/1.1 {status}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await?;
            stream.shutdown().await?;
            if let Some(error) = error {
                bail!("{error}")
            };
            return Ok(callback);
        }
    };
    tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| anyhow!("Login timed out. Please try again."))?
}
