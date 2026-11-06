use anyhow::{Context, Result};
use backchat_core::mcp_apps::McpApps;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
};
struct Fixture {
    child: Child,
    url: String,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn script() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/mcp-app-fixture.mjs")
}
fn fixture(mode: &str) -> Result<Fixture> {
    let mut child = Command::new("node")
        .arg(script())
        .arg(mode)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
    let v: Value = serde_json::from_str(&line).context("official fixture startup")?;
    Ok(Fixture {
        child,
        url: v["url"].as_str().unwrap().into(),
    })
}
#[tokio::test]
async fn official_sdk_streamable_http_and_sse_resource_and_tool_roundtrip() -> Result<()> {
    for mode in ["http", "sse"] {
        let fixture = fixture(mode)?;
        let servers = Arc::new(Mutex::new(vec![
            json!({"id":"charts","name":"Charts","type":mode,"url":fixture.url,"headers":[{"name":"X-Backchat-Test","value":"opaque-test-header"}]} ),
        ]));
        let shared = servers.clone();
        let host = McpApps::new(Arc::new(move || shared.lock().unwrap().clone()));
        assert!(
            host.resolve(&json!({"tool_name":"not matching"}))
                .await?
                .is_none()
        );
        let request =
            json!({"tool_name":"mcp__charts__show_sales","resource_uri":"ui://charts/sales.html"});
        let app = host
            .resolve(&request)
            .await?
            .context("official app discovered")?;
        assert_eq!(app["server_id"], "charts");
        assert!(app["html"].as_str().unwrap().contains("Actual MCP App"));
        assert_eq!(
            app["meta"]["csp"]["connectDomains"],
            json!(["https://api.example.com"])
        );
        assert_eq!(host.resolve(&request).await?, Some(app));
        let result=host.request(&json!({"server_id":"charts","method":"tools/call","params":{"name":"show_sales","arguments":{"region":"apac"}}})).await?;
        assert_eq!(
            result["content"],
            json!([{"type":"text","text":"sales:apac"}])
        );
        let prompt=host.request(&json!({"server_id":"charts","method":"prompts/get","params":{"name":"hello","arguments":{"name":"Cindy"}}})).await?;
        assert_eq!(prompt["messages"][0]["content"]["text"], "Hello Cindy");
        assert!(
            host.request(&json!({"server_id":"charts","method":"sampling/createMessage"}))
                .await
                .unwrap_err()
                .to_string()
                .contains("Unsupported MCP App method")
        );
        let receipts: Value = reqwest::get(fixture.url.replace("/mcp", "/receipt"))
            .await?
            .json()
            .await?;
        let init = receipts
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["body"]["method"] == "initialize")
            .unwrap();
        assert_eq!(
            init["body"]["params"]["capabilities"],
            backchat_core::mcp_apps::capabilities()
        );
        assert_eq!(init["headers"]["x-backchat-test"], "opaque-test-header");
        servers.lock().unwrap().clear();
        assert!(
            host.request(&json!({"server_id":"charts","method":"ping"}))
                .await
                .unwrap_err()
                .to_string()
                .contains("no longer configured")
        );
        host.close().await;
    }
    Ok(())
}
#[tokio::test]
async fn official_sdk_stdio_companion_keeps_configured_env_without_inheriting_unrelated_variables()
-> Result<()> {
    let configured = json!({"id":"stdio","name":"Stdio fixture","type":"stdio","command":"node","args":[script(),"stdio"],"env":[{"name":"MCP_TEST_EXPLICIT","value":"yes"}]});
    let host = McpApps::new(Arc::new(move || vec![configured.clone()]));
    let app = host
        .resolve(&json!({"tool_title":"Show sales"}))
        .await?
        .unwrap();
    assert_eq!(app["resource_uri"], "ui://charts/sales.html");
    let result=host.request(&json!({"server_id":"stdio","method":"tools/call","params":{"name":"stdio_environment","arguments":{}}})).await?;
    let keys: Vec<String> = serde_json::from_str(result["content"][0]["text"].as_str().unwrap())?;
    assert!(keys.contains(&"MCP_TEST_EXPLICIT".into()));
    assert!(
        keys.iter().all(|k| [
            "HOME",
            "LOGNAME",
            "PATH",
            "SHELL",
            "TERM",
            "USER",
            "MCP_TEST_EXPLICIT",
            "__CF_USER_TEXT_ENCODING"
        ]
        .contains(&k.as_str())),
        "inherited unexpected env names: {keys:?}"
    );
    host.close().await;
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_chromium_sandbox_app_handshake_tool_call_queue_and_teardown() -> Result<()> {
    use backchat_core::{
        browser::BrowserService,
        mcp_app_bridge::{Effect, notification as bridge_notification, result},
        mcp_app_browser::{AppChannel, ResourceServer},
    };
    use std::time::{Duration, Instant};
    let executable = std::env::var_os("BACKCHAT_BROWSER_EXECUTABLE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(4)
                .unwrap()
                .join("delivery/BackchatBrowser148.app/Contents/MacOS/BackchatBrowser")
        });
    if !executable.is_file() {
        anyhow::bail!("Chromium app integration requires bundled delivery/BackchatBrowser148.app");
    }
    let fixture = fixture("http")?;
    let config =
        json!({"id":"charts","name":"Charts","type":"http","url":fixture.url,"headers":[]});
    let apps = McpApps::new(Arc::new(move || vec![config.clone()]));
    let resource = apps
        .resolve(&json!({"tool_name":"show_sales"}))
        .await?
        .unwrap();
    let resources = ResourceServer::start(apps.documents.clone()).await?;
    let temp = tempfile::tempdir()?;
    let browser = BrowserService::spawn_with_executable(temp.path(), &executable)?;
    let context = json!({"theme":"dark","displayMode":"inline","availableDisplayModes":["inline","fullscreen","pip"],"containerDimensions":{"maxHeight":720},"locale":"en","timeZone":"UTC","platform":"desktop","userAgent":"Backchat/0.0.1"});
    let tool = json!({"rawInput":{"region":"apac"},"rawOutput":{"content":[{"type":"text","text":"initial result"}]},"status":"completed"});
    let (mut tab, mut channel) =
        AppChannel::create(browser.clone(), &resources, &resource, context, tool)?;
    let mut contexts = std::collections::HashMap::new();
    let mut queued = vec![];
    let mut mode = None;
    let deadline = Instant::now() + Duration::from_secs(35);
    let mut proof = Value::Null;
    while Instant::now() < deadline {
        for event in tab.poll() {
            if event["message"]["method"] == "Runtime.exceptionThrown"
                || event["event"] == "loadError"
            {
                eprintln!("CEF MCP diagnostic: {event}");
            }
            if event["message"]["method"] == "Runtime.executionContextCreated" {
                let c = &event["message"]["params"]["context"];
                if c["auxData"]["isDefault"] == true {
                    if let (Some(frame), Some(id)) =
                        (c["auxData"]["frameId"].as_str(), c["id"].as_i64())
                    {
                        contexts.insert(frame.to_string(), id);
                    }
                }
            }
            let effects = channel.event(&event);
            channel.send_effects(&effects)?;
            for effect in effects {
                match effect {
                    Effect::Server {
                        request,
                        method,
                        params,
                    } => {
                        let reply=apps.request(&json!({"server_id":resource["server_id"],"method":method,"params":params})).await?;
                        channel.send(result(request, reply))?
                    }
                    Effect::Message { request, text } => {
                        queued.push(text);
                        channel.send(result(request, json!({})))?
                    }
                    Effect::Mode(next) => mode = Some(next),
                    Effect::Log(log) => {
                        if log["data"]["proof"].is_object() {
                            proof = log["data"]["proof"].clone();
                        }
                    }
                    _ => {}
                }
            }
        }
        if proof["call"]
            .as_str()
            .is_some_and(|s| s.contains("sales:from-app"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if !channel.bridge.initialized {
        eprintln!(
            "MCP frame tree: {}",
            browser.cdp(
                &tab.id,
                "Page.getFrameTree",
                json!({}),
                Duration::from_secs(3)
            )?
        );
        eprintln!(
            "MCP host DOM: {}",
            browser.cdp(
                &tab.id,
                "Runtime.evaluate",
                json!({"expression":"document.documentElement.outerHTML","returnByValue":true}),
                Duration::from_secs(3)
            )?
        );
    }
    assert!(
        channel.bridge.initialized,
        "actual SDK app did not initialize: {proof}"
    );
    assert_eq!(proof["isolation"], "sandboxed");
    assert_eq!(proof["binding"], "undefined");
    assert!(proof["input"].as_str().unwrap_or("").contains("apac"));
    assert!(
        proof["result"]
            .as_str()
            .unwrap_or("")
            .contains("initial result")
    );
    assert!(
        proof["call"]
            .as_str()
            .unwrap_or("")
            .contains("sales:from-app"),
        "{proof}"
    );
    channel.send(bridge_notification(
        "ui/notifications/tool-input",
        json!({"arguments":{"__testActions":true}}),
    ))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && (queued.is_empty() || mode.is_none()) {
        for e in tab.poll() {
            let effects = channel.event(&e);
            channel.send_effects(&effects)?;
            for effect in effects {
                match effect {
                    Effect::Message { request, text } => {
                        queued.push(text);
                        channel.send(result(request, json!({})))?
                    }
                    Effect::Mode(next) => mode = Some(next),
                    _ => {}
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(queued, vec!["Message from real MCP app"]);
    assert_eq!(mode.as_deref(), Some("pip"));
    assert!(channel.teardown()?);
    let mut acknowledged = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !acknowledged {
        for event in tab.poll() {
            for effect in channel.event(&event) {
                if let Effect::Log(log) = effect {
                    acknowledged |= log["data"]["teardown"] == "acknowledged";
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(acknowledged, "official App teardown did not acknowledge");
    drop(tab);
    apps.close().await;
    Ok(())
}
#[tokio::test]
async fn accepted_http_response_waits_for_matching_stream_result() -> Result<()> {
    use axum::{
        Json, Router,
        extract::State,
        http::{StatusCode, header},
        response::{IntoResponse, Response},
        routing::post,
    };
    #[derive(Clone, Default)]
    struct Pending(Arc<Mutex<Option<Value>>>);
    async fn receive(State(state): State<Pending>, Json(message): Json<Value>) -> Response {
        if message["method"] == "initialize" {
            return Json(json!({"jsonrpc":"2.0","id":message["id"],"result":{"protocolVersion":"2025-11-25","serverInfo":{"name":"deferred","version":"1"},"capabilities":{"tools":{}}}})).into_response();
        }
        if message.get("id").is_none() {
            return StatusCode::ACCEPTED.into_response();
        }
        *state.0.lock().unwrap() = Some(
            json!({"jsonrpc":"2.0","id":message["id"],"result":{"content":[{"type":"text","text":"confirmed after acceptance"}]}}),
        );
        StatusCode::ACCEPTED.into_response()
    }
    async fn events(State(state): State<Pending>) -> Response {
        let result = state.0.lock().unwrap().take().unwrap();
        (
            [(header::CONTENT_TYPE, "text/event-stream")],
            format!("event: message\ndata: {result}\n\n"),
        )
            .into_response()
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/mcp", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/mcp", post(receive).get(events))
                .with_state(Pending::default()),
        )
        .await
        .unwrap()
    });
    let mut client =
        backchat_core::mcp_apps::McpClient::connect(&json!({"type":"http","url":url,"headers":[]}))
            .await?;
    let result = client
        .request("tools/call", json!({"name":"later","arguments":{}}))
        .await?;
    assert_eq!(result["content"][0]["text"], "confirmed after acceptance");
    client.close().await;
    server.abort();
    Ok(())
}
