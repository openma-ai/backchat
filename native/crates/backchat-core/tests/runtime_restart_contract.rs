#![cfg(feature = "test-fixtures")]
use backchat_core::{
    acp::AgentCommand,
    runtime::{Command, Event, RestartMode, Runtime, SessionOptions, StartSession},
    storage::{SessionInput, SessionStore},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};
const WAIT: Duration = Duration::from_secs(10);
fn start(root: &Path) -> StartSession {
    StartSession {
        local_id: "same-local".into(),
        agent: AgentCommand {
            program: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
            args: vec![],
            env: BTreeMap::from([
                (
                    "FIXTURE_CAPTURE".into(),
                    root.join("wire.jsonl").display().to_string(),
                ),
                (
                    "FIXTURE_PID_CAPTURE".into(),
                    root.join("pids.jsonl").display().to_string(),
                ),
                ("FIXTURE_GENERATION".into(), "first".into()),
            ]),
        },
        cwd: root.into(),
        acp_session_id: None,
        mcp_servers: vec![json!({"name":"fixture-tools","command":"cat","args":[],"env":[]})],
    }
}
fn until(runtime: &Runtime, predicate: impl Fn(&Event) -> bool) -> Vec<Event> {
    let end = Instant::now() + WAIT;
    let mut seen = vec![];
    loop {
        let event = runtime
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .expect("Expected runtime event");
        let done = predicate(&event);
        seen.push(event);
        if done {
            return seen;
        }
    }
}
fn ready(r: &Runtime) {
    until(r, |e| matches!(e, Event::SessionReady { .. }));
}
fn prompt(r: &Runtime, id: &str, text: &str) {
    r.send(Command::Prompt {
        local_id: "same-local".into(),
        turn_id: id.into(),
        prompt: vec![json!({"type":"text","text":text})],
    })
    .unwrap();
}
fn rows(root: &Path, file: &str) -> Vec<Value> {
    std::fs::read_to_string(root.join(file))
        .unwrap_or_default()
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}
fn sent_prompts(root: &Path) -> Vec<String> {
    rows(root, "wire.jsonl")
        .into_iter()
        .filter(|v| v["method"] == "session/prompt")
        .map(|v| v["params"]["prompt"][0]["text"].as_str().unwrap().into())
        .collect()
}
fn status(r: &Runtime) -> backchat_core::runtime::RuntimeStatus {
    r.sender()
        .inspect_status("same-local")
        .unwrap()
        .recv_timeout(WAIT)
        .unwrap()
}
fn restart(
    r: &Runtime,
    start: StartSession,
    options: SessionOptions,
    mode: RestartMode,
) -> Result<Value, Value> {
    r.sender()
        .restart_session(start, options, mode)
        .unwrap()
        .recv_timeout(WAIT)
        .unwrap()
}
fn stopped(pid: i32) {
    let end = Instant::now() + Duration::from_secs(4);
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(Instant::now() < end, "old child {pid} still alive");
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn config(r: &Runtime, value: &str) {
    r.send(Command::SetConfig {
        local_id: "same-local".into(),
        config_id: "model".into(),
        value: json!(value),
    })
    .unwrap();
    until(
        r,
        |e| matches!(e,Event::Response{method,..}if method=="session/set_config_option"),
    );
}

#[test]
fn cold_restart_resumes_saved_identity_and_workspace_without_prompt_replay() {
    let root = tempfile::tempdir().unwrap();
    let store = SessionStore::open(root.path().join("sessions.db")).unwrap();
    store
        .upsert_session(&SessionInput {
            id: "same-local".into(),
            agent_id: "codex-acp".into(),
            cwd: root.path().display().to_string(),
            acp_session_id: Some("original-remote".into()),
            title: Some("Retained title".into()),
            ..Default::default()
        })
        .unwrap();
    let runtime = Runtime::shared(root.path()).unwrap();
    let mut input = start(root.path());
    input.acp_session_id = Some("original-remote".into());
    let options = SessionOptions {
        agent_id: Some("codex-acp".into()),
        additional_directories: vec![root.path().into()],
        request_meta: json!({"fixture":"preserved"}),
        ..Default::default()
    };
    assert_eq!(
        restart(&runtime, input, options, RestartMode::Now).unwrap(),
        json!({"session_id":"same-local","status":"restarted"})
    );
    assert!(status(&runtime).ready);
    assert!(sent_prompts(root.path()).is_empty());
    let wire = rows(root.path(), "wire.jsonl");
    let loaded = wire
        .iter()
        .find(|v| v["method"] == "session/resume")
        .unwrap();
    assert_eq!(loaded["params"]["sessionId"], "original-remote");
    assert_eq!(loaded["params"]["cwd"], root.path().display().to_string());
    assert_eq!(
        loaded["params"]["additionalDirectories"],
        json!([root.path()])
    );
    assert_eq!(loaded["params"]["_meta"]["fixture"], "preserved");
    assert!(
        loaded["params"]["mcpServers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "fixture-tools")
    );
    runtime.sender().shutdown(WAIT).unwrap();
    let saved = store.get_session("same-local").unwrap().unwrap();
    assert_eq!(saved.title, "Retained title");
    assert_eq!(saved.acp_session_id, "original-remote");
}

#[test]
fn auth_restart_replaces_process_environment_and_never_replays_failed_prompt() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let input = start(root.path());
    runtime.send(Command::Start(input.clone())).unwrap();
    ready(&runtime);
    prompt(&runtime, "failed", "auth");
    until(
        &runtime,
        |e| matches!(e,Event::Error{turn_id:Some(t),..}if t=="failed"),
    );
    assert!(!status(&runtime).ready);
    let mut next = input;
    next.agent
        .env
        .insert("FIXTURE_GENERATION".into(), "signed-in".into());
    assert_eq!(
        restart(&runtime, next, SessionOptions::default(), RestartMode::Now).unwrap()["status"],
        "restarted"
    );
    assert!(status(&runtime).ready);
    let pids = rows(root.path(), "pids.jsonl");
    assert_eq!(pids.len(), 2);
    assert_eq!(pids[1]["generation"], "signed-in");
    stopped(pids[0]["pid"].as_i64().unwrap() as i32);
    assert_eq!(sent_prompts(root.path()), vec!["auth"]);
    let wire = rows(root.path(), "wire.jsonl");
    assert!(
        wire.iter()
            .any(|v| v["method"] == "session/resume"
                && v["params"]["sessionId"] == "fixture-session")
    );
    prompt(&runtime, "manual", "manual retry");
    until(
        &runtime,
        |e| matches!(e,Event::TurnComplete{turn_id,..}if turn_id=="manual"),
    );
    assert_eq!(sent_prompts(root.path()), vec!["auth", "manual retry"]);
    runtime.sender().shutdown(WAIT).unwrap();
}

#[test]
fn restart_now_settles_live_turn_and_transfers_queue_exactly_once() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let input = start(root.path());
    runtime.send(Command::Start(input.clone())).unwrap();
    ready(&runtime);
    prompt(&runtime, "live", "stall");
    until(
        &runtime,
        |e| matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="live"),
    );
    prompt(&runtime, "queued", "continue after restart");
    assert_eq!(
        restart(&runtime, input, SessionOptions::default(), RestartMode::Now).unwrap()["status"],
        "restarted"
    );
    let seen = until(
        &runtime,
        |e| matches!(e,Event::TurnComplete{turn_id,..}if turn_id=="queued"),
    );
    assert!(seen.iter().any(
        |e| matches!(e,Event::Error{turn_id:Some(t),error,..}if t=="live"&&error["code"]==-32800)
    ));
    assert_eq!(
        sent_prompts(root.path()),
        vec!["stall", "continue after restart"]
    );
    assert_eq!(rows(root.path(), "pids.jsonl").len(), 2);
    runtime.sender().shutdown(WAIT).unwrap();
}

#[test]
fn after_turn_waits_for_prompt_boundary_before_restarting_and_draining() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let input = start(root.path());
    runtime.send(Command::Start(input.clone())).unwrap();
    ready(&runtime);
    prompt(&runtime, "live", "stall");
    until(
        &runtime,
        |e| matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="live"),
    );
    prompt(&runtime, "queued", "queued once");
    assert_eq!(
        restart(
            &runtime,
            input,
            SessionOptions::default(),
            RestartMode::AfterTurn
        )
        .unwrap()["status"],
        "pending"
    );
    assert_eq!(status(&runtime).active_turn_ids, vec!["live"]);
    assert_eq!(rows(root.path(), "pids.jsonl").len(), 1);
    runtime
        .send(Command::Cancel {
            local_id: "same-local".into(),
        })
        .unwrap();
    let seen = until(
        &runtime,
        |e| matches!(e,Event::TurnComplete{turn_id,..}if turn_id=="queued"),
    );
    let boundary = seen
        .iter()
        .position(|e| matches!(e,Event::TurnComplete{turn_id,..}if turn_id=="live"))
        .unwrap();
    let restarted = seen
        .iter()
        .position(|e| matches!(e,Event::Response{method,..}if method=="session/restarted"))
        .unwrap();
    let queued = seen
        .iter()
        .position(|e| matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="queued"))
        .unwrap();
    assert!(boundary < restarted && restarted < queued);
    assert_eq!(sent_prompts(root.path()), vec!["stall", "queued once"]);
    runtime.sender().shutdown(WAIT).unwrap();
}

#[test]
fn failed_restart_settles_carried_queue_and_never_reports_restarted() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let input = start(root.path());
    runtime.send(Command::Start(input.clone())).unwrap();
    ready(&runtime);
    prompt(&runtime, "live", "stall");
    until(
        &runtime,
        |e| matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="live"),
    );
    prompt(&runtime, "queued", "must not disappear");
    let mut next = input;
    next.agent
        .env
        .insert("FIXTURE_AUTH_REQUIRED".into(), "1".into());
    let error = restart(&runtime, next, SessionOptions::default(), RestartMode::Now).unwrap_err();
    assert_eq!(error["code"], -32000);
    let seen = until(
        &runtime,
        |e| matches!(e,Event::Error{turn_id:Some(t),..}if t=="queued"),
    );
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e,Event::Response{method,..}if method=="session/restarted"))
    );
    assert_eq!(sent_prompts(root.path()), vec!["stall"]);
    runtime.sender().shutdown(WAIT).unwrap();
    for p in rows(root.path(), "pids.jsonl") {
        stopped(p["pid"].as_i64().unwrap() as i32);
    }
}

#[test]
fn confirmed_different_model_allows_manual_retry_but_same_model_does_not() {
    for notify in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::new().unwrap();
        let mut input = start(root.path());
        if notify {
            input
                .agent
                .env
                .insert("FIXTURE_CONFIG_NOTIFY".into(), "1".into());
        }
        runtime.send(Command::Start(input)).unwrap();
        ready(&runtime);
        prompt(&runtime, "model-one", "model-auth");
        until(
            &runtime,
            |e| matches!(e,Event::Error{turn_id:Some(t),..}if t=="model-one"),
        );
        assert!(!status(&runtime).ready);
        config(&runtime, "one");
        assert!(!status(&runtime).ready);
        prompt(&runtime, "blocked", "must not queue");
        until(
            &runtime,
            |e| matches!(e,Event::Error{turn_id:Some(t),..}if t=="blocked"),
        );
        config(&runtime, "two");
        assert!(status(&runtime).ready);
        assert_eq!(sent_prompts(root.path()), vec!["model-auth"]);
        prompt(&runtime, "model-two", "model-auth");
        until(
            &runtime,
            |e| matches!(e,Event::TurnComplete{turn_id,..}if turn_id=="model-two"),
        );
        assert_eq!(sent_prompts(root.path()), vec!["model-auth", "model-auth"]);
        runtime.sender().shutdown(WAIT).unwrap();
    }
}

#[test]
fn model_update_cannot_clear_authentication_failure_before_session_ready() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let mut input = start(root.path());
    input.acp_session_id = Some("persisted-identity".into());
    input
        .agent
        .env
        .insert("FIXTURE_AUTH_REQUIRED".into(), "1".into());
    runtime.send(Command::Start(input)).unwrap();
    until(
        &runtime,
        |e| matches!(e,Event::Error{error,..}if error["code"]==-32000),
    );
    config(&runtime, "two");
    assert!(!status(&runtime).ready);
    prompt(&runtime, "blocked", "not authenticated");
    until(
        &runtime,
        |e| matches!(e,Event::Error{turn_id:Some(t),..}if t=="blocked"),
    );
    assert!(sent_prompts(root.path()).is_empty());
    runtime.sender().shutdown(WAIT).unwrap();
}

#[test]
fn deferred_restart_failure_settles_queue_and_releases_process_ownership() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let input = start(root.path());
    runtime.send(Command::Start(input.clone())).unwrap();
    ready(&runtime);
    prompt(&runtime, "live", "stall");
    until(
        &runtime,
        |e| matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="live"),
    );
    prompt(&runtime, "queued", "must settle");
    let mut next = input;
    next.agent
        .env
        .insert("FIXTURE_AUTH_REQUIRED".into(), "1".into());
    assert_eq!(
        restart(
            &runtime,
            next,
            SessionOptions::default(),
            RestartMode::AfterTurn
        )
        .unwrap()["status"],
        "pending"
    );
    runtime
        .send(Command::Cancel {
            local_id: "same-local".into(),
        })
        .unwrap();
    let seen = until(
        &runtime,
        |e| matches!(e,Event::Error{turn_id:Some(t),..}if t=="queued"),
    );
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e,Event::Response{method,..}if method=="session/restarted"))
    );
    runtime.sender().shutdown(WAIT).unwrap();
    assert!(!runtime.sender().has_local_processes());
    assert_eq!(sent_prompts(root.path()), vec!["stall"]);
    for p in rows(root.path(), "pids.jsonl") {
        stopped(p["pid"].as_i64().unwrap() as i32);
    }
}
#[test]
fn failed_cold_auth_reconnect_keeps_identity_and_does_not_report_success() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let mut input = start(root.path());
    input.acp_session_id = Some("saved-auth-identity".into());
    input
        .agent
        .env
        .insert("FIXTURE_AUTH_REQUIRED".into(), "1".into());
    assert_eq!(
        restart(&runtime, input, SessionOptions::default(), RestartMode::Now).unwrap_err()["code"],
        -32000
    );
    runtime.sender().shutdown(WAIT).unwrap();
    assert!(!runtime.sender().has_local_processes());
    assert!(sent_prompts(root.path()).is_empty());
    let wire = rows(root.path(), "wire.jsonl");
    assert!(
        wire.iter().any(|v| v["method"] == "session/resume"
            && v["params"]["sessionId"] == "saved-auth-identity")
    );
    assert!(!wire.iter().any(|v| v["method"] == "session/new"));
    for p in rows(root.path(), "pids.jsonl") {
        stopped(p["pid"].as_i64().unwrap() as i32);
    }
}

#[test]
fn live_logout_reuses_process_and_persists_auth_observation_without_prompt_replay() {
    let root = tempfile::tempdir().unwrap();
    let store = SessionStore::open(root.path().join("sessions.db")).unwrap();
    store
        .upsert_session(&SessionInput {
            id: "same-local".into(),
            agent_id: "codex-acp".into(),
            cwd: root.path().display().to_string(),
            ..Default::default()
        })
        .unwrap();
    let runtime = Runtime::shared(root.path()).unwrap();
    runtime.send(Command::Start(start(root.path()))).unwrap();
    ready(&runtime);
    let child = rows(root.path(), "pids.jsonl")[0]["pid"].as_i64().unwrap() as i32;
    assert_eq!(
        runtime
            .sender()
            .logout_session("same-local")
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap(),
        true
    );
    let events = until(
        &runtime,
        |e| matches!(e,Event::Error{error,..}if error["message"]=="Logged out. Sign in again to continue."),
    );
    let Event::Error { error, .. } = events.last().unwrap() else {
        unreachable!()
    };
    assert_eq!(error["data"]["auth"]["status"], "needs-auth");
    assert_eq!(error["data"]["auth"]["supportsLogout"], true);
    assert!(
        error["data"]["auth"].get("methods").is_none(),
        "Do not replace normalized inspected methods with raw advertised auth metadata"
    );
    let history = store.load_history("same-local").unwrap();
    let event = history
        .iter()
        .filter_map(|e| serde_json::from_str::<Value>(&e.data).ok())
        .find(|v| {
            v["type"] == "turn.failed"
                || v["type"] == "session.error"
                || v["data"]["code"] == "auth_required"
        })
        .unwrap();
    assert_eq!(event["data"]["code"], "auth_required");
    assert_eq!(event["data"]["auth"]["supportsLogout"], true);
    assert_eq!(
        event["data"]["auth"]["message"],
        "Logged out. Sign in again to continue."
    );
    assert_eq!(unsafe { libc::kill(child, 0) }, 0);
    assert_eq!(rows(root.path(), "pids.jsonl").len(), 1);
    let logout: Vec<_> = rows(root.path(), "wire.jsonl")
        .into_iter()
        .filter(|v| v["method"] == "logout")
        .collect();
    assert_eq!(logout.len(), 1);
    assert_eq!(logout[0]["params"], json!({}));
    assert!(sent_prompts(root.path()).is_empty());
    assert!(!status(&runtime).ready);
    runtime.sender().shutdown(WAIT).unwrap();
    stopped(child);
}
#[test]
fn logout_without_live_actor_returns_false_without_starting_an_agent() {
    let runtime = Runtime::new().unwrap();
    assert!(
        !runtime
            .sender()
            .logout_session("missing")
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap()
    );
    assert!(runtime.try_recv().is_err());
    runtime.sender().shutdown(WAIT).unwrap();
}
#[test]
fn unsupported_logout_does_not_send_request_or_invalidate_session() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let mut input = start(root.path());
    input
        .agent
        .env
        .insert("FIXTURE_LOGOUT_UNSUPPORTED".into(), "1".into());
    runtime.send(Command::Start(input)).unwrap();
    ready(&runtime);
    let error = runtime
        .sender()
        .logout_session("same-local")
        .unwrap()
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap_err();
    assert_eq!(error["message"], "This agent does not support ACP logout.");
    assert!(status(&runtime).ready);
    assert!(
        !rows(root.path(), "wire.jsonl")
            .iter()
            .any(|v| v["method"] == "logout")
    );
    runtime.sender().shutdown(WAIT).unwrap();
}
#[test]
fn failed_logout_returns_original_rpc_error_and_keeps_session_usable() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let mut input = start(root.path());
    input
        .agent
        .env
        .insert("FIXTURE_LOGOUT_FAILURE".into(), "1".into());
    runtime.send(Command::Start(input)).unwrap();
    ready(&runtime);
    let error = runtime
        .sender()
        .logout_session("same-local")
        .unwrap()
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap_err();
    assert_eq!(
        error,
        json!({"code":-32603,"message":"Logout fixture failed","data":{"reason":"fixture"}})
    );
    assert!(status(&runtime).ready);
    runtime.sender().shutdown(WAIT).unwrap();
}
#[test]
fn connection_exit_settles_pending_logout_and_allows_setup_fallback_later() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let mut input = start(root.path());
    input
        .agent
        .env
        .insert("FIXTURE_LOGOUT_EXIT".into(), "1".into());
    runtime.send(Command::Start(input)).unwrap();
    ready(&runtime);
    let error = runtime
        .sender()
        .logout_session("same-local")
        .unwrap()
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap_err();
    assert_eq!(error["code"], -32001);
    until(&runtime, |e| matches!(e, Event::Exited { .. }));
    assert!(
        !runtime
            .sender()
            .logout_session("same-local")
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap()
    );
    runtime.sender().shutdown(WAIT).unwrap();
}

#[test]
fn live_logout_allows_only_explicit_retry_after_confirmed_different_model() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    runtime.send(Command::Start(start(root.path()))).unwrap();
    ready(&runtime);
    assert!(
        runtime
            .sender()
            .logout_session("same-local")
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap()
    );
    until(
        &runtime,
        |e| matches!(e,Event::Error{error,..}if error["message"]=="Logged out. Sign in again to continue."),
    );
    config(&runtime, "one");
    assert!(!status(&runtime).ready);
    assert!(sent_prompts(root.path()).is_empty());
    config(&runtime, "two");
    assert!(status(&runtime).ready);
    assert!(sent_prompts(root.path()).is_empty());
    prompt(&runtime, "manual-after-logout", "model-auth");
    until(
        &runtime,
        |e| matches!(e,Event::TurnComplete{turn_id,..}if turn_id=="manual-after-logout"),
    );
    assert_eq!(sent_prompts(root.path()), vec!["model-auth"]);
    runtime.sender().shutdown(WAIT).unwrap();
}

#[test]
fn runtime_version_status_is_live_managed_and_reports_pending_restart() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("registry-cache.json"),json!({"fetchedAt":chrono::Utc::now().timestamp_millis(),"data":{"agents":[{"id":"fixture-version","name":"Fixture","version":"3.0.0","distribution":{"npx":{"package":"@test/fixture@3.0.0"}}}]}}).to_string()).unwrap();
    let bin = root.path().join("acp/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("openma-acp-fixture-version"), "fixture").unwrap();
    let path = root.path().join("acp/registry/fixture-version");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("install.json"),json!({"source":"registry","registryId":"fixture-version","shimName":"openma-acp-fixture-version","version":"3.0.0"}).to_string()).unwrap();
    let runtime = Runtime::new().unwrap();
    let query = |id: &str| {
        runtime
            .sender()
            .runtime_version_status(id, root.path().into())
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap()
    };
    assert_eq!(query("missing"), None);
    assert!(!runtime.sender().has_local_processes());
    let input = start(root.path());
    let options = SessionOptions {
        agent_id: Some("fixture-version".into()),
        ..Default::default()
    };
    runtime
        .send(Command::StartConfigured {
            start: input.clone(),
            options: options.clone(),
        })
        .unwrap();
    ready(&runtime);
    assert_eq!(
        query("same-local").unwrap(),
        json!({"session_id":"same-local","agent_id":"fixture-version","running_version":"2.2.2","installed_version":"3.0.0","restart_required":true,"busy":false,"active_turn_ids":[],"restart_pending":false})
    );
    prompt(&runtime, "active", "stall");
    until(&runtime, |e| matches!(e, Event::TurnStarted { .. }));
    assert_eq!(
        restart(&runtime, input, options, RestartMode::AfterTurn).unwrap()["status"],
        "pending"
    );
    let state = query("same-local").unwrap();
    assert_eq!(state["busy"], true);
    assert_eq!(state["restart_pending"], true);
    assert_eq!(state["active_turn_ids"], json!(["active"]));
    // Version inequality is the original rule, including downgrades, not semver-newer.
    std::fs::write(path.join("install.json"),json!({"source":"registry","registryId":"fixture-version","shimName":"openma-acp-fixture-version","version":"1.0.0"}).to_string()).unwrap();
    assert_eq!(query("same-local").unwrap()["restart_required"], true);
    runtime.sender().shutdown(WAIT).unwrap();
}

#[test]
fn end_session_capability_gate_preserves_live_process() {
    let root = tempfile::tempdir().unwrap();
    let r = Runtime::new().unwrap();
    r.send(Command::Start(start(root.path()))).unwrap();
    ready(&r);
    r.send(Command::EndSession {
        local_id: "same-local".into(),
    })
    .unwrap();
    let events = until(&r, |e| matches!(e, Event::Error { .. }));
    assert!(events.iter().any(|e|matches!(e,Event::Error{error,..}if error["message"].as_str().unwrap().contains("does not support session/close"))));
    assert!(status(&r).ready);
    prompt(&r, "still-alive", "still alive");
    until(&r, |e| matches!(e, Event::TurnComplete { .. }));
    assert_eq!(sent_prompts(root.path()), vec!["still alive"]);
}
#[test]
fn end_session_kills_child_persists_closed_and_never_replays_queue() {
    let root = tempfile::tempdir().unwrap();
    let store = SessionStore::open(root.path().join("sessions.db")).unwrap();
    store
        .upsert_session(&SessionInput {
            id: "same-local".into(),
            agent_id: "codex-acp".into(),
            cwd: root.path().display().to_string(),
            ..Default::default()
        })
        .unwrap();
    let r = Runtime::shared(root.path()).unwrap();
    let mut input = start(root.path());
    input
        .agent
        .env
        .insert("FIXTURE_SESSION_CLOSE".into(), "1".into());
    r.send(Command::StartConfigured {
        start: input,
        options: SessionOptions {
            agent_id: Some("codex-acp".into()),
            ..Default::default()
        },
    })
    .unwrap();
    ready(&r);
    prompt(&r, "active", "stall");
    until(&r, |e| matches!(e, Event::TurnStarted { .. }));
    prompt(&r, "queued", "must not replay");
    until(
        &r,
        |e| matches!(e,Event::QueueChanged{turn_ids,..}if turn_ids.iter().any(|t|t=="queued")),
    );
    r.send(Command::EndSession {
        local_id: "same-local".into(),
    })
    .unwrap();
    let events = until(&r, |e| matches!(e, Event::Exited { .. }));
    let canonical = events
        .iter()
        .find_map(|e| match e {
            Event::Update { params, .. }
                if params["openma_event"]["type"] == "session.terminated" =>
            {
                Some(params["openma_event"].clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(canonical["event_id"], "session-terminated:same-local");
    assert_eq!(canonical["data"], json!({"reason":"closed"}));
    assert_eq!(
        canonical["source"],
        json!({"kind":"harness","harness":"codex-acp","adapter":"acp"})
    );
    assert!(!status(&r).ready);
    let history = store.load_history("same-local").unwrap();
    assert_eq!(
        history
            .iter()
            .filter(
                |e| serde_json::from_str::<Value>(&e.data).unwrap()["type"] == "session.terminated"
            )
            .count(),
        1
    );
    assert_eq!(sent_prompts(root.path()), vec!["stall"]);
    assert_eq!(
        rows(root.path(), "wire.jsonl")
            .iter()
            .filter(|v| v["method"] == "session/close")
            .count(),
        1
    );
    for row in rows(root.path(), "pids.jsonl") {
        stopped(row["pid"].as_i64().unwrap() as i32);
    }
    r.sender().shutdown(Duration::from_secs(6)).unwrap();
}
#[test]
fn end_session_missing_is_source_error_and_never_starts_process() {
    let r = Runtime::new().unwrap();
    r.send(Command::EndSession {
        local_id: "missing".into(),
    })
    .unwrap();
    let events = until(&r, |e| matches!(e, Event::Error { .. }));
    assert!(
        matches!(&events[0],Event::Error{error,..}if error["message"]=="no such active session")
    );
}

#[test]
fn end_session_best_effort_error_and_pending_restart_never_leave_a_replacement_child() {
    for fails in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::new().unwrap();
        let mut input = start(root.path());
        input
            .agent
            .env
            .insert("FIXTURE_SESSION_CLOSE".into(), "1".into());
        if fails {
            input
                .agent
                .env
                .insert("FIXTURE_CLOSE_ERROR".into(), "1".into());
        }
        runtime.send(Command::Start(input.clone())).unwrap();
        ready(&runtime);
        prompt(&runtime, "pending-end", "stall");
        until(&runtime, |e| matches!(e, Event::TurnStarted { .. }));
        assert_eq!(
            restart(
                &runtime,
                input,
                SessionOptions::default(),
                RestartMode::AfterTurn
            )
            .unwrap()["status"],
            "pending"
        );
        runtime
            .send(Command::EndSession {
                local_id: "same-local".into(),
            })
            .unwrap();
        let events = until(&runtime, |e| matches!(e, Event::Exited { .. }));
        assert!(events.iter().any(|e|matches!(e,Event::Update{params,..}if params["openma_event"]["type"]=="session.terminated")));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e,Event::Response{method,..}if method=="session/restarted"))
        );
        let processes = rows(root.path(), "pids.jsonl");
        assert_eq!(processes.len(), 1);
        stopped(processes[0]["pid"].as_i64().unwrap() as i32);
        assert_eq!(sent_prompts(root.path()), vec!["stall"]);
    }
}

#[test]
fn end_session_host_canonical_cannot_be_spoofed_by_agent_params() {
    let root = tempfile::tempdir().unwrap();
    let store = SessionStore::open(root.path().join("sessions.db")).unwrap();
    store
        .upsert_session(&SessionInput {
            id: "same-local".into(),
            agent_id: "codex-acp".into(),
            cwd: root.path().display().to_string(),
            ..Default::default()
        })
        .unwrap();
    let runtime = Runtime::shared(root.path()).unwrap();
    let mut input = start(root.path());
    input
        .agent
        .env
        .insert("FIXTURE_SESSION_CLOSE".into(), "1".into());
    runtime
        .send(Command::StartConfigured {
            start: input,
            options: SessionOptions {
                agent_id: Some("codex-acp".into()),
                ..Default::default()
            },
        })
        .unwrap();
    ready(&runtime);
    prompt(&runtime, "safe-turn", "canonical-spoof");
    let events = until(&runtime, |e| matches!(e, Event::TurnComplete { .. }));
    let update = events
        .iter()
        .find_map(|e| match e {
            Event::Update { params, .. }
                if params["update"]["content"]["text"] == "Actual agent output survives." =>
            {
                Some(params)
            }
            _ => None,
        })
        .unwrap();
    assert_ne!(update["openma_event"]["event_id"], "forged-host-event");
    assert_ne!(update["openma_event"]["type"], "session.terminated");
    let history = store.load_history("same-local").unwrap();
    assert!(!history.iter().any(|e| {
        let v: Value = serde_json::from_str(&e.data).unwrap();
        v["event_id"] == "forged-host-event" || v["type"] == "session.terminated"
    }));
    assert!(
        history
            .iter()
            .any(|e| e.data.contains("Actual agent output survives."))
    );
    runtime
        .send(Command::EndSession {
            local_id: "same-local".into(),
        })
        .unwrap();
    until(&runtime, |e| matches!(e, Event::Exited { .. }));
    let closed = store
        .load_history("same-local")
        .unwrap()
        .into_iter()
        .filter_map(|e| serde_json::from_str::<Value>(&e.data).ok())
        .filter(|e| e["type"] == "session.terminated")
        .collect::<Vec<_>>();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0]["event_id"], "session-terminated:same-local");
    assert_eq!(closed[0]["data"]["reason"], "closed");
    runtime.sender().shutdown(Duration::from_secs(6)).unwrap();
}

#[test]
fn removal_waits_for_cancelled_prompt_before_dispose_and_never_drains_queue() {
    for ignores in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::new().unwrap();
        let mut input = start(root.path());
        if ignores {
            input
                .agent
                .env
                .insert("FIXTURE_IGNORE_CANCEL".into(), "1".into());
        } else {
            input
                .agent
                .env
                .insert("FIXTURE_CANCEL_DELAY_MS".into(), "200".into());
            input
                .agent
                .env
                .insert("FIXTURE_SESSION_CLOSE".into(), "1".into());
        }
        runtime.send(Command::Start(input)).unwrap();
        ready(&runtime);
        prompt(&runtime, "working", "stall");
        until(&runtime, |e| matches!(e, Event::TurnStarted { .. }));
        prompt(&runtime, "queued", "must not start");
        until(
            &runtime,
            |e| matches!(e,Event::QueueChanged{turn_ids,..}if turn_ids.len()==1),
        );
        let before = Instant::now();
        runtime
            .sender()
            .stop_for_removal("same-local")
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap();
        if ignores {
            assert!(before.elapsed() >= Duration::from_secs(3));
        } else {
            assert!(before.elapsed() >= Duration::from_millis(180));
        }
        let events = until(&runtime, |e| matches!(e, Event::Exited { .. }));
        if !ignores {
            assert!(events.iter().any(
                |e| matches!(e,Event::TurnComplete{result,..}if result["stopReason"]=="cancelled")
            ));
        }
        let wire = rows(root.path(), "wire.jsonl");
        let cancel = wire
            .iter()
            .position(|v| v["method"] == "session/cancel")
            .unwrap();
        if !ignores {
            assert!(
                cancel
                    < wire
                        .iter()
                        .position(|v| v["method"] == "session/close")
                        .unwrap()
            );
        }
        assert_eq!(sent_prompts(root.path()), vec!["stall"]);
        for row in rows(root.path(), "pids.jsonl") {
            stopped(row["pid"].as_i64().unwrap() as i32);
        }
    }
}
fn removal_repo(root: &Path) -> std::path::PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.name", "Removal Fixture"],
        &["config", "user.email", "fixture@example.invalid"],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    std::fs::write(repo.join("README.md"), "fixture\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-m", "fixture"]] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    repo
}
#[test]
fn sidebar_workspace_dirty_preflight_preserves_running_session_then_clean_removal_archives() {
    use backchat_core::{
        sidebar_removal, storage::ProjectInput, workspace_service::WorkspaceService,
    };
    let root = tempfile::tempdir().unwrap();
    let repo = removal_repo(root.path());
    let store = SessionStore::open(root.path().join("sessions.db")).unwrap();
    store
        .save_project(&ProjectInput {
            id: "p".into(),
            name: "Project".into(),
            source_folders: vec![repo.display().to_string()],
            ..Default::default()
        })
        .unwrap();
    let workspace = WorkspaceService::new(root.path().into())
        .create(&json!({"project_id":"p","name":"Removal"}))
        .unwrap();
    let wid = workspace["id"].as_str().unwrap();
    let resolved = WorkspaceService::new(root.path().into())
        .resolve(wid)
        .unwrap()
        .unwrap();
    let checkout =
        std::path::PathBuf::from(resolved["roots"][0]["effectivePath"].as_str().unwrap());
    store
        .upsert_session(&SessionInput {
            id: "same-local".into(),
            agent_id: "fixture".into(),
            cwd: checkout.display().to_string(),
            project_id: Some("p".into()),
            workspace_id: Some(wid.into()),
            ..Default::default()
        })
        .unwrap();
    let runtime = Runtime::shared(root.path()).unwrap();
    runtime.send(Command::Start(start(root.path()))).unwrap();
    ready(&runtime);
    prompt(&runtime, "work", "stall");
    until(&runtime, |e| matches!(e, Event::TurnStarted { .. }));
    std::fs::write(checkout.join("dirty.txt"), "keep me").unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let error = executor
        .block_on(sidebar_removal::remove_workspace(
            root.path(),
            runtime.sender(),
            wid,
        ))
        .unwrap_err();
    assert!(error.to_string().contains("uncommitted"));
    assert_eq!(status(&runtime).active_turn_ids, vec!["work"]);
    assert!(
        store
            .get_session("same-local")
            .unwrap()
            .unwrap()
            .archived_at
            .is_none()
    );
    assert!(
        !rows(root.path(), "wire.jsonl")
            .iter()
            .any(|v| v["method"] == "session/cancel")
    );
    std::fs::remove_file(checkout.join("dirty.txt")).unwrap();
    executor
        .block_on(sidebar_removal::remove_workspace(
            root.path(),
            runtime.sender(),
            wid,
        ))
        .unwrap();
    assert!(!checkout.exists());
    assert!(store.get_workspace(wid).unwrap().is_none());
    assert!(
        store
            .get_session("same-local")
            .unwrap()
            .unwrap()
            .archived_at
            .is_some()
    );
    assert!(!store.load_history("same-local").unwrap().is_empty());
    runtime.sender().shutdown(Duration::from_secs(6)).unwrap();
}
#[test]
fn sidebar_project_removal_preserves_dirty_physical_worktree_and_archived_history() {
    use backchat_core::{
        project_work::{ProjectWork, ProjectWorkOptions},
        sidebar_removal,
        storage::ProjectInput,
        workspace_service::WorkspaceService,
    };
    let root = tempfile::tempdir().unwrap();
    let repo = removal_repo(root.path());
    let store = SessionStore::open(root.path().join("sessions.db")).unwrap();
    store
        .save_project(&ProjectInput {
            id: "p".into(),
            name: "Project".into(),
            source_folders: vec![repo.display().to_string()],
            ..Default::default()
        })
        .unwrap();
    let workspace = WorkspaceService::new(root.path().into())
        .create(&json!({"project_id":"p","name":"Removal"}))
        .unwrap();
    let wid = workspace["id"].as_str().unwrap();
    let resolved = WorkspaceService::new(root.path().into())
        .resolve(wid)
        .unwrap()
        .unwrap();
    let checkout =
        std::path::PathBuf::from(resolved["roots"][0]["effectivePath"].as_str().unwrap());
    store
        .upsert_session(&SessionInput {
            id: "same-local".into(),
            agent_id: "fixture".into(),
            cwd: checkout.display().to_string(),
            workspace_id: Some(wid.into()),
            ..Default::default()
        })
        .unwrap();
    let runtime = Runtime::shared(root.path()).unwrap();
    runtime.send(Command::Start(start(root.path()))).unwrap();
    ready(&runtime);
    prompt(&runtime, "work", "stall");
    until(&runtime, |e| matches!(e, Event::TurnStarted { .. }));
    std::fs::write(checkout.join("dirty.txt"), "keep me").unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let project = ProjectWork::open(ProjectWorkOptions {
        root: root.path().into(),
        runtime: Some(runtime.sender()),
        account: None,
        detect_agents: None,
    })
    .unwrap();
    executor
        .block_on(sidebar_removal::remove_project(
            root.path(),
            runtime.sender(),
            project,
            "p",
        ))
        .unwrap();
    assert!(store.get_project("p").unwrap().is_none());
    assert_eq!(
        std::fs::read_to_string(checkout.join("dirty.txt")).unwrap(),
        "keep me"
    );
    assert!(
        store
            .get_session("same-local")
            .unwrap()
            .unwrap()
            .archived_at
            .is_some()
    );
    assert!(!store.load_history("same-local").unwrap().is_empty());
    assert!(store.get_workspace(wid).unwrap().is_some());
    runtime.sender().shutdown(Duration::from_secs(6)).unwrap();
}
