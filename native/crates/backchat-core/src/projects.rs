//! Port of src/shared/projects.ts; ordered roots are protocol-significant.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    pub source_folders: Vec<String>,
    pub primary_folder: String,
    pub created_at: i64,
    pub updated_at: i64,
}

pub fn normalize_project_folders(
    folders: &[String],
    primary: Option<&str>,
) -> (Vec<String>, String) {
    let mut seen = HashSet::new();
    let mut folders: Vec<_> = folders
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect();
    let requested = primary.unwrap_or_default().trim();
    let primary = if seen.contains(requested) {
        requested.to_string()
    } else {
        folders.first().cloned().unwrap_or_default()
    };
    if !primary.is_empty() {
        folders.retain(|s| s != &primary);
        folders.insert(0, primary.clone());
    }
    (folders, primary)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_root_order_and_invalid_primary_fallback() {
        let roots = [" /a ", "/b", "/a", " "].map(String::from);
        assert_eq!(
            normalize_project_folders(&roots, Some("/b")),
            (vec!["/b".into(), "/a".into()], "/b".into())
        );
        assert_eq!(normalize_project_folders(&roots, Some("/c")).1, "/a");
    }
}
