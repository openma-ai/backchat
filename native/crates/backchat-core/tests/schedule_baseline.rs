use anyhow::Result;
use backchat_core::schedules::*;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
#[test]
fn original_schedule_trigger_oracle() -> Result<()> {
    let data: Value = serde_json::from_str(include_str!("fixtures/schedule-oracle.json"))?;
    let mut errors = vec![];
    for (index, f) in data["fixtures"].as_array().unwrap().iter().enumerate() {
        let trigger = serde_json::from_value(f["trigger"].clone())?;
        let actual =
            next_schedule_run(&trigger, f["after"].as_i64().unwrap(), f["anchor"].as_i64());
        if f.get("error").is_some() {
            if actual.is_ok() {
                errors.push(format!(
                    "{index}: expected error, got {actual:?}: {}",
                    f["trigger"]
                ));
            }
        } else if !actual.as_ref().is_ok_and(|v| json!(v) == f["result"]) {
            errors.push(format!(
                "{index}: expected {}, got {actual:?}: {}",
                f["result"], f["trigger"]
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "{} mismatches:\n{}",
        errors.len(),
        errors.join("\n")
    );
    Ok(())
}
fn input() -> CreateScheduleInput {
    CreateScheduleInput {
        name: " Reminder ".into(),
        prompt: " check ".into(),
        trigger: ScheduleTrigger::Interval { every_ms: 60000 },
        target: "current_task".into(),
        source_session_id: "task".into(),
        agent_id: "codex-acp".into(),
        cwd: "/project".into(),
        notification_policy: None,
    }
}
#[test]
fn atomic_claim_pause_ownership_run_history_and_cascade() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let time = Arc::new(AtomicI64::new(1793928000000));
    let clock = time.clone();
    let mut store = ScheduleStore::open_with_clock(
        dir.path().join("schedules.db"),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    )?;
    let s = store.create(&input())?;
    assert_eq!(s.name, "Reminder");
    assert_eq!(s.next_run_at, Some(1793928060000));
    assert!(store.begin_run(&s.id, Some(1793928059999))?.is_none());
    let run = store.begin_run(&s.id, Some(1793928060000))?.unwrap();
    assert!(store.begin_run(&s.id, Some(1793928060000))?.is_none());
    assert_eq!(run.schedule.next_run_at, Some(1793928120000));
    time.store(1793928065000, Ordering::SeqCst);
    store.finish_run(&run.run.id, "succeeded", Some("task"), None)?;
    store.finish_run(&run.run.id, "failed", None, Some("late error"))?;
    assert_eq!(store.list_runs(&s.id)?[0].status, "succeeded");
    let paused = store.update_owned(
        "task",
        &UpdateScheduleInput {
            id: s.id.clone(),
            status: Some("paused".into()),
            ..Default::default()
        },
    )?;
    assert_eq!(paused.next_run_at, None);
    assert!(store.delete_owned("other", &s.id).is_err());
    store.delete_by_source_session("task")?;
    assert!(store.list()?.is_empty());
    assert!(store.list_runs(&s.id)?.is_empty());
    Ok(())
}
#[tokio::test]
async fn engine_records_real_success_and_failure_and_notification_policy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store =
        ScheduleStore::open_with_clock(dir.path().join("schedules.db"), Arc::new(|| 100000))?;
    let mut a = input();
    a.trigger = ScheduleTrigger::Interval { every_ms: 1000 };
    let one = store.create(&a)?;
    a.name = "Fail".into();
    a.notification_policy = Some("failures".into());
    let two = store.create(&a)?;
    let engine = ScheduleEngine::new(store);
    let seen = std::sync::Mutex::new(vec![]);
    engine
        .run_due(
            101000,
            |s| async move {
                if s.name == "Fail" {
                    anyhow::bail!("actual error");
                }
                Ok("real-session".into())
            },
            |n| seen.lock().unwrap().push(n),
        )
        .await?;
    assert_eq!(seen.lock().unwrap().len(), 2);
    let store = engine.store.lock().unwrap();
    assert_eq!(
        store.list_runs(&one.id)?[0].session_id.as_deref(),
        Some("real-session")
    );
    assert_eq!(
        store.list_runs(&two.id)?[0].error.as_deref(),
        Some("actual error")
    );
    Ok(())
}
fn map_ids(v: Value, map: &std::collections::HashMap<String, String>) -> Value {
    match v {
        Value::String(s) => json!(map.get(&s).unwrap_or(&s)),
        Value::Array(a) => json!(a.into_iter().map(|v| map_ids(v, map)).collect::<Vec<_>>()),
        Value::Object(o) => {
            Value::Object(o.into_iter().map(|(k, v)| (k, map_ids(v, map))).collect())
        }
        v => v,
    }
}
#[test]
fn original_schedule_store_oracle() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/schedule-store-oracle.json"))?;
    let dir = tempfile::tempdir()?;
    let at = Arc::new(AtomicI64::new(0));
    let clock = at.clone();
    let mut store = ScheduleStore::open_with_clock(
        dir.path().join("schedules.db"),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    )?;
    let mut to_native = std::collections::HashMap::new();
    let mut to_original = std::collections::HashMap::new();
    for (index, step) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        at.store(step["at"].as_i64().unwrap(), Ordering::SeqCst);
        let method = step["method"].as_str().unwrap();
        let args = map_ids(step["args"].clone(), &to_native);
        let s = |i: usize| args[i].as_str().unwrap();
        let actual: Result<Value> = (|| {
            Ok(match method {
                "create" => json!(store.create(&serde_json::from_value(args[0].clone())?)?),
                "list" => json!(store.list()?),
                "get" => json!(store.get(s(0))?),
                "due" => json!(store.due(args[0].as_i64())?),
                "update" => json!(store.update(&serde_json::from_value(args[0].clone())?)?),
                "beginRun" => json!(store.begin_run(s(0), args[1].as_i64())?),
                "finishRun" => {
                    let result = &args[1];
                    store.finish_run(
                        s(0),
                        result["status"].as_str().unwrap(),
                        result["sessionId"].as_str(),
                        result["error"].as_str(),
                    )?;
                    Value::Null
                }
                "listRuns" => json!(store.list_runs(s(0))?),
                "delete" => {
                    store.delete(s(0))?;
                    Value::Null
                }
                "deleteBySourceSession" => {
                    store.delete_by_source_session(s(0))?;
                    Value::Null
                }
                _ => panic!("unsupported method {method}"),
            })
        })();
        if let Some(error) = step.get("error") {
            assert_eq!(
                actual.unwrap_err().to_string(),
                error.as_str().unwrap(),
                "error at step {index} {method}"
            );
            continue;
        }
        let actual = actual?;
        let expected = &step["result"];
        for pointer in if method == "create" {
            vec!["/id"]
        } else if method == "beginRun" {
            vec!["/run/id"]
        } else {
            vec![]
        } {
            if let (Some(a), Some(b)) = (
                actual.pointer(pointer).and_then(Value::as_str),
                expected.pointer(pointer).and_then(Value::as_str),
            ) {
                to_native.insert(b.to_owned(), a.to_owned());
                to_original.insert(a.to_owned(), b.to_owned());
            }
        }
        assert_eq!(
            map_ids(actual, &to_original),
            *expected,
            "store step {index} {method}"
        );
    }
    Ok(())
}
