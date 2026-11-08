//! Original shared/app-update.ts identity, channel and installation rules.
//! Download and install retain the original state machine and require a signed native bundle.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub fn parse_version(v: &str) -> Option<Value> {
    let re = regex::Regex::new(
        r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-preview\.(0|[1-9][0-9]*))?$",
    )
    .unwrap();
    let c = re.captures(v)?;
    Some(
        json!({"major":c[1].parse::<f64>().ok()?,"minor":c[2].parse::<f64>().ok()?,"patch":c[3].parse::<f64>().ok()?,"previewBuild":c.get(4).and_then(|m|m.as_str().parse::<f64>().ok())}),
    )
}
pub fn compare_versions(a: &str, b: &str) -> Option<f64> {
    let (a, b) = (parse_version(a)?, parse_version(b)?);
    for k in ["major", "minor", "patch"] {
        if a[k] != b[k] {
            return Some(a[k].as_f64()? - b[k].as_f64()?);
        }
    }
    match (a["previewBuild"].as_f64(), b["previewBuild"].as_f64()) {
        (None, None) => Some(0.),
        (None, Some(_)) => Some(1.),
        (Some(_), None) => Some(-1.),
        (Some(a), Some(b)) => Some(a - b),
    }
}
pub fn build_from_version(v: &str) -> Value {
    parse_version(v)
        .and_then(|v| v.get("previewBuild").filter(|v| !v.is_null()).cloned())
        .unwrap_or(json!(0))
}
pub fn identity(value: &Value, version: &str) -> Value {
    let v = if parse_version(version).is_some() {
        version
    } else {
        "0.0.0"
    };
    if !value.is_object() && !value.is_array() {
        return json!({"version":v,"channel":"dev","build":0,"commit":"","signed":false});
    }
    let channel = match value["channel"].as_str() {
        Some(c @ ("stable" | "preview" | "dev")) => c,
        _ => "dev",
    };
    let build = value["build"]
        .as_f64()
        .filter(|n| n.fract() == 0. && *n >= 0. && *n <= 9_007_199_254_740_991.)
        .map(|n| json!(n))
        .unwrap_or_else(|| build_from_version(v));
    let commit = value["commit"]
        .as_str()
        .filter(|s| {
            (7..=64).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .unwrap_or("");
    json!({"version":v,"channel":channel,"build":build,"commit":commit,"signed":value["signed"]==true})
}
pub fn assert_feed_url(s: &str) -> Result<()> {
    let u = url::Url::parse(s).map_err(|_| anyhow::anyhow!("update feed url is invalid"))?;
    ensure!(
        u.username().is_empty() && u.password().is_none(),
        "update feed url cannot include credentials"
    );
    let host = u.host_str().unwrap_or("");
    ensure!(
        (u.scheme() == "https" && host == "github.com")
            || (matches!(u.scheme(), "http" | "https")
                && matches!(host, "127.0.0.1" | "localhost" | "::1")),
        "update feed url is not allowed"
    );
    Ok(())
}
pub fn feed(channel: &str, override_url: Option<&str>, repository: &str) -> Result<Value> {
    if channel == "dev" {
        return Ok(Value::Null);
    }
    let preview = channel == "preview";
    let url = override_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "https://github.com/{repository}/releases/{}",
                if preview {
                    "download/preview"
                } else {
                    "latest/download"
                }
            )
        });
    assert_feed_url(&url)?;
    Ok(
        json!({"url":url,"channel":if preview{"preview"}else{"latest"},"fileName":if preview{"preview-mac.yml"}else{"latest-mac.yml"},"allowPrerelease":preview}),
    )
}
pub fn install_rule(platform: &str, packaged: bool, signed: bool, bundle: Option<&str>) -> Value {
    let reason = if platform != "darwin" {
        Some("platform")
    } else if !packaged {
        Some("dev")
    } else if !signed {
        Some("unsigned")
    } else {
        let b = bundle.unwrap_or("").trim_end_matches('/');
        let valid = b.strip_prefix("/Applications/").is_some_and(|n| {
            n.ends_with(".app") && !n.contains('/') && !n.contains("..") && !n.is_empty()
        });
        if valid { None } else { Some("location") }
    };
    match reason {
        Some(r) => json!({"ok":false,"reason":r}),
        None => json!({"ok":true}),
    }
}
pub fn bundle_from_executable(exe: &str, platform: &str) -> Option<String> {
    if platform != "darwin" {
        return None;
    }
    let n = exe.replace('\\', "/");
    n.rfind(".app/Contents/MacOS/").map(|i| n[..i + 4].into())
}
pub fn error_code(message: &str) -> &'static str {
    let m = message.to_lowercase();
    if ["sha512", "sha256", "checksum"]
        .iter()
        .any(|s| m.contains(s))
    {
        "checksum"
    } else if ["yaml", "yml", "manifest", "channel file", "update info"]
        .iter()
        .any(|s| m.contains(s))
    {
        "manifest"
    } else if m.contains("install") {
        "install"
    } else {
        "network"
    }
}

#[derive(Clone)]
pub struct AppUpdater {
    state: Arc<Mutex<Value>>,
    feed: Value,
    install: Option<crate::app_update_installer::InstallContext>,
    prepared: Arc<Mutex<Option<crate::app_update_installer::PreparedUpdate>>>,
    checking: Arc<AtomicBool>,
    prompting: Arc<AtomicBool>,
    prompted: Arc<Mutex<Option<String>>>,
}
impl AppUpdater {
    pub fn from_identity(
        identity: Value,
        packaged: bool,
        bundle: Option<&str>,
        override_url: Option<&str>,
    ) -> Result<Self> {
        let rule = install_rule(
            if cfg!(target_os = "macos") {
                "darwin"
            } else {
                std::env::consts::OS
            },
            packaged,
            identity["signed"] == true,
            bundle,
        );
        let feed = feed(
            identity["channel"].as_str().unwrap_or("dev"),
            override_url,
            "openma-ai/backchat",
        )?;
        let mut s = identity;
        s["status"] = json!("idle");
        s["canInstall"] = rule["ok"].clone();
        s["installBlock"] = if rule["ok"] == true {
            json!("none")
        } else {
            rule["reason"].clone()
        };
        s["available"] = Value::Null;
        s["errorCode"] = Value::Null;
        s["checkedAt"] = Value::Null;
        if s["build"].as_f64() == Some(0.) {
            s["build"] = build_from_version(s["version"].as_str().unwrap_or(""));
        }
        Ok(Self {
            install: if rule["ok"] == true {
                bundle.map(|path| {
                    crate::app_update_installer::InstallContext::production(
                        path.into(),
                        std::env::var_os("HOME")
                            .map(std::path::PathBuf::from)
                            .unwrap_or_else(std::env::temp_dir)
                            .join("Library/Caches/ai.openma.backchat.native/updates"),
                    )
                })
            } else {
                None
            },
            state: Arc::new(Mutex::new(s)),
            prepared: Arc::new(Mutex::new(None)),
            checking: Arc::new(AtomicBool::new(false)),
            prompting: Arc::new(AtomicBool::new(false)),
            prompted: Arc::new(Mutex::new(None)),
            feed,
        })
    }
    pub fn current() -> Self {
        static SERVICE: OnceLock<AppUpdater> = OnceLock::new();
        SERVICE.get_or_init(Self::current_inner).clone()
    }
    fn current_inner() -> Self {
        let exe = std::env::current_exe().unwrap_or_default();
        let bundle = bundle_from_executable(
            &exe.to_string_lossy(),
            if cfg!(target_os = "macos") {
                "darwin"
            } else {
                std::env::consts::OS
            },
        );
        let value = bundle
            .as_ref()
            .and_then(|b| {
                std::fs::read(Path::new(b).join("Contents/Resources/update-metadata.json")).ok()
            })
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or(Value::Null);
        let id = identity(&value, env!("CARGO_PKG_VERSION"));
        let service = Self::from_identity(
            id.clone(),
            bundle.is_some(),
            bundle.as_deref(),
            std::env::var("BACKCHAT_UPDATE_FEED_URL").ok().as_deref(),
        )
        .unwrap_or_else(|e| {
            crate::diagnostics::event(
                "app.update",
                json!({"status":"error","error":e.to_string()}),
                "error",
                "main",
            );
            Self::from_identity(
                identity(&Value::Null, env!("CARGO_PKG_VERSION")),
                bundle.is_some(),
                bundle.as_deref(),
                None,
            )
            .unwrap()
        });
        #[cfg(feature = "test-fixtures")]
        let service = if let (Some(root), Some(bundle)) = (
            std::env::var_os("BACKCHAT_UPDATE_FIXTURE_ROOT"),
            bundle.as_ref(),
        ) {
            match crate::app_update_installer::InstallContext::fixture(
                bundle.into(),
                std::path::PathBuf::from(&root).join("update-cache"),
                root.into(),
            ) {
                Ok(context) => service.with_fixture_install(context),
                Err(error) => {
                    service.fail(&error);
                    service
                }
            }
        } else {
            service
        };
        if !service.feed.is_null()
            && bundle.is_some()
            && std::env::var("BACKCHAT_DISABLE_UPDATE").as_deref() != Ok("1")
        {
            let s = service.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(
                    if std::env::var("BACKCHAT_UPDATE_E2E").as_deref() == Ok("1") {
                        1
                    } else {
                        20
                    },
                ));
                loop {
                    s.check();
                    std::thread::sleep(Duration::from_secs(4 * 60 * 60));
                }
            });
        }
        service
    }
    pub fn snapshot(&self) -> Value {
        self.state.lock().unwrap().clone()
    }
    /// Claim the original one-time automatic prompt, or a manual About retry.
    pub fn claim_prompt(&self, automatic: bool) -> bool {
        let state = self.snapshot();
        if state["status"] != "ready" || state["canInstall"] != true {
            return false;
        }
        if self
            .prompting
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        let version = state["available"]["version"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        if automatic {
            let mut prompted = self.prompted.lock().unwrap();
            if prompted.as_ref() == Some(&version) {
                self.finish_prompt();
                return false;
            }
            *prompted = Some(version);
        }
        true
    }
    pub fn finish_prompt(&self) {
        self.prompting.store(false, Ordering::SeqCst);
    }
    pub fn install_confirmed(&self) -> Result<Value> {
        let context = self
            .install
            .as_ref()
            .context("install is not available for this application")?;
        ensure!(
            self.snapshot()["status"] == "ready",
            "install update is not ready"
        );
        let prepared = self
            .prepared
            .lock()
            .unwrap()
            .clone()
            .context("install update is not prepared")?;
        match context.launch_handoff(&prepared) {
            Ok(()) => {
                self.state.lock().unwrap()["status"] = json!("installing");
                self.finish_prompt();
                Ok(self.snapshot())
            }
            Err(error) => {
                self.fail(&error);
                self.finish_prompt();
                Err(error)
            }
        }
    }
    #[cfg(feature = "test-fixtures")]
    pub fn with_fixture_install(
        mut self,
        context: crate::app_update_installer::InstallContext,
    ) -> Self {
        self.install = Some(context);
        let mut state = self.state.lock().unwrap();
        state["canInstall"] = json!(true);
        state["installBlock"] = json!("none");
        drop(state);
        self
    }
    fn fail(&self, error: &anyhow::Error) {
        let mut state = self.state.lock().unwrap();
        state["status"] = json!("error");
        state["errorCode"] = json!(error_code(&error.to_string()));
        state["checkedAt"] =
            json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
    pub fn check(&self) -> Value {
        if self.feed.is_null()
            || self
                .checking
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return self.snapshot();
        }
        struct Checking<'a>(&'a AtomicBool);
        impl Drop for Checking<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _checking = Checking(&self.checking);
        {
            let mut state = self.state.lock().unwrap();
            state["status"] = json!("checking");
            state["errorCode"] = Value::Null;
        }
        let result = (|| -> Result<Value> {
            let address = format!(
                "{}/{}",
                self.feed["url"].as_str().unwrap().trim_end_matches('/'),
                self.feed["fileName"].as_str().unwrap()
            );
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(45))
                .build()?;
            let mut response = client.get(address).send()?.error_for_status()?;
            let mut bytes = Vec::new();
            use std::io::Read;
            response
                .by_ref()
                .take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() <= 4 * 1024 * 1024,
                "update manifest is too large"
            );
            let manifest: Value = serde_yaml::from_slice(&bytes)
                .map_err(|e| anyhow::anyhow!("update manifest: {e}"))?;
            let version = manifest["version"]
                .as_str()
                .context("update info version is missing")?;
            ensure!(
                parse_version(version).is_some(),
                "update info version is invalid"
            );
            ensure!(
                manifest
                    .get("files")
                    .and_then(Value::as_array)
                    .is_some_and(|v| !v.is_empty())
                    || manifest["path"].is_string(),
                "update info files are missing"
            );
            Ok(manifest)
        })();
        match result {
            Ok(manifest) => {
                let version = manifest["version"].as_str().unwrap();
                let newer = compare_versions(version, self.snapshot()["version"].as_str().unwrap())
                    .is_some_and(|n| n > 0.);
                {
                    let mut state = self.state.lock().unwrap();
                    state["checkedAt"] = json!(
                        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                    );
                    state["available"] = if newer {
                        json!({"version":version,"build":build_from_version(version),"commit":""})
                    } else {
                        Value::Null
                    };
                    state["status"] = json!(if !newer {
                        "upToDate"
                    } else if self.install.is_some() {
                        "downloading"
                    } else {
                        "available"
                    });
                }
                if newer {
                    if let Some(context) = &self.install {
                        match context.download(&manifest, self.feed["url"].as_str().unwrap()) {
                            Ok(prepared) => {
                                *self.prepared.lock().unwrap() = Some(prepared);
                                self.state.lock().unwrap()["status"] = json!("ready");
                            }
                            Err(error) => self.fail(&error),
                        }
                    }
                }
            }
            Err(error) => self.fail(&error),
        }
        let state = self.snapshot();
        crate::diagnostics::event(
            "app.update",
            json!({"status":state["status"],"channel":state["channel"],"version":state["available"]["version"].as_str().or(state["version"].as_str()),"error":state["errorCode"]}),
            "info",
            "main",
        );
        state
    }
}
