//! Configured remote resources are never represented as observed local checkouts.
use crate::git_environment::{read_git_environment, read_git_reviews};
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf};
pub fn repository_url(value: &Value) -> Option<String> {
    let s = value.as_str().filter(|s| !s.is_empty())?;
    if let Ok(mut url) = url::Url::parse(s) {
        if !["http", "https", "ssh", "git"].contains(&url.scheme()) {
            return None;
        }
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        return Some(url.to_string());
    }
    let (host, path) = s.split_once(':')?;
    let host = host.rsplit('@').next().unwrap_or(host);
    if host.is_empty()
        || host.contains('/')
        || path.is_empty()
        || path.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(format!("{host}:{path}"))
}
fn unknown(path: &str) -> Value {
    json!({"path":path,"repositoryUrl":null,"configuredRevision":null,"state":"unavailable","branch":null,"headSha":null,"changes":null,"reviews":null,"observedAt":null})
}
pub fn configured_environment(environment: &str, resources: &[Value]) -> Value {
    let mut checkouts = vec![];
    for resource in resources {
        if resource["type"] != "github_repository" {
            continue;
        }
        let Some(path) = resource["mount_path"].as_str() else {
            continue;
        };
        let raw = &resource["checkout"];
        let revision = if raw["type"] == "branch" && raw["name"].is_string() {
            json!({"type":"branch","name":raw["name"]})
        } else if raw["type"] == "commit" && raw["sha"].is_string() {
            json!({"type":"commit","sha":raw["sha"]})
        } else {
            Value::Null
        };
        let mut value = unknown(path);
        value["repositoryUrl"] = json!(repository_url(&resource["url"]));
        value["configuredRevision"] = revision;
        value["state"] = json!("configured");
        checkouts.push(value);
    }
    json!({"environmentId":environment,"checkouts":checkouts})
}
pub async fn read_local_environment(environment: Option<&str>, paths: &[PathBuf]) -> Value {
    let mut seen = HashSet::new();
    let mut checkouts = vec![];
    for path in paths {
        let value = path.to_string_lossy();
        if value.is_empty() || !seen.insert(value.to_string()) {
            continue;
        }
        let mut checkout = unknown(&value);
        if let Some(git) = read_git_environment(path).await {
            checkout["state"] = json!("live");
            checkout["repositoryUrl"] = json!(repository_url(&git["remote"]));
            checkout["branch"] = git["branch"].clone();
            checkout["headSha"] = git["head"].clone();
            checkout["changes"] = json!({"files":git["changes"],"insertions":git["insertions"],"deletions":git["deletions"]});
            checkout["reviews"] = json!(read_git_reviews(path).await);
            checkout["observedAt"] = json!(chrono::Utc::now().timestamp_millis());
        }
        checkouts.push(checkout);
    }
    json!({"environmentId":environment,"checkouts":checkouts})
}
