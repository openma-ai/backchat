use anyhow::Result;
use backchat_core::{cursor_client::*, openma_account::OpenmaConnection};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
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
        for key in ["authorization", "accept", "content-type", "last-event-id"] {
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
async fn original_cursor_client_wire_and_cache_oracle() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/cursor-client-oracle.json"))?;
    let unauthorized = Arc::new(AtomicU64::new(0));
    for (index, f) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let connection = OpenmaConnection {
            provider: Some("cursor-cloud".into()),
            auth_method: None,
            can_manage_runtimes: None,
            base_url: format!("http://{}/v1/", listener.local_addr()?),
            workspace_id: "tenant".into(),
            api_key: "test-fixture-key".into(),
            user_id: "user".into(),
        };
        let counter = unauthorized.clone();
        let client = CursorCloudClient::new(connection).on_unauthorized(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        let server = tokio::spawn(serve(
            listener,
            f["requests"].as_array().unwrap().clone(),
            f["responses"].as_array().unwrap().clone(),
        ));
        let a = &f["args"];
        let s = |i: usize| a[i].as_str().unwrap();
        let method = f["method"].as_str().unwrap();
        let result: Result<Value> = async {
            Ok(match method {
                "listModels" => json!(client.list_models().await?),
                "repositoriesTwice" => json!([
                    client.list_repositories(0).await?,
                    client.list_repositories(0).await?
                ]),
                "listAgents" => json!(client.list_agents().await?),
                "getAgent" => json!(client.get_agent(s(0)).await?),
                "createAgent" => client.create_agent(&a[0]).await?,
                "createRun" => client.create_run(s(0), s(1)).await?,
                "cancelRun" => {
                    client.cancel_run(s(0), s(1)).await?;
                    Value::Null
                }
                "getRun" => client.get_run(s(0), s(1)).await?,
                "listRuns" => json!(client.list_runs(s(0)).await?),
                "conversation" => json!(client.conversation(s(0)).await?),
                "openRunStream" => {
                    let response = client
                        .open_run_stream(s(0), s(1), a.get(2).and_then(Value::as_str))
                        .await?;
                    json!({"status":response.status().as_u16()})
                }
                _ => panic!("unknown method {method}"),
            })
        }
        .await;
        if let Some(e) = f.get("error") {
            let e1 = result.unwrap_err();
            assert_eq!(e1.to_string(), e.as_str().unwrap(), "step {index}");
            assert!(!e1.to_string().contains("do not expose"));
            let err = e1.downcast_ref::<CursorRequestError>().unwrap();
            assert_eq!(json!(err.status), f["status"]);
            assert_eq!(json!(err.code), f["code"]);
            assert_eq!(json!(err.definitely_rejected()), f["definitelyRejected"]);
            assert_eq!(json!(err.busy()), f["busy"]);
        } else {
            assert_eq!(result?, f["result"], "step {index} {method}");
        }
        server.await??;
        assert_eq!(
            unauthorized.load(Ordering::SeqCst),
            f["unauthorized"].as_u64().unwrap()
        );
    }
    Ok(())
}
#[test]
fn original_cursor_pure_oracle() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/cursor-client-oracle.json"))?;
    for f in fixture["pure"].as_array().unwrap() {
        let input = f["input"].as_str().unwrap();
        let actual = match f["method"].as_str().unwrap() {
            "parse" => json!(parse_cursor_sse_frame(input)),
            "root" => json!(cursor_cloud_root(input)),
            "auth" => json!(cursor_cloud_authorization(input)),
            "repository" => json!(cursor_repository_url(input)),
            _ => unreachable!(),
        };
        assert_eq!(actual, f["result"], "{input}");
    }
    Ok(())
}
