#![cfg(all(unix, feature = "test-fixtures"))]
use backchat_core::{
    control_server::ControlServer,
    project_work::ProjectWork,
    runtime::{Command, Runtime},
    settings::SettingsStore,
};
use serde_json::{Value, json};
use std::{io::BufRead, os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};
struct Fixture {
    dir: tempfile::TempDir,
    server: Arc<ControlServer>,
    runtime: Runtime,
    client: reqwest::blocking::Client,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        SettingsStore::open(root).unwrap().patch(json!({"agents":[{"id":"control-fixture","enabled":true,"command_override":env!("CARGO_BIN_EXE_backchat-acp-fixture"),"args_override":[],"env":[{"name":"FIXTURE_FILE","value":root.join("agent-file.txt").to_string_lossy()}]}]})).unwrap();
        let runtime = Runtime::shared(root).unwrap();
        let work = ProjectWork::shared(root, Some(runtime.sender()), None).unwrap();
        let server =
            ControlServer::start_at(root.join("c.sock"), root.into(), runtime.sender(), work)
                .unwrap();
        let client = reqwest::blocking::Client::builder()
            .unix_socket(server.socket_path.clone())
            .no_proxy()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap();
        Self {
            dir,
            server,
            runtime,
            client,
        }
    }
    fn call(&self, m: &str, p: Value, c: Option<&str>) -> Value {
        self.client
            .post("http://localhost/v1/call")
            .json(&json!({"method":m,"params":p,"client":c}))
            .send()
            .unwrap()
            .json()
            .unwrap()
    }
    fn ok(&self, m: &str, p: Value, c: Option<&str>) -> Value {
        let v = self.call(m, p, c);
        assert_eq!(v["ok"], true, "{m}: {v}");
        v["result"].clone()
    }
    fn start(&self) -> String {
        self.ok(
            "session.start",
            json!({"agent_id":"control-fixture","root":self.dir.path(),"approve":"ask"}),
            Some("client-a"),
        )["session_id"]
            .as_str()
            .unwrap()
            .into()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.runtime.send(Command::Shutdown);
        self.server.close();
    }
}
fn git(path: &Path, args: &[&str]) {
    let o = std::process::Command::new("git")
        .args(args)
        .current_dir(path)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
#[test]
fn owner_only_socket_projects_workspaces_and_original_cli() {
    let f = Fixture::new();
    assert_eq!(
        std::fs::metadata(&f.server.socket_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let h: Value = f
        .client
        .get("http://localhost/health")
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(h, json!({"ok":true,"transport":"unix"}));
    let repo = f.dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.email", "fixture@example.invalid"]);
    git(&repo, &["config", "user.name", "Control Fixture"]);
    std::fs::write(repo.join("README.md"), "fixture\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "fixture"]);
    let p = f.ok(
        "project.create",
        json!({"name":"Project","sources":[repo]}),
        None,
    );
    let id = p["id"].as_str().unwrap();
    let again = f.ok(
        "project.create",
        json!({"name":"Project","sources":[repo]}),
        None,
    );
    assert_eq!(again["id"], id);
    assert_eq!(again["created"], false);
    let w = f.ok(
        "workspace.create",
        json!({"project_id":id,"branch":"feature/control","base":"main"}),
        None,
    );
    let wid = w["id"].as_str().unwrap();
    let shown = f.ok("workspace.show", json!({"id":wid}), None);
    assert_eq!(shown["repos"][0]["branch"], "feature/control");
    assert_eq!(shown["repos"][0]["dirty"], false);
    let checkout = shown["repos"][0]["path"].as_str().unwrap();
    std::fs::write(Path::new(checkout).join("dirty.txt"), "uncommitted").unwrap();
    let refused = f.call("workspace.remove", json!({"id":wid}), None);
    assert_eq!(refused["error"]["code"], "invalid_args");
    assert!(Path::new(checkout).exists());
    f.ok("workspace.remove", json!({"id":wid,"force":true}), None);
    assert!(!Path::new(checkout).exists());
    let native = std::process::Command::new(env!("CARGO_BIN_EXE_backchat"))
        .args(["project", "show", id, "--json"])
        .env("BACKCHAT_CONTROL_SOCK", &f.server.socket_path)
        .output()
        .unwrap();
    assert!(
        native.status.success(),
        "{}",
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&native.stdout).unwrap()["id"],
        id
    );
    let original = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/cli/backchat.mjs");
    let node = std::env::var("BACKCHAT_TEST_NODE").unwrap_or("node".into());
    let old = std::process::Command::new(node)
        .arg(original)
        .args(["workspace", "list", "--project", id, "--json"])
        .env("BACKCHAT_CONTROL_SOCK", &f.server.socket_path)
        .output()
        .unwrap();
    assert!(
        old.status.success(),
        "{}",
        String::from_utf8_lossy(&old.stderr)
    );
    assert!(
        serde_json::from_slice::<Value>(&old.stdout)
            .unwrap()
            .is_array()
    );
    std::fs::set_permissions(
        &f.server.socket_path,
        std::fs::Permissions::from_mode(0o666),
    )
    .unwrap();
    let denied = f.call("project.list", json!({}), None);
    assert_eq!(
        denied["error"]["message"],
        "Control socket is not owner-only"
    );
    std::fs::set_permissions(
        &f.server.socket_path,
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    f.ok("project.remove", json!({"id":id}), None);
    assert_eq!(
        f.call("project.show", json!({"id":id}), None)["error"]["code"],
        "not_found"
    );
}
#[test]
fn real_session_wait_stream_permission_timeout_and_client_scope() {
    let f = Fixture::new();
    let id = f.start();
    let done = f.ok(
        "session.send",
        json!({"id":id,"message":"Hello 世界","wait":true}),
        None,
    );
    assert_eq!(done["reply"], "Hello 世界");
    assert_eq!(done["status"]["busy"], false);
    let history = f.ok("session.transcript", json!({"id":id}), None);
    assert!(
        history["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["role"] == "assistant" && v["text"] == "Hello 世界")
    );
    assert_eq!(f.ok("session.list", json!({}), Some("client-b")), json!([]));
    assert_eq!(
        f.ok("session.list", json!({}), Some("client-a"))[0]["id"],
        id
    );
    let r=f.client.post("http://localhost/v1/call").json(&json!({"method":"session.send","params":{"id":id,"message":"permission","stream":true}})).send().unwrap();
    assert!(
        r.headers()["content-type"]
            .to_str()
            .unwrap()
            .contains("ndjson")
    );
    let mut events = vec![];
    for line in std::io::BufReader::new(r).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["type"] == "permission" {
            let asks = f.ok("session.pending", json!({"id":id}), None);
            assert_eq!(asks["requests"][0]["kind"], "permission");
            f.ok(
                "session.respond",
                json!({"id":id,"request_id":v["request_id"],"option":"allow"}),
                None,
            );
        }
        let end = v["type"] == "result";
        events.push(v);
        if end {
            break;
        }
    }
    assert!(events.iter().any(|e| e["type"] == "permission"));
    assert_eq!(events.last().unwrap()["status"], "complete");
    let timed = f.call(
        "session.send",
        json!({"id":id,"message":"stall","wait":true,"timeout":0.03}),
        None,
    );
    assert_eq!(timed["error"]["code"], "timeout");
    assert_eq!(timed["result"]["status"]["busy"], true);
    assert_eq!(
        f.ok("session.cancel", json!({"id":id}), None)["cancelled"],
        true
    );
    let after = f.ok(
        "session.send",
        json!({"id":id,"message":"after cancel","wait":true}),
        None,
    );
    assert_eq!(after["reply"], "after cancel");
    assert_eq!(
        f.call(
            "session.send",
            json!({"id":id,"message":"x","timeout":1}),
            None
        )["error"]["code"],
        "invalid_args"
    );
}
#[test]
fn external_work_all_operations_are_scoped_and_idempotent() {
    let f = Fixture::new();
    let p = f.ok(
        "project.create",
        json!({"name":"Client","sources":[f.dir.path()]}),
        None,
    );
    let id = p["id"].as_str().unwrap();
    let t = f.ok(
        "work.submit",
        json!({"project_id":id,"text":"Task","command_id":"same"}),
        Some("alice"),
    );
    assert_eq!(t["routed"], "external");
    let task = t["task"]["id"].as_str().unwrap();
    let again = f.ok(
        "work.submit",
        json!({"project_id":id,"text":"Changed","command_id":"same"}),
        Some("alice"),
    );
    assert_eq!(again["task"]["id"], task);
    assert_eq!(again["task"]["text"], "Task");
    assert_eq!(
        f.ok("work.list", json!({"project_id":id}), Some("bob"))["tasks"],
        json!([])
    );
    assert_eq!(
        f.call("work.view", json!({"task_id":task}), Some("bob"))["error"]["code"],
        "not_found"
    );
    f.ok(
        "work.steer",
        json!({"task_id":task,"text":"New detail"}),
        Some("alice"),
    );
    assert_eq!(
        f.ok("work.status", json!({"project_id":id}), Some("alice"))["tasks"][0]["notes"][0]["text"],
        "New detail"
    );
    let cancelled = f.ok("work.cancel", json!({"task_id":task}), Some("alice"));
    assert_eq!(cancelled["status"], "cancelled");
    let transcript = f.ok("work.transcript", json!({"task_id":task}), Some("alice"));
    assert_eq!(transcript["events"].as_array().unwrap().len(), 3);
    assert_eq!(transcript["events"][2]["status"], "cancelled");
    assert_eq!(
        f.call(
            "work.steer",
            json!({"task_id":task,"text":"No"}),
            Some("alice")
        )["error"]["code"],
        "invalid_args"
    );
    assert_eq!(
        f.call(
            "work.goal",
            json!({"project_id":id,"thread_id":"t","status":"complete"}),
            None
        )["error"]["code"],
        "invalid_args"
    );
}

#[test]
fn shared_control_service_closes_socket_before_runtime_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::shared(dir.path()).unwrap();
    let work = ProjectWork::shared(dir.path(), Some(runtime.sender()), None).unwrap();
    let server = ControlServer::start(dir.path().into(), runtime.sender(), work).unwrap();
    let socket = server.socket_path.clone();
    assert!(socket.exists());
    ControlServer::close_root(dir.path());
    let until = std::time::Instant::now() + Duration::from_secs(3);
    while socket.exists() && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!socket.exists(), "closed server must remove owned socket");
    runtime.sender().shutdown(Duration::from_secs(2)).unwrap();
}
