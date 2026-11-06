//! ACP v1 newline-delimited JSON-RPC transport.
//! Verified against https://agentclientprotocol.com/protocol/v1 on 2026-11-06.
//! Wire JSON is retained verbatim, including adapter `_meta` extensions.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCommand {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug)]
pub enum WireEvent {
    Message(Value),
    Stderr(String),
    Error(String),
    Exited(Option<i32>),
}

pub struct Connection {
    outbound: mpsc::UnboundedSender<Value>,
    close: Option<tokio::sync::oneshot::Sender<()>>,
    next_id: u64,
}

impl Connection {
    pub fn spawn(
        agent: &AgentCommand,
        cwd: &Path,
    ) -> Result<(Self, mpsc::UnboundedReceiver<WireEvent>)> {
        if agent.program.trim().is_empty() {
            bail!("Agent executable is empty");
        }
        if !cwd.is_absolute() || !cwd.is_dir() {
            bail!(
                "Agent working directory must be an existing absolute directory: {}",
                cwd.display()
            );
        }
        let mut command = Command::new(&agent.program);
        command
            .args(&agent.args)
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .env_remove("CLAUDE_CODE_SSE_PORT")
            .envs(&agent.env)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .spawn()
            .with_context(|| format!("Starting {}", agent.program))?;
        let pid = child.id();
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let (outbound, mut writes) = mpsc::unbounded_channel::<Value>();
        let (events, incoming) = mpsc::unbounded_channel();
        let (close, mut closing) = tokio::sync::oneshot::channel();
        let writer_events = events.clone();
        let writer = tokio::spawn(async move {
            while let Some(message) = writes.recv().await {
                let mut bytes = serde_json::to_vec(&message).expect("JSON Value serializes");
                bytes.push(b'\n');
                if let Err(error) = stdin.write_all(&bytes).await {
                    let _ = writer_events.send(WireEvent::Error(format!("ACP stdin: {error}")));
                    break;
                }
            }
        });
        let reader_events = events.clone();
        let reader = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            loop {
                // Limit a single frame without retaining unbounded malicious output.
                let mut bytes = Vec::new();
                let frame = async {
                    loop {
                        let buffer = reader.fill_buf().await?;
                        if buffer.is_empty() {
                            return Ok::<bool, std::io::Error>(!bytes.is_empty());
                        }
                        let take = buffer
                            .iter()
                            .position(|b| *b == b'\n')
                            .map(|i| i + 1)
                            .unwrap_or(buffer.len());
                        if bytes.len() + take > 64 * 1024 * 1024 {
                            return Err(std::io::Error::other("ACP frame exceeds 64 MiB"));
                        }
                        bytes.extend_from_slice(&buffer[..take]);
                        reader.consume(take);
                        if bytes.last() == Some(&b'\n') {
                            return Ok(true);
                        }
                    }
                }
                .await;
                match frame {
                    Ok(false) => break,
                    Ok(true) => {
                        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
                            continue;
                        }
                        match serde_json::from_slice::<Value>(&bytes) {
                            Ok(value) if value.is_object() && value["jsonrpc"] == "2.0" => {
                                let _ = reader_events.send(WireEvent::Message(value));
                            }
                            Ok(_) => {
                                let _ = reader_events
                                    .send(WireEvent::Error("Invalid ACP JSON-RPC envelope".into()));
                                break;
                            }
                            Err(error) => {
                                let _ = reader_events.send(WireEvent::Error(format!(
                                    "Invalid ACP stdout JSON: {error}"
                                )));
                                break;
                            }
                        }
                    }
                    Err(error) => {
                        let _ =
                            reader_events.send(WireEvent::Error(format!("ACP stdout: {error}")));
                        break;
                    }
                }
            }
        });
        let stderr_events = events.clone();
        let error_reader = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut stderr = stderr;
            let mut buffer = [0u8; 8192];
            loop {
                match stderr.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let _ = stderr_events.send(WireEvent::Stderr(
                            String::from_utf8_lossy(&buffer[..n]).into_owned(),
                        ));
                    }
                }
            }
        });
        let process_group = ProcessGroupGuard::new(pid);
        tokio::spawn(async move {
            let _process_group = process_group;
            let status = tokio::select! {
                status = child.wait() => status,
                _ = &mut closing => {
                    kill_process_group(pid);
                    let _ = child.start_kill();
                    child.wait().await
                }
            };
            // Read all tail output before the process terminal event.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), async {
                let _ = reader.await;
                let _ = error_reader.await;
            })
            .await;
            writer.abort();
            _process_group.kill();
            let _ = events.send(WireEvent::Exited(status.ok().and_then(|s| s.code())));
        });
        Ok((
            Self {
                outbound,
                close: Some(close),
                next_id: 1,
            },
            incoming,
        ))
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        self.outbound
            .send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .context("Agent connection closed")?;
        Ok(id)
    }
    pub fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.outbound
            .send(json!({"jsonrpc":"2.0","method":method,"params":params}))
            .context("Agent connection closed")
    }
    pub fn respond(&self, id: Value, result: std::result::Result<Value, Value>) -> Result<()> {
        let message = match result {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
        };
        self.outbound
            .send(message)
            .context("Agent connection closed")
    }
    pub fn close(&mut self) {
        if let Some(close) = self.close.take() {
            let _ = close.send(());
        }
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

/// Owns a fresh child process group. Cancellation of an async waiter must not
/// leave descendants behind when Tokio stops driving graceful termination.
#[derive(Clone)]
pub(crate) struct ProcessGroupGuard(std::sync::Arc<ProcessGroupOwner>);
struct ProcessGroupOwner(std::sync::Mutex<Option<u32>>);
impl ProcessGroupGuard {
    pub(crate) fn new(pid: Option<u32>) -> Self {
        Self(std::sync::Arc::new(ProcessGroupOwner(
            std::sync::Mutex::new(pid),
        )))
    }
    pub(crate) fn kill(&self) {
        if let Some(pid) = self.0.0.lock().unwrap().take() {
            kill_process_group(Some(pid));
        }
    }
}
impl Drop for ProcessGroupOwner {
    fn drop(&mut self) {
        if let Some(pid) = self.0.get_mut().unwrap().take() {
            kill_process_group(Some(pid));
        }
    }
}

pub(crate) fn kill_process_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForkSupport {
    None,
    Session,
    Message,
}

/// The same capability contract as @openma/common. Never infer from harness names.
pub fn fork_support(capabilities: &Value) -> ForkSupport {
    if capabilities
        .pointer("/sessionCapabilities/fork")
        .is_none_or(Value::is_null)
    {
        return ForkSupport::None;
    }
    if capabilities.pointer("/_meta/jetbrains/air/fork/version") == Some(&json!(1))
        && capabilities.pointer("/_meta/jetbrains/air/fork/inclusive") == Some(&json!(true))
    {
        ForkSupport::Message
    } else {
        ForkSupport::Session
    }
}

pub fn rpc_error(code: i64, message: impl Into<String>) -> Value {
    json!({"code":code,"message":message.into()})
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkPoint {
    pub message_id: String,
    pub message_text: String,
    pub message_occurrence: u64,
}

pub fn fork_request_meta(point: &ForkPoint) -> Value {
    use sha2::{Digest, Sha256};
    let fingerprint = format!("sha256:{:x}", Sha256::digest(point.message_text.as_bytes()));
    json!({"jetbrains":{"air":{"fork":{"version":1,"messageId":point.message_id,"messageFingerprint":fingerprint,"messageOccurrence":point.message_occurrence}}}})
}

/// Shared compatibility catalogue from @openma/common 0.11.1. GUI consumers
/// use this function and never branch on adapter identities themselves.
pub fn initialized_fork_support(initialized: &Value) -> ForkSupport {
    let capabilities = &initialized["agentCapabilities"];
    let support = fork_support(capabilities);
    if support != ForkSupport::Session {
        return support;
    }
    // Explicit unknown capability data is authoritative and disables fallback.
    if capabilities.pointer("/_meta/jetbrains/air/fork").is_some() {
        return ForkSupport::Session;
    }
    let info = &initialized["agentInfo"];
    let minimum = match info["name"].as_str().unwrap_or("") {
        "codex-acp" | "@agentclientprotocol/codex-acp" => [1, 10, 0],
        "claude-acp" | "@agentclientprotocol/claude-agent-acp" => [0, 75, 1],
        _ => return ForkSupport::Session,
    };
    let Some(version) = info["version"].as_str() else {
        return ForkSupport::Session;
    };
    let parts = version.split('.').collect::<Vec<_>>();
    if parts.len() != 3
        || parts.iter().any(|p| {
            p.is_empty()
                || (p.len() > 1 && p.starts_with('0'))
                || !p.chars().all(|c| c.is_ascii_digit())
        })
    {
        return ForkSupport::Session;
    }
    let parsed = parts
        .iter()
        .map(|p| p.parse::<u64>())
        .collect::<std::result::Result<Vec<_>, _>>();
    if parsed.is_ok_and(|v| v.as_slice() >= minimum.as_slice()) {
        ForkSupport::Message
    } else {
        ForkSupport::Session
    }
}
