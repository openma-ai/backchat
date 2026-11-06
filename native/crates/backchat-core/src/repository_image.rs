//! Original GitHub repository artwork discovery and durable last-known-good URL cache.
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::Duration,
};
pub fn custom(value: &Value) -> Option<String> {
    for candidate in [
        if value["usesCustomOpenGraphImage"] == true {
            value["openGraphImageUrl"].as_str()
        } else {
            None
        },
        value["owner"]["avatarUrl"].as_str(),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(url) = url::Url::parse(candidate) {
            if url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.host_str().is_some_and(|h| {
                    h.ends_with(".githubusercontent.com")
                        || (h == "github.com" && url.path().starts_with("/user-attachments/"))
                })
            {
                return Some(url.to_string());
            }
        }
    }
    None
}
pub fn remote_parts(remote: &str) -> Option<(String, String)> {
    let url = url::Url::parse(&if remote.contains("://") {
        remote.into()
    } else {
        format!("ssh://{}", remote.replacen(':', "/", 1))
    })
    .ok()?;
    if url.host_str() != Some("github.com") {
        return None;
    }
    let path = url.path().trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let p = path.split('/').collect::<Vec<_>>();
    if p.len() != 2
        || p.iter().any(|s| {
            s.is_empty()
                || matches!(*s, "." | "..")
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
    {
        return None;
    }
    Some((p[0].into(), p[1].into()))
}
pub fn fetch_with(
    cwd: &Path,
    run: &dyn Fn(&str, &[String], &Path) -> Result<String>,
) -> Result<Option<String>> {
    let Ok(remote) = run(
        "git",
        &["remote".into(), "get-url".into(), "origin".into()],
        cwd,
    ) else {
        return Ok(None);
    };
    let Some((owner, name)) = remote_parts(&remote) else {
        return Ok(None);
    };
    let args=["api","graphql","--hostname","github.com","-f","query=query($owner:String!,$name:String!){repository(owner:$owner,name:$name){usesCustomOpenGraphImage openGraphImageUrl owner{avatarUrl(size:64)}}}","-f",&format!("owner={owner}"),"-f",&format!("name={name}")].map(str::to_owned);
    if let Ok(value) = run("gh", &args, cwd).and_then(|s| Ok(serde_json::from_str::<Value>(&s)?)) {
        if let Some(image) = custom(&value["data"]["repository"]) {
            return Ok(Some(image));
        }
    }
    Ok(custom(
        &json!({"owner":{"avatarUrl":format!("https://avatars.githubusercontent.com/{owner}?s=64")}}),
    ))
}
fn command(name: &str, args: &[String], cwd: &Path) -> Result<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(name)
        .args(args)
        .current_dir(cwd)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut v = Vec::new();
        let result = stdout.by_ref().take(256_001).read_to_end(&mut v);
        let _ = tx.send((result, v));
    });
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let (r, v) = rx.recv_timeout(Duration::from_secs(1))?;
            r?;
            if !status.success() || v.len() > 256_000 {
                bail!("Repository image lookup failed")
            }
            return Ok(String::from_utf8(v)?.trim().into());
        }
        if start.elapsed() > Duration::from_secs(8) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Repository image lookup timed out")
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
pub type Reader = Arc<dyn Fn(&Path) -> Result<Option<String>> + Send + Sync>;
#[derive(Default)]
struct Cache {
    entries: HashMap<PathBuf, Value>,
    inflight: HashMap<PathBuf, bool>,
    failed: HashMap<PathBuf, i64>,
}
pub struct RepositoryImages {
    file: PathBuf,
    state: Mutex<Cache>,
    done: Condvar,
    read: Reader,
}
impl RepositoryImages {
    pub fn open(file: PathBuf, read: Option<Reader>) -> Arc<Self> {
        let mut cache = Cache::default();
        if let Ok(v) = std::fs::read(&file)
            .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(std::io::Error::other))
        {
            for (k, v) in v.as_object().into_iter().flatten() {
                if v["fetched_at"].is_number()
                    && (v["image"].is_null()
                        || custom(&json!({"owner":{"avatarUrl":v["image"]}})).as_deref()
                            == v["image"].as_str())
                {
                    cache.entries.insert(k.into(), v.clone());
                }
            }
        }
        Arc::new(Self {
            file,
            state: Mutex::new(cache),
            done: Condvar::new(),
            read: read.unwrap_or_else(|| Arc::new(|p| fetch_with(p, &command))),
        })
    }
    pub fn shared(root: &Path) -> Arc<Self> {
        static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<RepositoryImages>>>> = OnceLock::new();
        ALL.get_or_init(Default::default)
            .lock()
            .unwrap()
            .entry(root.into())
            .or_insert_with(|| Self::open(root.join("backchat/repository-images.json"), None))
            .clone()
    }
    /// Nonblocking for native rendering; cold callers repaint when their usual UI poll runs.
    pub fn peek(self: &Arc<Self>, cwd: &Path) -> Option<String> {
        let now = chrono::Utc::now().timestamp_millis();
        let mut state = self.state.lock().unwrap();
        let value = state.entries.get(cwd).cloned();
        let stale = value
            .as_ref()
            .is_none_or(|v| now - v["fetched_at"].as_i64().unwrap_or(0) >= 86400000);
        let retry = state.failed.get(cwd).is_none_or(|t| now - *t >= 600000);
        if stale && retry && !state.inflight.contains_key(cwd) {
            state.inflight.insert(cwd.into(), true);
            let this = self.clone();
            let cwd = cwd.to_path_buf();
            std::thread::spawn(move || {
                let value = (this.read)(&cwd);
                let mut state = this.state.lock().unwrap();
                match value {
                    Ok(value) => {
                        state.failed.remove(&cwd);
                        state.entries.insert(cwd.clone(),json!({"image":value,"fetched_at":chrono::Utc::now().timestamp_millis()}));
                    }
                    Err(_) => {
                        state
                            .failed
                            .insert(cwd.clone(), chrono::Utc::now().timestamp_millis());
                    }
                }
                state.inflight.remove(&cwd);
                this.done.notify_all();
                drop(state);
                let _ = this.flush();
            });
        }
        value.and_then(|v| v["image"].as_str().map(str::to_owned))
    }
    pub fn get(self: &Arc<Self>, cwd: &Path) -> Option<String> {
        let cached = self.state.lock().unwrap().entries.contains_key(cwd);
        let image = self.peek(cwd);
        if cached {
            return image;
        }
        let mut state = self.state.lock().unwrap();
        while state.inflight.contains_key(cwd) {
            state = self.done.wait(state).unwrap();
        }
        state
            .entries
            .get(cwd)
            .and_then(|v| v["image"].as_str().map(str::to_owned))
    }
    pub fn idle(&self) {
        let mut state = self.state.lock().unwrap();
        while !state.inflight.is_empty() {
            state = self.done.wait(state).unwrap()
        }
    }
    pub fn flush(&self) -> Result<()> {
        let state = self.state.lock().unwrap();
        if let Some(parent) = self.file.parent() {
            std::fs::create_dir_all(parent)?
        }
        let path = self
            .file
            .with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&path, serde_json::to_vec(&state.entries)?)?;
        std::fs::rename(path, &self.file)?;
        Ok(())
    }
}
