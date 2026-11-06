//! Ports of src/main/openma-tasks.test.ts's observer/ownership/race assertions, over actual HTTP/SSE.
use anyhow::{Context, Result};
use backchat_core::{
    openma_account::OpenmaAccount,
    openma_tasks::{OpenmaTasks, TaskOptions, input_identity_prefix},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Notify, broadcast},
};
#[derive(Default)]
struct State {
    events: Vec<Value>,
    title: String,
    lost_ack: bool,
    reject: bool,
    history_push: Option<Value>,
    list_gate: Option<Arc<Notify>>,
    requests: Vec<(String, String)>,
}
struct Server {
    state: Mutex<State>,
    sends: AtomicUsize,
    streams: AtomicUsize,
    lists: AtomicUsize,
    live: broadcast::Sender<Value>,
}
async fn read_request(
    stream: &mut TcpStream,
) -> Result<(
    String,
    String,
    std::collections::HashMap<String, String>,
    Value,
)> {
    let mut raw = vec![];
    let mut b = [0u8; 4096];
    let end = loop {
        let n = stream.read(&mut b).await?;
        anyhow::ensure!(n > 0, "closed request");
        raw.extend_from_slice(&b[..n]);
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let header = String::from_utf8_lossy(&raw[..end]);
    let mut lines = header.lines();
    let first = lines
        .next()
        .context("missing request")?
        .split_whitespace()
        .collect::<Vec<_>>();
    let method = first[0].to_string();
    let path = url::Url::parse(&format!("http://localhost{}", first[1]))?
        .path()
        .to_string();
    let headers: std::collections::HashMap<String, String> = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.to_lowercase(), v.trim().to_string()))
        })
        .collect();
    let len = headers
        .get("content-length")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    while raw.len() < end + len {
        let n = stream.read(&mut b).await?;
        anyhow::ensure!(n > 0, "closed body");
        raw.extend_from_slice(&b[..n]);
    }
    let body = if len > 0 {
        serde_json::from_slice(&raw[end..end + len])?
    } else {
        Value::Null
    };
    Ok((method, path, headers, body))
}
async fn response(stream: &mut TcpStream, status: u16, body: Value) -> Result<()> {
    let bytes = body.to_string();
    stream.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",bytes.len()).as_bytes()).await?;
    stream.shutdown().await?;
    Ok(())
}
async fn handle(mut stream: TcpStream, server: Arc<Server>) -> Result<()> {
    let (method, path, headers, body) = read_request(&mut stream).await?;
    assert_eq!(
        headers.get("x-active-tenant").map(String::as_str),
        Some("team")
    );
    server
        .state
        .lock()
        .unwrap()
        .requests
        .push((method.clone(), path.clone()));
    if path.ends_with("/stream") {
        let mut rx = server.live.subscribe();
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await?;
        server.streams.fetch_add(1, Ordering::SeqCst);
        let mut b = [0u8; 1];
        loop {
            tokio::select! {event=rx.recv()=>{let Ok(event)=event else{break};if stream.write_all(format!("data: {event}\n\n").as_bytes()).await.is_err(){break}},_=stream.read(&mut b)=>break}
        }
        return Ok(());
    }
    if path == "/v1/sessions" && method == "POST" {
        return response(&mut stream,200,json!({"id":"remote","status":"idle","created_at":"2026-09-14T00:00:00Z","updated_at":"2026-09-14T00:00:00Z"})).await;
    }
    if path == "/v1/sessions" {
        let (data, gate) = {
            let s = server.state.lock().unwrap();
            (
                json!({"data":[{"id":"remote","title":s.title,"agent":{"id":"agent","name":"Helper"},"environment_id":"env","status":"idle","created_at":"2026-09-14T00:00:00Z","metadata":{}}]}),
                s.list_gate.clone(),
            )
        };
        server.lists.fetch_add(1, Ordering::SeqCst);
        if let Some(g) = gate {
            g.notified().await;
        }
        return response(&mut stream, 200, data).await;
    }
    if path == "/v1/sessions/remote" {
        let data = {
            let mut s = server.state.lock().unwrap();
            if method == "POST" {
                s.title = body["title"].as_str().unwrap().into();
            }
            json!({"id":"remote","environment_id":"env","resources":[],"status":if s.events.iter().any(|e|e["type"]=="session.status_running"){"running"}else{"idle"},"title":s.title})
        };
        return response(&mut stream, 200, data).await;
    }
    if path == "/v1/sessions/remote/events" && method == "POST" {
        server.sends.fetch_add(1, Ordering::SeqCst);
        let (status, lost) = {
            let mut s = server.state.lock().unwrap();
            if s.reject {
                (403, false)
            } else {
                let mut event = body["events"][0].clone();
                assert!(
                    event.get("metadata").is_none(),
                    "no unsupported wire metadata"
                );
                let id = headers
                    .get("idempotency-key")
                    .map(|key| format!("{}0", input_identity_prefix("team", "remote", key)))
                    .unwrap_or_else(|| format!("e{}", s.events.len() + 1));
                event["id"] = json!(id);
                event["seq"] = json!(s.events.len() + 1);
                s.events.push(event);
                (202, s.lost_ack)
            }
        };
        if lost {
            return Ok(());
        }
        return response(&mut stream, status, json!({})).await;
    }
    if path == "/v1/sessions/remote/events" {
        let (events, push) = {
            let mut s = server.state.lock().unwrap();
            (s.events.clone(), s.history_push.take())
        };
        if let Some(event) = push {
            let _ = server.live.send(event);
        }
        return response(&mut stream, 200, json!({"data":events,"next_page":null})).await;
    }
    anyhow::bail!("Unexpected {method} {path}")
}
struct Fixture {
    _directory: tempfile::TempDir,
    server: Arc<Server>,
    account: Arc<OpenmaAccount>,
    tasks: Arc<OpenmaTasks>,
    id: String,
    accept: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.tasks.close();
        self.accept.abort();
    }
}
async fn setup() -> Result<Fixture> {
    let directory = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (live, _) = broadcast::channel(64);
    let server = Arc::new(Server {
        state: Mutex::new(State {
            title: "Task".into(),
            ..Default::default()
        }),
        sends: AtomicUsize::new(0),
        streams: AtomicUsize::new(0),
        lists: AtomicUsize::new(0),
        live,
    });
    let cloned = server.clone();
    let accept = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let s = cloned.clone();
            tokio::spawn(async move {
                if let Err(e) = handle(stream, s).await {
                    eprintln!("fixture HTTP: {e:#}");
                }
            });
        }
    });
    std::fs::write(
        directory.path().join("account.json"),
        serde_json::to_vec(
            &json!({"version":2,"base_url":base,"user":{"id":"user","name":"User","email":"user@example.invalid"},"active_tenant_id":"team","tenants":{"team":{"name":"Team","role":"owner","token":"fixture-key","key_id":"key","created_at":"2026-01-01T00:00:00Z"}}}),
        )?,
    )?;
    let account = Arc::new(OpenmaAccount::open(directory.path())?);
    let tasks = OpenmaTasks::open_with_options(
        directory.path(),
        account.clone(),
        tokio::runtime::Handle::current(),
        TaskOptions {
            catalog: Some(Arc::new(|_| {
                Box::pin(async {
                    Ok(
                        json!({"cloudAgents":[{"id":"agent","name":"Helper"}],"runners":[],"environments":[{"id":"env","name":"Cloud project","type":"cloud","runtimeId":null}]}),
                    )
                })
            })),
            reconnect: Duration::from_millis(10),
            ..Default::default()
        },
    )?;
    let snapshot=tasks.create(&json!({"baseUrl":base,"userId":"user","workspaceId":"team","kind":"cloud","agentId":"agent","agentName":"Helper","environmentId":"env","environmentName":"Cloud project","runtimeId":null,"runtimeName":"Cloud"}),"Task").await?;
    let id = snapshot["task"]["id"].as_str().unwrap().into();
    Ok(Fixture {
        _directory: directory,
        server,
        account,
        tasks,
        id,
        accept,
    })
}
async fn wait(mut predicate: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while !predicate() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("condition not reached");
}
#[tokio::test]
async fn shared_owners_resume_and_logout_never_resubmit() -> Result<()> {
    let f = setup().await?;
    f.tasks.open_task(&f.id, "a")?;
    f.tasks.open_task(&f.id, "b")?;
    wait(|| f.tasks.snapshot(&f.id).unwrap()["connection"] == "online").await;
    assert_eq!(f.server.streams.load(Ordering::SeqCst), 1);
    f.tasks.resume();
    wait(|| {
        f.server.streams.load(Ordering::SeqCst) == 2
            && f.tasks.snapshot(&f.id).unwrap()["connection"] == "online"
    })
    .await;
    f.tasks.detach(&f.id, "a");
    assert_eq!(f.tasks.snapshot(&f.id)?["connection"], "online");
    f.tasks.detach(&f.id, "b");
    assert_eq!(f.tasks.snapshot(&f.id)?["connection"], "offline");
    assert_eq!(f.server.sends.load(Ordering::SeqCst), 0);
    f.account.logout()?;
    assert!(f.tasks.list(None)?.is_empty());
    f.tasks.close();
    f.tasks.resume();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(f.server.streams.load(Ordering::SeqCst), 2);
    Ok(())
}
#[tokio::test]
async fn lost_ack_reconciles_from_history_once() -> Result<()> {
    let f = setup().await?;
    f.server.state.lock().unwrap().lost_ack = true;
    assert!(f.tasks.send(&f.id, "desktop-turn", "once").await.is_err());
    assert_eq!(
        f.tasks.snapshot(&f.id)?["operations"][0]["state"],
        "uncertain"
    );
    f.tasks.open_task(&f.id, "view")?;
    wait(|| f.tasks.snapshot(&f.id).unwrap()["connection"] == "online").await;
    assert!(
        f.tasks.snapshot(&f.id)?["operations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    f.tasks.send(&f.id, "desktop-turn", "once").await?;
    assert_eq!(f.server.sends.load(Ordering::SeqCst), 1);
    assert!(
        f.tasks.snapshot(&f.id)?["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"]
                == format!(
                    "{}0",
                    input_identity_prefix("team", "remote", "desktop-turn")
                ))
    );
    Ok(())
}
#[tokio::test]
async fn stream_before_history_catches_committed_output_and_not_promotion_cursor() -> Result<()> {
    let f = setup().await?;
    f.server.state.lock().unwrap().history_push = Some(
        json!({"id":"answer","type":"agent.message","seq":2,"message_id":"m","content":[{"type":"text","text":"Committed during catch-up"}]}),
    );
    f.tasks.open_task(&f.id, "view")?;
    wait(|| {
        f.tasks.snapshot(&f.id).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == "answer")
    })
    .await;
    let requests = f.server.state.lock().unwrap().requests.clone();
    assert!(
        requests
            .iter()
            .position(|(_, p)| p.ends_with("/stream"))
            .unwrap()
            < requests
                .iter()
                .position(|(m, p)| m == "GET" && p.ends_with("/events"))
                .unwrap()
    );
    let _ = requests;
    f.server.live.send(json!({"type":"system.user_message_pending","event_id":"future","seq":100,"event":{"type":"user.message","content":"pending"}}))?;
    wait(|| {
        f.tasks.snapshot(&f.id).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event_id"] == "future")
    })
    .await;
    assert_eq!(f.tasks.snapshot(&f.id)?["task"]["afterSeq"], 2);
    f.server
        .live
        .send(json!({"type":"system.user_message_promoted","event_id":"future","seq":100}))?;
    wait(|| {
        !f.tasks.snapshot(&f.id).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event_id"] == "future")
    })
    .await;
    assert_eq!(f.tasks.snapshot(&f.id)?["task"]["afterSeq"], 2);
    Ok(())
}
#[tokio::test]
async fn refresh_started_before_rename_does_not_overwrite_new_metadata() -> Result<()> {
    let f = setup().await?;
    let gate = Arc::new(Notify::new());
    f.server.state.lock().unwrap().list_gate = Some(gate.clone());
    let tasks = f.tasks.clone();
    let refresh = tokio::spawn(async move { tasks.refresh(None).await });
    wait(|| f.server.lists.load(Ordering::SeqCst) == 1).await;
    f.tasks.update(&f.id, &json!({"title":"Renamed"})).await?;
    gate.notify_one();
    let rows = refresh.await??;
    assert_eq!(rows[0]["title"], "Renamed");
    assert_eq!(f.tasks.task(&f.id)?["title"], "Renamed");
    Ok(())
}
