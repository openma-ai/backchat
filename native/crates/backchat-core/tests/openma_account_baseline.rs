use anyhow::Result;
use backchat_core::openma_account::*;
use serde_json::{Value, json};
#[tokio::test]
async fn original_account_oracle() -> Result<()> {
    let f: Value = serde_json::from_str(include_str!("fixtures/openma-account-oracle.json"))?;
    for f in f["urls"].as_array().unwrap() {
        let r = openma_base_url(f["input"].as_str().unwrap());
        if let Some(e) = f.get("error") {
            assert_eq!(r.unwrap_err().to_string(), e.as_str().unwrap());
        } else {
            assert_eq!(r?, f["result"]);
        }
    }
    let d = tempfile::tempdir()?;
    let mut account = OpenmaAccount::open(d.path())?;
    let mut connections = vec![];
    for (i, f) in f["steps"].as_array().unwrap().iter().enumerate() {
        let args = &f["args"];
        let s = |i: usize| args[i].as_str().unwrap();
        let method = f["method"].as_str().unwrap();
        let result: Result<Value> = async {
            Ok(match method {
                "state" => account.state(),
                "connectDirect" => account.connect(&args[0]).await?,
                "connection" => json!(
                    account.connection(
                        args.get(0)
                            .map(|v| serde_json::from_value(v.clone()))
                            .transpose()?
                            .as_ref()
                    )?
                ),
                "connections" => {
                    connections = account.connections();
                    json!(connections)
                }
                "selectWorkspace" => account.select_workspace(s(0))?,
                "removeDirect" => account.remove_direct(s(0))?,
                "invalidate" => {
                    account.invalidate(&connections[args[0].as_u64().unwrap() as usize]);
                    account.state()
                }
                "restore" => {
                    account = OpenmaAccount::open(d.path())?;
                    account.state()
                }
                "logout" => account.logout()?,
                _ => panic!("{method}"),
            })
        }
        .await;
        if let Some(e) = f.get("error") {
            assert_eq!(
                result.unwrap_err().to_string(),
                e.as_str().unwrap(),
                "action {i} {method}"
            );
        } else {
            assert_eq!(result?, f["result"], "action {i} {method}");
        }
    }
    Ok(())
}
#[tokio::test]
async fn browser_callback_real_socket_validation_and_private_file() -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (output, seen) = tokio::sync::oneshot::channel();
    let callback = browser_handoff(
        "https://app.openma.ai",
        "/cli/login",
        "callback",
        std::time::Duration::from_secs(3),
        move |url| async move {
            let url = url::Url::parse(&url)?;
            let q: std::collections::HashMap<_, _> = url.query_pairs().collect();
            let mut cb = url::Url::parse(&q["callback"])?;
            cb.query_pairs_mut()
                .append_pair("state", &q["state"])
                .append_pair("tenant", "tenant")
                .append_pair("token", "test-only-token")
                .append_pair("key_id", "key");
            tokio::spawn(async move {
                let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", cb.port().unwrap()))
                    .await
                    .unwrap();
                socket
                    .write_all(
                        format!(
                            "GET {}?{} HTTP/1.1\r\nHost: localhost\r\n\r\n",
                            cb.path(),
                            cb.query().unwrap()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let mut response = String::new();
                socket.read_to_string(&mut response).await.unwrap();
                let _ = output.send(response);
            });
            Ok(())
        },
    )
    .await?;
    assert_eq!(
        parse_callback_tokens(&callback)?["tokens"][0]["tenant_id"],
        "tenant"
    );
    assert!(seen.await?.contains("Cache-Control: no-store"));
    let dir = tempfile::tempdir()?;
    let account = OpenmaAccount::open(dir.path())?;
    account.connect(&json!({"provider":"claude-managed","baseUrl":"https://example.com","apiKey":"not-a-real-secret"})).await?;
    assert!(!account.state().to_string().contains("not-a-real-secret"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(dir.path().join("account.json"))?
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(dir.path())?.permissions().mode() & 0o777,
            0o700
        );
    }
    Ok(())
}
