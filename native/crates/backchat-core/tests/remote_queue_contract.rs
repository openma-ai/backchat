use anyhow::Result;
use backchat_core::{
    openma_account::OpenmaAccount,
    openma_projection::project_openma_task,
    openma_store::OpenmaTaskStore,
    openma_tasks::{OpenmaTasks, TaskOptions},
};
use serde_json::Value;
use std::sync::Arc;
#[tokio::test]
async fn original_cursor_queue_edit_reorder_clear_and_delivery_states() -> Result<()> {
    let f: Value = serde_json::from_str(include_str!("fixtures/remote-queue-oracle.json"))?;
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("account.json"),
        serde_json::to_vec(&f["credentials"])?,
    )?;
    let account = Arc::new(OpenmaAccount::open(dir.path())?);
    let now = f["now"].as_i64().unwrap();
    let tasks = OpenmaTasks::open_with_options(
        dir.path(),
        account,
        tokio::runtime::Handle::current(),
        TaskOptions {
            clock: Arc::new(move || now),
            ..Default::default()
        },
    )?;
    let store =
        OpenmaTaskStore::open_with_clock(dir.path().join("tasks.db"), Arc::new(move || now))?;
    store.save(&f["task"])?;
    let id = f["task"]["id"].as_str().unwrap();
    for op in f["seeds"].as_array().unwrap() {
        let key = op["id"].as_str().unwrap();
        store.begin_operation(id, key, &op["event"])?;
        let state = op["state"].as_str().unwrap();
        if state != "pending" {
            store.settle_operation(id, key, state)?;
        }
    }
    for (i, step) in f["steps"].as_array().unwrap().iter().enumerate() {
        let a = &step["args"];
        let result = if step["method"] == "send" {
            tasks
                .send(
                    a[0].as_str().unwrap(),
                    a[1].as_str().unwrap(),
                    a[2].as_str().unwrap(),
                )
                .await
        } else {
            tasks.update_prompt_queue(&a[0])
        };
        if let Some(error) = step["error"].as_str() {
            assert_eq!(result.unwrap_err().to_string(), error, "action {i}");
        } else {
            result?;
        }
        let snapshot = tasks.snapshot(id)?;
        assert_eq!(
            snapshot["operations"], step["operations"],
            "operation action {i}"
        );
        let projection = project_openma_task(&snapshot)?;
        assert_eq!(
            projection["row"]["queuedPrompts"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            step["queue"].as_array().unwrap().clone(),
            "queue action {i}"
        );
    }
    tasks.close();
    Ok(())
}
