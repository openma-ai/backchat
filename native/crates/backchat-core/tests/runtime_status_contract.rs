#![cfg(feature = "test-fixtures")]
use backchat_core::{acp::AgentCommand,runtime::{Command,Event,Runtime,StartSession,RuntimeStatus}};
use serde_json::json;
use std::{collections::BTreeMap,time::Duration};

fn until(runtime:&Runtime, predicate: impl Fn(&Event)->bool) {
    let end=std::time::Instant::now()+Duration::from_secs(8);
    loop {
        let event=runtime.recv_timeout(end.saturating_duration_since(std::time::Instant::now())).unwrap();
        if predicate(&event) {break;}
    }
}
#[test]
fn correlated_history_status_distinguishes_absent_surviving_and_new_prompts() {
    let root=tempfile::tempdir().unwrap();
    let runtime=Runtime::shared(root.path()).unwrap();
    let sender=runtime.sender();
    let status=|id:&str|sender.inspect_status(id).unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
    assert_eq!(status("missing"),RuntimeStatus::default());
    assert!(!sender.has_local_processes(),"Inspecting history must not start an agent");
    runtime.send(Command::Start(StartSession{
        local_id:"s".into(),agent:AgentCommand{program:env!("CARGO_BIN_EXE_backchat-acp-fixture").into(),args:vec![],env:BTreeMap::new()},
        cwd:root.path().into(),acp_session_id:None,mcp_servers:vec![],
    })).unwrap();
    until(&runtime,|e|matches!(e,Event::SessionReady{..}));
    assert!(status("s").ready);
    assert!(status("s").active_turn_ids.is_empty());
    // An older unrelated broadcast is deliberately pending while the new prompt
    // starts. The dedicated reply must reflect the actor after that prompt.
    runtime.send(Command::Snapshot{local_id:"s".into()}).unwrap();
    runtime.send(Command::Prompt{local_id:"s".into(),turn_id:"live".into(),prompt:vec![json!({"type":"text","text":"stall"})]}).unwrap();
    until(&runtime,|e|matches!(e,Event::TurnStarted{turn_id,..}if turn_id=="live"));
    let pending=sender.inspect_status("s").unwrap();
    let unrelated=sender.inspect_status("missing").unwrap();
    assert!(unrelated.recv_timeout(Duration::from_secs(8)).unwrap().active_turn_ids.is_empty());
    assert_eq!(pending.recv_timeout(Duration::from_secs(8)).unwrap().active_turn_ids,vec!["live"]);
    // Another window attaching to the same root observes the surviving process.
    let other=Runtime::shared(root.path()).unwrap();
    assert_eq!(other.sender().inspect_status("s").unwrap().recv_timeout(Duration::from_secs(8)).unwrap().active_turn_ids,vec!["live"]);
    runtime.send(Command::Cancel{local_id:"s".into()}).unwrap();
    until(&runtime,|e|matches!(e,Event::TurnComplete{turn_id,..}if turn_id=="live"));
    assert!(status("s").active_turn_ids.is_empty());
    sender.shutdown(Duration::from_secs(8)).unwrap();
    assert!(sender.inspect_status("s").is_err(),"A stopped host is unknown, never an authoritative empty response");
}
