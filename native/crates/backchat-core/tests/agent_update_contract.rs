use backchat_core::{agent_updates, installer::SetupService};
use serde_json::json;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    process::Command,
    sync::mpsc,
    time::Duration,
};
fn response(body: &str, status: u16) -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    let body = body.to_owned();
    std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = [0; 8192];
        let n = socket.read(&mut bytes).unwrap();
        tx.send(String::from_utf8_lossy(&bytes[..n]).into_owned())
            .unwrap();
        write!(
            socket,
            "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    (url, rx)
}
#[test]
fn npm_latest_uses_encoded_package_accept_and_next_mirror() {
    let (a, first) = response("failure", 503);
    let (b, second) = response(r#"{"dist-tags":{"latest":"2.3.4"}}"#, 200);
    assert_eq!(
        agent_updates::latest_npm("@scope/agent", &[a, b]),
        Some("2.3.4".into())
    );
    for rx in [first, second] {
        let request = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            request.starts_with("GET /%40scope%2Fagent HTTP/1.1"),
            "{request}"
        );
        assert!(
            request
                .to_lowercase()
                .contains("accept: application/vnd.npm.install-v1+json"),
            "{request}"
        );
    }
}
#[test]
fn managed_pi_reads_npm_latest_while_registry_agents_keep_registry_version() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("acp/bin")).unwrap();
    fs::write(root.path().join("acp/bin/fixture"), "fixture").unwrap();
    let meta = root.path().join("acp/registry/pi-acp");
    fs::create_dir_all(&meta).unwrap();
    fs::write(
        meta.join("install.json"),
        json!({"source":"registry","registryId":"pi-acp","shimName":"fixture","version":"1.0.0"})
            .to_string(),
    )
    .unwrap();
    let entry = json!({"id":"alias","registryId":"pi-acp","installSource":"registry","version":"9.0.0","spec":{"command":"fixture"},"registryDistribution":{"npx":{"package":"@scope/agent@latest"}}});
    let (url, rx) = response(r#"{"dist-tags":{"latest":"2.0.0"}}"#, 200);
    let state = agent_updates::read_with_registries(root.path(), &entry, &[url]);
    assert_eq!(state.latest_version.as_deref(), Some("2.0.0"));
    assert!(state.update_available);
    assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    let mut registry = entry;
    registry["registryId"] = json!("fixture");
    registry["id"] = json!("fixture");
    assert_eq!(
        agent_updates::read_with_registries(root.path(), &registry, &["http://127.0.0.1:1".into()])
            .latest_version
            .as_deref(),
        Some("9.0.0")
    );
}
#[cfg(unix)]
fn executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}
#[cfg(unix)]
#[test]
fn upgrade_requires_managed_install_and_pins_registry_version() {
    let root = tempfile::tempdir().unwrap();
    let npm = root.path().join("npm-fixture");
    executable(
        &npm,
        r##"#!/bin/sh
set -eu
[ "$1" = install ]
[ "$2" = --prefix ]
prefix=$3
for arg do last=$arg; done
[ "$last" = '@test/agent@2.0.0' ]
mkdir -p "$prefix/node_modules/@test/agent" "$prefix/node_modules/.bin"
printf '%s' '{"version":"2.0.0","bin":{"agent":"cli"}}' > "$prefix/node_modules/@test/agent/package.json"
printf '#!/bin/sh\nprintf managed-version-2' > "$prefix/node_modules/@test/agent/cli"
chmod +x "$prefix/node_modules/@test/agent/cli"
ln -s ../@test/agent/cli "$prefix/node_modules/.bin/agent"
"##,
    );
    fs::write(root.path().join("registry-cache.json"),json!({"fetchedAt":chrono::Utc::now().timestamp_millis(),"data":{"agents":[{"id":"fixture","name":"Fixture","version":"2.0.0","distribution":{"npx":{"package":"@test/agent@latest"}}}]}}).to_string()).unwrap();
    let service = SetupService::new(root.path().into()).with_tool("npm", npm);
    assert!(
        service
            .upgrade("fixture")
            .unwrap_err()
            .to_string()
            .contains("Fixture is not installed by Backchat")
    );
    let bin = root.path().join("acp/bin");
    fs::create_dir_all(&bin).unwrap();
    executable(
        &bin.join("openma-acp-fixture"),
        "#!/bin/sh\nprintf old-version",
    );
    let metadata = root.path().join("acp/registry/fixture");
    fs::create_dir_all(&metadata).unwrap();
    fs::write(metadata.join("install.json"),json!({"source":"registry","registryId":"fixture","shimName":"openma-acp-fixture","version":"1.0.0"}).to_string()).unwrap();
    let receipt = service.upgrade("fixture").unwrap();
    assert_eq!(receipt.version.as_deref(), Some("2.0.0"));
    assert_eq!(
        Command::new(receipt.command_path).output().unwrap().stdout,
        b"managed-version-2"
    );
}
