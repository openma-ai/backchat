use anyhow::Result;
use backchat_core::openma_store::*;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
#[test]
fn original_openma_store_and_identity_oracle() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/openma-store-oracle.json"))?;
    for f in fixture["identities"].as_array().unwrap() {
        let scope: OpenmaScope = serde_json::from_value(f["scope"].clone())?;
        assert_eq!(scope_key(&scope), f["key"]);
        assert_eq!(desktop_task_id(&scope, "remote"), f["id"]);
        assert_eq!(runner_session_id(&scope, "remote"), f["runner"]);
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("tasks.db");
    let at = Arc::new(AtomicI64::new(0));
    let clock = at.clone();
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(move || clock.load(Ordering::SeqCst));
    let mut store = OpenmaTaskStore::open_with_clock(&path, clock.clone())?;
    for (index, step) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        at.store(step["at"].as_i64().unwrap(), Ordering::SeqCst);
        let method = step["method"].as_str().unwrap();
        let a = &step["args"];
        let s = |i: usize| a[i].as_str().unwrap();
        let result: Result<Value> = (|| {
            Ok(match method {
                "save" => {
                    store.save(&a[0])?;
                    Value::Null
                }
                "get" => json!(store.get(s(0))?),
                "list" => json!(store.list(&serde_json::from_value(a[0].clone())?)?),
                "setPreferences" => {
                    store.set_preferences(
                        s(0),
                        &serde_json::from_value(a[1].clone())?,
                        a.get(2).and_then(Value::as_i64),
                    )?;
                    Value::Null
                }
                "append" => json!(store.append(s(0), &a[1])?),
                "events" => json!(store.events(s(0))?),
                "search" => json!(store.search(
                    &serde_json::from_value(a[0].clone())?,
                    s(1),
                    a[2].as_i64().unwrap()
                )?),
                "beginOperation" => json!(store.begin_operation(s(0), s(1), &a[2])?),
                "operations" => json!(store.operations(s(0))?),
                "reorderOperations" => {
                    store.reorder_operations(
                        s(0),
                        &serde_json::from_value::<Vec<String>>(a[1].clone())?,
                        a.get(2).and_then(Value::as_i64),
                    )?;
                    Value::Null
                }
                "replaceOperation" => {
                    store.replace_operation(s(0), s(1), &a[2])?;
                    Value::Null
                }
                "settleOperation" => {
                    store.settle_operation(s(0), s(1), s(2))?;
                    Value::Null
                }
                "rejectOperation" => {
                    store.reject_operation(s(0), s(1))?;
                    Value::Null
                }
                "removeOperation" => {
                    store.remove_operation(s(0), s(1))?;
                    Value::Null
                }
                "reopen" => {
                    store = OpenmaTaskStore::open_with_clock(&path, clock.clone())?;
                    Value::Null
                }
                _ => panic!("{method}"),
            })
        })();
        if let Some(error) = step.get("error") {
            assert_eq!(
                result.unwrap_err().to_string(),
                error.as_str().unwrap(),
                "action {index} {method}"
            );
        } else {
            assert_eq!(result?, step["result"], "action {index} {method}");
        }
    }
    Ok(())
}
