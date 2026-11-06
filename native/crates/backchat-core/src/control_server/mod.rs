//! Original owner-only Unix HTTP control surface; shares the desktop session actor.
mod api;
pub mod cli;
mod live;
pub mod transcript;
use crate::{
    project_work::ProjectWork,
    runtime::{Event, RuntimeSender},
    storage::SessionStore,
};
use anyhow::{Context, Result, bail};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{ConnectInfo, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use tokio::sync::{mpsc, oneshot};
#[derive(Debug)]
pub struct ControlError {
    pub code: String,
    pub message: String,
    pub data: Option<Value>,
}
impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for ControlError {}
pub(super) fn err(code: &str, message: impl Into<String>) -> anyhow::Error {
    ControlError {
        code: code.into(),
        message: message.into(),
        data: None,
    }
    .into()
}
pub(super) fn invalid(message: impl Into<String>) -> anyhow::Error {
    err("invalid_args", message)
}
pub(super) fn classify(e: &anyhow::Error) -> String {
    if let Some(c) = e.downcast_ref::<ControlError>() {
        return c.code.clone();
    }
    let s = e.to_string().to_lowercase();
    if s.contains("not found") {
        "not_found"
    } else if [
        "required",
        "must be absolute",
        "invalid",
        "uncommitted changes",
        "cannot be deleted",
        "not managed",
        "already exists",
        "does not exist",
        "unknown acp agent",
    ]
    .iter()
    .any(|s2| s.contains(s2))
    {
        "invalid_args"
    } else {
        "error"
    }
    .into()
}
pub fn exit_code(code: &str) -> i32 {
    match code {
        "app_not_running" => 2,
        "not_found" => 3,
        "timeout" => 4,
        "invalid_args" => 5,
        _ => 1,
    }
}
pub fn socket_path(root: &Path) -> PathBuf {
    if let Ok(s) = std::env::var("BACKCHAT_CONTROL_SOCK") {
        if !s.trim().is_empty() {
            return s.trim().into();
        }
    }
    let p = root.join("control.sock");
    if p.as_os_str().len() <= 100 {
        p
    } else {
        PathBuf::from(format!(
            "/tmp/backchat-{}.sock",
            &format!("{:x}", Sha256::digest(p.to_string_lossy().as_bytes()))[..16]
        ))
    }
}
#[derive(Clone, Default)]
pub(super) struct SessionState {
    pub ready: bool,
    pub active: Option<String>,
    pub asks: HashMap<String, Value>,
    pub queued: Vec<String>,
}
pub enum Reply {
    Json(Value),
    Stream(mpsc::UnboundedReceiver<Value>),
}
pub struct ControlApi {
    pub root: PathBuf,
    pub runtime: RuntimeSender,
    pub work: Arc<ProjectWork>,
    sessions: Mutex<HashMap<String, SessionState>>,
}
impl ControlApi {
    pub fn new(root: PathBuf, runtime: RuntimeSender, work: Arc<ProjectWork>) -> Arc<Self> {
        let service = Arc::new(Self {
            root,
            runtime,
            work,
            sessions: Mutex::new(HashMap::new()),
        });
        let mut events = service.runtime.subscribe();
        let weak = Arc::downgrade(&service);
        tokio::spawn(async move {
            while let Some(e) = events.recv().await {
                let Some(s) = weak.upgrade() else { break };
                s.observe(&e)
            }
        });
        service
    }
    fn store(&self) -> Result<SessionStore> {
        SessionStore::open(self.root.join("sessions.db"))
    }
    fn observe(&self, event: &Event) {
        let Some(id) = event.local_id() else { return };
        let mut map = self.sessions.lock().unwrap();
        let s = map.entry(id.into()).or_default();
        match event {
            Event::SessionReady { .. } => s.ready = true,
            Event::SnapshotState {
                ready,
                active_turn_id,
                queued,
                ..
            } => {
                s.ready = *ready;
                s.active = active_turn_id.clone();
                s.queued = queued.iter().map(|x| x.0.clone()).collect()
            }
            Event::TurnStarted { turn_id, .. } => s.active = Some(turn_id.clone()),
            Event::TurnComplete { turn_id, .. }
            | Event::Error {
                turn_id: Some(turn_id),
                ..
            } => {
                if s.active.as_ref() == Some(turn_id) {
                    s.active = None
                }
            }
            Event::Exited { .. } => {
                s.ready = false;
                s.active = None;
                s.asks.clear()
            }
            Event::Request {
                request_id,
                method,
                params,
                ..
            } => {
                s.asks.insert(live::id(request_id),json!({"id":request_id,"request_id":live::id(request_id),"method":method,"params":params}));
            }
            Event::RequestResolved { request_id, .. } => {
                s.asks.remove(&live::id(request_id));
            }
            Event::QueueChanged { turn_ids, .. } => s.queued = turn_ids.clone(),
            _ => {}
        }
    }
}
pub struct ControlServer {
    pub socket_path: PathBuf,
    pub api: Arc<ControlApi>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
}
fn shared_servers() -> &'static Mutex<HashMap<PathBuf, Arc<ControlServer>>> {
    static SHARED: OnceLock<Mutex<HashMap<PathBuf, Arc<ControlServer>>>> = OnceLock::new();
    SHARED.get_or_init(Default::default)
}
impl ControlServer {
    pub fn close_root(root: &Path) {
        let key = root.canonicalize().unwrap_or(root.into());
        if let Some(server) = shared_servers().lock().unwrap().remove(&key) {
            server.close();
        }
    }
    pub fn start(
        root: PathBuf,
        runtime: RuntimeSender,
        work: Arc<ProjectWork>,
    ) -> Result<Arc<Self>> {
        let key = root.canonicalize().unwrap_or(root.clone());
        let mut services = shared_servers().lock().unwrap();
        if let Some(s) = services.get(&key) {
            return Ok(s.clone());
        }
        let server = Self::start_at(socket_path(&root), root, runtime, work)?;
        services.insert(key, server.clone());
        Ok(server)
    }
    pub fn start_at(
        path: PathBuf,
        root: PathBuf,
        runtime: RuntimeSender,
        work: Arc<ProjectWork>,
    ) -> Result<Arc<Self>> {
        use std::os::unix::{
            fs::{DirBuilderExt, MetadataExt, PermissionsExt},
            net::UnixStream,
        };
        if let Some(parent) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }
        if path.exists() {
            if UnixStream::connect(&path).is_ok() {
                bail!("Control server is already listening on {}", path.display())
            }
            let m = std::fs::symlink_metadata(&path)?;
            if m.uid() != unsafe { libc::geteuid() } {
                bail!("Control socket is owned by another user")
            };
            std::fs::remove_file(&path)?;
        }
        let listener = std::os::unix::net::UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let (stop, stopped) = oneshot::channel();
        let (ready, receiver) = std::sync::mpsc::sync_channel(1);
        let sock = path.clone();
        std::thread::Builder::new()
            .name("backchat-control".into())
            .spawn(move || {
                let result = (|| -> Result<()> {
                    let executor = tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(2)
                        .enable_all()
                        .build()?;
                    executor.block_on(async move {
                        let api = ControlApi::new(root, runtime, work);
                        let _ = ready.send(api.clone());
                        let state = HttpState {
                            api,
                            path: sock.clone(),
                            uid: unsafe { libc::geteuid() },
                        };
                        let app = Router::new().fallback(handle).with_state(state);
                        let listener = tokio::net::UnixListener::from_std(listener)?;
                        axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
                            .with_graceful_shutdown(async {
                                let _ = stopped.await;
                            })
                            .await?;
                        let _ = std::fs::remove_file(sock);
                        Ok(())
                    })
                })();
                if let Err(e) = result {
                    eprintln!("Control server stopped: {e:#}")
                }
            })?;
        let api = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .context("Control server did not start")?;
        Ok(Arc::new(Self {
            socket_path: path,
            api,
            stop: Mutex::new(Some(stop)),
        }))
    }
    pub fn close(&self) {
        if let Some(stop) = self.stop.lock().unwrap().take() {
            let _ = stop.send(());
        }
    }
}
impl Drop for ControlServer {
    fn drop(&mut self) {
        self.close();
    }
}
#[derive(Clone)]
struct HttpState {
    api: Arc<ControlApi>,
    path: PathBuf,
    uid: u32,
}
#[derive(Clone)]
struct Peer(Option<u32>);
impl
    axum::extract::connect_info::Connected<
        axum::serve::IncomingStream<'_, tokio::net::UnixListener>,
    > for Peer
{
    fn connect_info(s: axum::serve::IncomingStream<'_, tokio::net::UnixListener>) -> Self {
        Self(s.io().peer_cred().ok().map(|p| p.uid()))
    }
}
fn response(status: u16, value: Value) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        value.to_string(),
    )
        .into_response()
}
fn failure(status: u16, code: &str, message: impl Into<String>) -> Response {
    response(
        status,
        json!({"ok":false,"error":{"code":code,"message":message.into()}}),
    )
}
async fn handle(
    State(state): State<HttpState>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    req: axum::extract::Request,
) -> Response {
    use std::os::unix::fs::MetadataExt;
    if peer.0.is_some_and(|uid| uid != state.uid) {
        return failure(
            403,
            "error",
            "Control socket requests must come from the Backchat user",
        );
    }
    if !std::fs::metadata(&state.path)
        .is_ok_and(|m| m.uid() == state.uid && m.mode() & 0o777 == 0o600)
    {
        return failure(403, "error", "Control socket is not owner-only");
    }
    if req.method() == "GET" && req.uri().path() == "/health" {
        return response(200, json!({"ok":true,"transport":"unix"}));
    }
    if req.method() != "POST" || req.uri().path() != "/v1/call" {
        return failure(404, "not_found", "Unknown control route");
    }
    let bytes = match to_bytes(req.into_body(), 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return failure(400, "invalid_args", "Control request is too large"),
    };
    let body: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return failure(400, "invalid_args", e.to_string()),
    };
    let method = body["method"].as_str().unwrap_or("");
    if method.is_empty() {
        return failure(400, "invalid_args", "method is required");
    }
    match state
        .api
        .call(
            method,
            body.get("params").unwrap_or(&json!({})),
            body["client"].as_str(),
        )
        .await
    {
        Ok(Reply::Json(v)) => response(200, json!({"ok":true,"result":v})),
        Ok(Reply::Stream(rx)) => {
            let stream = futures_util::stream::unfold(rx, |mut rx| async move {
                rx.recv()
                    .await
                    .map(|v| (Ok::<_, std::io::Error>(format!("{v}\n")), rx))
            });
            (
                [(header::CONTENT_TYPE, "application/x-ndjson; charset=utf-8")],
                Body::from_stream(stream),
            )
                .into_response()
        }
        Err(e) => {
            let code = classify(&e);
            let status = match code.as_str() {
                "invalid_args" => 400,
                "not_found" => 404,
                "timeout" => 408,
                _ => 500,
            };
            let mut v = json!({"ok":false,"error":{"code":code,"message":e.to_string()}});
            if let Some(d) = e
                .downcast_ref::<ControlError>()
                .and_then(|c| c.data.as_ref())
            {
                v["result"] = d.clone()
            }
            response(status, v)
        }
    }
}
