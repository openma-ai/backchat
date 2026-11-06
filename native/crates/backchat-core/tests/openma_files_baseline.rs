use anyhow::{Context, Result};
use backchat_core::{
    direct_runtime::DirectAgentRuntime, openma_account::OpenmaConnection,
    openma_cloud::OpenmaCloud, openma_files::*, openma_tasks::RemoteClient,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
async fn server(listener: TcpListener, requests: Vec<Value>, responses: Vec<Value>) -> Result<()> {
    let mut pairs: Vec<_> = requests.into_iter().zip(responses).collect();
    while !pairs.is_empty() {
        let (mut stream, _) = listener.accept().await?;
        let mut raw = vec![];
        loop {
            let mut b = [0u8; 4096];
            let n = stream.read(&mut b).await?;
            assert!(n > 0);
            raw.extend_from_slice(&b[..n]);
            if raw.windows(4).any(|x| x == b"\r\n\r\n") {
                break;
            }
        }
        let raw = String::from_utf8(raw)?;
        let mut lines = raw.lines();
        let mut first = lines.next().unwrap().split_whitespace();
        let method = first.next().unwrap();
        let url = url::Url::parse(&format!("http://localhost{}", first.next().unwrap()))?;
        let headers: std::collections::HashMap<String, String> = lines
            .filter_map(|l| {
                l.split_once(':')
                    .map(|(k, v)| (k.to_lowercase(), v.trim().into()))
            })
            .collect();
        let mut selected = serde_json::Map::new();
        for key in [
            "authorization",
            "openai-beta",
            "x-api-key",
            "x-active-tenant",
            "anthropic-version",
            "anthropic-beta",
        ] {
            if let Some(v) = headers.get(key) {
                selected.insert(key.into(), json!(v));
            }
        }
        let mut query: Vec<(String, String)> = url
            .query_pairs()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        query.sort();
        let actual =
            json!({"method":method,"path":url.path(),"query":query,"headers":selected,"body":null});
        let index = pairs
            .iter()
            .position(|(e, _)| e == &actual)
            .with_context(|| format!("unexpected request {actual}; expected {pairs:?}"))?;
        let (_, response) = pairs.remove(index);
        let body = response["body"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| response["body"].to_string());
        let length = response["headers"]["content-length"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or(body.len().to_string());
        stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}",response["type"].as_str().unwrap()).as_bytes()).await?;
        stream.shutdown().await?;
    }
    Ok(())
}
#[tokio::test]
async fn original_file_membership_headers_preview_and_limits() -> Result<()> {
    let f: Value = serde_json::from_str(include_str!("fixtures/openma-files-oracle.json"))?;
    for (step, case) in f["steps"].as_array().unwrap().iter().enumerate() {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let connection = OpenmaConnection {
            auth_method: None,
            can_manage_runtimes: None,
            base_url: format!("http://{}", listener.local_addr()?),
            api_key: "fixture-key".into(),
            workspace_id: "team".into(),
            user_id: "user".into(),
            provider: if case["provider"] == "openma" {
                None
            } else {
                Some(case["provider"].as_str().unwrap().into())
            },
        };
        let client = if connection.provider.is_some() {
            RemoteClient::Direct(DirectAgentRuntime::new(connection)?)
        } else {
            RemoteClient::Cloud(OpenmaCloud::new(connection)?)
        };
        let handle = tokio::spawn(server(
            listener,
            case["requests"].as_array().unwrap().clone(),
            case["responses"].as_array().unwrap().clone(),
        ));
        let files = OpenmaFiles {
            client: &client,
            session_id: "session/你好",
        };
        let id = case["id"].as_str().unwrap();
        let result: Result<Value> = match case["mode"].as_str().unwrap() {
            "list" => files.list().await.map(|v| json!(v)),
            "large" => files
                .read(id, 4)
                .await
                .map(|f| json!({"file":f.file,"bytes":f.bytes,"mediaType":f.media_type})),
            _ => files.preview(id).await,
        };
        if let Some(expected) = case.get("error") {
            assert_eq!(
                result.unwrap_err().to_string(),
                expected.as_str().unwrap(),
                "step{step}"
            );
        } else {
            assert_eq!(result?, case["result"], "step{step}");
        }
        handle.await??;
    }
    Ok(())
}
