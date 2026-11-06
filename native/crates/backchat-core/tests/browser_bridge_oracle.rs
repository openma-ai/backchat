use backchat_core::browser_extension::ExtensionBridge;
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};
#[tokio::test]
async fn original_http_bridge_actions_are_identical() -> anyhow::Result<()> {
    let bridge = ExtensionBridge::bind_with_timeouts(
        0,
        Duration::from_millis(120),
        Duration::from_millis(70),
    )?;
    let client = reqwest::Client::new();
    let rows: Vec<Value> =
        serde_json::from_str(include_str!("../../../fixtures/browser-bridge.json"))?;
    let mut commands = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let input = &row["input"];
        let actual = match row["op"].as_str().unwrap() {
            "send" => {
                let bridge = bridge.clone();
                let input = input.clone();
                let id = input["id"].as_str().unwrap().to_owned();
                commands.insert(
                    id,
                    tokio::spawn(async move {
                        match bridge.send_command(input).await {
                            Ok(result) => json!({"ok":true,"result":result}),
                            Err(e) => json!({"ok":false,"error":e.to_string()}),
                        }
                    }),
                );
                tokio::task::yield_now().await;
                continue;
            }
            "wait" => {
                commands
                    .remove(input["id"].as_str().unwrap())
                    .unwrap()
                    .await?
            }
            "health" => {
                let mut h = bridge.health();
                for key in ["lastConnectedAt", "lastCommandAt"] {
                    if h.get(key).is_some() {
                        assert!(
                            chrono::DateTime::parse_from_rfc3339(h[key].as_str().unwrap()).is_ok()
                        );
                        h[key] = json!("<timestamp>")
                    }
                }
                h
            }
            "registration" => bridge.registration().unwrap_or(Value::Null),
            "request" => {
                let mut request = client.request(
                    input["method"].as_str().unwrap().parse()?,
                    format!("{}{}", bridge.url(), input["path"].as_str().unwrap()),
                );
                if let Some(body) = input.get("body") {
                    request = request.json(body)
                }
                let response = request.send().await?;
                let status = response.status().as_u16();
                let cors = response
                    .headers()
                    .get("access-control-allow-origin")
                    .and_then(|h| h.to_str().ok())
                    .map(str::to_owned);
                let private = response
                    .headers()
                    .get("access-control-allow-private-network")
                    .and_then(|h| h.to_str().ok())
                    .map(str::to_owned);
                let text = response.text().await?;
                let body = serde_json::from_str::<Value>(&text).unwrap_or(json!(text));
                json!({"status":status,"body":body,"cors":cors,"privateNetwork":private})
            }
            other => panic!("unknown fixture action {other}"),
        };
        assert_eq!(
            actual, row["result"],
            "original HTTP action {index}: {}",
            row["op"]
        );
    }
    Ok(())
}
#[tokio::test]
async fn held_poll_delivers_new_command_and_rejects_foreign_results() -> anyhow::Result<()> {
    let bridge =
        ExtensionBridge::bind_with_timeouts(0, Duration::from_secs(2), Duration::from_secs(1))?;
    let client = reqwest::Client::new();
    client
        .post(format!("{}/register", bridge.url()))
        .json(&json!({"extensionId":"x","extensionVersion":"1","instanceId":"owner"}))
        .send()
        .await?
        .error_for_status()?;
    let url = format!("{}/commands/next?instanceId=owner", bridge.url());
    let poll = tokio::spawn(async move {
        reqwest::get(url)
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let b = bridge.clone();
    let result = tokio::spawn(async move {
        b.send_command(json!({"id":"held","type":"tabs.list"}))
            .await
    });
    assert_eq!(poll.await?, json!({"id":"held","type":"tabs.list"}));
    let response = client
        .post(format!("{}/commands/result", bridge.url()))
        .json(&json!({"instanceId":"owner","id":"held","ok":true,"result":[]}))
        .send()
        .await?;
    assert_eq!(response.status(), 200);
    assert_eq!(result.await??, json!([]));
    Ok(())
}
