use anyhow::Result;
use backchat_core::{openma_account::OpenmaAccount, openma_store::*, openma_tasks::*};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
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
        let mut actual = json!({"method":method,"path":url.path(),"query":query,"headers":selected,"body":if length>0{serde_json::from_slice::<Value>(&raw[end..end+length])?}else{Value::Null}});
        if actual["body"]["metadata"]["backchat.creation_id"].is_string() {
            actual["body"]["metadata"]["backchat.creation_id"] = json!("CREATION_ID");
        }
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

fn translate(value: Value, map: &HashMap<String, String>) -> Value {
    match value {
        Value::String(s) => json!(map.get(&s).unwrap_or(&s)),
        Value::Array(a) => json!(a.into_iter().map(|v| translate(v, map)).collect::<Vec<_>>()),
        Value::Object(o) => {
            Value::Object(o.into_iter().map(|(k, v)| (k, translate(v, map))).collect())
        }
        v => v,
    }
}
#[tokio::test]
async fn original_remote_task_lifecycle_oracle() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/openma-tasks-oracle.json"))?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let original = fixture["credentials"]["base_url"]
        .as_str()
        .unwrap()
        .to_string();
    let scope = OpenmaScope {
        base_url: base.clone(),
        user_id: "user".into(),
        workspace_id: "team".into(),
    };
    let original_scope = OpenmaScope {
        base_url: original.clone(),
        ..scope.clone()
    };
    let map = HashMap::from([
        (original, base),
        (
            desktop_task_id(&original_scope, "remote"),
            desktop_task_id(&scope, "remote"),
        ),
    ]);
    let reverse = map.iter().map(|(k, v)| (v.clone(), k.clone())).collect();
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("account.json"),
        serde_json::to_vec(&translate(fixture["credentials"].clone(), &map))?,
    )?;
    let account = Arc::new(OpenmaAccount::open(dir.path())?);
    let catalog = fixture["catalog"].clone();
    let clock = fixture["now"].as_i64().unwrap();
    let tasks = OpenmaTasks::open_with_options(
        dir.path(),
        account.clone(),
        tokio::runtime::Handle::current(),
        TaskOptions {
            catalog: Some(Arc::new(move |_| {
                let catalog = catalog.clone();
                Box::pin(async move { Ok(catalog) })
            })),
            clock: Arc::new(move || clock),
            ..Default::default()
        },
    )?;
    let requests = fixture["steps"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| s["requests"].as_array().unwrap().clone())
        .collect();
    let responses = fixture["steps"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| s["responses"].as_array().unwrap().clone())
        .collect();
    let server = tokio::spawn(serve(listener, requests, responses));
    for (index, f) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        let a = translate(f["args"].clone(), &map);
        let s = |i: usize| a[i].as_str().unwrap();
        let method = f["method"].as_str().unwrap();
        let result: Result<Value> = async {
            Ok(match method {
                "create" => tasks.create(&a[0], s(1)).await?,
                "list" => json!(
                    tasks.list(
                        a.get(0)
                            .map(|v| serde_json::from_value(v.clone()))
                            .transpose()?
                            .as_ref()
                    )?
                ),
                "owns" => json!(tasks.owns(s(0))),
                "snapshot" => tasks.snapshot(s(0))?,
                "send" => {
                    tasks.send(s(0), s(1), s(2)).await?;
                    Value::Null
                }
                "update" => tasks.update(s(0), &a[1]).await?,
                "search" => json!(tasks.search(s(0), a[1].as_u64().unwrap() as usize)?),
                "refresh" => json!(
                    tasks
                        .refresh(
                            a.get(0)
                                .map(|v| serde_json::from_value(v.clone()))
                                .transpose()?
                                .as_ref()
                        )
                        .await?
                ),
                "respond" => {
                    tasks.respond(s(0), s(1), &a[2]).await?;
                    Value::Null
                }
                "updatePromptQueue" => {
                    tasks.update_prompt_queue(&a[0])?;
                    Value::Null
                }
                "logout" => account.logout()?,
                _ => panic!("unknown method {method}"),
            })
        }
        .await;
        if let Some(e) = f.get("error") {
            assert_eq!(
                result.unwrap_err().to_string(),
                e.as_str().unwrap(),
                "step {index} {method}"
            );
        } else {
            assert_eq!(
                translate(result?, &reverse),
                f["result"],
                "step {index} {method}"
            );
        }
    }
    tasks.close();
    server.await??;
    Ok(())
}
