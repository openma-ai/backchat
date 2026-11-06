//! Shared isolated Chromium host with tab-owned command/event channels.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};
#[derive(Clone)]
pub struct BrowserService {
    inner: Arc<Inner>,
}
struct Inner {
    origins: Arc<Mutex<HashSet<String>>>,
    metadata: Arc<Mutex<HashMap<String, Value>>>,
    requests: Arc<Mutex<HashMap<u64, Sender<Value>>>>,
    sequence: AtomicU64,
    child: Mutex<Child>,
    input: Mutex<ChildStdin>,
    routes: Arc<Mutex<HashMap<String, Sender<Value>>>>,
    root: PathBuf,
}
impl Drop for Inner {
    fn drop(&mut self) {
        if let Ok(input) = self.input.get_mut() {
            let _ = input.write_all(b"{\"op\":\"quit\"}\n");
            let _ = input.flush();
        }
        if let Ok(child) = self.child.get_mut() {
            for _ in 0..20 {
                if child.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
impl BrowserService {
    pub fn spawn(root: &Path) -> Result<Self> {
        let exe = std::env::current_exe()?;
        let test_override = (std::env::var("BACKCHAT_TEST_HOOKS").as_deref() == Ok("1"))
            .then(|| std::env::var_os("BACKCHAT_BROWSER_EXECUTABLE").map(PathBuf::from))
            .flatten();
        let path = test_override.unwrap_or_else(|| {
            exe.parent()
                .unwrap()
                .join("../Frameworks/BackchatBrowser.app/Contents/MacOS/BackchatBrowser")
        });
        Self::spawn_with_executable(root, &path)
    }
    pub fn spawn_with_executable(root: &Path, executable: &Path) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        let root = root.canonicalize()?;
        static SERVICES: OnceLock<Mutex<HashMap<(PathBuf, PathBuf), Weak<Inner>>>> =
            OnceLock::new();
        let key = (root.clone(), executable.to_owned());
        let mut services = SERVICES
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap();
        if let Some(inner) = services.get(&key).and_then(Weak::upgrade) {
            return Ok(Self { inner });
        }

        let mut command = Command::new(executable);
        // The isolated integration harness runs while the host Mac is locked.
        // Chromium's documented test keychain avoids touching any user Keychain.
        if std::env::var("BACKCHAT_TEST_HOOKS").as_deref() == Ok("1") {
            command.arg("--use-mock-keychain");
        }
        let mut child = command
            .env("BACKCHAT_BROWSER_ROOT", &root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(root.join("process.log"))?,
            )
            .spawn()
            .with_context(|| format!("Cannot start Chromium helper {}", executable.display()))?;
        let input = child.stdin.take().context("Chromium input unavailable")?;
        let output = child.stdout.take().context("Chromium output unavailable")?;
        let routes: Arc<Mutex<HashMap<String, Sender<Value>>>> = Arc::default();
        let deliver = routes.clone();
        let metadata: Arc<Mutex<HashMap<String, Value>>> = Arc::default();
        let states = metadata.clone();
        let origins: Arc<Mutex<HashSet<String>>> = Arc::default();
        let known_origins = origins.clone();
        let requests: Arc<Mutex<HashMap<u64, Sender<Value>>>> = Arc::default();
        let replies = requests.clone();
        std::thread::Builder::new()
            .name("backchat-browser-events".into())
            .spawn(move || {
                for line in BufReader::new(output).lines() {
                    let Ok(line) = line else { break };
                    let Ok(value) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if value["event"] == "cdp" {
                        if let Some(id) = value["message"]["id"].as_u64() {
                            if let Some(tx) = replies.lock().unwrap().remove(&id) {
                                let _ = tx.send(value["message"].clone());
                            }
                        }
                    }
                    if matches!(
                        value["event"].as_str(),
                        Some("rendererCrash" | "rendererUnresponsive")
                    ) {
                        crate::diagnostics::renderer_crash(&value["report"]);
                    }
                    if value["event"] == "url" {
                        if let Some(url) =
                            value["url"].as_str().and_then(|s| url::Url::parse(s).ok())
                        {
                            if matches!(url.scheme(), "http" | "https") {
                                known_origins
                                    .lock()
                                    .unwrap()
                                    .insert(url.origin().ascii_serialization());
                            }
                        }
                    }
                    if let Some(id) = value["tab"].as_str() {
                        let mut states = states.lock().unwrap();
                        if value["event"] == "closed" {
                            states.remove(id);
                        } else if let Some(state) = states.get_mut(id) {
                            for key in [
                                "url",
                                "title",
                                "loading",
                                "canBack",
                                "canForward",
                                "devToolsOpen",
                            ] {
                                if let Some(v) = value.get(key) {
                                    state[key] = v.clone();
                                }
                            }
                        }
                    }
                    let routes = deliver.lock().unwrap();
                    if let Some(id) = value["tab"].as_str() {
                        if let Some(tx) = routes.get(id) {
                            let _ = tx.send(value);
                        }
                    } else {
                        for tx in routes.values() {
                            let _ = tx.send(value.clone());
                        }
                    }
                }
                let routes = deliver.lock().unwrap();
                for tx in routes.values() {
                    let _ = tx
                        .send(json!({"event":"error","message":"Chromium browser process exited"}));
                }
            })?;
        let inner = Arc::new(Inner {
            origins,
            metadata,
            requests,
            sequence: AtomicU64::new(1),
            child: Mutex::new(child),
            input: Mutex::new(input),
            routes,
            root,
        });
        services.insert(key, Arc::downgrade(&inner));
        Ok(Self { inner })
    }
    pub fn create_tab(&self, url: &str, width: u32, height: u32) -> Result<BrowserTab> {
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, events) = mpsc::channel();
        self.inner.metadata.lock().unwrap().insert(id.clone(),json!({"id":id,"url":url,"title":"","loading":true,"canBack":false,"canForward":false,"devToolsOpen":false}));
        self.inner.routes.lock().unwrap().insert(id.clone(), tx);
        let tab = BrowserTab {
            service: self.clone(),
            id: id.clone(),
            events,
            sequence: 0,
            pending: HashMap::new(),
            owned_requests: HashSet::new(),
            url: url.into(),
            title: String::new(),
            loading: true,
            can_back: false,
            can_forward: false,
            error: None,
        };
        self.send(json!({"op":"create","tab":id,"url":url,"width":width,"height":height}))?;
        Ok(tab)
    }
    pub fn clear_profile_data(&self, cache: bool, cookies: bool) -> Result<()> {
        let existing = self
            .tabs()
            .first()
            .and_then(|v| v["id"].as_str())
            .map(str::to_owned);
        let mut temporary = None;
        let id = if let Some(id) = existing {
            id
        } else {
            let tab = self.create_tab("about:blank", 1, 1)?;
            let id = tab.id.clone();
            temporary = Some(tab);
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(10) {
                let events = temporary.as_mut().unwrap().poll();
                if events.iter().any(|e| e["event"] == "created") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            id
        };
        let timeout = Duration::from_secs(10);
        if cache {
            self.cdp(&id, "Network.clearBrowserCache", json!({}), timeout)?;
        }
        if cookies {
            self.cdp(&id, "Network.clearBrowserCookies", json!({}), timeout)?;
            let origins: Vec<_> = self.inner.origins.lock().unwrap().iter().cloned().collect();
            for origin in origins {
                self.cdp(&id,"Storage.clearDataForOrigin",json!({"origin":origin,"storageTypes":"cookies,file_systems,indexeddb,local_storage,service_workers,websql"}),timeout)?;
            }
        }
        drop(temporary);
        Ok(())
    }
    pub fn tabs(&self) -> Vec<Value> {
        self.inner
            .metadata
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }
    pub fn cdp(&self, tab: &str, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        anyhow::ensure!(
            self.inner.metadata.lock().unwrap().contains_key(tab),
            "tabs.get could not find tab id \"{tab}\""
        );
        let id = self.inner.sequence.fetch_add(1, Ordering::Relaxed);
        anyhow::ensure!(id <= i32::MAX as u64, "Chromium request ID space exhausted");
        let (tx, rx) = mpsc::channel();
        self.inner.requests.lock().unwrap().insert(id, tx);
        if let Err(e) = self
            .send(json!({"op":"cdp","tab":tab,"message":{"id":id,"method":method,"params":params}}))
        {
            self.inner.requests.lock().unwrap().remove(&id);
            return Err(e);
        }
        let result = rx.recv_timeout(timeout);
        self.inner.requests.lock().unwrap().remove(&id);
        let value = result.context("Chromium command timed out")?;
        if let Some(error) = value.get("error") {
            anyhow::bail!("Chromium: {error}")
        };
        Ok(value["result"].clone())
    }
    pub fn dispatch_cdp(&self, tab: &str, method: &str, params: Value) -> Result<u64> {
        anyhow::ensure!(
            self.inner.metadata.lock().unwrap().contains_key(tab),
            "Chromium tab is no longer available"
        );
        let id = self.inner.sequence.fetch_add(1, Ordering::Relaxed);
        anyhow::ensure!(id <= i32::MAX as u64, "Chromium request ID space exhausted");
        self.send(
            json!({"op":"cdp","tab":tab,"message":{"id":id,"method":method,"params":params}}),
        )?;
        Ok(id)
    }
    pub fn send(&self, value: Value) -> Result<()> {
        let mut input = self.inner.input.lock().unwrap();
        serde_json::to_writer(&mut *input, &value)?;
        input.write_all(b"\n")?;
        input.flush()?;
        Ok(())
    }
}
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub sequence: u64,
    pub bgra: Vec<u8>,
}
pub struct BrowserTab {
    service: BrowserService,
    pub id: String,
    events: Receiver<Value>,
    sequence: u64,
    pending: HashMap<u64, Value>,
    owned_requests: HashSet<u64>,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub error: Option<String>,
}
impl Drop for BrowserTab {
    fn drop(&mut self) {
        let _ = self.send(json!({"op":"close"}));
        self.service.inner.routes.lock().unwrap().remove(&self.id);
        let _ = std::fs::remove_file(self.service.inner.root.join(format!("{}.bgra", self.id)));
    }
}
impl BrowserTab {
    pub fn send(&self, mut value: Value) -> Result<()> {
        value["tab"] = json!(self.id);
        self.service.send(value)
    }
    pub fn navigate(&mut self, url: &str) -> Result<()> {
        self.error = None;
        self.loading = true;
        self.send(json!({"op":"navigate","url":url}))
    }
    pub fn poll(&mut self) -> Vec<Value> {
        let mut out = vec![];
        while let Ok(v) = self.events.try_recv() {
            match v["event"].as_str().unwrap_or("") {
                "url" => self.url = v["url"].as_str().unwrap_or("").into(),
                "title" => self.title = v["title"].as_str().unwrap_or("").into(),
                "loading" => {
                    self.loading = v["loading"] == true;
                    if self.loading {
                        self.error = None;
                    }
                    self.can_back = v["canBack"] == true;
                    self.can_forward = v["canForward"] == true;
                }
                "rendererCrash" => {
                    self.error = v["report"]["message"].as_str().map(str::to_owned);
                    self.loading = false;
                }
                "error" | "loadError" => {
                    self.error = v["message"].as_str().map(str::to_owned);
                    self.loading = false;
                }
                "cdp" => {
                    if let Some(id) = v["message"]["id"].as_u64() {
                        if self.owned_requests.contains(&id) {
                            self.pending.insert(id, v["message"].clone());
                        }
                    }
                }
                _ => {}
            }
            out.push(v)
        }
        out
    }
    pub fn frame(&mut self) -> Result<Option<Frame>> {
        let path = self.service.inner.root.join(format!("{}.bgra", self.id));
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        anyhow::ensure!(bytes.len() >= 16, "Invalid Chromium frame header");
        let width = u32::from_le_bytes(bytes[0..4].try_into()?);
        let height = u32::from_le_bytes(bytes[4..8].try_into()?);
        let sequence = u64::from_le_bytes(bytes[8..16].try_into()?);
        if sequence == self.sequence {
            return Ok(None);
        }
        anyhow::ensure!(
            width > 0 && height > 0 && width <= 16384 && height <= 16384,
            "Invalid Chromium frame size"
        );
        anyhow::ensure!(
            bytes.len() == 16 + width as usize * height as usize * 4,
            "Incomplete Chromium frame"
        );
        self.sequence = sequence;
        Ok(Some(Frame {
            width,
            height,
            sequence,
            bgra: bytes[16..].to_vec(),
        }))
    }
    pub fn cdp(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.service.dispatch_cdp(&self.id, method, params)?;
        self.owned_requests.insert(id);
        Ok(id)
    }
    pub fn dispatch(&self, method: &str, params: Value) -> Result<u64> {
        self.service.dispatch_cdp(&self.id, method, params)
    }
    pub fn take_response(&mut self, id: u64) -> Option<Value> {
        let result = self.pending.remove(&id);
        if result.is_some() {
            self.owned_requests.remove(&id);
        }
        result
    }
    pub fn wait_response(&mut self, id: u64, timeout: Duration) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        loop {
            self.poll();
            if let Some(v) = self.take_response(id) {
                if let Some(e) = v.get("error") {
                    anyhow::bail!("Chromium: {e}")
                }
                return Ok(v["result"].clone());
            }
            if Instant::now() >= deadline {
                self.owned_requests.remove(&id);
                anyhow::bail!("Chromium command timed out")
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
pub fn normalize_url(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return "about:blank".into();
    }
    let lower = s.to_ascii_lowercase();
    if ["http:", "https:", "file:", "about:"]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return s.into();
    }
    if s.starts_with('/') {
        return format!("file://{s}");
    }
    if regex::Regex::new(r"(?i)^[a-z0-9.-]+(:\d+)?(/.*)?$")
        .unwrap()
        .is_match(s)
    {
        return format!("https://{s}");
    }
    let encoded = s
        .as_bytes()
        .iter()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(b) {
                (*b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect::<String>();
    format!("https://www.google.com/search?q={encoded}")
}
pub fn address_label(raw: &str) -> String {
    if let Ok(url) = url::Url::parse(raw) {
        if matches!(url.scheme(), "http" | "https") {
            let mut host = url.host_str().unwrap_or("").to_owned();
            if let Some(port) = url.port() {
                host.push_str(&format!(":{port}"))
            }
            if url.path() != "/" {
                host.push_str(url.path())
            }
            return host;
        }
    }
    raw.into()
}
pub fn is_local_url(raw: &str) -> bool {
    if raw.to_ascii_lowercase().starts_with("file:") {
        return true;
    }
    url::Url::parse(raw).ok().is_some_and(|u| {
        let host = u.host_str().unwrap_or("").to_lowercase();
        host == "localhost"
            || host.ends_with(".localhost")
            || host == "::1"
            || regex::Regex::new(r"^127(?:\.\d{1,3}){3}$")
                .unwrap()
                .is_match(&host)
    })
}
