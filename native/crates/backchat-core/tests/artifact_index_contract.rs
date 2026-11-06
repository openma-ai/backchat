use anyhow::Result;
use backchat_core::{
    session_artifacts::ArtifactIndex,
    storage::{SessionInput, SessionStore},
};
use serde_json::{Value, json};
#[test]
fn original_event_sequence_artifacts_survive_restart_and_preserve_tabs() -> Result<()> {
    let groups: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/artifact-index-oracle.json"))?;
    for group in groups {
        let dir = tempfile::tempdir()?;
        let store = SessionStore::open(dir.path().join("sessions.db"))?;
        store.upsert_session(&SessionInput {
            id: "s".into(),
            agent_id: group["agent"].as_str().unwrap().into(),
            cwd: dir.path().display().to_string(),
            ..Default::default()
        })?;
        store.save_side_workspace("s",&json!({"version":1,"tabs":[{"type":"file","payload":"/tmp"}],"artifacts":{"files":[],"services":[],"sources":[]},"custom":{"preserve":true}}).to_string())?;
        let mut index = ArtifactIndex::default();
        for step in group["steps"].as_array().unwrap() {
            store.append_event("s", "openma_event", &step["event"])?;
            let result = index.ingest(&store, "s", &step["event"])?;
            assert_eq!(
                result, step["expected"],
                "{} {}",
                group["agent"], step["event"]
            );
            assert_eq!(index.ingest(&store, "s", &step["event"])?, result);
            let mut restart = ArtifactIndex::default();
            assert_eq!(restart.ingest(&store, "s", &step["event"])?, result);
        }
        let state: Value = serde_json::from_str(&store.list_side_workspaces()?[0].state_json)?;
        assert_eq!(state["tabs"], json!([{"type":"file","payload":"/tmp"}]));
        assert_eq!(state["custom"], json!({"preserve":true}));
    }
    Ok(())
}
#[test]
fn simultaneous_artifact_merges_preserve_both_sources() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sessions.db");
    let store = SessionStore::open(&path)?;
    let mut handles = vec![];
    for i in 0..8 {
        let path = path.clone();
        handles.push(std::thread::spawn(move || -> Result<()> {
            let store = SessionStore::open(path)?;
            store.merge_workspace_artifacts(
                "s",
                &json!({"sources":[{"kind":"web","uri":format!("https://example.com/{i}")}]}),
            )?;
            Ok(())
        }));
    }
    for h in handles {
        h.join().unwrap()?;
    }
    assert_eq!(
        store.workspace_artifacts("s")?["sources"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    Ok(())
}
#[test]
fn simultaneous_view_fields_and_artifacts_do_not_overwrite_each_other() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sessions.db");
    let store = SessionStore::open(&path)?;
    store.save_side_workspace(
        "s",
        &json!({"version":1,"tabs":[],"custom":{"unchanged":true}}).to_string(),
    )?;
    let mut jobs = vec![];
    for i in 0..8 {
        let path = path.clone();
        jobs.push(std::thread::spawn(move||->Result<()>{let s=SessionStore::open(path)?;for j in 0..10{s.merge_workspace_artifacts("s",&json!({"files":[format!("/task/{i}-{j}")]}))?;s.merge_side_workspace("s",&json!({format!("view-{i}"):j,"tabs":[{"id":format!("tab-{i}"),"type":"file"}]}))?;}Ok(())}));
    }
    for j in jobs {
        j.join().unwrap()?;
    }
    let v: Value = serde_json::from_str(&store.list_side_workspaces()?[0].state_json)?;
    assert_eq!(v["custom"], json!({"unchanged":true}));
    assert_eq!(v["artifacts"]["files"].as_array().unwrap().len(), 50);
    for i in 0..8 {
        assert_eq!(v[format!("view-{i}")], 9)
    }
    assert_eq!(v["tabs"].as_array().unwrap().len(), 1);
    Ok(())
}
