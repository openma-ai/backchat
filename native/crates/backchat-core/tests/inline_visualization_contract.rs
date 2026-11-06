use backchat_core::inline_visualization as v;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
#[test]
fn original_directive_document_file_and_theme_oracle() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/inline-viz-oracle.json")).unwrap();
    let fixture = inline_fixture();
    let root = fixture.path();
    let options = v::Options {
        visualization_root: Some(root.join("external")),
        ..Default::default()
    };
    let mut failures = vec![];
    for (i, c) in cases.iter().enumerate() {
        let a = &c["args"];
        let result: Result<Value, anyhow::Error> = match c["kind"].as_str().unwrap() {
            "split" => Ok(json!(v::split(a[0].as_str().unwrap()))),
            "height" => Ok(json!(v::clamp_height(a[0].as_f64()) as i64)),
            "theme" => Ok(v::theme(&a[0])),
            "document" => Ok(json!(v::document(a[0].as_str().unwrap(), &a[1]))),
            "read" => v::read(&root.join("work"), a[0].as_str().unwrap(), &options),
            _ => unreachable!(),
        };
        match result {
            Ok(x) if c.get("error").is_none() && x == c["expected"] => {}
            Err(e) if c["error"] == e.to_string() => {}
            result => failures.push(format!(
                "{i} {}: expected error {} actual {:?}",
                c["kind"],
                c["error"],
                result.map(|r| if r.is_string() {
                    json!(r.as_str().unwrap().len())
                } else {
                    r
                })
            )),
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
#[test]
fn real_file_watcher_notices_edits_deletion_and_recreation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chart.html");
    std::fs::write(&path, "initial").unwrap();
    let watch = v::watch(
        dir.path(),
        "chart.html",
        &v::Options {
            interval: Some(Duration::from_millis(50)),
            ..Default::default()
        },
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(60));
    std::fs::write(&path, "changed size").unwrap();
    watch.events.recv_timeout(Duration::from_secs(2)).unwrap();
    std::fs::remove_file(&path).unwrap();
    watch.events.recv_timeout(Duration::from_secs(2)).unwrap();
    std::fs::write(&path, "new").unwrap();
    watch.events.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(watch);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_cef_opaque_visualization_resize_followup_and_csp() -> anyhow::Result<()> {
    use backchat_core::{
        browser::BrowserService, mcp_app_browser::ResourceServer, mcp_apps::Documents,
    };
    let executable = std::env::var_os("BACKCHAT_BROWSER_EXECUTABLE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(4)
                .unwrap()
                .join("delivery/BackchatBrowser148.app/Contents/MacOS/BackchatBrowser")
        });
    anyhow::ensure!(
        executable.is_file(),
        "CEF test requires actual bundled browser"
    );
    let root = tempfile::tempdir()?;
    let docs = Arc::new(Documents::default());
    let resources = ResourceServer::start(docs.clone()).await?;
    let service = BrowserService::spawn_with_executable(root.path(), &executable)?;
    let fragment = r#"<div style="height:180px"><button id="follow" style="position:absolute;left:0;top:0;width:200px;height:80px" onclick="let blocked=false;try{parent.document.body}catch(e){blocked=true}window.openma.sendFollowUpMessage({prompt:JSON.stringify({prompt:'Follow-up 世界',blocked,origin:origin,hasNode:typeof require!=='undefined'})})">Continue</button></div>"#;
    let (mut tab, mut channel) = v::browser::Channel::create(
        &service,
        &resources,
        &docs,
        &v::document(fragment, &json!({})),
    )?;

    let mut height = 0.;
    let mut follow = None;
    let mut clicked = false;

    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        for event in tab.poll() {
            if let Some(e) = channel.event(&event) {
                if e["type"] == "resize" {
                    height = e["height"].as_f64().unwrap_or(0.)
                }
                if e["type"] == "follow-up" {
                    follow = Some(e["prompt"].clone())
                }
            }
        }
        if height > 1. && !clicked {
            tab.send(json!({"op":"resize","width":800,"height":height as u32}))?;
            tokio::time::sleep(Duration::from_millis(100)).await;
            service.cdp(
                &tab.id,
                "Input.dispatchMouseEvent",
                json!({"type":"mouseMoved","x":30,"y":30}),
                Duration::from_secs(2),
            )?;
            service.cdp(
                &tab.id,
                "Input.dispatchMouseEvent",
                json!({"type":"mousePressed","button":"left","clickCount":1,"x":30,"y":30}),
                Duration::from_secs(2),
            )?;
            service.cdp(
                &tab.id,
                "Input.dispatchMouseEvent",
                json!({"type":"mouseReleased","button":"left","clickCount":1,"x":30,"y":30}),
                Duration::from_secs(2),
            )?;
            clicked = true;
        }
        if follow.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(height >= 180., "height={height}");
    let proof: Value = serde_json::from_str(
        follow
            .as_ref()
            .and_then(Value::as_str)
            .expect("real iframe click must reach host"),
    )?;
    assert_eq!(
        proof,
        json!({"prompt":"Follow-up 世界","blocked":true,"origin":"null","hasNode":false})
    );
    drop(tab);
    Ok(())
}

fn inline_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for p in [
        "work/sub",
        "external/old/sub",
        "external/new/sub",
        "work/dir.html",
    ] {
        std::fs::create_dir_all(root.join(p)).unwrap();
    }
    for (p, b) in [
        ("work/ok.html", b"<p>local</p>".as_slice()),
        ("work/sub/utf.html", &[0x61, 0xef, 0xbb, 0xbf, 0xff]),
        ("external/old/sub/remote.html", b"older"),
        ("external/new/sub/remote.html", b"newer"),
        ("outside.html", b"outside"),
    ] {
        std::fs::write(root.join(p), b).unwrap();
    }
    for (p, n) in [
        ("external/old/sub/remote.html", 1),
        ("external/new/sub/remote.html", 2),
    ] {
        std::fs::File::options()
            .write(true)
            .open(root.join(p))
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(n)),
            )
            .unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("outside.html"), root.join("work/escape.html")).unwrap();
    std::fs::write(root.join("work/huge.html"), vec![b'x'; 2 * 1024 * 1024 + 1]).unwrap();
    dir
}
