#![cfg(feature = "test-fixtures")]
use backchat_core::{
    agents::AgentInfo,
    project_work::{ProjectWork, ProjectWorkOptions, coordinator_config},
    runtime::Runtime,
    storage::{ProjectInput, SessionStore},
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
fn setup(root: &std::path::Path, runtime: &Runtime) -> Arc<ProjectWork> {
    let sessions = SessionStore::open(root.join("sessions.db")).unwrap();
    sessions
        .save_project(&ProjectInput {
            id: "p".into(),
            name: "Research".into(),
            source_folders: vec![],
            primary_folder: None,
        })
        .unwrap();
    ProjectWork::open(ProjectWorkOptions {
        root: root.into(),
        runtime: Some(runtime.sender()),
        account: None,
        detect_agents: Some(Arc::new(|| {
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
        })),
    })
    .unwrap()
}
async fn drain(service: &Arc<ProjectWork>) {
    tokio::time::timeout(Duration::from_secs(10), service.drain())
        .await
        .unwrap()
        .unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_worker_results_and_commands_survive_reopen_without_replay() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let service = setup(root.path(), &runtime);
    assert!(
        service
            .submit_local(
                json!({"projectId":"p","commandId":"unconfigured","type":"message","text":"Hello"})
            )
            .unwrap_err()
            .to_string()
            .contains("Configure")
    );
    let mut config = coordinator_config("p", None);
    config["coordinatorAgent"] = json!("fixture");
    config["resources"] = json!([{"id":"brief","name":"Brief","text":"Read me"}]);
    config["instructions"] = json!("Cite sources");
    service.save_local(config).unwrap();
    assert_eq!(
        service.config("p").unwrap().unwrap()["workerAgent"],
        "fixture"
    );
    let first = json!({"projectId":"p","commandId":"first","type":"message","text":"Start","configOverrides":{"model":"two"}});
    service.submit(first.clone()).await.unwrap();
    drain(&service).await;
    let mut view = service.local_view("p").unwrap();
    assert_eq!(view["pending"], 0, "{view}");
    assert_eq!(view["facts"]["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(view["facts"]["turns"][0]["state"], "completed");
    assert_eq!(
        service.run_config("p", "first").unwrap(),
        json!({"model":"two"})
    );
    let worker = json!({"projectId":"p","commandId":"job","type":"delegate","workerId":"business-task","text":"Find sources"});
    service.submit(worker.clone()).await.unwrap();
    drain(&service).await;
    view = service.local_view("p").unwrap();
    assert_eq!(view["pending"], 0, "{view}");
    assert_eq!(view["facts"]["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(view["facts"]["turns"].as_array().unwrap().len(), 3);
    assert!(
        view["facts"]["contexts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["kind"] == "coordinator-worker-result"))
    );
    assert!(
        view["facts"]["contexts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["kind"] == "project-resource" && i["value"]["text"] == "Read me"))
    );
    drop(service);
    let reopened = setup(root.path(), &runtime);
    reopened.submit(worker).await.unwrap();
    reopened.submit(first.clone()).await.unwrap();
    drain(&reopened).await;
    assert_eq!(
        reopened.local_view("p").unwrap()["facts"]["turns"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let mut changed = first;
    changed["configOverrides"] = json!({"model":"one"});
    assert!(
        reopened
            .submit(changed)
            .await
            .unwrap_err()
            .to_string()
            .contains("run options")
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drafts_per_run_and_goal_controls_keep_host_authority() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let service = setup(root.path(), &runtime);
    let mut config = coordinator_config("p", None);
    config["description"] = json!("Draft goal");
    config["continuity"] = json!("per-run");
    service.save_local(config).unwrap();
    for run in ["one", "two"] {
        service.submit(json!({"projectId":"p","commandId":run,"runId":run,"type":"message","text":"Hello","agentId":"fixture"})).await.unwrap();
        drain(&service).await;
    }
    let view = service.local_view("p").unwrap();
    assert_eq!(view["facts"]["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(view["config"]["description"], "Draft goal");
    assert!(service.goal(json!({"projectId":"p","workThreadId":"project:p:run:one:coordinator","objective":"Finish all work","tokenBudget":0})).await.is_err());
    let goal=service.goal(json!({"projectId":"p","workThreadId":"project:p:run:one:coordinator","objective":"Finish all work","tokenBudget":1000})).await.unwrap();
    assert_eq!(goal["status"], "active");
    let paused=service.goal(json!({"projectId":"p","workThreadId":"project:p:run:one:coordinator","status":"paused"})).await.unwrap();
    assert_eq!(paused["id"], goal["id"]);
    assert_eq!(paused["status"], "paused");
    assert!(service.goal(json!({"projectId":"p","workThreadId":"project:p:run:one:coordinator","status":"complete"})).await.is_err());
    let resumed=service.goal(json!({"projectId":"p","workThreadId":"project:p:run:one:coordinator","status":"active"})).await.unwrap();
    assert_eq!(resumed["revision"], 3);
    assert!(service.goal(json!({"projectId":"p","workThreadId":"project:other:coordinator","objective":"Wrong scope"})).await.is_err());
    service
        .goal(json!({"projectId":"p","workThreadId":"project:p:run:one:coordinator","clear":true}))
        .await
        .unwrap();
    assert!(
        service.local_view("p").unwrap()["facts"]["goals"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_mcp_requires_bound_token_and_restricts_worker_controls() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let service = setup(root.path(), &runtime);
    service.start().unwrap();
    service.submit(json!({"projectId":"p","commandId":"first","type":"message","text":"Hello","agentId":"fixture"})).await.unwrap();
    let local = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let view = service.local_view("p").unwrap();
            if view["pending"] == 0 {
                if let Some(id) = view["facts"]["sessions"][0]["id"].as_str() {
                    if service.descriptor(id).is_some() {
                        break id.to_string();
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await
        }
    })
    .await
    .unwrap();
    let descriptor = service.descriptor(&local).unwrap();
    let address = descriptor["url"].as_str().unwrap();
    let auth = descriptor["headers"][0]["value"].as_str().unwrap();
    let client = reqwest::Client::new();
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    assert_eq!(
        client
            .post(address)
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .post(address)
            .header("Authorization", auth)
            .header("Origin", "https://evil.invalid")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let tools: Value = client
        .post(address)
        .header("Authorization", auth)
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 8);
    let bad:Value=client.post(address).header("Authorization",auth).json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"project.delegate","arguments":{"projectId":"other","workerId":"w","task":"Work"}}})).send().await.unwrap().json().await.unwrap();
    assert_eq!(bad["result"]["isError"], true);
    let receipt:Value=client.post(address).header("Authorization",auth).json(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"project.delegate","arguments":{"workerId":"w","task":"Work"}}})).send().await.unwrap().json().await.unwrap();
    assert_eq!(receipt["result"]["structuredContent"]["status"], "accepted");
    let worker = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let view = service.local_view("p").unwrap();
            if view["pending"] == 0 {
                if let Some(row) = view["facts"]["sessions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["agentId"] == "worker")
                {
                    break row["id"].as_str().unwrap().to_string();
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await
        }
    })
    .await
    .unwrap();
    let d = service.descriptor(&worker).unwrap();
    let tools: Value = client
        .post(d["url"].as_str().unwrap())
        .header("Authorization", d["headers"][0]["value"].as_str().unwrap())
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 3);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_prompt_settles_failed_after_the_rpc_boundary_and_does_not_replay() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new().unwrap();
    let service = setup(root.path(), &runtime);
    let mut config = coordinator_config("p", None);
    config["coordinatorAgent"] = json!("fixture");
    service.save_local(config).unwrap();
    let command = json!({"projectId":"p","commandId":"rpc-failure","type":"message","text":"[project-error-fixture]"});
    service.submit(command.clone()).await.unwrap();
    drain(&service).await;
    let view = service.local_view("p").unwrap();
    assert_eq!(view["pending"], 0);
    assert_eq!(view["facts"]["turns"][0]["state"], "failed");
    let events = view["facts"]["agentEvents"].as_array().unwrap();
    assert!(events.iter().any(|e| e["type"] == "session.error"));
    assert!(events.iter().any(|e| e["type"] == "turn.failed"));
    assert!(!events.iter().any(|e| e["type"] == "turn.interrupted"));
    service.submit(command).await.unwrap();
    drain(&service).await;
    assert_eq!(
        service.local_view("p").unwrap()["facts"]["turns"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
