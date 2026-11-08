#![cfg(all(feature = "test-fixtures", target_os = "macos"))]
use anyhow::Result;
use backchat_core::{
    app_update::AppUpdater,
    app_update_installer::{InstallContext, select_zip},
};
use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
fn contents(version: &str, identifier: &str, fail: bool) -> Vec<(String, Vec<u8>, u32)> {
    vec![
 ("Contents/Info.plist".into(),format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{identifier}</string><key>CFBundleShortVersionString</key><string>{version}</string><key>CFBundleExecutable</key><string>Backchat</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>").into_bytes(),0o644),
 ("Contents/Resources/build-manifest.json".into(),json!({"version":version,"executablePaths":{"desktop":"Contents/MacOS/Backchat"}}).to_string().into_bytes(),0o644),
 ("Contents/MacOS/Backchat".into(),if fail{b"#!/bin/sh\nexit 37\n".to_vec()}else{format!("#!/bin/sh\nprintf '%s' '{version}' > \"$1\"\n").into_bytes()},0o755),
 ("Contents/Resources/Unicode 中文.txt".into(),"真实文件校验 🦀".as_bytes().to_vec(),0o644)]
}
fn app(path: &Path, version: &str) -> Result<()> {
    for (name, data, mode) in contents(version, "ai.openma.backchat.native", false) {
        let file = path.join(name);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(&file, data)?;
        fs::set_permissions(file, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}
fn archive(version: &str, identifier: &str, fail: bool, escape: bool) -> Result<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data, mode) in contents(version, identifier, fail) {
        zip.start_file(
            format!("Backchat.app/{name}"),
            zip::write::SimpleFileOptions::default().unix_permissions(mode),
        )?;
        zip.write_all(&data)?;
    }
    if escape {
        zip.start_file(
            "Backchat.app/../outside.txt",
            zip::write::SimpleFileOptions::default(),
        )?;
        zip.write_all(b"escape")?;
    } else {
        zip.add_symlink(
            "Backchat.app/Contents/Resources/text-link",
            "Unicode 中文.txt",
            zip::write::SimpleFileOptions::default(),
        )?;
    }
    Ok(zip.finish()?.into_inner())
}
fn manifest(bytes: &[u8]) -> Value {
    json!({"version":"0.0.21","files":[{"url":"Backchat-arm64.zip","sha512":base64::engine::general_purpose::STANDARD.encode(Sha512::digest(bytes)),"size":bytes.len()}]})
}
fn serve(
    bytes: Vec<u8>,
    manifest: Value,
    include_manifest: bool,
) -> Result<(String, thread::JoinHandle<()>)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = format!("http://{}", listener.local_addr()?);
    let handle = thread::spawn(move || {
        for path in if include_manifest {
            vec!["/latest-mac.yml", "/Backchat-arm64.zip"]
        } else {
            vec!["/Backchat-arm64.zip"]
        } {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = [0u8; 4096];
            let n = stream.read(&mut req).unwrap();
            assert!(
                std::str::from_utf8(&req[..n])
                    .unwrap()
                    .starts_with(&format!("GET {path} "))
            );
            let body = if path.ends_with(".yml") {
                serde_yaml::to_string(&manifest).unwrap().into_bytes()
            } else {
                bytes.clone()
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            for chunk in body.chunks(79) {
                stream.write_all(chunk).unwrap();
            }
        }
    });
    Ok((address, handle))
}
fn wait_receipt(path: &Path) -> Result<Value> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !path.exists() {
        anyhow::ensure!(Instant::now() < deadline, "helper receipt timeout");
        thread::sleep(Duration::from_millis(25));
    }
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
#[test]
fn automatic_download_ready_and_prompt_lifecycle_matches_original() -> Result<()> {
    let root = tempfile::tempdir()?;
    let target = root.path().join("Backchat.app");
    app(&target, "0.0.20")?;
    let context = InstallContext::fixture(target, root.path().join("cache"), root.path().into())?;
    let bytes = archive("0.0.21", "ai.openma.backchat.native", false, false)?;
    let (url, server) = serve(bytes.clone(), manifest(&bytes), true)?;
    let updater = AppUpdater::from_identity(
        json!({"version":"0.0.20","channel":"stable","build":0,"commit":"","signed":true}),
        true,
        None,
        Some(&url),
    )?
    .with_fixture_install(context);
    let state = updater.check();
    assert_eq!(state["status"], "ready", "{state}");
    assert_eq!(state["available"]["version"], "0.0.21");
    assert!(updater.claim_prompt(true));
    assert!(!updater.clone().claim_prompt(false));
    updater.finish_prompt();
    assert!(
        !updater.claim_prompt(true),
        "Later must not re-prompt automatically for same version"
    );
    assert!(
        updater.claim_prompt(false),
        "About button can retry declined prompt"
    );
    updater.finish_prompt();
    server.join().unwrap();
    Ok(())
}
#[test]
fn real_helper_waits_for_parent_then_replaces_and_relaunches() -> Result<()> {
    handoff(false)
}
#[test]
fn real_helper_rolls_back_when_new_application_cannot_restart() -> Result<()> {
    handoff(true)
}
fn handoff(fail: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let target = root.path().join("Backchat.app");
    app(&target, "0.0.20")?;
    let context = InstallContext::fixture(
        target.clone(),
        root.path().join("cache"),
        root.path().into(),
    )?;
    let bytes = archive("0.0.21", "ai.openma.backchat.native", fail, false)?;
    let info = manifest(&bytes);
    let (url, server) = serve(bytes, info.clone(), false)?;
    let prepared = context.download(&info, &url)?;
    server.join().unwrap();
    let mut parent = Command::new("/bin/sleep")
        .arg("30")
        .stdin(Stdio::null())
        .spawn()?;
    let launched = root.path().join("relaunched.txt");
    context.launch_fixture_handoff(
        &prepared,
        Path::new(env!("CARGO_BIN_EXE_backchat-update-helper")),
        parent.id(),
        Some(launched.clone()),
    )?;
    let old = fs::read_to_string(target.join("Contents/MacOS/Backchat"))?;
    assert!(old.contains("0.0.20"));
    assert!(
        !launched.exists(),
        "must not restart before parent shutdown"
    );
    parent.kill()?;
    parent.wait()?;
    let receipt = wait_receipt(
        &prepared
            .archive
            .parent()
            .unwrap()
            .join("install.receipt.json"),
    )?;
    if fail {
        assert_eq!(receipt["status"], "error");
        assert!(
            receipt["error"]
                .as_str()
                .unwrap()
                .contains("restored previous version")
        );
        assert!(
            receipt["error"]
                .as_str()
                .unwrap()
                .contains("fixture restart failed")
        );
        assert_eq!(
            fs::read_to_string(target.join("Contents/MacOS/Backchat"))?,
            old
        );
    } else {
        assert_eq!(receipt["status"], "installed", "{receipt}");
        assert_eq!(fs::read_to_string(&launched)?, "0.0.21");
        assert_eq!(
            fs::read_to_string(target.join("Contents/Resources/text-link"))?,
            "真实文件校验 🦀"
        );
    }
    assert!(
        !root
            .path()
            .read_dir()?
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with(".backchat-"))
    );
    Ok(())
}
#[test]
fn checksum_identity_and_archive_path_fail_before_install() -> Result<()> {
    for variant in ["checksum", "identity", "traversal"] {
        let root = tempfile::tempdir()?;
        let target = root.path().join("Backchat.app");
        app(&target, "0.0.20")?;
        let context = InstallContext::fixture(
            target.clone(),
            root.path().join("cache"),
            root.path().into(),
        )?;
        let bytes = archive(
            "0.0.21",
            if variant == "identity" {
                "ai.openma.backchat.electron"
            } else {
                "ai.openma.backchat.native"
            },
            false,
            variant == "traversal",
        )?;
        let mut info = manifest(&bytes);
        if variant == "checksum" {
            info["files"][0]["sha512"] =
                json!(base64::engine::general_purpose::STANDARD.encode([0u8; 64]));
        }
        let (url, server) = serve(bytes, info.clone(), false)?;
        let error = context.download(&info, &url).unwrap_err().to_string();
        assert!(
            match variant {
                "checksum" => error.contains("checksum"),
                "identity" => error.contains("identifier mismatch"),
                _ => error.contains("escapes application"),
            },
            "{variant}: {error}"
        );
        server.join().unwrap();
        assert!(fs::read_to_string(target.join("Contents/MacOS/Backchat"))?.contains("0.0.20"));
        assert_eq!(
            fs::read_dir(root.path().join("cache"))?.count(),
            0,
            "failed downloads must be removed"
        );
    }
    Ok(())
}
#[test]
fn architecture_choice_matches_electron_mac_updater() {
    let info = json!({"files":[{"url":"Backchat-x64.zip"},{"url":"Backchat-arm64.dmg"},{"url":"Backchat-arm64.zip"}]});
    assert_eq!(
        select_zip(&info, true).unwrap()["url"],
        "Backchat-arm64.zip"
    );
    assert_eq!(select_zip(&info, false).unwrap()["url"], "Backchat-x64.zip");
    assert!(select_zip(&json!({"files":[{"url":"Backchat-arm64.dmg"}]}), true).is_err());
}
