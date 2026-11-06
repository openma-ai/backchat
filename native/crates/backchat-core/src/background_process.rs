//! Process-wide views of actual ACP command runners, matching brokers.ts list/snapshot/kill.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};
use tokio::sync::{mpsc, watch};
#[derive(Clone)]
struct Record {
    info: Value,
    output: Arc<Mutex<(String, bool)>>,
    status: watch::Receiver<Option<Value>>,
    stop: mpsc::UnboundedSender<()>,
    reason: Arc<Mutex<Option<String>>>,
}
fn records() -> &'static Mutex<HashMap<String, Record>> {
    static R: OnceLock<Mutex<HashMap<String, Record>>> = OnceLock::new();
    R.get_or_init(Default::default)
}
pub(crate) struct Lease {
    pub id: String,
    pub reason: Arc<Mutex<Option<String>>>,
}
impl Lease {
    pub fn stop(&self, reason: &str) {
        stop(&self.id, reason)
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        records().lock().unwrap().remove(&self.id);
    }
}
pub(crate) fn register(
    id: &str,
    session: &str,
    params: &Value,
    cwd: &Path,
    output: Arc<Mutex<(String, bool)>>,
    status: watch::Receiver<Option<Value>>,
    stop: mpsc::UnboundedSender<()>,
) -> Lease {
    let reason = Arc::new(Mutex::new(None));
    let info = json!({"sessionId":session,"terminalId":id,"command":params["command"],"args":params.get("args").filter(|v|v.is_array()).cloned().unwrap_or(json!([])),"cwd":params["cwd"].as_str().map(str::to_owned).unwrap_or_else(||cwd.to_string_lossy().into()),"startedAt":chrono::Utc::now().timestamp_millis()});
    records().lock().unwrap().insert(
        id.into(),
        Record {
            info,
            output,
            status,
            stop,
            reason: reason.clone(),
        },
    );
    Lease {
        id: id.into(),
        reason,
    }
}
fn info(r: &Record) -> Value {
    let mut v = r.info.clone();
    let status = r.status.borrow();
    v["exited"] = json!(status.is_some());
    v["exitCode"] = status
        .as_ref()
        .map(|s| s["exitCode"].clone())
        .unwrap_or(Value::Null);
    v["signal"] = status
        .as_ref()
        .map(|s| s["signal"].clone())
        .unwrap_or(Value::Null);
    if let Some(reason) = r.reason.lock().unwrap().as_ref() {
        v["terminationReason"] = json!(reason)
    }
    v
}
pub fn list(session: Option<&str>) -> Vec<Value> {
    let records = records().lock().unwrap();
    let mut v = records
        .values()
        .filter(|r| session.is_none_or(|s| s.is_empty() || r.info["sessionId"] == s))
        .map(info)
        .collect::<Vec<_>>();
    v.sort_by(|a, b| b["startedAt"].as_i64().cmp(&a["startedAt"].as_i64()));
    v
}
pub fn snapshot(id: &str) -> Option<Value> {
    let records = records().lock().unwrap();
    let r = records.get(id)?;
    let mut v = info(r);
    let output = r.output.lock().unwrap();
    v["output"] = json!(output.0);
    v["truncated"] = json!(output.1);
    Some(v)
}
pub fn kill(id: &str) {
    stop(id, "user_kill")
}
fn stop(id: &str, why: &str) {
    let records = records().lock().unwrap();
    let Some(r) = records.get(id) else { return };
    if r.status.borrow().is_some() {
        return;
    }
    let mut reason = r.reason.lock().unwrap();
    if reason.is_none() {
        *reason = Some(why.into());
        let _ = r.stop.send(());
    }
}
pub fn presentation(v: &Value, killing: bool) -> Value {
    if v["exited"] != true {
        return json!({"status":if killing{"cancelling"}else{"running"},"label":if killing{"Cancelling"}else{"Running"}});
    }
    let suffix = if let Some(signal) = v["signal"].as_str().filter(|s| !s.is_empty()) {
        format!(" · {signal}")
    } else if !v["exitCode"].is_null() {
        format!(" · code {}", v["exitCode"])
    } else {
        String::new()
    };
    let (status, label) = if v["terminationReason"] == "user_kill" {
        ("cancelled", "Cancelled")
    } else if v["exitCode"] == 0 && v["signal"].as_str().is_none_or(str::is_empty) {
        ("exited", "Exited")
    } else {
        ("failed", "Failed")
    };
    json!({"status":status,"label":format!("{label}{suffix}")})
}
pub fn after_exit(snapshot: &Value, frame: &Value) -> Value {
    let mut v = snapshot.clone();
    v["exited"] = json!(true);
    v["exitCode"] = frame["exitCode"].clone();
    v["signal"] = frame["signal"].clone();
    if frame["terminationReason"]
        .as_str()
        .is_some_and(|s| !s.is_empty())
    {
        v["terminationReason"] = frame["terminationReason"].clone()
    }
    v
}
#[cfg(unix)]
pub(crate) fn signal_name(signal: i32) -> String {
    match signal {
        libc::SIGTERM => "SIGTERM".into(),
        libc::SIGKILL => "SIGKILL".into(),
        libc::SIGINT => "SIGINT".into(),
        libc::SIGHUP => "SIGHUP".into(),
        libc::SIGQUIT => "SIGQUIT".into(),
        libc::SIGABRT => "SIGABRT".into(),
        libc::SIGPIPE => "SIGPIPE".into(),
        libc::SIGSEGV => "SIGSEGV".into(),
        _ => signal.to_string(),
    }
}
pub(crate) async fn terminate(
    child: &mut tokio::process::Child,
    pid: Option<u32>,
) -> std::io::Result<std::process::ExitStatus> {
    #[cfg(unix)]
    if let Some(pid) = pid {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGTERM);
        }
        // The owning waiter synchronously kills remaining descendants after
        // completion or cancellation; no escalation task may outlive the runtime.
    }
    #[cfg(not(unix))]
    let _ = child.start_kill();
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), child.wait()).await;
    match result {
        Ok(r) => r,
        Err(_) => {
            crate::acp::kill_process_group(pid);
            let _ = child.start_kill();
            child.wait().await
        }
    }
}

/// A mounted detail view retains final output after the agent releases its terminal.
#[derive(Clone)]
pub struct View(Record);
impl View {
    pub fn snapshot(&self) -> Value {
        let mut v = info(&self.0);
        let output = self.0.output.lock().unwrap();
        v["output"] = json!(output.0);
        v["truncated"] = json!(output.1);
        v
    }
}
pub fn view(id: &str) -> Option<View> {
    records().lock().unwrap().get(id).cloned().map(View)
}
