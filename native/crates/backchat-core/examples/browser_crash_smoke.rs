//! Isolated real CEF renderer crash/reload test. Never targets a user browser.
use backchat_core::{browser::BrowserService, diagnostics};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let executable = PathBuf::from(args.next().unwrap());
    let root = PathBuf::from(args.next().unwrap());
    let log = diagnostics::install(&root);
    let service = BrowserService::spawn_with_executable(&root.join("browser"), &executable)?;
    let mut tab=service.create_tab("data:text/html;charset=utf-8,<title>Recovery fixture</title><h1 id='message'>Renderer works 中文</h1>",640,480)?;
    let start = Instant::now();
    loop {
        tab.poll();
        if tab.title == "Recovery fixture" && tab.frame()?.is_some() {
            break;
        }
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(20),
            "Initial renderer did not load"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let before = service.cdp(
        &tab.id,
        "Runtime.evaluate",
        json!({"expression":"document.querySelector('h1').textContent","returnByValue":true}),
        Duration::from_secs(10),
    )?;
    anyhow::ensure!(
        before["result"]["value"] == "Renderer works 中文",
        "Initial DOM differs"
    );
    service.dispatch_cdp(&tab.id, "Page.crash", json!({}))?;
    let start = Instant::now();
    let report = loop {
        let events = tab.poll();
        if let Some(event) = events.iter().find(|e| e["event"] == "rendererCrash") {
            break event["report"].clone();
        }
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(20),
            "CEF did not report the intentional renderer crash"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    anyhow::ensure!(tab.error.is_some(), "Tab did not expose crash error");
    log.flush();
    let logs = std::fs::read_to_string(root.join("logs/backchat.log"))?;
    let records: Vec<Value> = logs
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    anyhow::ensure!(
        records.iter().any(|r| r["event"] == "app.renderer_crash"
            && r["source"] == "render-process-gone"
            && r["reason"] == report["reason"]),
        "Crash diagnostics not persisted"
    );
    tab.send(json!({"op":"reload"}))?;
    let start = Instant::now();
    let mut started = false;
    loop {
        let events = tab.poll();
        started |= events
            .iter()
            .any(|e| e["event"] == "loading" && e["loading"] == true);
        if started && !tab.loading && tab.error.is_none() {
            break;
        }
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(20),
            "Renderer reload did not recover"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let after = service.cdp(
        &tab.id,
        "Runtime.evaluate",
        json!({"expression":"document.querySelector('h1').textContent","returnByValue":true}),
        Duration::from_secs(10),
    )?;
    anyhow::ensure!(
        after["result"]["value"] == "Renderer works 中文",
        "Reloaded DOM differs"
    );
    println!(
        "{}",
        json!({"real_cef":true,"intentional_renderer_crash":report,"diagnostics_persisted":true,"helper_survived":true,"reload_restored_dom":true,"tab_id_retained":tab.id})
    );
    Ok(())
}
