use backchat_core::browser_harness::BrowserHarness;
use serde_json::{Value, json};
async fn call(
    client: &reqwest::Client,
    descriptor: &Value,
    body: Value,
) -> anyhow::Result<(u16, Value)> {
    let response = client
        .post(descriptor["url"].as_str().unwrap())
        .header(
            "Authorization",
            descriptor["headers"][0]["value"].as_str().unwrap(),
        )
        .header("Accept", "application/json, text/event-stream")
        .json(&body)
        .send()
        .await?;
    let status = response.status().as_u16();
    let raw = response.text().await?;
    let value = if raw.is_empty() {
        Value::Null
    } else if let Some(data) = raw.lines().find_map(|s| s.strip_prefix("data: ")) {
        serde_json::from_str(data)?
    } else {
        serde_json::from_str(&raw)?
    };
    Ok((status, value))
}
#[tokio::test]
async fn original_mcp_protocol_and_task_ownership() -> anyhow::Result<()> {
    let bridge = BrowserHarness::start()?;
    let descriptor = bridge.descriptor("test task");
    let client = reqwest::Client::new();
    assert_eq!(
        client
            .get(descriptor["url"].as_str().unwrap())
            .send()
            .await?
            .status(),
        401
    );
    let receipt: Value =
        serde_json::from_str(include_str!("../../../fixtures/browser-harness-http.json"))?;
    let(status,body)=call(&client,&descriptor,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"baseline","version":"1"}}})).await?;
    assert_eq!(status, receipt["initialize"]["status"]);
    assert_eq!(body, receipt["initialize"]["body"]);
    for case in receipt["contracts"].as_array().unwrap() {
        let (status, body) = call(&client, &descriptor, case["input"].clone()).await?;
        assert_eq!(status, case["status"]);
        assert_eq!(body, case["body"]);
    }
    let one = bridge.subscribe();
    let two = bridge.subscribe();
    one.claim("first");
    two.claim("second");
    let descriptor = bridge.descriptor("second");
    let request = tokio::spawn(async move {
        call(&reqwest::Client::new(),&descriptor,json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"browser_eval","arguments":{"expression":"document.title"}}})).await
    });
    let pending = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if let Some(r) = two.try_recv() {
                break r;
            }
            tokio::task::yield_now().await
        }
    })
    .await?;
    assert_eq!(pending.task, "second");
    assert!(one.try_recv().is_none());
    pending
        .reply
        .send(Ok(
            json!({"content":[{"type":"text","text":"Actual page"}]}),
        ))
        .unwrap();
    assert_eq!(
        request.await??.1["result"]["content"][0]["text"],
        "Actual page"
    );
    Ok(())
}
