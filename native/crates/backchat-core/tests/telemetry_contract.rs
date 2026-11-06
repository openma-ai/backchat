use backchat_core::{
    diagnostics::{Diagnostics, Retention},
    telemetry as t,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
fn equivalent(a: &Value, b: &Value) {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => assert_eq!(a.as_f64(), b.as_f64()),
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(b) {
                equivalent(a, b)
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            assert_eq!(a.len(), b.len(), "{a:?} vs {b:?}");
            for (k, a) in a {
                equivalent(a, b.get(k).unwrap_or_else(|| panic!("missing {k}")))
            }
        }
        _ => assert_eq!(a, b),
    }
}
#[test]
fn original_config_decoder_and_official_sdk_wire() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../fixtures/telemetry.json")).unwrap();
    for (i, c) in fixture["configs"].as_array().unwrap().iter().enumerate() {
        assert_eq!(
            t::resolve(&c["env"], &c["settings"]),
            c["expected"],
            "config {i}"
        )
    }
    for (i, c) in fixture["cases"].as_array().unwrap().iter().enumerate() {
        let spans = t::decode(&c["input"], "test");
        equivalent(&json!(spans), &c["decoded"]);
        equivalent(
            &json!(spans.iter().map(t::summary).collect::<Vec<_>>()),
            &c["summaries"],
        );
        let wire = t::wire::json(&spans);
        equivalent(&wire, &c["wire"]);
        let bytes = t::wire::protobuf(&wire);
        let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex, c["protobuf"].as_str().unwrap(), "protobuf case {i}")
    }
}
#[test]
fn actual_http_export_and_private_local_summary() {
    for protocol in ["http/json", "http/protobuf"] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/v1/traces", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut buf = vec![];
            let mut tmp = [0; 4096];
            loop {
                let n = stream.read(&mut tmp).unwrap();
                buf.extend(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|b| b == b"\r\n\r\n") {
                    let h = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                    let size = h
                        .lines()
                        .find_map(|s| s.strip_prefix("content-length: "))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    if buf.len() >= pos + 4 + size {
                        break;
                    }
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
            tx.send(buf).unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let tele = t::Telemetry::new(
            dir.path(),
            "test",
            json!({}),
            json!({"BACKCHAT_ENABLE_TELEMETRY":"true","OTEL_EXPORTER_OTLP_TRACES_ENDPOINT":endpoint,"OTEL_EXPORTER_OTLP_TRACES_PROTOCOL":protocol,"OTEL_EXPORTER_OTLP_HEADERS":"authorization=private-secret"}),
        );
        let fixture: Value =
            serde_json::from_str(include_str!("../../../fixtures/telemetry.json")).unwrap();
        assert_eq!(tele.ingest(&fixture["cases"][0]["input"]), 1);
        tele.flush();
        let request = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let text = String::from_utf8_lossy(&request);
        assert!(text.contains("authorization: private-secret"));
        assert!(text.contains(if protocol == "http/json" {
            "application/json"
        } else {
            "application/x-protobuf"
        }));
        let log = std::fs::read_to_string(dir.path().join("logs/backchat.log")).unwrap();
        assert!(log.contains("span.end"));
        assert!(!log.contains("private-secret"));
        tele.apply_settings(&json!({}));
        assert_eq!(tele.ingest(&fixture["cases"][0]["input"]), 1);
        tele.flush();
    }
}
#[test]
fn diagnostics_rotation_and_source_crash_fields() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("logs")).unwrap();
    std::fs::write(dir.path().join("logs/unrelated.log"), "preserve").unwrap();
    let log = Diagnostics::open(
        dir.path(),
        Retention {
            max_file_bytes: 150,
            max_total_bytes: 400,
            max_age_days: 7,
        },
    )
    .unwrap();
    for i in 0..10 {
        log.record("fixture", json!({"i":i}), "info", "main")
    }
    log.renderer_crash(&json!({"source":"render-process-gone","message":"Crash","componentStack":"Component","exitCode":0,"reason":"crashed"}));
    log.flush();
    let rows = std::fs::read_to_string(dir.path().join("logs/backchat.log")).unwrap();
    let last: Value = serde_json::from_str(rows.lines().last().unwrap()).unwrap();
    assert_eq!(last["event"], "app.renderer_crash");
    assert_eq!(last["component_stack"], "Component");
    assert_eq!(last["exit_code"], 0);
    assert!(dir.path().join("logs/unrelated.log").exists());
    assert!(std::fs::read_dir(dir.path().join("logs")).unwrap().count() > 2)
}
#[test]
fn runtime_spans_never_include_prompt_or_tool_payload() {
    let dir = tempfile::tempdir().unwrap();
    let tele = t::Telemetry::new(dir.path(), "test", json!({}), json!({}));
    tele.session_starting("s", "agent", json!({"backchat.acp.resumed":false}));
    for msg in [
        json!({"type":"session.ready","session_id":"s","acp_session_id":"a"}),
        json!({"type":"session.prompt_accepted","session_id":"s","turn_id":"t","text":"private prompt 你好"}),
        json!({"type":"session.event","session_id":"s","turn_id":"t","event":{"sessionUpdate":"tool_call","toolCallId":"tool","kind":"read","title":"private path","status":"completed"}}),
        json!({"type":"session.complete","session_id":"s","turn_id":"t","stop_reason":"end_turn"}),
    ] {
        tele.observe(&msg)
    }
    tele.flush();
    let log = std::fs::read_to_string(dir.path().join("logs/backchat.log")).unwrap();
    assert!(!log.contains("private prompt"));
    assert!(!log.contains("private path"));
    for name in ["create_agent", "invoke_agent", "execute_tool"] {
        assert!(log.contains(name), "{name}")
    }
}
