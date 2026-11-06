use anyhow::Result;
use backchat_core::{openma_account::OpenmaConnection, openma_cloud::*};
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
        for key in [
            "x-api-key",
            "x-active-tenant",
            "anthropic-version",
            "anthropic-beta",
            "idempotency-key",
        ] {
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
async fn original_sdk_wire_requests_pagination_errors_and_sse() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/openma-cloud-oracle.json"))?;
    let unauthorized = Arc::new(AtomicU64::new(0));
    for (index, f) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let connection = OpenmaConnection {
            provider: None,
            auth_method: None,
            can_manage_runtimes: None,
            base_url: format!("http://{}", listener.local_addr()?),
            workspace_id: "tenant".into(),
            api_key: "test-fixture-key".into(),
            user_id: "user".into(),
        };
        let counter = unauthorized.clone();
        let client = OpenmaCloud::new(connection)?.on_unauthorized(Arc::new(move || {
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
                "listSessions" => json!(client.list_sessions().await?),
                "retrieveSession" => client.retrieve_session(s(0)).await?,
                "updateSession" => client.update_session(s(0), s(1)).await?,
                "createSession" => client.create_session(&a[0]).await?,
                "sendMessage" => json!(client.send_message(s(0), s(1)).await?),
                "sendEvent" => {
                    client
                        .send_event(s(0), &a[1], a.get(2).and_then(Value::as_str))
                        .await?;
                    Value::Null
                }
                "interrupt" => {
                    client
                        .interrupt(s(0), a.get(1).and_then(Value::as_str))
                        .await?;
                    Value::Null
                }
                "history" => json!(client.history(s(0)).await?),
                "stream" => {
                    let mut events = vec![];
                    client.stream(s(0), None, || {}, |e| events.push(e)).await?;
                    json!(events)
                }
                _ => panic!("unknown method"),
            })
        }
        .await;
        if let Some(e) = f.get("error") {
            let e1 = result.unwrap_err();
            assert_eq!(e1.to_string(), e.as_str().unwrap(), "step {index}");
            assert!(!e1.to_string().contains("SECRET"));
            if let Some(status) = f.get("status") {
                let err = e1.downcast_ref::<OpenmaRequestError>().unwrap();
                assert_eq!(json!(err.status), *status);
                assert_eq!(json!(err.definitely_rejected()), f["definitelyRejected"]);
            }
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
fn sse_fragmented_utf8_crlf_and_multiline() {
    let source =
        "event: message\r\ndata: {\"type\":\"message\",\r\ndata: \"text\":\"你好 🦀\"}\r\n\r\n";
    for n in 1..source.len() {
        let mut decoder = SseDecoder::default();
        let mut events = vec![];
        for bytes in source.as_bytes().chunks(n) {
            events.extend(decoder.push(bytes, false).unwrap());
        }
        events.extend(decoder.push(&[], true).unwrap());
        assert_eq!(events.len(), 1);
        let data: Value = serde_json::from_str(&events[0].data).unwrap();
        assert_eq!(data["text"], "你好 🦀");
    }
}
