//! Original browser-data-broker.ts download destinations, shared by CEF and screenshots.
use std::path::{Path, PathBuf};
pub fn directory(configured: Option<&str>, fallback: &Path) -> PathBuf {
    configured
        .and_then(crate::browser_metadata::title)
        .map(PathBuf::from)
        .unwrap_or_else(|| fallback.to_path_buf())
}
pub fn safe_file_name(raw: &str) -> String {
    let basename = raw.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let mut name = String::new();
    let mut invalid = false;
    for c in basename.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            name.push(c);
            invalid = false;
        } else if !invalid {
            name.push('-');
            invalid = true;
        }
    }
    if name.is_empty() {
        "download".into()
    } else {
        name
    }
}
pub fn path(directory: &Path, file_name: &str, now: i64, id: &str) -> PathBuf {
    let file = format!(
        "{now}-{}-{}",
        id.chars().take(8).collect::<String>(),
        safe_file_name(file_name)
    );
    // Node path.join normalizes dot segments and repeated separators on macOS.
    let directory = directory.to_string_lossy();
    let raw = if directory.is_empty() {
        file
    } else {
        format!("{directory}/{file}")
    };
    let absolute = raw.starts_with('/');
    let mut parts = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push(part)
                }
            }
            _ => parts.push(part),
        }
    }
    PathBuf::from(format!(
        "{}{}",
        if absolute { "/" } else { "" },
        parts.join("/")
    ))
}
