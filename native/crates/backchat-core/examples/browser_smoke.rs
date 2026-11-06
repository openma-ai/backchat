use backchat_core::browser::BrowserService;
use serde_json::json;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let executable = PathBuf::from(args.next().expect("helper app executable"));
    let root = PathBuf::from(args.next().expect("isolated state path"));
    let service = BrowserService::spawn_with_executable(&root, &executable)?;
    let mut tab=service.create_tab("data:text/html;charset=utf-8,<title>Native Chromium</title><h1>真实网页测试</h1><input id='value'><button onclick=\"document.querySelector('h1').textContent='Clicked'\">Click</button>",800,600)?;
    let start = Instant::now();
    let mut painted = false;
    while start.elapsed() < Duration::from_secs(20) {
        tab.poll();
        if tab.frame()?.is_some() {
            painted = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    anyhow::ensure!(painted, "Chromium never painted");
    let id = tab.cdp(
        "Runtime.evaluate",
        json!({"expression":"document.querySelector('h1').textContent","returnByValue":true}),
    )?;
    let r = tab.wait_response(id, Duration::from_secs(10))?;
    anyhow::ensure!(
        r["result"]["value"] == "真实网页测试",
        "UTF-8 DOM mismatch: {r}"
    );
    let id=tab.cdp("Runtime.evaluate",json!({"expression":"document.querySelector('button').click();document.querySelector('h1').textContent","returnByValue":true}))?;
    let r = tab.wait_response(id, Duration::from_secs(10))?;
    anyhow::ensure!(r["result"]["value"] == "Clicked", "page event did not run");
    let id = tab.cdp(
        "Runtime.evaluate",
        json!({"expression":"document.querySelector('input').focus()"}),
    )?;
    tab.wait_response(id, Duration::from_secs(10))?;
    let id = tab.cdp("Input.insertText", json!({"text":"你好，浏览器"}))?;
    tab.wait_response(id, Duration::from_secs(10))?;
    let id = tab.cdp(
        "Runtime.evaluate",
        json!({"expression":"document.querySelector('input').value","returnByValue":true}),
    )?;
    let r = tab.wait_response(id, Duration::from_secs(10))?;
    anyhow::ensure!(
        r["result"]["value"] == "你好，浏览器",
        "input mismatch: {r}"
    );
    println!(
        "{}",
        json!({"painted":true,"unicode_dom":true,"real_click_js":true,"unicode_input":true,"title":tab.title,"engine":"Chromium"})
    );
    Ok(())
}
