use anyhow::Result;
use backchat_core::{
    cursor_client::CursorRequestError, direct_runtime::DirectAgentRuntime,
    openma_account::OpenmaConnection,
};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::watch,
};
async fn serve(listener: TcpListener, expected: Vec<Value>, responses: Vec<Value>) -> Result<()> {
    for (expected, response) in expected.iter().zip(&responses) {
        let (mut stream, _) = listener.accept().await?;
        let mut raw = vec![];
        let mut b = [0u8; 4096];
        let end = loop {
            let n = stream.read(&mut b).await?;
            assert!(n > 0);
            raw.extend_from_slice(&b[..n]);
            if let Some(i) = raw.windows(4).position(|x| x == b"\r\n\r\n") {
                break i + 4;
            }
        };
        let headers = String::from_utf8(raw[..end].to_vec())?;
        let mut lines = headers.lines();
        let mut first = lines.next().unwrap().split_whitespace();
        let method = first.next().unwrap();
        let target = first.next().unwrap();
        let url = url::Url::parse(&format!("http://localhost{target}"))?;
        let all: std::collections::HashMap<String, String> = lines
            .filter_map(|line| {
                line.split_once(':')
                    .map(|(k, v)| (k.to_lowercase(), v.trim().into()))
            })
            .collect();
        let length = all
            .get("content-length")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        while raw.len() < end + length {
            let n = stream.read(&mut b).await?;
            assert!(n > 0);
            raw.extend_from_slice(&b[..n]);
        }
        let mut selected = serde_json::Map::new();
        for key in ["authorization", "last-event-id"] {
            if let Some(v) = all.get(key) {
                selected.insert(key.into(), json!(v));
            }
        }
        let mut query: Vec<(String, String)> = url
            .query_pairs()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        query.sort();
        let actual = json!({"method":method,"path":url.path(),"query":query,"headers":selected,"body":if length>0{serde_json::from_slice::<Value>(&raw[end..end+length])?}else{Value::Null}});
        assert_eq!(
            &actual, expected,
            "HTTP wire request diverged from original SDK"
        );
        let status = response["status"].as_u64().unwrap_or(200);
        let body = if status == 204 {
            String::new()
        } else if let Some(s) = response["body"].as_str() {
            s.to_owned()
        } else {
            response["body"].to_string()
        };
        let kind = if response["sse"] == true {
            "text/event-stream"
        } else {
            "application/json"
        };
        stream.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).as_bytes()).await?;
        for bytes in body.as_bytes().chunks(2) {
            stream.write_all(bytes).await?;
        }
        stream.shutdown().await?;
    }
    Ok(())
}

#[tokio::test]
async fn original_cursor_runtime_creation_history_resume_and_expiry() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/cursor-runtime-oracle.json"))?;
    for (index, f) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let connection = OpenmaConnection {
            provider: Some("cursor-cloud".into()),
            auth_method: None,
            can_manage_runtimes: None,
            base_url: format!("http://{}", listener.local_addr()?),
            workspace_id: "team".into(),
            user_id: "user".into(),
            api_key: "cursor-key".into(),
        };
        let stamp = fixture["stamp"].as_str().unwrap().to_string();
        let client =
            DirectAgentRuntime::new(connection)?.with_clock(Arc::new(move || stamp.clone()));
        let server = tokio::spawn(serve(
            listener,
            f["requests"].as_array().unwrap().clone(),
            f["responses"].as_array().unwrap().clone(),
        ));
        let a = &f["args"];
        let result: Result<Value> = async {
            Ok(match f["method"].as_str().unwrap() {
                "createRemoteSession" => {
                    let mut r = client.create_remote_session(&a[0]).await?;
                    assert!(r["id"].as_str().unwrap().starts_with("bc-"));
                    r["id"] = json!("GENERATED");
                    r
                }
                "sendEvent" => {
                    client
                        .send_event(a[0].as_str().unwrap(), &a[1], None)
                        .await?
                }
                "retrieveSession" => client.retrieve_session(a[0].as_str().unwrap()).await?,
                "updateSession" => {
                    client
                        .update_session(a[0].as_str().unwrap(), a[1].as_str().unwrap())
                        .await?
                }
                "history" => json!(
                    client
                        .history(a[0].as_str().unwrap(), a[1]["preferLocal"] == true)
                        .await?
                ),
                "stream" => {
                    let (cancel, rx) = watch::channel(false);
                    let mut events = vec![];
                    tokio::time::timeout(
                        std::time::Duration::from_secs(4),
                        client.stream(
                            a[0].as_str().unwrap(),
                            Some(rx),
                            || {},
                            |e| {
                                let stop = e["type"] == "vendor.event";
                                events.push(e);
                                if stop {
                                    cancel.send_replace(true);
                                }
                            },
                        ),
                    )
                    .await??;
                    json!(events)
                }
                v => panic!("unknown {v}"),
            })
        }
        .await;
        if let Some(error) = f.get("error") {
            let result = result.unwrap_err();
            assert_eq!(result.to_string(), error.as_str().unwrap(), "step {index}");
            let e = result.downcast_ref::<CursorRequestError>().unwrap();
            assert_eq!(json!(e.status), f["status"]);
            assert_eq!(json!(e.code), f["code"]);
            assert_eq!(json!(e.busy()), f["busy"]);
            assert_eq!(json!(e.definitely_rejected()), f["definitelyRejected"]);
        } else {
            assert_eq!(
                result.unwrap_or_else(|e| panic!("step {index} {}: {e:#}", f["method"])),
                f["result"],
                "step {index} {}",
                f["method"]
            );
        }
        server.await??;
    }
    Ok(())
}
