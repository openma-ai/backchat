use backchat_core::{browser::BrowserService, browser_picker::BrowserPicker};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let root = PathBuf::from(&args[1]);
    let service = BrowserService::spawn_with_executable(&root, &PathBuf::from(&args[2]))?;
    let mut tab=service.create_tab("data:text/html,<html><head><title>Picker real Chromium</title></head><body><button id='target' style='position:absolute;left:40px;top:60px;width:120px;height:50px'>Hello picker</button></body></html>",640,480)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        tab.poll();
        if tab.title == "Picker real Chromium" && !tab.loading {
            break;
        }
        anyhow::ensure!(Instant::now() < deadline, "page load timeout");
        std::thread::sleep(Duration::from_millis(20));
    }
    let picker = BrowserPicker::new(service.clone(), tab.id.clone());
    picker.begin()?;
    let hover = picker.hover(65., 80.)?;
    assert_eq!(hover["selector"], "#target");
    assert_eq!(hover["rect"]["width"], 120);
    let result = picker.commit()?;
    assert_eq!(result["element"]["selector"], "#target");
    assert!(result["screenshotData"].as_str().unwrap().len() > 1000);
    let cleared=service.cdp(&tab.id,"Runtime.evaluate",json!({"expression":"document.querySelectorAll('[id^=__backchat-cdp]').length","returnByValue":true}),Duration::from_secs(5))?;
    assert_eq!(cleared["result"]["value"], 0);
    picker.begin()?;
    let region = picker.capture_region(&json!({"x":20,"y":30,"width":160,"height":100}))?;
    assert_eq!(
        region["region"]["rect"],
        json!({"x":20,"y":30,"width":160,"height":100})
    );
    assert!(region["screenshotData"].as_str().unwrap().len() > 1000);
    picker.begin()?;
    assert!(
        picker
            .capture_region(&json!({"x":1,"y":1,"width":2,"height":2}))
            .unwrap_err()
            .to_string()
            .contains("too small")
    );
    assert!(
        picker
            .hover(1., 1.)
            .unwrap_err()
            .to_string()
            .contains("not active")
    );
    println!(
        "{}",
        json!({"engine":"Chromium148","hover":hover,"element":result["element"],"region":region["region"],"capture":true,"temporaryMarkersRemoved":true,"tinyRegionRejected":true,"closedPickerRejected":true})
    );
    let _: Option<Value> = tab.take_response(0);
    Ok(())
}
