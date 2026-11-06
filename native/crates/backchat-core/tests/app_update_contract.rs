use backchat_core::app_update::*;
use serde_json::{Value, json};
fn equivalent(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equivalent(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|b| equivalent(v, b)))
        }
        _ => a == b,
    }
}
#[test]
fn original_update_rules() {
    let rows: Value =
        serde_json::from_str(include_str!("../../../fixtures/app-update-oracle.json")).unwrap();
    for r in rows.as_array().unwrap() {
        let a = &r["args"];
        let result: Result<Value, String> = match r["fn"].as_str().unwrap() {
            "parseAppVersion" => Ok(parse_version(a[0].as_str().unwrap()).unwrap_or(Value::Null)),
            "buildFromVersion" => Ok(build_from_version(a[0].as_str().unwrap())),
            "compareAppVersions" => Ok(json!(compare_versions(
                a[0].as_str().unwrap(),
                a[1].as_str().unwrap()
            ))),
            "parseUpdateIdentity" => Ok(identity(&a[0], a[1].as_str().unwrap())),
            "feedForChannel" => feed(
                a[0].as_str().unwrap(),
                a[1]["BACKCHAT_UPDATE_FEED_URL"].as_str(),
                "openma-ai/backchat",
            )
            .map_err(|e| e.to_string()),
            "canInstallUpdate" => Ok(install_rule(
                a[0]["platform"].as_str().unwrap(),
                a[0]["packaged"] == true,
                a[0]["signed"] == true,
                a[0]["appBundlePath"].as_str(),
            )),
            "appBundlePathFromExecutable" => Ok(json!(bundle_from_executable(
                a[0].as_str().unwrap(),
                a[1].as_str().unwrap()
            ))),
            "updateErrorCode" => Ok(json!(error_code(a[0].as_str().unwrap()))),
            _ => panic!("unknown case"),
        };
        if let Some(error) = r.get("error") {
            assert_eq!(json!(result.unwrap_err()), *error, "{r}")
        } else {
            assert!(equivalent(&result.unwrap(), &r["value"]), "{r}")
        }
    }
}
#[test]
fn unsigned_check_reads_real_http_feed_without_installing() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for (version, code) in [
            ("0.0.21", 200),
            ("0.0.19", 200),
            ("broken", 200),
            ("0.0.21", 500),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut b = [0; 4096];
            let n = stream.read(&mut b).unwrap();
            assert!(
                std::str::from_utf8(&b[..n])
                    .unwrap()
                    .starts_with("GET /latest-mac.yml ")
            );
            let body = format!(
                "version: {version}\nfiles:\n  - url: Backchat.zip\n    sha512: example\n    size: 9\n"
            );
            write!(
                stream,
                "HTTP/1.1 {code} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let s = AppUpdater::from_identity(
        identity(&json!({"channel":"stable","signed":false}), "0.0.20"),
        true,
        Some("/Applications/Backchat.app"),
        Some(&address),
    )
    .unwrap();
    assert_eq!(s.snapshot()["installBlock"], "unsigned");
    let v = s.check();
    assert_eq!(v["status"], "available");
    assert_eq!(v["available"]["version"], "0.0.21");
    assert_eq!(v["canInstall"], false);
    assert_eq!(s.check()["status"], "upToDate");
    assert_eq!(s.check()["errorCode"], "manifest");
    assert_eq!(s.check()["errorCode"], "manifest");
    server.join().unwrap();
    let dev = AppUpdater::from_identity(
        identity(&Value::Null, "0.0.20"),
        false,
        None,
        Some(&address),
    )
    .unwrap();
    assert_eq!(dev.check(), dev.snapshot());
    assert_eq!(dev.snapshot()["status"], "idle");
}
