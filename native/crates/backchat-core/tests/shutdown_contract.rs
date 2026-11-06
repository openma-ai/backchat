#![cfg(feature = "test-fixtures")]
use backchat_core::{
    acp::AgentCommand,
    runtime::{Command, Event, Runtime, StartSession},
    storage::SessionStore,
};
use serde_json::json;
use std::{collections::BTreeMap, time::Duration};
#[test]
fn shared_runtime_shutdown_stops_background_processes_and_flushes_canonical_history() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::shared(root.path()).unwrap();
    let sender = runtime.sender();
    let session = format!("quit-{}", uuid::Uuid::new_v4());
    assert!(!sender.has_local_processes());
    let store = SessionStore::open(root.path().join("sessions.db")).unwrap();
    store
        .upsert_session(&backchat_core::storage::SessionInput {
            id: session.clone(),
            agent_id: "fixture".into(),
            cwd: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        })
        .unwrap();
    runtime
        .send(Command::Start(StartSession {
            local_id: session.clone(),
            agent: AgentCommand {
                program: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
                args: vec![],
                env: BTreeMap::new(),
            },
            cwd: root.path().into(),
            acp_session_id: None,
            mcp_servers: vec![],
        }))
        .unwrap();
    loop {
        if matches!(
            runtime.recv_timeout(Duration::from_secs(8)).unwrap(),
            Event::SessionReady { .. }
        ) {
            break;
        }
    }
    assert!(sender.has_local_processes());
    runtime
        .send(Command::Prompt {
            local_id: session.clone(),
            turn_id: "background".into(),
            prompt: vec![json!({"type":"text","text":"background-terminal"})],
        })
        .unwrap();
    loop {
        if matches!(
            runtime.recv_timeout(Duration::from_secs(8)).unwrap(),
            Event::TurnComplete { .. }
        ) {
            break;
        }
    }
    assert_eq!(
        backchat_core::background_process::list(Some(&session)).len(),
        1
    );
    runtime
        .remember_prompt(
            &session,
            "active",
            json!({"text":"退出前中文🦀","prompt_text":"退出前中文🦀"}),
        )
        .unwrap();
    runtime
        .send(Command::Prompt {
            local_id: session.clone(),
            turn_id: "active".into(),
            prompt: vec![json!({"type":"text","text":"stall"})],
        })
        .unwrap();
    loop {
        if matches!(runtime.recv_timeout(Duration::from_secs(8)).unwrap(),Event::TurnStarted{turn_id,..}if turn_id=="active")
        {
            break;
        }
    }
    sender.shutdown(Duration::from_secs(8)).unwrap();
    assert!(!sender.has_local_processes());
    assert!(backchat_core::background_process::list(Some(&session)).is_empty());
    let store = SessionStore::open(root.path().join("sessions.db")).unwrap();
    let history = store.load_history(&session).unwrap();
    assert!(
        history.iter().any(|row| {
            let data: serde_json::Value = serde_json::from_str(&row.data).unwrap();
            row.r#type == "openma_event"
                && data["type"] == "user.message"
                && data["turn_id"] == "active"
        }),
        "{history:#?}"
    );
    let again = Runtime::shared(root.path()).unwrap();
    assert!(!again.sender().has_local_processes());
    again.sender().shutdown(Duration::from_secs(8)).unwrap();
}

#[cfg(unix)]
fn wait_pid(path: &std::path::Path) -> i32 {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(pid) = text.trim().parse() {
                return pid;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "missing PID {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[cfg(unix)]
fn assert_dead(pid: i32) {
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "owned process {pid} survived shutdown"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[cfg(unix)]
#[test]
fn shutdown_kills_term_ignoring_terminal_descendants_and_preserves_unrelated_process() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::shared(root.path()).unwrap();
    let sender = runtime.sender();
    let mut sentinel = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    runtime
        .send(Command::Start(StartSession {
            local_id: "tree".into(),
            agent: AgentCommand {
                program: env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),
                args: vec![],
                env: BTreeMap::new(),
            },
            cwd: root.path().into(),
            acp_session_id: None,
            mcp_servers: vec![],
        }))
        .unwrap();
    loop {
        if matches!(
            runtime.recv_timeout(Duration::from_secs(8)).unwrap(),
            Event::SessionReady { .. }
        ) {
            break;
        }
    }
    runtime
        .send(Command::Prompt {
            local_id: "tree".into(),
            turn_id: "tree-turn".into(),
            prompt: vec![json!({"type":"text","text":"shutdown-process-tree"})],
        })
        .unwrap();
    let parent = wait_pid(&root.path().join("process-parent.pid"));
    let child = wait_pid(&root.path().join("process-child.pid"));
    assert_ne!(parent, child);
    assert_eq!(unsafe { libc::getpgid(parent) }, parent);
    assert_eq!(unsafe { libc::getpgid(child) }, parent);
    unsafe {
        libc::kill(-parent, libc::SIGTERM);
    }
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(unsafe { libc::kill(parent, 0) }, 0);
    assert_eq!(unsafe { libc::kill(child, 0) }, 0);
    sender.shutdown(Duration::from_secs(8)).unwrap();
    assert_dead(parent);
    assert_dead(child);
    assert_ne!(unsafe { libc::kill(-parent, 0) }, 0);
    assert!(sentinel.try_wait().unwrap().is_none());
    sentinel.kill().unwrap();
    let _ = sentinel.wait();
}
#[cfg(unix)]
#[test]
fn interactive_pty_drop_kills_shell_and_descendant_without_touching_unrelated_process() {
    let root = tempfile::tempdir().unwrap();
    let mut sentinel = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let terminal=backchat_core::terminal::Terminal::spawn_command("/bin/sh",&["-c".into(),"trap '' TERM HUP; echo $$ > process-parent.pid; /bin/sh -c 'trap : TERM HUP; echo $$ > process-child.pid; while :; do sleep 1; done' & wait".into()],root.path(),80,24).unwrap();
    let parent = wait_pid(&root.path().join("process-parent.pid"));
    let child = wait_pid(&root.path().join("process-child.pid"));
    drop(terminal);
    assert_dead(parent);
    assert_dead(child);
    assert_ne!(unsafe { libc::kill(-parent, 0) }, 0);
    assert!(sentinel.try_wait().unwrap().is_none());
    sentinel.kill().unwrap();
    let _ = sentinel.wait();
}
