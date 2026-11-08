//! Exercise CEF's real input hang monitor in an isolated renderer.
use backchat_core::{browser::BrowserService, diagnostics};
use serde_json::json;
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
    let mut tab = service.create_tab(
        "data:text/html,<title>Hang monitor</title><button onclick=\"const end=Date.now()+25000;while(Date.now()<end){};document.body.dataset.recovered=1\">Respond</button>",
        640,
        480,
    )?;
    let start = Instant::now();
    while tab.title != "Hang monitor" {
        tab.poll();
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(20),
            "Initial page did not load"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    tab.send(json!({"op":"focus","focused":true}))?;
    // A pending input acknowledgement drives Chromium's hang monitor. Blocking
    // a DevTools evaluation first can suppress that monitor as debugger work.
    tab.send(json!({"op":"hidden","hidden":false}))?;
    for kind in ["down", "up"] {
        tab.send(json!({"op":"mouse","kind":kind,"x":30,"y":20,"button":"left","count":1}))?;
    }
    let start = Instant::now();
    let mut unresponsive = false;
    let mut responsive = false;
    while start.elapsed() < Duration::from_secs(40) {
        for e in tab.poll() {
            unresponsive |= e["event"] == "rendererUnresponsive";
            responsive |= e["event"] == "rendererResponsive";
        }
        if unresponsive && responsive {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    log.flush();
    anyhow::ensure!(unresponsive, "CEF hang monitor did not emit unresponsive");
    anyhow::ensure!(
        responsive,
        "CEF did not emit renderer responsive after the loop ended"
    );
    let result = service.cdp(
        &tab.id,
        "Runtime.evaluate",
        json!({"expression":"document.title+':'+document.body.dataset.recovered","returnByValue":true}),
        Duration::from_secs(10),
    )?;
    anyhow::ensure!(
        result["result"]["value"] == "Hang monitor:1",
        "DOM did not recover"
    );
    let logged = std::fs::read_to_string(root.join("logs/backchat.log"))?
        .contains("Renderer became unresponsive");
    anyhow::ensure!(logged, "Unresponsive log missing");
    println!(
        "{}",
        json!({"real_cef_input_hang_monitor":true,"unresponsive_logged":true,"renderer_resumed_without_termination":true,"dom_responsive":true})
    );
    Ok(())
}
