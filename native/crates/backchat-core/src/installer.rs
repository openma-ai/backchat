//! Managed ACP installation and setup, ported from packages/acp/src/installer.ts
//! and packages/acp-agent-setup. No package is installed into a global prefix.
use crate::{
    acp::{AgentCommand, Connection, WireEvent, rpc_error},
    agents::{self, AgentInfo},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct SetupService {
    root: PathBuf,
    tool_commands: BTreeMap<String, PathBuf>,
    locks: Arc<Mutex<BTreeMap<String, Arc<Mutex<()>>>>>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallMetadata {
    pub source: String,
    pub registry_id: String,
    pub shim_name: String,
    pub version: Option<String>,
    pub installed_at: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReceipt {
    pub agent_id: String,
    pub command_path: PathBuf,
    pub version: Option<String>,
    pub operation: String,
}
struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl SetupService {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            tool_commands: BTreeMap::new(),
            locks: Arc::default(),
        }
    }
    pub fn with_tool(mut self, name: impl Into<String>, path: PathBuf) -> Self {
        self.tool_commands.insert(name.into(), path);
        self
    }
    fn tool(&self, name: &str) -> Option<PathBuf> {
        self.tool_commands
            .get(name)
            .cloned()
            .or_else(|| find_command(name))
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn metadata(&self, id: &str) -> Option<InstallMetadata> {
        let entry = agents::registry_entries(&self.root)
            .into_iter()
            .find(|e| e["id"] == id)?;
        let registry = entry["registryId"].as_str()?;
        let path = self
            .root
            .join("acp/registry")
            .join(sanitize(registry))
            .join("install.json");
        let metadata: InstallMetadata = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        if metadata.source == "registry"
            && metadata.registry_id == registry
            && safe_component(&metadata.shim_name).is_ok()
        {
            Some(metadata)
        } else {
            None
        }
    }
    pub fn install(&self, id: &str) -> Result<InstallReceipt> {
        self.install_operation(id, "install")
    }
    pub fn upgrade(&self, id: &str) -> Result<InstallReceipt> {
        self.install_operation(id, "upgrade")
    }
    fn install_operation(&self, id: &str, operation: &str) -> Result<InstallReceipt> {
        let lock = self
            .locks
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .clone();
        let _guard = lock.lock().unwrap();
        // Original upgrade uses the existing fresh registry snapshot; install
        // explicitly refreshes its catalog before resolving the target version.
        let _ = if operation == "install" { agents::refresh_registry_force(&self.root) } else { agents::refresh_registry(&self.root) };
        let mut entry = agents::registry_entries(&self.root)
            .into_iter()
            .find(|e| e["id"] == id)
            .context("Unknown ACP agent")?;
        let state=if operation=="upgrade" {crate::agent_updates::read(&self.root,&entry)}else{crate::agent_updates::InstallState::default()};
        if operation=="upgrade" {ensure!(state.installed,"{} is not installed by Backchat",entry["label"].as_str().unwrap_or(id));}
        let version=if crate::agent_updates::uses_npm_latest(&entry) {
            if let Some(package)=entry["registryDistribution"]["npx"]["package"].as_str(){let name=crate::agent_updates::npm_name(package);Some(crate::agent_updates::latest_npm(name,&[]).with_context(||format!("Could not resolve npm latest version for {name}"))?)}else{entry["version"].as_str().map(str::to_owned)}
        }else{state.latest_version.or_else(||entry["version"].as_str().map(str::to_owned))};
        if let Some(version)=version {entry["version"]=json!(version);if let Some(package)=entry["registryDistribution"]["npx"]["package"].as_str(){let package=format!("{}@{version}",crate::agent_updates::npm_name(package));entry["registryDistribution"]["npx"]["package"]=json!(package);}}
        self.install_entry(&entry, operation)
    }
    /// Uses the same registry shape as the official catalog; also permits an offline catalog.
    pub fn install_entry(&self, entry: &Value, operation: &str) -> Result<InstallReceipt> {
        let id = entry["id"].as_str().context("Agent id missing")?;
        let shim = entry["spec"]["command"]
            .as_str()
            .context("Agent command missing")?;
        safe_component(shim)?;
        let bin = self.root.join("acp/bin");
        fs::create_dir_all(&bin)?;
        if entry["installSource"] == "adapter" {
            let url = entry["downloadUrl"]
                .as_str()
                .context("Adapter download URL missing")?;
            let bytes = download(url, None)?;
            write_atomic(&bin.join(shim), &bytes, true)?;
            return Ok(InstallReceipt {
                agent_id: id.into(),
                command_path: bin.join(shim),
                version: None,
                operation: operation.into(),
            });
        }
        ensure!(
            entry["installSource"] == "registry",
            "This agent is installed outside Backchat; follow its install instructions"
        );
        let registry = entry["registryId"].as_str().unwrap_or(id);
        let dist = &entry["registryDistribution"];
        let mut version = entry["version"].as_str().map(String::from);
        let platform = platform_key();
        let (kind, target) = if let Some(t) = dist["binary"].get(&platform) {
            ("binary", t)
        } else if dist["npx"].is_object() {
            ("npx", &dist["npx"])
        } else if dist["uvx"].is_object() {
            ("uvx", &dist["uvx"])
        } else {
            bail!("No managed distribution for {id} on {platform}")
        };
        let mut package = target["package"].as_str().unwrap_or_default().to_string();
        if kind == "npx" && version.is_none() && package.starts_with("@openma/") {
            let name = npm_name(&package)?;
            version = Some(latest_npm_version(&name)?);
            package = format!("{name}@{}", version.as_deref().unwrap());
        }
        let source = match kind {
            "binary" => target["archive"]
                .as_str()
                .context("Binary archive URL missing")?
                .to_string(),
            _ => format!("{kind}:{package}"),
        };
        let prefix = versioned_dir(
            &self.root.join("acp"),
            registry,
            version.as_deref(),
            &source,
        );
        fs::create_dir_all(prefix.parent().unwrap())?;
        let args = string_array(entry["spec"].get("args").unwrap_or(&target["args"]));
        let mut env = string_map(&target["env"]);
        env.extend(string_map(&entry["spec"]["env"]));
        // Validate all public shim text before doing any installation.
        for key in env.keys() {
            ensure!(
                safe_env_key(key),
                "Registry env key is not shell-safe: {key}"
            );
        }
        let command = match kind {
            "binary" => {
                let relative =
                    safe_relative(target["cmd"].as_str().context("Binary command missing")?)?;
                if !agents::executable(&prefix.join(&relative)) {
                    let stage = Stage(PathBuf::from(format!(
                        "{}.tmp-{}",
                        prefix.display(),
                        uuid::Uuid::new_v4()
                    )));
                    fs::create_dir_all(&stage.0)?;
                    let bytes = download(&source, target["sha256"].as_str())?;
                    unpack(&bytes, &source, &stage.0)?;
                    let command = stage.0.join(&relative);
                    ensure!(
                        command.is_file(),
                        "Archive does not contain {}",
                        relative.display()
                    );
                    ensure_within(&stage.0, &command)?;
                    make_executable(&command)?;
                    replace_directory(&stage.0, &prefix)?;
                }
                prefix.join(relative)
            }
            "npx" => {
                ensure!(!package.is_empty(), "npm package missing");
                if resolve_package_bin(&prefix, &package).is_err() {
                    let npm = self
                        .tool("npm")
                        .context("Node.js and npm are required to install this agent")?;
                    let stage = Stage(PathBuf::from(format!(
                        "{}.tmp-{}",
                        prefix.display(),
                        uuid::Uuid::new_v4()
                    )));
                    let env = self.spawn_env();
                    let mut last = None;
                    for preference in ["--prefer-offline", "--prefer-online"] {
                        fs::create_dir_all(&stage.0)?;
                        let args = vec![
                            "install".into(),
                            "--prefix".into(),
                            stage.0.to_string_lossy().into_owned(),
                            "--omit=dev".into(),
                            "--no-audit".into(),
                            "--no-fund".into(),
                            preference.into(),
                            package.clone(),
                        ];
                        match run_child(&npm, &args, &env, &self.root, Duration::from_secs(600)) {
                            Ok(_) => {
                                last = None;
                                break;
                            }
                            Err(e) => {
                                let retry = e.to_string().contains("ETARGET")
                                    || e.to_string().contains("No matching version");
                                last = Some(e);
                                let _ = fs::remove_dir_all(&stage.0);
                                if !retry {
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(error) = last {
                        return Err(error);
                    }
                    resolve_package_bin(&stage.0, &package)?;
                    replace_directory(&stage.0, &prefix)?;
                }
                resolve_package_bin(&prefix, &package)?
            }
            "uvx" => {
                ensure!(!package.is_empty(), "Python package missing");
                let uv =
                    find_command("uv").context("uv is required to install this Python agent")?;
                // Virtualenv entry points embed absolute paths, so never rename a prepared uv env.
                let uv_prefix = self
                    .root
                    .join("acp/registry")
                    .join(sanitize(registry))
                    .join("uvx");
                let tool_bin = uv_prefix.join("bin");
                fs::create_dir_all(&tool_bin)?;
                let mut env = self.spawn_env();
                env.insert(
                    "UV_TOOL_DIR".into(),
                    uv_prefix.join("tools").to_string_lossy().into_owned(),
                );
                env.insert(
                    "UV_TOOL_BIN_DIR".into(),
                    tool_bin.to_string_lossy().into_owned(),
                );
                run_child(
                    &uv,
                    &[
                        "tool".into(),
                        "install".into(),
                        "--force".into(),
                        package.clone(),
                    ],
                    &env,
                    &self.root,
                    Duration::from_secs(120),
                )?;
                first_executable(&tool_bin, &python_name(&package))?
            }
            _ => unreachable!(),
        };
        ensure!(
            agents::executable(&command),
            "Installed agent is not executable: {}",
            command.display()
        );
        let metadata = InstallMetadata {
            source: "registry".into(),
            registry_id: registry.into(),
            shim_name: shim.into(),
            version: version.clone(),
            installed_at: chrono::Utc::now().to_rfc3339(),
        };
        let metadata_path = self
            .root
            .join("acp/registry")
            .join(sanitize(registry))
            .join("install.json");
        write_atomic(
            &metadata_path,
            &serde_json::to_vec_pretty(&metadata)?,
            false,
        )?;
        write_atomic(
            &bin.join(shim),
            shell_shim(&command, &args, &env)?.as_bytes(),
            true,
        )?;
        Ok(InstallReceipt {
            agent_id: id.into(),
            command_path: bin.join(shim),
            version,
            operation: operation.into(),
        })
    }
    pub fn uninstall(&self, id: &str) -> Result<InstallReceipt> {
        let lock = self
            .locks
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .clone();
        let _guard = lock.lock().unwrap();
        let entry = agents::registry_entries(&self.root)
            .into_iter()
            .find(|e| e["id"] == id)
            .context("Unknown ACP agent")?;
        ensure!(
            entry["installSource"] == "registry" || entry["installSource"] == "adapter",
            "Only agents installed by Backchat can be removed here"
        );
        let shim = entry["spec"]["command"]
            .as_str()
            .context("Agent command missing")?;
        safe_component(shim)?;
        let command = self.root.join("acp/bin").join(shim);
        remove_file_if_present(&command)?;
        if entry["installSource"] == "registry" {
            let registry = entry["registryId"].as_str().unwrap_or(id);
            let dir = self.root.join("acp/registry").join(sanitize(registry));
            if dir.exists() {
                fs::remove_dir_all(dir)?
            }
        }
        Ok(InstallReceipt {
            agent_id: id.into(),
            command_path: command,
            version: None,
            operation: "uninstall".into(),
        })
    }
    pub fn repair_relocated(&self, id: &str) -> Result<bool> {
        let Some(metadata) = self.metadata(id) else {
            return Ok(false);
        };
        let shim = self.root.join("acp/bin").join(&metadata.shim_name);
        let Ok(text) = fs::read_to_string(&shim) else {
            return Ok(false);
        };
        let Some((old, range)) = parse_shim_command(&text) else {
            return Ok(false);
        };
        if agents::executable(Path::new(&old)) {
            return Ok(false);
        }
        let suffix = format!("/registry/{}/", sanitize(&metadata.registry_id));
        let Some(index) = old.rfind(&suffix) else {
            return Ok(false);
        };
        let relative = safe_relative(&old[index + 1..])?;
        let new = self.root.join("acp").join(relative);
        if !agents::executable(&new) {
            return Ok(false);
        }
        ensure_within(&self.root.join("acp"), &new)?;
        let replaced = format!(
            "{}{}{}",
            &text[..range.start],
            quote(&new.to_string_lossy()),
            &text[range.end..]
        );
        write_atomic(&shim, replaced.as_bytes(), true)?;
        Ok(true)
    }
    pub fn spawn_env(&self) -> BTreeMap<String, String> {
        let mut dirs = vec![self.root.join("acp/bin")];
        dirs.extend(agents::system_bin_dirs());
        let mut env = BTreeMap::new();
        if let Ok(path) = std::env::join_paths(dirs) {
            env.insert("PATH".into(), path.to_string_lossy().into_owned());
        }
        env.insert(
            "OPENMA_ACP_BIN_DIR".into(),
            self.root.join("acp/bin").to_string_lossy().into_owned(),
        );
        env
    }
}
fn platform_key() -> String {
    format!(
        "{}-{}",
        if cfg!(target_os = "macos") {
            "darwin"
        } else if cfg!(windows) {
            "windows"
        } else {
            std::env::consts::OS
        },
        std::env::consts::ARCH
    )
}
fn sanitize(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    if s.is_empty() || s == "." || s == ".." {
        "unknown".into()
    } else {
        s
    }
}
fn safe_component(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', '\0']),
        "Unsafe command name: {s}"
    );
    Ok(())
}
fn safe_relative(s: &str) -> Result<PathBuf> {
    ensure!(
        !s.is_empty() && !s.contains(['\\', '\0']),
        "Unsafe archive path: {s}"
    );
    let path = PathBuf::from(s);
    ensure!(
        !path.is_absolute()
            && path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
        "Archive path must be relative and cannot contain '..': {s}"
    );
    Ok(path)
}
fn ensure_within(root: &Path, path: &Path) -> Result<()> {
    ensure!(
        path.canonicalize()?.starts_with(root.canonicalize()?),
        "Path escapes managed installation: {}",
        path.display()
    );
    Ok(())
}
fn safe_env_key(k: &str) -> bool {
    let mut chars = k.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
fn shell_shim(command: &Path, args: &[String], env: &BTreeMap<String, String>) -> Result<String> {
    let mut text = "#!/bin/sh\nset -eu\n".to_string();
    for (k, v) in env {
        ensure!(safe_env_key(k), "Registry env key is not shell-safe: {k}");
        text += &format!("export {k}={}\n", quote(v));
    }
    text += &format!("exec {}", quote(&command.to_string_lossy()));
    for arg in args {
        text.push(' ');
        text += &quote(arg)
    }
    text += " \"$@\"\n";
    Ok(text)
}
fn make_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
fn remove_file_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn write_atomic(path: &Path, bytes: &[u8], executable: bool) -> Result<()> {
    fs::create_dir_all(path.parent().context("File parent missing")?)?;
    let temporary = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        if executable {
            make_executable(&temporary)?
        }
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
fn replace_directory(stage: &Path, destination: &Path) -> Result<()> {
    if !destination.exists() {
        fs::rename(stage, destination)?;
        return Ok(());
    }
    let backup = destination.with_extension(format!("old-{}", uuid::Uuid::new_v4()));
    fs::rename(destination, &backup)?;
    if let Err(error) = fs::rename(stage, destination) {
        let _ = fs::rename(&backup, destination);
        return Err(error.into());
    }
    let _ = fs::remove_dir_all(backup);
    Ok(())
}
fn versioned_dir(root: &Path, id: &str, version: Option<&str>, source: &str) -> PathBuf {
    let hash = format!(
        "{:x}",
        Sha256::digest(format!("{}\0{source}", version.unwrap_or_default()))
    );
    root.join("registry").join(sanitize(id)).join(format!(
        "v_{}_{}",
        sanitize(version.unwrap_or("unknown")),
        &hash[..16]
    ))
}
fn string_array(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}
fn string_map(v: &Value) -> BTreeMap<String, String> {
    v.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.into())))
        .collect()
}
fn find_command(command: &str) -> Option<PathBuf> {
    agents::system_bin_dirs()
        .into_iter()
        .map(|d| d.join(command))
        .find(|p| agents::executable(p))
}
fn npm_name(spec: &str) -> Result<String> {
    let spec = spec.trim();
    let boundary = if spec.starts_with('@') {
        spec[1..].find('@').map(|i| i + 1)
    } else {
        spec.find('@')
    };
    let name = boundary.map(|i| &spec[..i]).unwrap_or(spec);
    ensure!(
        !name.is_empty()
            && name
                .split('/')
                .all(|s| !s.is_empty() && s != "." && s != "..")
            && !name.contains(['\\', '\0', ':']),
        "Invalid npm package spec: {spec}"
    );
    Ok(name.into())
}
fn latest_npm_version(name: &str) -> Result<String> {
    let url = format!("https://registry.npmjs.org/{name}/latest");
    let data: Value = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?
        .get(url)
        .send()?
        .error_for_status()?
        .json()?;
    Ok(data["version"]
        .as_str()
        .context("npm latest version missing")?
        .into())
}
fn resolve_package_bin(prefix: &Path, spec: &str) -> Result<PathBuf> {
    let name = npm_name(spec)?;
    let package: Value = serde_json::from_slice(&fs::read(
        prefix.join("node_modules").join(&name).join("package.json"),
    )?)?;
    let unscoped = name.rsplit('/').next().unwrap();
    let bin = if package["bin"].is_string() {
        unscoped
    } else {
        let map = package["bin"]
            .as_object()
            .context("Package does not expose an executable")?;
        if map.contains_key(unscoped) {
            unscoped
        } else {
            map.keys().next().context("Package has no executable")?
        }
    };
    safe_component(bin)?;
    let path = prefix.join("node_modules/.bin").join(if cfg!(windows) {
        format!("{bin}.cmd")
    } else {
        bin.into()
    });
    ensure!(
        agents::executable(&path),
        "npm executable missing: {}",
        path.display()
    );
    ensure_within(prefix, &path)?;
    Ok(path)
}
fn python_name(spec: &str) -> String {
    spec.split(['<', '>', '=', '!', '~', '['])
        .next()
        .unwrap_or(spec)
        .trim()
        .replace('_', "-")
}
fn first_executable(dir: &Path, preferred: &str) -> Result<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| agents::executable(p))
        .collect();
    files.sort();
    files
        .iter()
        .find(|p| p.file_name().is_some_and(|n| n == preferred))
        .cloned()
        .or_else(|| files.into_iter().next())
        .context("Installed tool exposes no executable")
}
fn run_child(
    program: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: &Path,
    timeout: Duration,
) -> Result<String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .env_remove("CLAUDE_CODE_SSE_PORT")
        .envs(env)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("Starting {}", program.display()))?;
    let pid = child.id();
    let capture = |mut reader: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut bytes = [0; 8192];
            while let Ok(n) = reader.read(&mut bytes) {
                if n == 0 {
                    break;
                }
                out.extend_from_slice(&bytes[..n]);
                if out.len() > 1024 * 1024 {
                    out.drain(..out.len() - 1024 * 1024);
                }
            }
            out
        })
    };
    let stdout = capture(Box::new(child.stdout.take().unwrap()));
    let stderr = capture(Box::new(child.stderr.take().unwrap()));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if start.elapsed() > timeout {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = String::from_utf8_lossy(&stdout.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned();
    let status = status.context("Agent package installation timed out")?;
    ensure!(
        status.success(),
        "Agent package installation failed ({status}): {err}\n{out}"
    );
    Ok(out)
}
fn download(source: &str, checksum: Option<&str>) -> Result<Vec<u8>> {
    let url = url::Url::parse(source)?;
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "Agent download URL must use HTTP(S)"
    );
    let mut response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()?
        .get(url)
        .send()?
        .error_for_status()?;
    let limit = 1024 * 1024 * 1024;
    ensure!(
        response.content_length().is_none_or(|n| n <= limit),
        "Agent archive exceeds 1 GiB"
    );
    let mut bytes = Vec::new();
    Read::by_ref(&mut response)
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Agent archive exceeds 1 GiB");
    if let Some(checksum) = checksum {
        let expected = checksum
            .strip_prefix("sha256:")
            .unwrap_or(checksum)
            .to_lowercase();
        ensure!(
            expected.len() == 64 && expected.chars().all(|c| c.is_ascii_hexdigit()),
            "Invalid SHA-256 checksum"
        );
        ensure!(
            format!("{:x}", Sha256::digest(&bytes)) == expected,
            "Agent archive SHA-256 mismatch"
        );
    }
    Ok(bytes)
}
fn unpack(bytes: &[u8], source: &str, root: &Path) -> Result<()> {
    let url = url::Url::parse(source)?;
    let path = url.path().to_lowercase();
    if path.ends_with(".zip") {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
        let mut total = 0u64;
        let mut links = Vec::new();
        for index in 0..archive.len() {
            let mut file = archive.by_index(index)?;
            let relative = safe_relative(file.name())?;
            let target = root.join(&relative);
            if file.is_dir() {
                fs::create_dir_all(target)?;
            } else if file.is_symlink() {
                ensure!(file.size() <= 65536, "Archive link target too long");
                let mut link = String::new();
                file.read_to_string(&mut link)?;
                links.push((relative, PathBuf::from(link), false));
            } else {
                fs::create_dir_all(target.parent().unwrap())?;
                let mut output = fs::File::create(&target)?;
                copy_archive_member(&mut file, &mut output, &mut total)?;
                if file.unix_mode().is_some_and(|m| m & 0o111 != 0) {
                    make_executable(&target)?
                }
            }
        }
        install_archive_links(root, links)?;
        return Ok(());
    }
    if path.ends_with(".tar.gz") || path.ends_with(".tgz") {
        return unpack_tar(flate2::read::GzDecoder::new(bytes), root);
    }
    if path.ends_with(".tar.bz2") || path.ends_with(".tbz2") {
        return unpack_tar(bzip2::read::BzDecoder::new(bytes), root);
    }
    let name = url
        .path_segments()
        .and_then(|mut parts| parts.next_back())
        .context("Binary file name missing")?;
    let decoded = decode_path_segment(name)?;
    safe_component(&decoded)?;
    fs::write(root.join(decoded), bytes)?;
    Ok(())
}
fn decode_path_segment(input: &str) -> Result<String> {
    let mut bytes = Vec::new();
    let mut chars = input.as_bytes().iter().copied();
    while let Some(c) = chars.next() {
        if c == b'%' {
            let a = chars.next().context("Invalid URL escape")?;
            let b = chars.next().context("Invalid URL escape")?;
            let hex = |c: u8| (c as char).to_digit(16).context("Invalid URL escape");
            bytes.push((hex(a)? * 16 + hex(b)?) as u8)
        } else {
            bytes.push(c)
        }
    }
    Ok(String::from_utf8(bytes)?)
}
fn copy_archive_member(
    reader: &mut impl Read,
    writer: &mut impl Write,
    total: &mut u64,
) -> Result<()> {
    const LIMIT: u64 = 4 * 1024 * 1024 * 1024;
    let copied = std::io::copy(&mut reader.take(LIMIT.saturating_sub(*total) + 1), writer)?;
    *total = total.saturating_add(copied);
    ensure!(*total <= LIMIT, "Expanded archive exceeds 4 GiB");
    Ok(())
}
fn unpack_tar(reader: impl Read, root: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(reader);
    let mut total = 0u64;
    let mut links = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let relative = safe_relative(&entry.path()?.to_string_lossy())?;
        let kind = entry.header().entry_type();
        let target = root.join(&relative);
        if kind.is_dir() {
            fs::create_dir_all(target)?
        } else if kind.is_symlink() || kind.is_hard_link() {
            links.push((
                relative,
                entry
                    .link_name()?
                    .context("Archive link target missing")?
                    .into_owned(),
                kind.is_hard_link(),
            ));
        } else {
            ensure!(kind.is_file(), "Archive special files are not supported");
            fs::create_dir_all(target.parent().unwrap())?;
            let mut file = fs::File::create(&target)?;
            copy_archive_member(&mut entry, &mut file, &mut total)?;
            if entry.header().mode()? & 0o111 != 0 {
                make_executable(&target)?
            }
        }
    }
    install_archive_links(root, links)
}
fn lexical_link(root: &Path, relative: &Path, target: &Path, hard: bool) -> Result<PathBuf> {
    ensure!(
        !target.is_absolute() && !target.to_string_lossy().contains('\\'),
        "Archive link escapes installation"
    );
    let mut parts: Vec<_> = if hard {
        vec![]
    } else {
        relative
            .parent()
            .unwrap_or(Path::new(""))
            .components()
            .filter_map(|c| {
                if let Component::Normal(v) = c {
                    Some(v.to_os_string())
                } else {
                    None
                }
            })
            .collect()
    };
    for component in target.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(v) => parts.push(v.to_os_string()),
            Component::ParentDir => {
                ensure!(parts.pop().is_some(), "Archive link escapes installation");
            }
            _ => bail!("Archive link escapes installation"),
        }
    }
    Ok(parts
        .into_iter()
        .fold(root.to_path_buf(), |path, part| path.join(part)))
}
fn install_archive_links(root: &Path, links: Vec<(PathBuf, PathBuf, bool)>) -> Result<()> {
    // Extract ordinary files first, so an archive cannot write through a symlink.
    let mut hard_links = Vec::new();
    let mut symlinks = Vec::new();
    for (relative, target, hard) in links {
        let resolved = lexical_link(root, &relative, &target, hard)?;
        let path = root.join(&relative);
        if hard {
            hard_links.push((path, resolved));
            continue;
        }
        fs::create_dir_all(path.parent().context("Archive link parent missing")?)?;
        ensure_within(root, path.parent().unwrap())?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, &path)?;
        }
        #[cfg(windows)]
        {
            if resolved.is_dir() {
                std::os::windows::fs::symlink_dir(&target, &path)?
            } else {
                std::os::windows::fs::symlink_file(&target, &path)?
            }
        }
        symlinks.push((path, resolved));
    }
    for (path, resolved) in &symlinks {
        if path.exists() {
            ensure_within(root, path)?
        } else if resolved.exists() {
            ensure_within(root, resolved)?
        }
    }
    while !hard_links.is_empty() {
        let old = hard_links.len();
        let mut pending = Vec::new();
        for (path, target) in hard_links {
            if !target.exists() {
                pending.push((path, target));
                continue;
            }
            ensure_within(root, &target)?;
            fs::create_dir_all(path.parent().context("Archive hardlink parent missing")?)?;
            ensure_within(root, path.parent().unwrap())?;
            fs::hard_link(target, path)?;
        }
        ensure!(pending.len() < old, "Archive hardlink target missing");
        hard_links = pending;
    }
    Ok(())
}
fn parse_shim_command(text: &str) -> Option<(String, std::ops::Range<usize>)> {
    let line = text.lines().find(|l| l.starts_with("exec '"))?;
    let offset = text.find(line)? + 5;
    let bytes = text.as_bytes();
    let mut index = offset + 1;
    let mut value = String::new();
    let mut start = index;
    while index < bytes.len() {
        if bytes[index] == b'\'' {
            value.push_str(&text[start..index]);
            if text[index..].starts_with("'\\''") {
                value.push('\'');
                index += 4;
                start = index;
                continue;
            }
            return Some((value, offset..index + 1));
        }
        index += 1
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    pub status: String,
    pub inspected_at: String,
    pub auth: Value,
    pub initialized: Value,
    pub session: Value,
    pub config_options: Vec<Value>,
    pub available_commands: Vec<Value>,
    pub modes: Value,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthLaunch {
    pub label: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
}
#[derive(Debug, Clone)]
pub enum AuthEvent {
    Terminal {
        request_id: Option<Value>,
        launch: AuthLaunch,
    },
    Request {
        request_id: Value,
        method: String,
        params: Value,
    },
    /// The caller must persist explicitly entered environment credentials in its settings.
    Environment {
        values: BTreeMap<String, String>,
    },
    Completed {
        result: Value,
    },
    Error {
        error: Value,
    },
    Stderr {
        text: String,
    },
}
enum AuthControl {
    Reply(Value, std::result::Result<Value, Value>),
    Shutdown,
}
pub struct AuthHandle {
    commands: tokio::sync::mpsc::UnboundedSender<AuthControl>,
    events: std::sync::mpsc::Receiver<AuthEvent>,
}
impl AuthHandle {
    pub fn try_recv(&self) -> std::result::Result<AuthEvent, std::sync::mpsc::TryRecvError> {
        self.events.try_recv()
    }
    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> std::result::Result<AuthEvent, std::sync::mpsc::RecvTimeoutError> {
        self.events.recv_timeout(timeout)
    }
    pub fn reply(&self, id: Value, result: std::result::Result<Value, Value>) -> Result<()> {
        self.commands
            .send(AuthControl::Reply(id, result))
            .map_err(|_| anyhow::anyhow!("Authentication flow has closed"))
    }
    pub fn cancel(&self) {
        let _ = self.commands.send(AuthControl::Shutdown);
    }
}
impl Drop for AuthHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl SetupService {
    fn command(&self, agent: &AgentInfo) -> AgentCommand {
        let mut env = self.spawn_env();
        env.extend(agent.env.iter().map(|(k, v)| (k.clone(), v.clone())));
        AgentCommand {
            program: agent.command.clone(),
            args: agent.args.clone(),
            env,
        }
    }
    pub fn inspect(&self, agent: &AgentInfo, cwd: &Path) -> Result<Inspection> {
        let command = self.command(agent);
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(inspect_agent(command, cwd));
        match result {
            Ok(mut inspection) => {
                self.persist_inspection(agent, cwd, &inspection)?;
                if let Some(cached) = self.cached_inspection(agent, cwd) {
                    if inspection.error.is_some() {
                        inspection.auth = cached.auth.clone();
                    }
                    if inspection.config_options.is_empty() {
                        inspection.config_options = cached.config_options;
                    }
                    if inspection.available_commands.is_empty() {
                        inspection.available_commands = cached.available_commands;
                    }
                    if inspection.modes.is_null() {
                        inspection.modes = cached.modes;
                    }
                }
                Ok(inspection)
            }
            Err(error) => {
                if let Some(mut cached) = self.cached_inspection(agent, cwd) {
                    cached.status = "degraded".into();
                    cached.error = Some(error.to_string());
                    Ok(cached)
                } else {
                    Err(error)
                }
            }
        }
    }
    /// Reads original version-1 cache without spawning an agent or probing credentials.
    pub fn cached_inspection(&self, agent: &AgentInfo, cwd: &Path) -> Option<Inspection> {
        let cache: Value =
            serde_json::from_slice(&fs::read(self.root.join("agent-probe-cache.json")).ok()?)
                .ok()?;
        if cache["version"] != 1 {
            return None;
        }
        let row = cache["agents"].get(&agent.id)?;
        let valid = row["auth_inputs_key"]
            .as_str()
            .is_none_or(|key| key == auth_inputs_key(agent, cwd));
        let auth = if valid {
            row.get("auth")
                .cloned()
                .unwrap_or_else(|| json!({"status":"unknown"}))
        } else {
            json!({"status":"unknown"})
        };
        Some(Inspection {
            status: if auth["status"] == "needs-auth" {
                "blocked-auth"
            } else {
                "ready"
            }
            .into(),
            inspected_at: row["updated_at"].as_str().unwrap_or_default().into(),
            auth,
            initialized: Value::Null,
            session: Value::Null,
            config_options: row["config_options"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            available_commands: row["available_commands"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            modes: row["session_modes"].clone(),
            error: None,
        })
    }
    /// Update observed live-session auth without starting a probe or replacing
    /// the last advertised config/methods. Callers may ignore persistence errors.
    pub fn observe_auth(&self, agent: &AgentInfo, cwd: &Path, auth: &Value) -> Result<()> {
        anyhow::ensure!(auth.is_object(), "Auth observation must be an object");
        let mut inspection=self.cached_inspection(agent,cwd).unwrap_or(Inspection {
            status:"ready".into(), inspected_at:String::new(), auth:json!({}),
            initialized:Value::Null, session:Value::Null, config_options:vec![], available_commands:vec![], modes:Value::Null,error:None,
        });
        if !inspection.auth.is_object() { inspection.auth=json!({}); }
        for (key,value) in auth.as_object().unwrap() { inspection.auth[key]=value.clone(); }
        inspection.status=if inspection.auth["status"]=="needs-auth"{"blocked-auth"}else{"ready"}.into();
        inspection.inspected_at=chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true);
        inspection.error=None;
        self.persist_inspection(agent,cwd,&inspection)
    }
    fn persist_inspection(
        &self,
        agent: &AgentInfo,
        cwd: &Path,
        inspection: &Inspection,
    ) -> Result<()> {
        let _guard = probe_cache_lock().lock().unwrap();
        let path = self.root.join("agent-probe-cache.json");
        let mut cache: Value = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .filter(|cache: &Value| cache["version"] == 1 && cache["agents"].is_object())
            .unwrap_or_else(|| json!({"version":1,"agents":{}}));
        let mut row = cache["agents"]
            .get(&agent.id)
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({"config_options":[],"available_commands":[]}));
        if !inspection.config_options.is_empty()
            || !row["config_options"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        {
            row["config_options"] = json!(inspection.config_options);
        }
        if !inspection.available_commands.is_empty()
            || !row["available_commands"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        {
            row["available_commands"] = json!(inspection.available_commands);
        }
        if !inspection.modes.is_null() {
            row["session_modes"] = inspection.modes.clone();
        }
        if inspection.error.is_none() || row.get("auth").is_none() {
            row["auth"] = inspection.auth.clone();
        }
        row["auth_inputs_key"] = json!(auth_inputs_key(agent, cwd));
        row["updated_at"] = json!(inspection.inspected_at);
        cache["agents"][&agent.id] = row;
        write_atomic(&path, &serde_json::to_vec_pretty(&cache)?, false)
    }
    pub fn authenticate(
        &self,
        agent: &AgentInfo,
        cwd: &Path,
        method_id: Option<&str>,
        values: BTreeMap<String, String>,
    ) -> Result<AuthHandle> {
        let command = self.command(agent);
        let cwd = cwd.to_owned();
        let method = method_id.map(String::from);
        let (tx, events) = std::sync::mpsc::channel();
        let (commands, rx) = tokio::sync::mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name("backchat-agent-auth".into())
            .spawn(move || {
                let result = (|| -> Result<()> {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?
                        .block_on(authenticate_agent(
                            command,
                            &cwd,
                            method.as_deref(),
                            values,
                            tx.clone(),
                            rx,
                        ))
                })();
                if let Err(error) = result {
                    let _ = tx.send(AuthEvent::Error {
                        error: rpc_error(-32603, error.to_string()),
                    });
                }
            })?;
        Ok(AuthHandle { commands, events })
    }
    pub fn logout(&self, agent: &AgentInfo, cwd: &Path) -> Result<Value> {
        let command = self.command(agent);
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let (mut conn, mut input) = Connection::spawn(&command, cwd)?;
                let mut state = ProbeState::default();
                let initialized = probe_call(
                    &mut conn,
                    &mut input,
                    "initialize",
                    setup_initialize(),
                    &mut state,
                    Duration::from_secs(15),
                )
                .await
                .map_err(rpc_as_error)?;
                ensure!(
                    initialized
                        .pointer("/agentCapabilities/auth/logout")
                        .is_some_and(|v| v == true || v.is_object()),
                    "This agent does not advertise ACP logout"
                );
                let result = probe_call(
                    &mut conn,
                    &mut input,
                    "logout",
                    json!({}),
                    &mut state,
                    Duration::from_secs(15),
                )
                .await
                .map_err(rpc_as_error);
                conn.close();
                result
            })?;
        if let Some(mut cached) = self.cached_inspection(agent, cwd) {
            cached.auth["status"] = json!("needs-auth");
            cached.status = "blocked-auth".into();
            cached.inspected_at = chrono::Utc::now().to_rfc3339();
            self.persist_inspection(agent, cwd, &cached)?;
        }
        Ok(result)
    }
}
fn probe_cache_lock() -> &'static Mutex<()> {
    static LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}
fn auth_inputs_key(agent: &AgentInfo, cwd: &Path) -> String {
    let env: BTreeMap<_, _> = agent
        .env
        .iter()
        .filter(|(key, _)| !key.is_empty())
        .collect();
    let mut payload = json!({"command":agent.command,"args":agent.args,"env":env});
    if agent.id == "codex-acp" {
        let config = fs::read_to_string(cwd.join(".codex/config.toml")).ok();
        let auth = fs::read_to_string(cwd.join(".codex/auth.json")).ok();
        payload["codex"] = if config.as_deref().is_none_or(str::is_empty)
            && auth.as_deref().is_none_or(str::is_empty)
        {
            Value::Null
        } else {
            json!({"configToml":config,"authJson":auth})
        };
    }
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&payload).expect("JSON fingerprint"))
    )
}
#[derive(Default)]
struct ProbeState {
    config: Vec<Value>,
    commands: Vec<Value>,
    mode: Option<String>,
    stderr: String,
}
fn setup_initialize() -> Value {
    json!({"protocolVersion":1,"clientInfo":{"name":"backchat","version":env!("CARGO_PKG_VERSION")},"clientCapabilities":{"terminal":true,"session":{"configOptions":{"boolean":{}}},"_meta":{"terminal-auth":true}}})
}
fn rpc_as_error(error: Value) -> anyhow::Error {
    anyhow::anyhow!(
        "{}",
        error["message"].as_str().unwrap_or("ACP request failed")
    )
}
fn probe_update(params: &Value, state: &mut ProbeState) {
    let update = &params["update"];
    match update["sessionUpdate"].as_str() {
        Some("config_option_update") => {
            if let Some(options) = update["configOptions"].as_array() {
                state.config = options.clone()
            }
        }
        Some("available_commands_update") => {
            if let Some(commands) = update["availableCommands"].as_array() {
                state.commands = commands.clone()
            }
        }
        Some("current_mode_update") => {
            state.mode = update["currentModeId"].as_str().map(String::from)
        }
        _ => {}
    }
}
async fn probe_call(
    conn: &mut Connection,
    input: &mut tokio::sync::mpsc::UnboundedReceiver<WireEvent>,
    method: &str,
    params: Value,
    state: &mut ProbeState,
    timeout: Duration,
) -> std::result::Result<Value, Value> {
    let id = conn
        .request(method, params)
        .map_err(|e| rpc_error(-32603, e.to_string()))?;
    let result = tokio::time::timeout(timeout, async {
        while let Some(event) = input.recv().await {
            match event {
                WireEvent::Message(message) => {
                    if message.get("method").is_none() && message["id"] == id {
                        return if let Some(error) = message.get("error") {
                            Err(error.clone())
                        } else {
                            Ok(message["result"].clone())
                        };
                    }
                    if let Some(method) = message["method"].as_str() {
                        if message.get("id").is_some() {
                            let result = match method {
                                "session/request_permission" => {
                                    Ok(json!({"outcome":{"outcome":"cancelled"}}))
                                }
                                "elicitation/create" => Ok(json!({"action":"cancel"})),
                                _ => Err(rpc_error(
                                    -32601,
                                    "Setup inspection does not perform agent tool actions",
                                )),
                            };
                            let _ = conn.respond(message["id"].clone(), result);
                        } else if method == "session/update" {
                            probe_update(&message["params"], state)
                        }
                    }
                }
                WireEvent::Stderr(text) => {
                    state.stderr.push_str(&text);
                    if state.stderr.len() > 65536 {
                        let mut at = state.stderr.len() - 65536;
                        while !state.stderr.is_char_boundary(at) {
                            at += 1
                        }
                        state.stderr.drain(..at);
                    }
                }
                WireEvent::Error(error) => return Err(rpc_error(-32603, error)),
                WireEvent::Exited(code) => {
                    return Err(rpc_error(
                        -32603,
                        format!("Agent exited during setup ({code:?})"),
                    ));
                }
            }
        }
        Err(rpc_error(-32603, "Agent setup transport closed"))
    })
    .await;
    result.unwrap_or_else(|_| {
        Err(rpc_error(
            -32001,
            format!(
                "Agent {method} timed out after {} seconds",
                timeout.as_secs()
            ),
        ))
    })
}
fn method_meta(method: &Value) -> &Value {
    method
        .get("_meta")
        .or_else(|| method.get("meta"))
        .unwrap_or(&Value::Null)
}
fn method_type(method: &Value) -> &str {
    method["type"]
        .as_str()
        .or_else(|| method_meta(method)["type"].as_str())
        .unwrap_or("agent")
}
fn credential_vars(method: &Value) -> Vec<Value> {
    if method_type(method) == "env_var" {
        if let Some(vars) = method["vars"].as_array() {
            return vars
                .iter()
                .filter(|v| v["name"].as_str().is_some_and(safe_env_key))
                .cloned()
                .collect();
        }
    }
    let description = method["description"].as_str().unwrap_or_default();
    let lower = description.to_lowercase();
    if lower.contains("environment variable") || lower.contains("env var") {
        let pattern = regex::Regex::new(r"\b[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+\b").unwrap();
        let mut names = std::collections::BTreeSet::new();
        return pattern.find_iter(description).filter(|m|names.insert(m.as_str())).map(|m|{let name=m.as_str();json!({"name":name,"secret":(["KEY","TOKEN","SECRET","PASSWORD","CREDENTIAL"].iter().any(|s|name.split('_').any(|p|p==*s)))})}).collect();
    }
    vec![]
}
fn public_method(method: &Value, command: &AgentCommand, cwd: &Path) -> Value {
    let mut result = json!({"id":method["id"]});
    for key in ["name", "description", "link"] {
        if let Some(value) = method[key].as_str().filter(|s| !s.is_empty()) {
            result[key] = json!(value);
        }
    }
    let vars = credential_vars(method);
    let kind = if method_type(method) == "env_var"
        || method_type(method) == "terminal" && !vars.is_empty()
    {
        "env_var"
    } else {
        method_type(method)
    };
    result["type"] = json!(kind);
    if !vars.is_empty() {
        result["vars"] = json!(vars);
    }
    let meta = method_meta(method);
    if meta["gateway"].is_object() {
        result["form"] = json!("fields");
        result["vars"] = json!([{"name":"baseUrl","label":"Base URL"},{"name":"api-key","label":"API key","secret":true},{"name":"providerName","label":"Provider","optional":true}]);
    } else if meta["api-key"].is_object() {
        result["form"] = json!("fields");
        result["vars"] = json!([{"name":"api-key","label":"API key","secret":true}]);
    }
    if kind == "terminal" {
        result["terminalLaunch"] =
            serde_json::to_value(auth_launch(method, command, cwd)).expect("AuthLaunch is JSON");
    }
    result
}
fn auth_status(initialized: &Value, command: &AgentCommand, cwd: &Path) -> Value {
    let declared = initialized["authMethods"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let methods: Vec<_> = declared
        .iter()
        .filter(|m| {
            m["id"].is_string() && matches!(method_type(m), "agent" | "terminal" | "env_var")
        })
        .map(|method| public_method(method, command, cwd))
        .collect();
    let mut status = json!({"status":if declared.is_empty(){"none"}else{"unknown"},"methods":methods,"supportsLogout":initialized.pointer("/agentCapabilities/auth/logout").is_some_and(|v|v==true||v.is_object())});
    if let Some(method) = methods.first() {
        status["methodId"] = method["id"].clone();
        status["methodName"] = method["name"].clone();
        if method["type"] == "env_var" {
            let missing: Vec<_> = credential_vars(method)
                .into_iter()
                .filter(|v| v["optional"] != true)
                .filter_map(|v| v["name"].as_str().map(String::from))
                .filter(|k| {
                    command.env.get(k).filter(|v| !v.is_empty()).is_none()
                        && std::env::var(k).ok().filter(|v| !v.is_empty()).is_none()
                })
                .collect();
            if !missing.is_empty() {
                status["status"] = json!("needs-auth");
                status["message"] = json!(format!(
                    "Missing credential variables: {}.",
                    missing.join(", ")
                ));
            }
        }
    } else if !declared.is_empty() {
        status["message"] = json!("No supported ACP authentication method is available.");
    }
    status
}
fn auth_error(error: &Value) -> bool {
    if error["code"] == -32000 {
        return true;
    }
    let lower = error["message"].as_str().unwrap_or_default().to_lowercase();
    [
        "authentication required",
        "not authenticated",
        "not logged in",
        "unauthorized",
        "login required",
        "sign in",
        "sign-in",
    ]
    .iter()
    .any(|s| lower.contains(s))
}
fn auth_diagnostic(stderr: &str) -> Option<String> {
    stderr
        .lines()
        .find(|line| {
            let lower = line.to_lowercase();
            lower.contains("creating session without credentials")
                || lower.contains("agent may not work") && lower.contains("credential")
        })
        .map(|s| s.trim().to_string())
}
async fn inspect_agent(command: AgentCommand, cwd: &Path) -> Result<Inspection> {
    let (mut conn, mut input) = Connection::spawn(&command, cwd)?;
    let mut state = ProbeState::default();
    let initialized = probe_call(
        &mut conn,
        &mut input,
        "initialize",
        setup_initialize(),
        &mut state,
        Duration::from_secs(15),
    )
    .await
    .map_err(rpc_as_error)?;
    let mut auth = auth_status(&initialized, &command, cwd);
    let mut session = Value::Null;
    let mut error = None;
    if auth["status"] != "needs-auth"
        && !(auth["status"] == "unknown" && auth["methods"].as_array().is_some_and(Vec::is_empty))
    {
        match probe_call(
            &mut conn,
            &mut input,
            "session/new",
            json!({"cwd":cwd,"mcpServers":[]}),
            &mut state,
            Duration::from_secs(90),
        )
        .await
        {
            Ok(result) => {
                session = result;
                if let Some(config) = session["configOptions"].as_array() {
                    if !config.is_empty() {
                        state.config = config.clone()
                    }
                }
                let deadline = tokio::time::Instant::now() + Duration::from_millis(750);
                while let Ok(Some(event)) = tokio::time::timeout_at(deadline, input.recv()).await {
                    match event {
                        WireEvent::Message(message) if message["method"] == "session/update" => {
                            probe_update(&message["params"], &mut state)
                        }
                        WireEvent::Stderr(text) => state.stderr.push_str(&text),
                        _ => {}
                    }
                }
                auth["status"] = json!(if auth["methods"].as_array().is_some_and(Vec::is_empty) {
                    "none"
                } else {
                    "configured"
                });
                if let Some(diagnostic) = auth_diagnostic(&state.stderr) {
                    auth["status"] = json!("needs-auth");
                    auth["message"] = json!(diagnostic);
                }
            }
            Err(e) => {
                if auth_error(&e) {
                    auth["status"] = json!("needs-auth");
                    auth["message"] = e["message"].clone();
                } else {
                    error = Some(
                        e["message"]
                            .as_str()
                            .unwrap_or("Agent inspection failed")
                            .into(),
                    );
                }
            }
        }
    }
    conn.close();
    let mut modes = session["modes"].clone();
    if modes.is_object() {
        if let Some(id) = state.mode {
            modes["currentModeId"] = json!(id)
        }
    }
    Ok(Inspection {
        status: if error.is_some() {
            "degraded"
        } else if auth["status"] == "needs-auth" {
            "blocked-auth"
        } else {
            "ready"
        }
        .into(),
        inspected_at: chrono::Utc::now().to_rfc3339(),
        auth,
        initialized,
        session,
        config_options: state.config,
        available_commands: state.commands,
        modes,
        error,
    })
}
fn auth_launch(method: &Value, agent: &AgentCommand, cwd: &Path) -> AuthLaunch {
    let meta = method_meta(method);
    let terminal = &meta["terminal-auth"];
    if let Some(command) = terminal["command"].as_str().filter(|s| !s.is_empty()) {
        return AuthLaunch {
            label: terminal["label"]
                .as_str()
                .or_else(|| method["name"].as_str())
                .unwrap_or("Login")
                .into(),
            command: command.into(),
            args: string_array(&terminal["args"]),
            env: string_map(&terminal["env"]),
            cwd: cwd.into(),
        };
    }
    let shim = fs::read_to_string(&agent.program)
        .ok()
        .and_then(|text| parse_shim_command(&text).map(|p| p.0));
    let command = meta["command"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or(shim)
        .unwrap_or_else(|| agent.program.clone());
    let mut env = agent.env.clone();
    env.extend(string_map(&method["env"]));
    env.extend(string_map(&meta["env"]));
    let meta_args = string_array(&meta["args"]);
    AuthLaunch {
        label: method["name"].as_str().unwrap_or("Login").into(),
        command,
        args: if meta_args.is_empty() {
            string_array(&method["args"])
        } else {
            meta_args
        },
        env,
        cwd: cwd.into(),
    }
}
async fn authenticate_agent(
    command: AgentCommand,
    cwd: &Path,
    method_id: Option<&str>,
    values: BTreeMap<String, String>,
    events: std::sync::mpsc::Sender<AuthEvent>,
    mut controls: tokio::sync::mpsc::UnboundedReceiver<AuthControl>,
) -> Result<()> {
    let (mut conn, mut input) = Connection::spawn(&command, cwd)?;
    let mut state = ProbeState::default();
    let initialized = probe_call(
        &mut conn,
        &mut input,
        "initialize",
        setup_initialize(),
        &mut state,
        Duration::from_secs(15),
    )
    .await
    .map_err(rpc_as_error)?;
    let methods = initialized["authMethods"]
        .as_array()
        .context("Agent advertises no authentication methods")?;
    let method = methods
        .iter()
        .filter(|m| matches!(method_type(m), "agent" | "terminal" | "env_var"))
        .find(|m| method_id.is_none_or(|id| m["id"] == id))
        .context("Requested authentication method is unavailable")?;
    let meta = method_meta(method);
    let vars = credential_vars(method);
    if method_type(method) == "env_var" || method_type(method) == "terminal" && !vars.is_empty() {
        let mut supplied = BTreeMap::new();
        for var in vars {
            let name = var["name"]
                .as_str()
                .context("Credential variable missing name")?;
            let value = values
                .get(name)
                .or_else(|| command.env.get(name))
                .cloned()
                .or_else(|| std::env::var(name).ok())
                .unwrap_or_default();
            ensure!(
                var["optional"] == true || !value.is_empty(),
                "Missing credential variable: {name}"
            );
            if !value.is_empty() {
                supplied.insert(name.into(), value);
            }
        }
        let _ = events.send(AuthEvent::Environment { values: supplied });
        let _ = events.send(AuthEvent::Completed {
            result: json!({"status":"configured","requiresInspection":true}),
        });
        conn.close();
        return Ok(());
    }
    let mut params = json!({"methodId":method["id"]});
    if meta["gateway"].is_object() {
        let base = values.get("baseUrl").map(|s| s.trim()).unwrap_or_default();
        ensure!(!base.is_empty(), "Base URL is required");
        let api_key = values.get("api-key").map(|s| s.trim()).unwrap_or_default();
        let provider = values
            .get("providerName")
            .map(|s| s.trim())
            .unwrap_or_default();
        let mut gateway = json!({"baseUrl":base,"headers":if api_key.is_empty(){json!({})}else{json!({"Authorization":format!("Bearer {api_key}")})}});
        if !provider.is_empty() {
            gateway["providerName"] = json!(provider)
        }
        params["_meta"] = json!({"gateway":gateway});
    } else if meta["api-key"].is_object() {
        let key = values.get("api-key").map(|s| s.trim()).unwrap_or_default();
        ensure!(!key.is_empty(), "API key is required");
        params["_meta"] = json!({"api-key":{"apiKey":key}});
    } else if method_type(method) == "terminal" || meta["terminal-auth"]["command"].is_string() {
        let _ = events.send(AuthEvent::Terminal {
            request_id: None,
            launch: auth_launch(method, &command, cwd),
        });
        conn.close();
        return Ok(());
    }
    let id = conn.request("authenticate", params)?;
    let deadline = tokio::time::sleep(Duration::from_secs(600));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
         control=controls.recv()=>match control{Some(AuthControl::Reply(id,result))=>{conn.respond(id,result)?},Some(AuthControl::Shutdown)|None=>{conn.close();return Ok(())}},
         _=&mut deadline=>{conn.close();bail!("Agent authentication timed out after 10 minutes")},
         event=input.recv()=>match event{
          Some(WireEvent::Message(message))=>{
           if message.get("method").is_none()&&message["id"]==id {if let Some(error)=message.get("error"){let _=events.send(AuthEvent::Error{error:error.clone()});}else{let _=events.send(AuthEvent::Completed{result:message["result"].clone()});}conn.close();return Ok(())}
           if let Some(method)=message["method"].as_str(){if message.get("id").is_some(){let request_id=message["id"].clone();let params=&message["params"];match method{
            "terminal/create"=>{let mut env=command.env.clone();if let Some(array)=params["env"].as_array(){for row in array{if let(Some(name),Some(value))=(row["name"].as_str(),row["value"].as_str()){env.insert(name.into(),value.into());}}}else{env.extend(string_map(&params["env"]));}let launch=AuthLaunch{label:"Sign in".into(),command:params["command"].as_str().context("Authentication terminal command missing")?.into(),args:string_array(&params["args"]),env,cwd:params["cwd"].as_str().map(PathBuf::from).unwrap_or_else(||cwd.into())};let _=events.send(AuthEvent::Terminal{request_id:Some(request_id),launch});},
            "session/request_permission"=>{conn.respond(request_id,Ok(json!({"outcome":{"outcome":"cancelled"}})))?},
            "terminal/output"|"terminal/wait_for_exit"|"terminal/kill"|"terminal/release"=>{let _=events.send(AuthEvent::Request{request_id,method:method.into(),params:params.clone()});},
            _=>{conn.respond(request_id,Err(rpc_error(-32601,"Unsupported request during authentication")))?}
           }}}
          },Some(WireEvent::Stderr(text))=>{let _=events.send(AuthEvent::Stderr{text});},Some(WireEvent::Error(error))=>bail!("{error}"),Some(WireEvent::Exited(code))=>bail!("Agent authentication process exited ({code:?})"),None=>bail!("Authentication transport closed")}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn serve(bytes: Vec<u8>, name: &str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut socket, _)) = listener.accept() {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request);
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                )
                .unwrap();
                socket.write_all(&bytes).unwrap();
            }
        });
        format!("http://{address}/{name}")
    }
    fn catalog(root: &Path, distribution: &Value) {
        fs::create_dir_all(root).unwrap();
        fs::write(root.join("registry-cache.json"),json!({"fetchedAt":chrono::Utc::now().timestamp_millis(),"data":{"agents":[{"id":"fixture","name":"Fixture","distribution":distribution}]}}).to_string()).unwrap();
    }
    fn entry(url: &str, checksum: &str, version: &str) -> Value {
        json!({"id":"fixture","registryId":"fixture","installSource":"registry","version":version,"spec":{"command":"openma-acp-fixture","args":["one's $(literal)"],"env":{"TEST_VALUE":"safe ' value"}},"registryDistribution":{"binary":{platform_key():{"archive":url,"cmd":"agent.sh","sha256":checksum}}}})
    }
    #[test]
    fn binary_install_execute_relocate_and_uninstall() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("old root's");
        let service = SetupService::new(root.clone());
        let bytes = b"#!/bin/sh\nprintf '%s\\n%s\\n%s\\n' \"$TEST_VALUE\" \"$1\" \"$2\"\n".to_vec();
        let checksum = format!("{:x}", Sha256::digest(&bytes));
        let url = serve(bytes, "agent.sh");
        let entry = entry(&url, &checksum, "1.0");
        catalog(&root, &entry["registryDistribution"]);
        let receipt = service.install_entry(&entry, "install").unwrap();
        let output = Command::new(&receipt.command_path)
            .arg("tail value")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "safe ' value\none's $(literal)\ntail value\n"
        );
        assert_eq!(
            service.metadata("fixture").unwrap().version.as_deref(),
            Some("1.0")
        );
        let moved = temp.path().join("new root's");
        fs::rename(&root, &moved).unwrap();
        let service = SetupService::new(moved.clone());
        assert!(service.repair_relocated("fixture").unwrap());
        assert!(
            Command::new(moved.join("acp/bin/openma-acp-fixture"))
                .arg("moved")
                .status()
                .unwrap()
                .success()
        );
        assert!(!service.repair_relocated("fixture").unwrap());
        service.uninstall("fixture").unwrap();
        assert!(!moved.join("acp/bin/openma-acp-fixture").exists());
        assert!(!moved.join("acp/registry/fixture").exists());
    }
    #[test]
    fn failed_checksum_preserves_previous_install() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let service = SetupService::new(root.clone());
        let bytes = b"#!/bin/sh\nexit 0\n".to_vec();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let first = entry(&serve(bytes.clone(), "agent.sh"), &hash, "1");
        service.install_entry(&first, "install").unwrap();
        let shim = fs::read(root.join("acp/bin/openma-acp-fixture")).unwrap();
        let wrong = entry(&serve(bytes, "agent.sh"), &"0".repeat(64), "2");
        assert!(
            service
                .install_entry(&wrong, "upgrade")
                .unwrap_err()
                .to_string()
                .contains("SHA-256 mismatch")
        );
        assert_eq!(
            fs::read(root.join("acp/bin/openma-acp-fixture")).unwrap(),
            shim
        );
        let metadata: InstallMetadata = serde_json::from_slice(
            &fs::read(root.join("acp/registry/fixture/install.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metadata.version.as_deref(), Some("1"));
    }
    #[test]
    fn paths_and_shims_are_validated() {
        assert!(safe_relative("../escape").is_err());
        assert!(safe_relative("/tmp/escape").is_err());
        assert!(safe_relative("x\\..\\escape").is_err());
        assert!(safe_relative("./bin/agent").is_ok());
        assert!(
            shell_shim(
                Path::new("/ok"),
                &[],
                &BTreeMap::from([("BAD;echo".into(), "x".into())])
            )
            .is_err()
        );
        assert_eq!(sanitize(".."), "unknown");
        assert_eq!(npm_name("@scope/agent@1.2").unwrap(), "@scope/agent");
        assert_eq!(npm_name("agent@next").unwrap(), "agent");
        let shim = shell_shim(Path::new("/a's path/x"), &[], &BTreeMap::new()).unwrap();
        assert_eq!(parse_shim_command(&shim).unwrap().0, "/a's path/x");
    }
    #[test]
    fn archive_extracts_nested_executable_and_rejects_links() {
        let temp = tempfile::tempdir().unwrap();
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        let payload = b"#!/bin/sh\nexit 0\n";
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, "bin/agent", &payload[..])
            .unwrap();
        let data = tar.into_inner().unwrap();
        unpack_tar(&data[..], temp.path()).unwrap();
        assert!(agents::executable(&temp.path().join("bin/agent")));
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("/outside").unwrap();
        header.set_cksum();
        tar.append_data(&mut header, "evil", std::io::empty())
            .unwrap();
        assert!(unpack_tar(&tar.into_inner().unwrap()[..], temp.path()).is_err());
    }
    #[test]
    fn npm_installer_is_scoped_and_publishes_real_shim() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let npm = temp.path().join("npm-fixture");
        fs::write(
            &npm,
            r##"#!/bin/sh
set -eu
[ "$1" = install ]
[ "$2" = --prefix ]
prefix=$3
mkdir -p "$prefix/node_modules/@test/agent" "$prefix/node_modules/.bin"
printf '%s' '{"bin":{"agent":"cli"}}' > "$prefix/node_modules/@test/agent/package.json"
printf '#!/bin/sh\nprintf fixture-installed' > "$prefix/node_modules/@test/agent/cli"
chmod +x "$prefix/node_modules/@test/agent/cli"
ln -s ../@test/agent/cli "$prefix/node_modules/.bin/agent"
"##,
        )
        .unwrap();
        make_executable(&npm).unwrap();
        let service = SetupService::new(root.clone()).with_tool("npm", npm);
        let entry = json!({"id":"fixture","registryId":"fixture","installSource":"registry","version":"1","spec":{"command":"openma-acp-fixture"},"registryDistribution":{"npx":{"package":"@test/agent@1"}}});
        let receipt = service.install_entry(&entry, "install").unwrap();
        assert_eq!(
            Command::new(receipt.command_path).output().unwrap().stdout,
            b"fixture-installed"
        );
        assert!(root.join("acp/registry/fixture/install.json").exists());
    }
}
