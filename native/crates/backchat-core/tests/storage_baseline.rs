use anyhow::Result;
use backchat_core::storage::*;
use serde_json::{Value, json};
fn clean(v: Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.into_iter().map(clean).collect()),
        Value::Object(o) => Value::Object(
            o.into_iter()
                .map(|(k, x)| {
                    let x = if [
                        "created_at",
                        "last_used_at",
                        "updated_at",
                        "archived_at",
                        "ts",
                    ]
                    .contains(&k.as_str())
                        && x.is_number()
                    {
                        json!(0)
                    } else if k == "data" && x.is_string() {
                        clean(serde_json::from_str(x.as_str().unwrap()).unwrap())
                    } else {
                        clean(x)
                    };
                    (k, x)
                })
                .collect(),
        ),
        v => v,
    }
}
#[test]
fn original_sql_store_oracle() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let store = SessionStore::open_with_clock(
        temp.path().join("sessions.db"),
        std::sync::Arc::new(|| 1793928000000),
    )?;
    let fixture: Value = serde_json::from_str(include_str!("fixtures/storage-oracle.json"))?;
    for (index, step) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        let method = step["method"].as_str().unwrap();
        let args = step["args"].as_array().unwrap();
        let s = |i: usize| args[i].as_str().unwrap();
        let actual = match method {
            "upsertSession" => {
                store.upsert_session(&serde_json::from_value(args[0].clone())?)?;
                Value::Null
            }
            "getSession" => json!(store.get_session(s(0))?),
            "renameSession" => {
                store.rename_session(s(0), s(1))?;
                Value::Null
            }
            "setSessionTitle" => {
                store.set_session_title(s(0), s(1))?;
                Value::Null
            }
            "setSessionTitleIfEmpty" => json!(store.set_session_title_if_empty(s(0), s(1))?),
            "pinSession" => {
                store.pin_session(s(0), args.get(1).and_then(Value::as_i64))?;
                Value::Null
            }
            "unpinSession" => {
                store.unpin_session(s(0))?;
                Value::Null
            }
            "archiveSession" => {
                store.archive_session(s(0))?;
                Value::Null
            }
            "unarchiveSession" => {
                store.unarchive_session(s(0))?;
                Value::Null
            }
            "deleteSession" => {
                store.delete_session(s(0))?;
                Value::Null
            }
            "listSessionsForSidebar" => json!(store.list_sessions_for_sidebar()?),
            "listArchivedSessions" => json!(store.list_archived_sessions()?),
            "listProjects" => json!(store.list_projects()?),
            "listWorkspaces" => json!(store.list_workspaces(args.first().and_then(Value::as_str))?),
            "saveProject" => json!(store.save_project(&serde_json::from_value(args[0].clone())?)?),
            "saveWorkspace" => {
                let mut w = args[0].clone();
                w["created_at"] = json!(0);
                w["updated_at"] = json!(0);
                json!(store.save_workspace(&serde_json::from_value(w)?)?)
            }
            "listSessionsForProjectRemoval" => json!(store.list_sessions_for_project_removal(
                s(0),
                &serde_json::from_value::<Vec<String>>(args[1].clone())?
            )?),
            "countSessionsForWorkspace" => json!(store.count_sessions_for_workspace(s(0))?),
            "saveSideWorkspace" => {
                store.save_side_workspace(
                    args[0]["task_id"].as_str().unwrap(),
                    args[0]["state_json"].as_str().unwrap(),
                )?;
                Value::Null
            }
            "listSideWorkspaces" => json!(store.list_side_workspaces()?),
            "savePairGroup" => {
                let v = &args[0];
                let members = v["members"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| SessionInput {
                        id: m["id"].as_str().unwrap().into(),
                        agent_id: m["agent_id"].as_str().unwrap().into(),
                        cwd: m["cwd"].as_str().unwrap_or("").into(),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>();
                store.save_pair_group(
                    v["id"].as_str().unwrap(),
                    v["title"].as_str().unwrap_or(""),
                    v["workspace_cwd"].as_str().unwrap_or(""),
                    &members,
                )?;
                Value::Null
            }
            "listPairGroups" => json!(store.list_pair_groups()?),
            "deleteWorkspace" => {
                store.delete_workspace(s(0))?;
                Value::Null
            }
            "deleteProject" => {
                store.delete_project(s(0))?;
                Value::Null
            }
            "appendEvent" => {
                store.append_event(s(0), s(1), &args[2])?;
                Value::Null
            }
            "appendEventsTx" => {
                let rows = args[1]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| (v["type"].as_str().unwrap().to_owned(), v["data"].clone()))
                    .collect::<Vec<_>>();
                store.append_events_tx(s(0), &rows)?;
                Value::Null
            }
            "loadHistory" => json!(store.load_history(s(0))?),
            "loadHistoryPage" => {
                json!(store.load_history_page(s(0), &serde_json::from_value(args[1].clone())?)?)
            }
            "latestOpenMAEventSequence" => json!(store.latest_openma_event_sequence(s(0))?),
            "searchMessages" => {
                json!(store.search_messages(s(0), args[1].as_u64().unwrap() as usize)?)
            }
            _ => panic!("unhandled oracle operation {method}"),
        };
        assert_eq!(
            clean(actual),
            step["result"],
            "original store parity at step {index}: {method}"
        );
    }
    Ok(())
}
#[test]
fn files_rebuild_and_delete_are_compatible() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("sessions.db");
    {
        let s = SessionStore::open(&path)?;
        s.upsert_session(&SessionInput {
            id: "parent".into(),
            agent_id: "codex-acp".into(),
            cwd: "/original".into(),
            ..Default::default()
        })?;
        s.rename_session("parent", "Preserved 🦀 title")?;
        s.upsert_session(&SessionInput {
            id: "child".into(),
            agent_id: "claude-acp".into(),
            cwd: "/child".into(),
            parent_session_id: Some("parent".into()),
            fork_kind: Some("message".into()),
            additional_directories: Some(vec![]),
            ..Default::default()
        })?;
        s.append_event("child", "user_prompt", &json!({"text":"Hello"}))?;
        s.append_event("child","openma_event",&json!({"schema_version":"oma.event.v1","event_id":"id","seq":7,"type":"agent.message","data":{"text":"Answer"}}))?;
    }
    std::fs::remove_file(&path)?;
    {
        let s = SessionStore::open(&path)?;
        assert_eq!(s.rebuild_result.sessions_imported, 2);
        assert_eq!(s.rebuild_result.events_imported, 2);
        assert_eq!(
            s.get_session("parent")?.unwrap().title,
            "Preserved 🦀 title"
        );
        let child = s.get_session("child")?.unwrap();
        assert_eq!(child.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(child.additional_directories, Some(vec![]));
        assert_eq!(s.latest_openma_event_sequence("child")?, 7);
        s.delete_session("child")?;
    }
    std::fs::remove_file(&path)?;
    let s = SessionStore::open(&path)?;
    assert!(s.get_session("child")?.is_none());
    Ok(())
}
#[test]
fn duplicate_legacy_index_keeps_rows_and_deduplicates_new_appends() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("sessions.db");
    {
        let s = SessionStore::open(&path)?;
        s.upsert_session(&SessionInput {
            id: "s".into(),
            agent_id: "a".into(),
            cwd: "/p".into(),
            ..Default::default()
        })?;
    }
    {
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch("DROP INDEX events_openma_event_id_idx; INSERT INTO events(session_id,type,data,ts) VALUES('s','openma_event','{\"event_id\":\"dup\",\"schema\":\"oma.event.v1\",\"seq\":4}',1); INSERT INTO events(session_id,type,data,ts) SELECT session_id,type,data,ts FROM events;")?;
    }
    let s = SessionStore::open(&path)?;
    assert_eq!(s.event_index_status().dedupe, "fallback");
    assert_eq!(s.event_index_status().duplicates, 1);
    assert_eq!(s.load_history("s")?.len(), 2);
    assert!(!s.append_event("s", "openma_event", &json!({"event_id":"dup"}))?);
    assert_eq!(s.latest_openma_event_sequence("s")?, 4);
    let plans = s.explain_event_query_plans()?;
    assert!(plans.to_string().contains("events_openma_event_id_idx"));
    assert!(plans.to_string().contains("events_openma_seq_idx"));
    Ok(())
}
#[test]
fn external_coordinator_commands_are_idempotent_and_removal_is_scoped() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let s = SessionStore::open(temp.path().join("sessions.db"))?;
    let (c, new) = s.ensure_external_coordinator("p", "  coordinator  ")?;
    assert!(new);
    assert!(!s.ensure_external_coordinator("p", "coordinator")?.1);
    s.upsert_session(&SessionInput {
        id: "s".into(),
        agent_id: "a".into(),
        cwd: "/p".into(),
        project_id: Some("p".into()),
        ..Default::default()
    })?;
    s.set_session_external_client("s", "coordinator")?;
    let task = s.insert_external_task("p", &c, "command", "delegate", "work", Some("s"))?;
    assert_eq!(
        task.id,
        s.insert_external_task("p", &c, "command", "delegate", "retry", None)?
            .id
    );
    s.append_external_task_note(&task.id, "steer", "note")?;
    assert_eq!(s.list_external_task_notes(&task.id)?.len(), 1);
    let removed = s.remove_external_coordinator(&c.id, true)?;
    assert_eq!(removed["sessions_deleted"], json!(["s"]));
    assert_eq!(removed["tasks_deleted"], 1);
    assert!(s.get_session("s")?.is_none());
    Ok(())
}
