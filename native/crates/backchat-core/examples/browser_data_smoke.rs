use backchat_core::browser::BrowserService;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    time::{Duration, Instant},
};
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let executable = PathBuf::from(args.next().unwrap());
    let root = PathBuf::from(args.next().unwrap());
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let origin = format!("http://{}", listener.local_addr()?);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut bytes = [0; 8192];
            let n = stream.read(&mut bytes).unwrap_or(0);
            let request = String::from_utf8_lossy(&bytes[..n]);
            let download = request.starts_with("GET /download ");
            let body = if download {
                "actual-download\n"
            } else {
                "<title>Data smoke</title><input id='value'><a id='download' href='/download'>Download</a>"
            };
            let headers = if download {
                "Content-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"native-test.txt\"\r\n"
            } else {
                "Content-Type: text/html; charset=utf-8\r\n"
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let service = BrowserService::spawn_with_executable(&root, &executable)?;
    service.send(json!({"op":"settings","browser":{"download_path":root.join("downloads"),"ask_before_download":false}}))?;
    let mut tab = service.create_tab(&origin, 800, 600)?;
    let start = Instant::now();
    while tab.title != "Data smoke" {
        tab.poll();
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(20),
            "page did not load"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let eval = |expression: &str| {
        service.cdp(
            &tab.id,
            "Runtime.evaluate",
            json!({"expression":expression,"returnByValue":true}),
            Duration::from_secs(10),
        )
    };
    eval("document.cookie='native=one; path=/';localStorage.setItem('native','one')")?;
    service.clear_profile_data(true, true)?;
    let cleared = eval("[document.cookie,localStorage.getItem('native')]")?;
    anyhow::ensure!(
        cleared["result"]["value"] == json!(["", null]),
        "site storage did not clear: {cleared}"
    );
    eval("document.querySelector('#download').click()")?;
    let start = Instant::now();
    let path = loop {
        let events = tab.poll();
        if let Some(path) = events
            .iter()
            .filter(|v| v["event"] == "downloads")
            .flat_map(|v| v["downloads"].as_array().into_iter().flatten())
            .find(|v| v["state"] == "completed")
            .and_then(|v| v["savePath"].as_str())
        {
            break PathBuf::from(path);
        }
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(20),
            "download did not complete"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    anyhow::ensure!(
        std::fs::read_to_string(&path)? == "actual-download\n",
        "download contents changed"
    );
    println!(
        "{}",
        json!({"real_http":true,"cookie_clear":true,"local_storage_clear":true,"download_completed":true,"download_contents_match":true})
    );
    Ok(())
}
