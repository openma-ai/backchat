//! Managed update state from pinned @openma/common/acp-harnesses/install-state.js.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{cmp::Ordering, fs, path::Path, sync::OnceLock, time::Duration};
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallState {
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub update_available: bool,
}
pub fn uses_npm_latest(entry: &Value) -> bool {
    [entry["id"].as_str(), entry["registryId"].as_str()]
        .into_iter()
        .flatten()
        .any(|id| matches!(id, "pi-acp" | "dsh-acp"))
}
pub fn npm_name(spec: &str) -> &str {
    let at = if spec.starts_with('@') {
        spec[1..].find('@').map(|n| n + 1)
    } else {
        spec.rfind('@')
    };
    at.filter(|n| *n > 0).map(|n| &spec[..n]).unwrap_or(spec)
}
fn sanitize(s: &str) -> String {
    let v: String = s
        .chars()
        .flat_map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                vec![c]
            } else {
                vec!['-'; c.len_utf16()]
            }
        })
        .collect();
    if v.is_empty() { "unknown".into() } else { v }
}
fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
fn nonempty(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}
fn package_version(prefix: &Path, name: &str) -> Option<String> {
    nonempty(&read_json(&prefix.join("node_modules").join(name).join("package.json"))?["version"])
}
pub fn installed_from_shim(shim: &Path, name: &str) -> Option<String> {
    static POSIX: OnceLock<regex::Regex> = OnceLock::new();
    static WIN: OnceLock<regex::Regex> = OnceLock::new();
    let text = fs::read_to_string(shim).ok()?;
    let command = POSIX
        .get_or_init(|| regex::Regex::new(r"(?m)^exec\s+'([^']+)'(?:\s|$)").unwrap())
        .captures(&text)
        .map(|c| c[1].to_owned())
        .or_else(|| {
            WIN.get_or_init(|| regex::Regex::new(r#"(?m)^call\s+"([^"]+)"(?:\s|$)"#).unwrap())
                .captures(&text)
                .map(|c| c[1].replace("%%", "%"))
        })?;
    let normalized = command.replace('\\', "/");
    let marker = normalized.rfind("/node_modules/.bin/")?;
    package_version(Path::new(&normalized[..marker]), name)
}
fn installed_npm(root: &Path, shim: &Path, registry: Option<&str>, name: &str) -> Option<String> {
    if let Some(version) = installed_from_shim(shim, name) {
        return Some(version);
    }
    let registry = root.join("registry").join(sanitize(registry?));
    let mut entries = fs::read_dir(&registry)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.file_name())
        .collect::<Vec<_>>();
    entries.sort();
    entries
        .into_iter()
        .filter(|e| e.to_string_lossy().starts_with("v_"))
        .find_map(|e| package_version(&registry.join(e), name))
}
pub fn latest_npm(name: &str, registries: &[String]) -> Option<String> {
    let urls = if registries.is_empty() {
        vec!["https://registry.npmjs.org".into()]
    } else {
        registries.to_vec()
    };
    let encoded = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect::<String>();
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .ok()?;
    for base in urls {
        let url = format!("{}/{}", base.strip_suffix('/').unwrap_or(&base), encoded);
        let result = (|| {
            let response = client
                .get(url)
                .header("accept", "application/vnd.npm.install-v1+json")
                .send()
                .ok()?
                .error_for_status()
                .ok()?;
            let data: Value = response.json().ok()?;
            nonempty(&data["dist-tags"]["latest"])
        })();
        if result.is_some() {
            return result;
        }
    }
    None
}
pub fn read(root: &Path, entry: &Value) -> InstallState {
    read_with_registries(root, entry, &[])
}
pub fn read_with_registries(root: &Path, entry: &Value, registries: &[String]) -> InstallState {
    let registry_latest = if uses_npm_latest(entry) {
        None
    } else {
        nonempty(&entry["version"])
    };
    let shim_name = entry["spec"]["command"]
        .as_str()
        .unwrap_or("")
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let shim = root.join("acp/bin").join(shim_name);
    if entry["installSource"].as_str().is_none_or(str::is_empty) || fs::metadata(&shim).is_err() {
        return InstallState {
            latest_version: registry_latest,
            ..Default::default()
        };
    }
    let install_root = root.join("acp");
    let registry = entry["registryId"].as_str();
    let package = entry["registryDistribution"]["npx"]["package"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(npm_name);
    let metadata = if entry["installSource"] == "registry" {
        registry.and_then(|id| {
            let data = read_json(
                &install_root
                    .join("registry")
                    .join(sanitize(id))
                    .join("install.json"),
            )?;
            if data["source"] == "registry"
                && data["registryId"] == id
                && data["shimName"].is_string()
            {
                nonempty(&data["version"])
            } else {
                None
            }
        })
    } else {
        None
    };
    let installed = package
        .and_then(|name| installed_npm(&install_root, &shim, registry, name))
        .or(metadata);
    let latest = registry_latest.or_else(|| {
        package
            .filter(|_| uses_npm_latest(entry))
            .and_then(|name| latest_npm(name, registries))
    });
    let available = entry["installSource"] == "registry"
        && installed
            .as_deref()
            .zip(latest.as_deref())
            .is_some_and(|(current, candidate)| strictly_newer(candidate, current));
    InstallState {
        installed: true,
        installed_version: installed,
        latest_version: latest,
        update_available: available,
    }
}
#[derive(Debug)]
struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}
fn parse(version: &str) -> Option<Version> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let version = crate::browser_metadata::title(version)?;
    let m=RE.get_or_init(||regex::Regex::new(r"^v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$").unwrap()).captures(version)?;
    let mut core = [0; 3];
    for i in 0..3 {
        core[i] = m[i + 1].parse().ok()?;
        if core[i] > 9_007_199_254_740_991 {
            return None;
        }
    }
    Some(Version {
        core,
        pre: m
            .get(4)
            .map(|m| m.as_str().split('.').map(str::to_owned).collect())
            .unwrap_or_default(),
    })
}
pub fn strictly_newer(candidate: &str, current: &str) -> bool {
    let (Some(a), Some(b)) = (parse(candidate), parse(current)) else {
        return false;
    };
    match a.core.cmp(&b.core) {
        Ordering::Greater => return true,
        Ordering::Less => return false,
        _ => {}
    }
    if a.pre.is_empty() || b.pre.is_empty() {
        return b.pre.len() > a.pre.len();
    }
    for i in 0..a.pre.len().max(b.pre.len()) {
        let (Some(a), Some(b)) = (a.pre.get(i), b.pre.get(i)) else {
            return a.pre.len() > b.pre.len();
        };
        if a == b {
            continue;
        }
        let an = a.bytes().all(|b| b.is_ascii_digit());
        let bn = b.bytes().all(|b| b.is_ascii_digit());
        if an != bn {
            return !an;
        }
        if an {
            let a = a.trim_start_matches('0');
            let b = b.trim_start_matches('0');
            let a = if a.is_empty() { "0" } else { a };
            let b = if b.is_empty() { "0" } else { b };
            if a.len() != b.len() {
                return a.len() > b.len();
            }
            return a >= b;
        }
        return a > b;
    }
    false
}
pub fn error_kind(error: &str) -> &'static str {
    static DISK: OnceLock<regex::Regex> = OnceLock::new();
    static NPM: OnceLock<regex::Regex> = OnceLock::new();
    static TIME: OnceLock<regex::Regex> = OnceLock::new();
    if DISK
        .get_or_init(|| {
            regex::Regex::new("(?i)ENOSPC|no space left on device|insufficient space").unwrap()
        })
        .is_match(error)
    {
        "disk"
    } else if NPM
        .get_or_init(|| {
            regex::Regex::new("(?i)spawn npm ENOENT|npm.*not found|command not found.*npm").unwrap()
        })
        .is_match(error)
    {
        "npm"
    } else if TIME
        .get_or_init(|| regex::Regex::new("(?i)SIGTERM|timed? out|ETIMEDOUT").unwrap())
        .is_match(error)
    {
        "timeout"
    } else {
        "other"
    }
}
