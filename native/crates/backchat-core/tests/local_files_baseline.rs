use anyhow::Result;
use backchat_core::local_files::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
fn norm(v: Value, root: &Path) -> Value {
    match v {
        Value::String(s) => json!(s.replace(&root.to_string_lossy().to_string(), "$ROOT")),
        Value::Array(a) => json!(a.into_iter().map(|v| norm(v, root)).collect::<Vec<_>>()),
        Value::Object(m) => {
            let mut out = serde_json::Map::new();
            for (k, v) in m {
                if k == "id" {
                    continue;
                }
                if k == "content" && v.as_str().is_some_and(|s| s.encode_utf16().count() > 10000) {
                    let s = v.as_str().unwrap();
                    out.insert(
                        "contentDigest".into(),
                        json!(format!("{:x}", Sha256::digest(s.as_bytes()))),
                    );
                    out.insert("contentLength".into(), json!(s.encode_utf16().count()));
                } else {
                    out.insert(k, norm(v, root));
                }
            }
            Value::Object(out)
        }
        v => v,
    }
}
#[test]
fn original_file_preview_icons_language_search_and_listing_oracle() -> Result<()> {
    let f: Value = serde_json::from_str(include_str!("fixtures/local-files-oracle.json"))?;
    let d = tempfile::tempdir()?;
    let root = d.path();
    for s in f["specs"].as_array().unwrap() {
        let p = root.join(s["name"].as_str().unwrap());
        if s["dir"] == true {
            fs::create_dir_all(p)?;
        } else if let Some(target) = s["symlink"].as_str() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(root.join(target), p)?;
        } else {
            let mut b = if let Some(t) = s["text"].as_str() {
                t.as_bytes().to_vec()
            } else if let Some(r) = s["repeat"].as_str() {
                vec![r.as_bytes()[0]; s["count"].as_u64().unwrap() as usize]
            } else {
                s["bytes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|n| n.as_u64().unwrap() as u8)
                    .collect()
            };
            b.extend(
                s["tail"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|n| n.as_u64().unwrap() as u8),
            );
            fs::write(p, b)?;
        }
    }
    for row in f["contents"].as_array().unwrap() {
        let path = root.join(row["path"].as_str().unwrap());
        assert_eq!(
            norm(read_content(&path)?, root),
            row["read"],
            "read {path:?}"
        );
        assert_eq!(
            norm(resolve_preview(&path)?, root),
            row["preview"],
            "preview {path:?}"
        );
    }
    for row in f["icons"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let light = row["light"].as_bool().unwrap();
        let actual = if let Some(open) = row["open"].as_bool() {
            folder_icon(name, open, light)
        } else {
            file_icon(name, light)
        };
        assert_eq!(json!(actual), row["expected"], "icon {row}");
    }
    for row in f["languages"].as_array().unwrap() {
        assert_eq!(
            json!(language_for_path(row["path"].as_str().unwrap())),
            row["expected"],
            "language {row}"
        );
    }
    for row in f["searches"].as_array().unwrap() {
        assert_eq!(
            norm(
                json!(search_files(
                    root,
                    row["query"].as_str().unwrap(),
                    row["limit"].as_u64().unwrap() as usize
                )?),
                root
            ),
            row["expected"],
            "search {row}"
        );
    }
    assert_eq!(norm(json!(list_dir(root)), root), f["listing"]);
    Ok(())
}
