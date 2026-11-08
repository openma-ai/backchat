//! Native update transport and post-quit replacement. Never executes downloaded code
//! before checking its bundle identity and signature against the running application.
use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
const MAX_DOWNLOAD: u64 = 4 * 1024 * 1024 * 1024;
const MAX_EXTRACT: u64 = 12 * 1024 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstallContext {
    pub target: PathBuf,
    pub cache: PathBuf,
    #[serde(default)]
    fixture_root: Option<PathBuf>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreparedUpdate {
    pub candidate: PathBuf,
    pub version: String,
    pub archive: PathBuf,
}
#[derive(Debug, Serialize, Deserialize)]
struct Handoff {
    context: InstallContext,
    update: PreparedUpdate,
    parent: u32,
    source_version: String,
    source_executable_sha512: String,
    #[serde(default)]
    fixture_relaunch: Option<PathBuf>,
}
fn private_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        ensure!(
            fs::symlink_metadata(path)?.uid() == unsafe { libc::geteuid() },
            "install directory has another owner"
        );
    }
    ensure!(
        !fs::symlink_metadata(path)?.file_type().is_symlink(),
        "install directory cannot be a symlink"
    );
    Ok(())
}
fn private_write(path: &Path, data: &[u8]) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut f = opts.open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}
fn sha512(path: &Path) -> Result<String> {
    let mut reader = File::open(path)?;
    let mut hash = Sha512::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(base64::engine::general_purpose::STANDARD.encode(hash.finalize()))
}
fn command(cmd: &str, args: &[&std::ffi::OsStr]) -> Result<String> {
    let result = Command::new(cmd)
        .args(args)
        .output()
        .with_context(|| format!("install: cannot run {cmd}"))?;
    ensure!(
        result.status.success(),
        "install verification failed: {}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}
fn plist(path: &Path, key: &str) -> Result<String> {
    command(
        "/usr/libexec/PlistBuddy",
        &[
            "-c".as_ref(),
            format!("Print :{key}").as_ref(),
            path.join("Contents/Info.plist").as_os_str(),
        ],
    )
    .map(|s| s.trim().to_owned())
}
fn bundle_identity(path: &Path) -> Result<(String, String, String)> {
    Ok((
        plist(path, "CFBundleIdentifier")?,
        plist(path, "CFBundleShortVersionString")?,
        plist(path, "CFBundleExecutable")?,
    ))
}
fn developer_identity(path: &Path) -> Result<(String, String)> {
    command(
        "/usr/bin/codesign",
        &[
            "--verify".as_ref(),
            "--deep".as_ref(),
            "--strict".as_ref(),
            path.as_os_str(),
        ],
    )?;
    let out = Command::new("/usr/bin/codesign")
        .args(["--display", "--verbose=4"])
        .arg(path)
        .output()?;
    ensure!(
        out.status.success(),
        "install signature metadata unavailable"
    );
    let details = String::from_utf8_lossy(&out.stderr);
    let field = |name: &str| {
        details
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .map(str::to_owned)
    };
    let team = field("TeamIdentifier=")
        .filter(|v| !v.is_empty() && v != "not set")
        .context("install requires a Developer ID signature")?;
    ensure!(
        details
            .lines()
            .any(|l| l.starts_with("Authority=Developer ID Application:")),
        "install requires a Developer ID Application signature"
    );
    Ok((
        field("Identifier=").context("install signature identifier missing")?,
        team,
    ))
}
impl InstallContext {
    pub fn production(target: PathBuf, cache: PathBuf) -> Self {
        Self {
            target,
            cache,
            fixture_root: None,
        }
    }
    #[cfg(feature = "test-fixtures")]
    pub fn fixture(target: PathBuf, cache: PathBuf, root: PathBuf) -> Result<Self> {
        let this = Self {
            target,
            cache,
            fixture_root: Some(fs::canonicalize(root)?),
        };
        this.validate_location()?;
        Ok(this)
    }
    fn validate_location(&self) -> Result<()> {
        if let Some(root) = &self.fixture_root {
            ensure!(
                cfg!(feature = "test-fixtures"),
                "install fixture policy is disabled in production"
            );
            let root = fs::canonicalize(root)?;
            let target = fs::canonicalize(&self.target)?;
            ensure!(
                target.starts_with(&root) && target != root,
                "install fixture target must stay inside isolated fixture root"
            );
            ensure!(
                fs::canonicalize(
                    self.cache
                        .parent()
                        .context("install cache parent missing")?
                )?
                .starts_with(&root),
                "install fixture cache must stay inside isolated fixture root"
            );
        } else {
            ensure!(
                super::app_update::install_rule("darwin", true, true, self.target.to_str())["ok"]
                    == true,
                "install target must be directly inside /Applications"
            );
        }
        ensure!(
            !fs::symlink_metadata(&self.target)?.file_type().is_symlink(),
            "install target cannot be a symlink"
        );
        Ok(())
    }
    fn validate_bundle(&self, candidate: &Path, version: &str) -> Result<()> {
        self.validate_location()?;
        let (identifier, old_version, exe) = bundle_identity(&self.target)?;
        let (new_identifier, new_version, new_exe) = bundle_identity(candidate)?;
        ensure!(
            identifier == "ai.openma.backchat.native" && new_identifier == identifier,
            "install bundle identifier mismatch (Electron releases are not native updates)"
        );
        ensure!(
            new_version == version
                && super::app_update::compare_versions(version, &old_version)
                    .is_some_and(|n| n > 0.),
            "install version must match the manifest and be newer"
        );
        ensure!(
            exe == "Backchat"
                && new_exe == exe
                && candidate.join("Contents/MacOS/Backchat").is_file(),
            "install executable mismatch"
        );
        let manifest: Value = serde_json::from_slice(
            &fs::read(candidate.join("Contents/Resources/build-manifest.json"))
                .context("install native build manifest missing")?,
        )?;
        ensure!(
            manifest["version"] == version
                && manifest["executablePaths"]["desktop"] == "Contents/MacOS/Backchat",
            "install native build manifest mismatch"
        );
        if self.fixture_root.is_none() {
            let old = developer_identity(&self.target)?;
            let new = developer_identity(candidate)?;
            ensure!(
                old == new,
                "install signing identity differs from the running application"
            );
        }
        Ok(())
    }
    pub fn download(&self, manifest: &Value, feed: &str) -> Result<PreparedUpdate> {
        self.validate_location()?;
        private_dir(&self.cache)?;
        let version = manifest["version"]
            .as_str()
            .context("update manifest version missing")?;
        let file = select_zip(manifest, cfg!(target_arch = "aarch64"))?;
        let base = url::Url::parse(&format!("{}/", feed.trim_end_matches('/')))?;
        let address = base.join(
            file["url"]
                .as_str()
                .context("update manifest URL missing")?,
        )?;
        ensure!(
            address.username().is_empty() && address.password().is_none(),
            "update manifest URL contains credentials"
        );
        ensure!(
            address.scheme() == "https"
                || (address.scheme() == "http"
                    && matches!(address.host_str(), Some("127.0.0.1" | "localhost" | "::1"))),
            "update manifest download must use HTTPS"
        );
        let checksum = file["sha512"]
            .as_str()
            .context("update manifest sha512 missing")?;
        ensure!(
            base64::engine::general_purpose::STANDARD
                .decode(checksum)
                .is_ok_and(|v| v.len() == 64),
            "update manifest sha512 is invalid"
        );
        let directory = self.cache.join(uuid::Uuid::new_v4().to_string());
        private_dir(&directory)?;
        let result = (|| -> Result<PreparedUpdate> {
            let partial = directory.join("update.zip.part");
            let client = reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .timeout(Duration::from_secs(30 * 60))
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    let u = attempt.url();
                    if u.scheme() == "https"
                        || (u.scheme() == "http"
                            && matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "::1")))
                    {
                        if attempt.previous().len() < 10 {
                            attempt.follow()
                        } else {
                            attempt.error("too many update redirects")
                        }
                    } else {
                        attempt.error("update redirect must use HTTPS")
                    }
                }))
                .build()?;
            let mut response = client.get(address).send()?.error_for_status()?;
            ensure!(
                response.content_length().unwrap_or(0) <= MAX_DOWNLOAD,
                "update archive is too large"
            );
            let mut out = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&partial)?;
            let mut hash = Sha512::new();
            let mut length = 0u64;
            let mut buf = [0u8; 65536];
            loop {
                let n = response.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                length += n as u64;
                ensure!(length <= MAX_DOWNLOAD, "update archive is too large");
                hash.update(&buf[..n]);
                out.write_all(&buf[..n])?;
            }
            out.sync_all()?;
            drop(out);
            ensure!(
                file["size"].as_u64().is_none_or(|v| v == length),
                "update checksum size mismatch"
            );
            ensure!(
                base64::engine::general_purpose::STANDARD.encode(hash.finalize()) == checksum,
                "update sha512 checksum mismatch"
            );
            let archive = directory.join("update.zip");
            fs::rename(partial, &archive)?;
            let extracted = directory.join("extracted");
            private_dir(&extracted)?;
            let candidate = extract_bundle(&archive, &extracted)?;
            self.validate_bundle(&candidate, version)?;
            Ok(PreparedUpdate {
                candidate,
                version: version.into(),
                archive,
            })
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&directory);
        }
        result
    }
    pub fn launch_handoff(&self, update: &PreparedUpdate) -> Result<()> {
        let helper = self
            .target
            .join("Contents/MacOS/bin/backchat-update-helper");
        self.launch_handoff_with(update, &helper, std::process::id(), None)
    }
    fn launch_handoff_with(
        &self,
        update: &PreparedUpdate,
        helper: &Path,
        parent: u32,
        fixture_relaunch: Option<PathBuf>,
    ) -> Result<()> {
        self.validate_bundle(&update.candidate, &update.version)?;
        let (_, source_version, exe) = bundle_identity(&self.target)?;
        ensure!(
            helper.is_file(),
            "install helper is missing from the application"
        );
        let directory = update
            .archive
            .parent()
            .context("install update directory missing")?;
        let copy = directory.join("backchat-update-helper");
        fs::copy(helper, &copy)?;
        #[cfg(unix)]
        fs::set_permissions(&copy, fs::Permissions::from_mode(0o700))?;
        let plan = Handoff {
            context: self.clone(),
            update: update.clone(),
            parent,
            source_version,
            source_executable_sha512: sha512(&self.target.join("Contents/MacOS").join(exe))?,
            fixture_relaunch,
        };
        let path = directory.join("install.json");
        private_write(&path, &serde_json::to_vec(&plan)?)?;
        let mut child = Command::new(&copy)
            .arg("--install-plan")
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("install helper could not start")?;
        let ready = path.with_extension("ready");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if ready.exists() {
                return Ok(());
            }
            if let Some(status) = child.try_wait()? {
                bail!("install helper exited before handoff: {status}");
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                bail!("install helper did not acknowledge handoff");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    #[cfg(feature = "test-fixtures")]
    pub fn launch_fixture_handoff(
        &self,
        update: &PreparedUpdate,
        helper: &Path,
        parent: u32,
        relaunch: Option<PathBuf>,
    ) -> Result<()> {
        ensure!(
            self.fixture_root.is_some(),
            "install fixture policy required"
        );
        self.launch_handoff_with(update, helper, parent, relaunch)
    }
}
pub fn select_zip(manifest: &Value, arm64: bool) -> Result<Value> {
    let files = manifest["files"].as_array().cloned().unwrap_or_else(|| {
        vec![json!({"url":manifest["path"],"sha512":manifest["sha512"],"size":manifest["size"]})]
    });
    let has_arm = files
        .iter()
        .any(|v| v["url"].as_str().is_some_and(|v| v.contains("arm64")));
    files
        .into_iter()
        .filter(|v| {
            let is_arm = v["url"].as_str().is_some_and(|v| v.contains("arm64"));
            if arm64 && has_arm { is_arm } else { !is_arm }
        })
        .find(|v| {
            v["url"]
                .as_str()
                .is_some_and(|u| u.split(['?', '#']).next().unwrap_or(u).ends_with(".zip"))
        })
        .context("update manifest ZIP file not provided")
}
fn clean_relative(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            Component::ParentDir => {
                ensure!(out.pop(), "install archive path escapes application");
            }
            _ => bail!("install archive path must be relative"),
        }
    }
    Ok(out)
}
fn extract_bundle(archive: &Path, destination: &Path) -> Result<PathBuf> {
    let mut zip = zip::ZipArchive::new(File::open(archive)?)?;
    ensure!(zip.len() <= 200_000, "install archive has too many entries");
    let mut app: Option<String> = None;
    let mut total = 0u64;
    let mut links = vec![];
    let mut names = std::collections::HashSet::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let name = entry.name().to_owned();
        ensure!(
            !name.contains('\\') && !name.contains('\0'),
            "install archive path is invalid"
        );
        let path = Path::new(&name);
        ensure!(
            !path.components().any(|c| matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )),
            "install archive path escapes application"
        );
        let relative = clean_relative(path)?;
        let Some(top) = relative.components().next() else {
            continue;
        };
        let top = top.as_os_str().to_string_lossy().to_string();
        if top == "__MACOSX" {
            continue;
        }
        ensure!(
            top.ends_with(".app"),
            "install archive contains content outside application"
        );
        ensure!(
            app.as_ref().is_none_or(|v| v == &top),
            "install archive contains multiple applications"
        );
        app = Some(top);
        ensure!(
            names.insert(relative.to_string_lossy().to_lowercase()),
            "install archive contains conflicting paths"
        );
        total = total
            .checked_add(entry.size())
            .context("install archive size overflow")?;
        ensure!(total <= MAX_EXTRACT, "install archive expands beyond limit");
        let target = destination.join(&relative);
        let mode = entry.unix_mode().unwrap_or(0o644);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(p) = target.parent() {
            fs::create_dir_all(p)?;
        }
        if mode & 0o170000 == 0o120000 {
            ensure!(entry.size() <= 4096, "install archive symlink is too long");
            let mut link = String::new();
            entry.read_to_string(&mut link)?;
            let resolved = clean_relative(&relative.parent().unwrap().join(&link))?;
            ensure!(
                resolved.components().next() == relative.components().next(),
                "install archive symlink escapes application"
            );
            links.push((target, link));
            continue;
        }
        ensure!(
            mode & 0o170000 == 0 || mode & 0o170000 == 0o100000,
            "install archive contains unsupported file type"
        );
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        std::io::copy(&mut entry, &mut file)?;
        #[cfg(unix)]
        fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o777))?;
    }
    for (target, link) in links {
        #[cfg(unix)]
        std::os::unix::fs::symlink(link, target)?;
        #[cfg(not(unix))]
        bail!("install symlinks require macOS");
    }
    Ok(destination.join(app.context("install archive application missing")?))
}
fn copy_bundle(source: &Path, target: &Path) -> Result<()> {
    command("/usr/bin/ditto", &[source.as_os_str(), target.as_os_str()])?;
    Ok(())
}
fn install(plan: &Handoff) -> Result<()> {
    let ctx = &plan.context;
    ctx.validate_bundle(&plan.update.candidate, &plan.update.version)?;
    let (_, version, exe) = bundle_identity(&ctx.target)?;
    ensure!(
        version == plan.source_version
            && sha512(&ctx.target.join("Contents/MacOS").join(exe))?
                == plan.source_executable_sha512,
        "install running application changed after confirmation"
    );
    let parent = ctx
        .target
        .parent()
        .context("install application parent missing")?;
    let nonce = uuid::Uuid::new_v4().to_string();
    let stage = parent.join(format!(".backchat-update-{nonce}.app"));
    let backup = parent.join(format!(".backchat-backup-{nonce}.app"));
    let prepared = (|| -> Result<()> {
        copy_bundle(&plan.update.candidate, &stage)?;
        ctx.validate_bundle(&stage, &plan.update.version)?;
        Ok(())
    })();
    if let Err(error) = prepared {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }
    fs::rename(&ctx.target, &backup).context("install cannot move current application")?;
    if let Err(error) = fs::rename(&stage, &ctx.target) {
        let _ = fs::rename(&backup, &ctx.target);
        let _ = fs::remove_dir_all(&stage);
        return Err(error)
            .context("install could not replace application; restored previous version");
    }
    let restart = (|| -> Result<()> {
        if let Some(receipt) = &plan.fixture_relaunch {
            ensure!(
                cfg!(feature = "test-fixtures")
                    && ctx.fixture_root.as_ref().is_some_and(|root| receipt
                        .parent()
                        .and_then(|p| fs::canonicalize(p).ok())
                        .is_some_and(|p| p.starts_with(root))),
                "install fixture restart path invalid"
            );
            let executable = ctx.target.join("Contents/MacOS/Backchat");
            let status = Command::new(executable).arg(receipt).status()?;
            ensure!(status.success(), "install fixture restart failed");
        } else {
            command("/usr/bin/open", &["-n".as_ref(), ctx.target.as_os_str()])?;
        }
        Ok(())
    })();
    if let Err(error) = restart {
        let failed = parent.join(format!(".backchat-failed-{nonce}.app"));
        fs::rename(&ctx.target, &failed)
            .context("install restart failed and could not move failed update")?;
        fs::rename(&backup, &ctx.target).context("install restart failed and rollback failed")?;
        let _ = fs::remove_dir_all(failed);
        return Err(error).context("install restart failed; restored previous version");
    }
    let _ = fs::remove_dir_all(backup);
    Ok(())
}
pub fn run_handoff(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "install plan must be a regular file"
    );
    #[cfg(unix)]
    ensure!(
        metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0,
        "install plan permissions are not private"
    );
    let bytes = fs::read(path)?;
    ensure!(bytes.len() < 64 * 1024, "install plan is too large");
    let plan: Handoff = serde_json::from_slice(&bytes)?;
    plan.context
        .validate_bundle(&plan.update.candidate, &plan.update.version)?;
    ensure!(plan.parent > 1, "install parent process is invalid");
    private_write(&path.with_extension("ready"), b"ready")?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let result = (|| -> Result<()> {
        loop {
            #[cfg(unix)]
            let alive = unsafe { libc::kill(plan.parent as i32, 0) } == 0;
            #[cfg(not(unix))]
            let alive = false;
            if !alive {
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "install timed out waiting for application shutdown"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        install(&plan)
    })();
    let receipt = match &result {
        Ok(()) => json!({"status":"installed","version":plan.update.version}),
        Err(e) => json!({"status":"error","error":format!("{e:#}")}),
    };
    let _ = private_write(
        &path.with_extension("receipt.json"),
        &serde_json::to_vec_pretty(&receipt)?,
    );
    result
}

#[cfg(all(test,target_os="macos"))]
mod signature_tests {
    use super::*;
    #[test]
    fn production_signature_policy_rejects_real_adhoc_signed_application()->Result<()> {
        let root=tempfile::tempdir()?;let app=root.path().join("Unsigned.app");fs::create_dir_all(app.join("Contents/MacOS"))?;
        fs::copy("/usr/bin/true",app.join("Contents/MacOS/Backchat"))?;
        fs::write(app.join("Contents/Info.plist"),br#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>ai.openma.backchat.native</string><key>CFBundleExecutable</key><string>Backchat</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>"#)?;
        command("/usr/bin/codesign",&["--force".as_ref(),"--sign".as_ref(),"-".as_ref(),app.as_os_str()])?;
        command("/usr/bin/codesign",&["--verify".as_ref(),"--deep".as_ref(),"--strict".as_ref(),app.as_os_str()])?;
        assert!(developer_identity(&app).unwrap_err().to_string().contains("Developer ID"));Ok(())
    }
}
