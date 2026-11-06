//! Original JSONL app diagnostics and owned-file rotation, shared by native host and browser reports.
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, mpsc},
};
#[derive(Clone)]
pub struct Retention {
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_age_days: i64,
}
impl Default for Retention {
    fn default() -> Self {
        Self {
            max_file_bytes: 5 * 1024 * 1024,
            max_total_bytes: 25 * 1024 * 1024,
            max_age_days: 7,
        }
    }
}
enum Command {
    Record(Value, chrono::DateTime<chrono::Local>),
    Flush(mpsc::Sender<()>),
}
pub struct Diagnostics {
    tx: mpsc::Sender<Command>,
}
impl Diagnostics {
    pub fn open(root: &Path, retention: Retention) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let dir = root.join("logs");
        std::thread::Builder::new()
            .name("backchat-diagnostics".into())
            .spawn(move || {
                let mut bytes = None;
                let mut day = String::new();
                while let Ok(c) = rx.recv() {
                    match c {
                        Command::Flush(tx) => {
                            let _ = tx.send(());
                        }
                        Command::Record(record, at) => {
                            let _ = (|| -> Result<()> {
                                std::fs::create_dir_all(&dir)?;
                                let active = dir.join("backchat.log");
                                let today = at.format("%Y%m%d").to_string();
                                if bytes.is_none() {
                                    let meta = std::fs::metadata(&active).ok();
                                    bytes = Some(meta.as_ref().map(|m| m.len()).unwrap_or(0));
                                    day = meta
                                        .and_then(|m| m.modified().ok())
                                        .map(chrono::DateTime::<chrono::Local>::from)
                                        .unwrap_or(at)
                                        .format("%Y%m%d")
                                        .to_string();
                                }
                                let line = format!("{}\n", serde_json::to_string(&record)?);
                                if bytes.unwrap_or(0) > 0
                                    && (day != today
                                        || bytes.unwrap_or(0) + line.len() as u64
                                            > retention.max_file_bytes)
                                {
                                    let stamp = at.format("%Y%m%d-%H%M%S");
                                    let mut n = 0;
                                    loop {
                                        let path = dir.join(format!(
                                            "backchat-{stamp}{}.log",
                                            if n == 0 {
                                                String::new()
                                            } else {
                                                format!("-{n}")
                                            }
                                        ));
                                        if !path.exists() {
                                            let _ = std::fs::rename(&active, path);
                                            break;
                                        }
                                        n += 1;
                                    }
                                    bytes = Some(0);
                                    day = today;
                                    prune(&dir, &retention, at.timestamp_millis(), 0);
                                }
                                let mut file = std::fs::OpenOptions::new()
                                    .create(true)
                                    .append(true)
                                    .open(active)?;
                                file.write_all(line.as_bytes())?;
                                bytes = Some(bytes.unwrap_or(0) + line.len() as u64);
                                Ok(())
                            })();
                        }
                    }
                }
            })?;
        Ok(Self { tx })
    }
    pub fn shared(root: &Path) -> Arc<Self> {
        static ALL: OnceLock<Mutex<std::collections::HashMap<PathBuf, Arc<Diagnostics>>>> =
            OnceLock::new();
        let mut all = ALL.get_or_init(Default::default).lock().unwrap();
        all.entry(root.to_path_buf())
            .or_insert_with(|| {
                Arc::new(Self::open(root, Retention::default()).expect("diagnostics thread"))
            })
            .clone()
    }
    pub fn record_at(
        &self,
        event: &str,
        fields: Value,
        level: &str,
        component: &str,
        at: chrono::DateTime<chrono::Local>,
    ) {
        let mut v = json!({"timestamp":at.to_utc().to_rfc3339_opts(chrono::SecondsFormat::Millis,true),"level":level,"component":component,"event":event});
        if let Some(fields) = fields.as_object() {
            for (k, x) in fields {
                v[k] = x.clone();
            }
        }
        let _ = self.tx.send(Command::Record(v, at));
    }
    pub fn record(&self, event: &str, fields: Value, level: &str, component: &str) {
        self.record_at(event, fields, level, component, chrono::Local::now())
    }
    pub fn renderer_crash(&self, report: &Value) {
        self.record(
            "app.renderer_crash",
            renderer_crash_fields(report),
            "error",
            "renderer",
        )
    }
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Command::Flush(tx));
        let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
    }
}
fn prune(dir: &Path, retention: &Retention, now: i64, mut total: u64) {
    let re = regex::Regex::new(r"^backchat-\d{8}-\d{6}(?:-\d+)?\.log$").unwrap();
    let mut files = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| re.is_match(&e.file_name().to_string_lossy()))
        .collect::<Vec<_>>();
    files.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
    for e in files {
        if let Ok(m) = e.metadata() {
            total += m.len();
            let old = m
                .modified()
                .ok()
                .map(chrono::DateTime::<chrono::Utc>::from)
                .is_some_and(|t| t.timestamp_millis() < now - retention.max_age_days * 86400000);
            if old || total > retention.max_total_bytes {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}
pub fn renderer_crash_fields(report: &Value) -> Value {
    let mut v = json!({"source":report["source"],"message":report["message"]});
    for (a, b) in [
        ("stack", "stack"),
        ("componentStack", "component_stack"),
        ("reason", "reason"),
    ] {
        if report[a].as_str().is_some_and(|s| !s.is_empty()) {
            v[b] = report[a].clone();
        }
    }
    if let Some(code) = report.get("exitCode") {
        v["exit_code"] = code.clone();
    }
    v
}
static INSTALLED: OnceLock<Arc<Diagnostics>> = OnceLock::new();
pub fn install(root: &Path) -> Arc<Diagnostics> {
    let log = Diagnostics::shared(root);
    if INSTALLED.set(log.clone()).is_ok() {
        let old = std::panic::take_hook();
        let logger = log.clone();
        let telemetry_root = root.to_path_buf();
        std::panic::set_hook(Box::new(move |info| {
            logger.renderer_crash(&json!({"source":"window.onerror","message":info.to_string(),"stack":std::backtrace::Backtrace::force_capture().to_string()}));
            crate::telemetry::uncaught_for_root(&telemetry_root);
            logger.flush();
            old(info);
        }));
    }
    log
}
pub fn renderer_crash(report: &Value) {
    if let Some(log) = INSTALLED.get() {
        log.renderer_crash(report)
    }
}
pub fn event(name: &str, fields: Value, level: &str, component: &str) {
    if let Some(log) = INSTALLED.get() {
        log.record(name, fields, level, component)
    }
}
pub fn flush() {
    if let Some(log) = INSTALLED.get() {
        log.flush()
    }
}
