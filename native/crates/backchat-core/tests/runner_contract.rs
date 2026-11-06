#![cfg(feature = "test-fixtures")]
use backchat_core::{
    agents::AgentInfo,
    openma_account::OpenmaAccount,
    project_environments::{ProjectBinding, ProjectEnvironments},
    project_service::ProjectService,
    runner::{OpenUrl, Runner, RunnerOptions},
    runtime::Runtime,
    storage::ProjectInfo,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{broadcast, mpsc},
};
struct Service {
    base: String,
    commands: broadcast::Sender<Value>,
    received: mpsc::UnboundedReceiver<Value>,
    requests: Arc<Mutex<Vec<Value>>>,
    state: Arc<Mutex<Value>>,
    attachments: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Service {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Service {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (commands, _) = broadcast::channel(256);
        let (tx, received) = mpsc::unbounded_channel();
        let requests = Arc::new(Mutex::new(vec![]));
        let state = Arc::new(Mutex::new(
            json!({"online":false,"offline":false,"wrongMachine":false,"metadata":{"custom":"kept"}}),
        ));
        let attachments = Arc::new(AtomicUsize::new(0));
        let task = {
            let commands = commands.clone();
            let requests = requests.clone();
            let state = state.clone();
            let attachments = attachments.clone();
            tokio::spawn(async move {
                let mut tasks = tokio::task::JoinSet::new();
                loop {
                    tokio::select! {client=listener.accept()=>{let Ok((stream,_))=client else{break};let rx=commands.subscribe();let tx=tx.clone();let requests=requests.clone();let state=state.clone();let attachments=attachments.clone();tasks.spawn(async move{handle(stream,rx,tx,requests,state,attachments).await});},_=tasks.join_next(),if !tasks.is_empty()=>{}}
                }
            })
        };
        Self {
            base,
            commands,
            received,
            requests,
            state,
            attachments,
            task,
        }
    }
    fn send(&self, value: Value) {
        self.commands.send(value).unwrap();
    }
    async fn until(&mut self, condition: impl Fn(&Value) -> bool) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let frame = self.received.recv().await.unwrap();
                if condition(&frame) {
                    return frame;
                }
            }
        })
        .await
        .unwrap()
    }
}
async fn handle(
    mut stream: TcpStream,
    mut commands: broadcast::Receiver<Value>,
    received: mpsc::UnboundedSender<Value>,
    requests: Arc<Mutex<Vec<Value>>>,
    state: Arc<Mutex<Value>>,
    attachments: Arc<AtomicUsize>,
) {
    let mut header = vec![0u8; 65536];
    let size = loop {
        let n = stream.peek(&mut header).await.unwrap();
        if n == 0 {
            return;
        }
        if header[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            break n;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    };
    let text = String::from_utf8_lossy(&header[..size]).to_string();
    if text.to_lowercase().contains("upgrade: websocket") {
        assert!(
            text.to_lowercase()
                .contains("authorization: bearer machine-token")
        );
        attachments.fetch_add(1, Ordering::SeqCst);
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        loop {
            tokio::select! {frame=socket.next()=>match frame{Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text)))=>{let value:Value=serde_json::from_str(&text).unwrap();let _=received.send(value.clone());if value["type"]=="hello"{socket.send(tokio_tungstenite::tungstenite::Message::Text(json!({"type":"welcome","capabilities":["durable_session_events_v1"]}).to_string().into())).await.unwrap();}if value["type"]=="ping"{socket.send(tokio_tungstenite::tungstenite::Message::Text(json!({"type":"pong"}).to_string().into())).await.unwrap();}},_=>break},command=commands.recv()=>match command{Ok(command)if command["_test"]=="close"=>{let _=socket.close(None).await;break},Ok(command)=>{if socket.send(tokio_tungstenite::tungstenite::Message::Text(command.to_string().into())).await.is_err(){break}},Err(_)=>break}}
        }
        return;
    }
    let header_len = header[..size]
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap()
        + 4;
    let content_length = text
        .lines()
        .find_map(|line| {
            line.to_lowercase()
                .strip_prefix("content-length:")
                .and_then(|s| s.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    let mut bytes = vec![0; header_len + content_length];
    stream.read_exact(&mut bytes).await.unwrap();
    let first = text.lines().next().unwrap();
    let mut words = first.split_whitespace();
    let method = words.next().unwrap();
    let route = words.next().unwrap();
    let body: Value = serde_json::from_slice(&bytes[header_len..]).unwrap_or(Value::Null);
    requests
        .lock()
        .unwrap()
        .push(json!({"method":method,"path":route,"body":body}));
    let result = {
        let mut state = state.lock().unwrap();
        if state["offline"] == true {
            return;
        }
        let result = if route.starts_with("/v1/oma/me") {
            json!({"user":{"id":"user","email":"fixture@example.invalid","name":"Fixture"},"tenant":{"id":"team"},"tenants":[{"id":"team","name":"Team","role":"owner"}]})
        } else if route == "/v1/oma/runtimes/connect-runtime" {
            json!({"code":"authorization-code"})
        } else if route == "/agents/runtime/exchange" {
            state["machineId"] = body["machine_id"].clone();
            json!({"runtime_id":"runtime","token":"machine-token","tenants":[{"id":"team","name":"Team","agent_api_key":"workspace-key"}]})
        } else if route == "/v1/oma/runtimes" {
            json!({"runtimes":[{"id":"runtime"}]})
        } else if route == "/agents/runtime/me" {
            json!({"runtime":{"id":"runtime","machine_id":if state["wrongMachine"]==true{json!("wrong")}else{state.get("machineId").cloned().unwrap_or(json!("machine"))},"status":if state["online"]==true{"online"}else{"offline"},"last_heartbeat":chrono::Utc::now().timestamp()},"tenants":[{"id":"team"}]})
        } else if route.starts_with("/v1/environments/") {
            if method == "POST" {
                state["metadata"] = body["metadata"].clone();
            }
            json!({"id":"env","name":"Fixture environment","config":{"type":"self_hosted"},"metadata":state["metadata"],"archived_at":null})
        } else if route.starts_with("/v1/sessions/") {
            json!({"id":"remote","environment_id":"env"})
        } else {
            panic!("unexpected route {route}")
        };
        result
    };
    let payload = result.to_string();
    stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",payload.len()).as_bytes()).await.unwrap();
}
fn no_browser() -> OpenUrl {
    Arc::new(|_| Box::pin(async { anyhow::bail!("API-key registration must not open browser") }))
}
async fn account(root: &std::path::Path, base: &str) -> Arc<OpenmaAccount> {
    let account = Arc::new(OpenmaAccount::open(root).unwrap());
    account
        .connect(&json!({"provider":"openma","baseUrl":base,"apiKey":"user-key"}))
        .await
        .unwrap();
    account
}
fn options(
    root: &std::path::Path,
    account: Arc<OpenmaAccount>,
    runtime: &Runtime,
) -> RunnerOptions {
    let project = ProjectInfo {
        id: "p".into(),
        name: "Project".into(),
        primary_folder: root.to_string_lossy().into_owned(),
        source_folders: vec![root.to_string_lossy().into_owned()],
        ..Default::default()
    };
    let bindings = Arc::new(
        ProjectEnvironments::open(
            &root.join("projects.db"),
            Arc::new(move |_| Some(project.clone())),
        )
        .unwrap(),
    );
    RunnerOptions {
        directory: root.join("backchat/openma"),
        bridge_directory: root.join("bridge"),
        session_store_path: root.join("sessions.db"),
        account,
        bindings,
        runtime: runtime.sender(),
        detect_agents: Arc::new(|| {
            vec![AgentInfo {
                id: "fixture".into(),
                label: "Fixture".into(),
                command: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
                args: vec![],
                env: HashMap::new(),
                installed: true,
                enabled: true,
                featured: false,
                custom: true,
                icon: None,
                install_hint: None,
                homepage: None,
                registry_distribution: Value::Null,
            }]
        }),
        version: "test".into(),
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_real_socket_shared_acp_permission_and_durable_output() {
    let mut service = Service::new().await;
    let root = tempfile::tempdir().unwrap();
    let account = account(&root.path().join("account"), &service.base).await;
    let runtime = Runtime::new().unwrap();
    let options = options(root.path(), account.clone(), &runtime);
    options
        .bindings
        .link(
            &account.connection(None).unwrap().scope(),
            &ProjectBinding {
                project_id: "p".into(),
                environment_id: "env".into(),
                runtime_id: Some("runtime".into()),
            },
        )
        .unwrap();
    let runner = Arc::new(Runner::new(options).unwrap());
    runner.enable(no_browser()).await.unwrap();
    let hello = service.until(|v| v["type"] == "hello").await;
    assert_eq!(hello["agents"][0]["id"], "fixture");
    assert_eq!(hello["capabilities"], json!(["durable_session_events_v1"]));
    service.send(json!({"type":"session.start","session_id":"remote","tenant_id":"team","agent_id":"fixture","cwd":"/attacker-supplied-path"}));
    service.until(|v| v["type"] == "session.ready").await;
    service.send(json!({"type":"session.prompt","session_id":"remote","tenant_id":"team","turn_id":"turn","text":"permission"}));
    let request = service
        .until(|v| v["event"]["type"] == "client.request")
        .await;
    let request_id = request["event"]["request_id"].clone();
    service.send(json!({"type":"session.start","session_id":"remote","tenant_id":"team","agent_id":"fixture"}));
    let replay = service
        .until(|v| v["event"]["type"] == "client.request")
        .await;
    assert_eq!(
        request["event"]["request_id"],
        replay["event"]["request_id"]
    );
    service.send(json!({"_test":"close"}));
    service.until(|v| v["type"] == "hello").await;
    let reconnected = service
        .until(|v| v["event"]["type"] == "client.request")
        .await;
    assert_eq!(reconnected["event"]["request_id"], request_id);
    assert!(service.attachments.load(Ordering::SeqCst) >= 2);
    service.send(json!({"type":"session.response","session_id":"remote","tenant_id":"other-team","turn_id":"turn","request_id":request_id,"response":{"outcome":{"outcome":"selected","optionId":"allow"}}}));
    tokio::time::sleep(Duration::from_millis(50)).await;
    service.send(json!({"type":"session.response","session_id":"remote","tenant_id":"team","turn_id":"turn","request_id":request_id,"response":{"outcome":{"outcome":"selected","optionId":"allow"}}}));
    let terminal = service
        .until(|v| v["event"]["type"] == "promptComplete")
        .await;
    assert_eq!(terminal["event"]["response"]["stopReason"], "end_turn");
    let complete = service.until(|v| v["type"] == "session.complete").await;
    assert!(complete["delivery"]["seq"].as_i64().unwrap() > 1);
    service.send(json!({"type":"session.ack","session_id":"remote","tenant_id":"team","delivery":complete["delivery"]}));
    service.send(json!({"type":"session.dispose","session_id":"remote","tenant_id":"team"}));
    service.until(|v| v["type"] == "session.disposed").await;
    runner.disable().unwrap();
    let requests = service.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|v| v["path"] == "/v1/oma/runtimes/connect-runtime")
    );
    assert!(
        requests
            .iter()
            .any(|v| v["path"] == "/agents/runtime/exchange" && v["body"]["multi_tenant"] == true)
    );
    drop(requests);
    assert!(root.path().join("bridge/credentials.json").is_file());
    let store =
        backchat_core::storage::SessionStore::open(&root.path().join("sessions.db")).unwrap();
    let sessions = store.list_sessions(100).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title, "permission");
    let history = store.load_history(&sessions[0].id).unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|row| row.r#type == "user_prompt")
            .count(),
        1
    );
    assert!(history.iter().any(|row| row.r#type == "openma_event"
        && serde_json::from_str::<Value>(&row.data).unwrap()["type"] == "user.message"
        && serde_json::from_str::<Value>(&row.data).unwrap()["turn_id"] == "turn"));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn existing_external_host_is_observed_without_socket_or_credential_mutation() {
    let service = Service::new().await;
    service.state.lock().unwrap()["online"] = json!(true);
    let root = tempfile::tempdir().unwrap();
    let account = account(&root.path().join("account"), &service.base).await;
    let runtime = Runtime::new().unwrap();
    let options = options(root.path(), account, &runtime);
    std::fs::create_dir_all(&options.bridge_directory).unwrap();
    let credentials = json!({"v":2,"serverUrl":service.base,"machineId":"machine","runtimeId":"runtime","token":"machine-token","tenants":[{"id":"team","name":"Team","agentApiKey":"workspace-key"}]});
    let path = options.bridge_directory.join("credentials.json");
    std::fs::write(&path, credentials.to_string()).unwrap();
    let runner = Runner::new(options).unwrap();
    runner.enable(no_browser()).await.unwrap();
    assert_eq!(runner.state()["hosting"], "external");
    assert_eq!(runner.state()["status"], "online");
    assert_eq!(service.attachments.load(Ordering::SeqCst), 0);
    runner.disable().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap(),
        credentials
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_link_preserves_metadata_external_ownership_and_immediate_unlink() {
    let service = Service::new().await;
    let root = tempfile::tempdir().unwrap();
    let account = account(&root.path().join("account"), &service.base).await;
    let runtime = Runtime::new().unwrap();
    let options = options(root.path(), account.clone(), &runtime);
    let hosting = Arc::new(Mutex::new("external".to_string()));
    let source = {
        let hosting = hosting.clone();
        Arc::new(move || json!({"runtimeId":"runtime","hosting":hosting.lock().unwrap().clone()}))
    };
    let projects = ProjectService::new(account, options.bindings.clone(), source);
    let binding = ProjectBinding {
        project_id: "p".into(),
        environment_id: "env".into(),
        runtime_id: Some("runtime".into()),
    };
    assert!(
        projects
            .link(&binding)
            .await
            .unwrap_err()
            .to_string()
            .contains("external daemon")
    );
    assert!(projects.list().unwrap().is_empty());
    *hosting.lock().unwrap() = "backchat".into();
    projects.link(&binding).await.unwrap();
    let metadata = service.state.lock().unwrap()["metadata"].clone();
    assert_eq!(
        metadata,
        json!({"custom":"kept","backchat.runtime_id":"runtime","backchat.project_id":"p","backchat.project_name":"Project"})
    );
    assert!(!metadata.to_string().contains(root.path().to_str().unwrap()));
    service.state.lock().unwrap()["offline"] = json!(true);
    assert!(projects.unlink(&binding).await.is_err());
    assert!(projects.list().unwrap().is_empty());
}

async fn browser_account(root: &std::path::Path, base: &str) -> Arc<OpenmaAccount> {
    let original = account(root, base).await;
    drop(original);
    let path = root.join("account.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for tenant in saved["tenants"].as_object_mut().unwrap().values_mut() {
        tenant.as_object_mut().unwrap().remove("auth_method");
    }
    std::fs::write(&path, saved.to_string()).unwrap();
    Arc::new(OpenmaAccount::open(root).unwrap())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_registration_uses_original_cb_handoff_and_checks_state() {
    let mut service = Service::new().await;
    let root = tempfile::tempdir().unwrap();
    let account = browser_account(&root.path().join("account"), &service.base).await;
    let runtime = Runtime::new().unwrap();
    let runner = Runner::new(options(root.path(), account, &runtime)).unwrap();
    let open: OpenUrl = Arc::new(|url| {
        Box::pin(async move {
            let url = url::Url::parse(&url)?;
            assert_eq!(url.path(), "/connect-runtime");
            let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
            assert!(!query.contains_key("callback"));
            let mut callback = url::Url::parse(query.get("cb").unwrap())?;
            callback
                .query_pairs_mut()
                .append_pair("state", query.get("state").unwrap())
                .append_pair("code", "browser-code");
            tokio::spawn(async move {
                let response = reqwest::get(callback).await.unwrap();
                assert!(response.status().is_success());
            });
            Ok(())
        })
    });
    runner.enable(open).await.unwrap();
    service.until(|v| v["type"] == "hello").await;
    assert!(service.requests.lock().unwrap().iter().any(|r|r["path"]=="/agents/runtime/exchange"&&r["body"]["code"]=="browser-code"));
    assert!(
        !service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|r| r["path"] == "/v1/oma/runtimes/connect-runtime")
    );
    runner.disable().unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_browser_registration_closes_listener_and_does_not_write_credentials() {
    let service = Service::new().await;
    let root = tempfile::tempdir().unwrap();
    let account = browser_account(&root.path().join("account"), &service.base).await;
    let runtime = Runtime::new().unwrap();
    let runner = Arc::new(Runner::new(options(root.path(), account, &runtime)).unwrap());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let open: OpenUrl = Arc::new(move |url| {
        tx.send(url).unwrap();
        Box::pin(async { Ok(()) })
    });
    let task = {
        let runner = runner.clone();
        tokio::spawn(async move { runner.enable(open).await })
    };
    let url = url::Url::parse(&rx.recv().await.unwrap()).unwrap();
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    runner.disable().unwrap();
    assert!(task.await.unwrap().is_err());
    assert_eq!(runner.state()["enabled"], false);
    assert!(!root.path().join("bridge/credentials.json").exists());
    assert!(reqwest::get(query.get("cb").unwrap()).await.is_err());
}
