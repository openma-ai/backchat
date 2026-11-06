//! Original file-preview.ts / ui-fs-broker.ts read-only filesystem contract.
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
};
pub const TEXT_PREVIEW_MAX_BYTES: usize = 2 * 1024 * 1024;
pub const IMAGE_PREVIEW_MAX_BYTES: usize = 20 * 1024 * 1024;
fn ext(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}
pub fn filename(p: &str) -> &str {
    p.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(p)
}
pub fn extension(p: &str) -> &str {
    let n = filename(p);
    n.rfind('.')
        .filter(|i| *i > 0)
        .map(|i| &n[i + 1..])
        .unwrap_or("")
}
pub fn format_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.)
    } else {
        format!("{:.1} MB", n as f64 / 1024. / 1024.)
    }
}
fn io_message(e: &std::io::Error, op: &str, p: &Path) -> String {
    let (code, desc) = match e.raw_os_error() {
        Some(2) => ("ENOENT", "no such file or directory"),
        Some(13) => ("EACCES", "permission denied"),
        Some(20) => ("ENOTDIR", "not a directory"),
        Some(21) => ("EISDIR", "illegal operation on a directory"),
        Some(1) => ("EPERM", "operation not permitted"),
        _ => return e.to_string(),
    };
    format!("{code}: {desc}, {op} '{}'", p.display())
}
pub fn read_content(path: &Path) -> Result<Value> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return Ok(json!({"kind":"error","message":io_message(&e,"stat",path)})),
    };
    if meta.is_dir() {
        return Ok(json!({"kind":"directory"}));
    }
    let size = meta.len();
    let mime = match ext(path).as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "avif" => Some("image/avif"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        _ => None,
    };
    if mime.is_some() && size > IMAGE_PREVIEW_MAX_BYTES as u64 {
        return Ok(json!({"kind":"too-large","size":size}));
    }
    let max = if mime.is_some() {
        size
    } else {
        size.min(TEXT_PREVIEW_MAX_BYTES as u64)
    };
    let mut bytes = Vec::with_capacity(max as usize);
    fs::File::open(path)?.take(max).read_to_end(&mut bytes)?;
    if let Some(mime) = mime {
        return Ok(
            json!({"kind":"image","size":size,"dataUrl":format!("data:{mime};base64,{}",STANDARD.encode(bytes))}),
        );
    }
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return Ok(json!({"kind":"binary","size":size}));
    }
    // TextDecoder strips a leading UTF-8 BOM, replaces malformed sequences and cut tails.
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    Ok(
        json!({"kind":"text","size":size,"content":String::from_utf8_lossy(bytes),"truncated":size>TEXT_PREVIEW_MAX_BYTES as u64}),
    )
}
pub fn resolve_preview(path: &Path) -> Result<Value> {
    let direct = |p: &Path, kind: &str| json!({"sourcePath":path,"previewPath":p,"kind":kind});
    if fs::metadata(path).is_ok_and(|m| m.is_dir()) {
        return Ok(direct(path, "directory"));
    }
    let extension = ext(path);
    let kind = match extension.as_str() {
        "pdf" => Some("document"),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "avif" => Some("image"),
        "html" | "htm" => Some("web"),
        "txt" | "md" | "markdown" | "json" | "csv" | "log" => Some("text"),
        _ => None,
    };
    if let Some(kind) = kind {
        if path.try_exists()? {
            return Ok(direct(path, kind));
        }
    }
    if !matches!(extension.as_str(), "docx" | "doc") {
        return Ok(Value::Null);
    }
    let parent = path.parent().unwrap_or(Path::new("."));
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let fixed = [
        parent.join("docx_render_final").join(format!("{stem}.pdf")),
        parent.join("docx_render_final/page-1.png"),
        parent.join(format!("{stem}.pdf")),
        parent.join(format!("{stem}_render/{stem}.pdf")),
        parent.join(format!("{stem}_render/page-1.png")),
    ];
    for p in fixed {
        if p.exists() {
            return Ok(direct(&p, "document"));
        }
    }
    let re = regex::Regex::new("(?i)(?:docx|document).*render|render.*(?:docx|document)")?;
    let mut dirs = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir()) && re.is_match(&e.file_name().to_string_lossy())
        })
        .map(|e| e.path())
        .collect::<Vec<_>>();
    dirs.sort();
    dirs.reverse();
    for d in dirs {
        for n in [format!("{stem}.pdf"), "page-1.png".into()] {
            let p = d.join(n);
            if p.exists() {
                return Ok(direct(&p, "document"));
            }
        }
    }
    Ok(Value::Null)
}
pub fn list_dir(path: &Path) -> Vec<Value> {
    let entries = match fs::read_dir(path) {
        Ok(v) => v,
        Err(e) => {
            let message = io_message(&e, "scandir", path);
            return vec![
                json!({"name":format!("<{message}>"),"isDir":false,"error":format!("Error: {message}")}),
            ];
        }
    };
    let mut rows = entries
        .filter_map(|e| e.ok())
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            match fs::metadata(e.path()) {
                Ok(m) => json!({"name":name,"isDir":m.is_dir()}),
                Err(error) => {
                    json!({"name":name,"isDir":false,"error":io_message(&error,"stat",&e.path())})
                }
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| {
        b["isDir"]
            .as_bool()
            .cmp(&a["isDir"].as_bool())
            .then_with(|| {
                collate(
                    a["name"].as_str().unwrap_or(""),
                    b["name"].as_str().unwrap_or(""),
                )
            })
    });
    rows
}
fn collate(a: &str, b: &str) -> std::cmp::Ordering {
    collator(true).compare(a, b)
}
fn collator(base: bool) -> &'static icu_collator::CollatorBorrowed<'static> {
    static BASE: OnceLock<icu_collator::CollatorBorrowed<'static>> = OnceLock::new();
    static FULL: OnceLock<icu_collator::CollatorBorrowed<'static>> = OnceLock::new();
    let cache = if base { &BASE } else { &FULL };
    cache.get_or_init(|| {
        let mut options = icu_collator::options::CollatorOptions::default();
        if base {
            options.strength = Some(icu_collator::options::Strength::Primary)
        }
        icu_collator::Collator::try_new(icu_locale::locale!("en-US").into(), options)
            .expect("bundled locale collation")
    })
}
pub fn ancestors_within(root: &str, path: Option<&str>) -> Vec<String> {
    let root = root.trim_end_matches('/');
    let Some(p) = path.and_then(|p| p.strip_prefix(&format!("{root}/"))) else {
        return vec![];
    };
    let parts = p.split('/').collect::<Vec<_>>();
    (0..parts.len().saturating_sub(1))
        .map(|i| format!("{root}/{}", parts[..=i].join("/")))
        .collect()
}
fn manifest() -> &'static Value {
    static M: OnceLock<Value> = OnceLock::new();
    M.get_or_init(|| {
        serde_json::from_str(include_str!("assets/material-icons.json"))
            .expect("bundled original material icon manifest")
    })
}
fn lookup(map: &Value, name: &str) -> Option<String> {
    map.as_object()?
        .iter()
        .find(|(k, _)| k.to_lowercase() == name)
        .and_then(|(_, v)| v.as_str().map(str::to_owned))
}
pub fn file_icon(name: &str, light: bool) -> String {
    let m = manifest();
    let name = name.to_lowercase();
    let find = |table: &str, key: &str| {
        if light {
            lookup(&m["light"][table], key).or_else(|| lookup(&m[table], key))
        } else {
            lookup(&m[table], key)
        }
    };
    if let Some(n) = find("fileNames", &name) {
        return n;
    }
    let parts = name.split('.').collect::<Vec<_>>();
    for i in 1..parts.len() {
        if let Some(n) = find("fileExtensions", &parts[i..].join(".")) {
            return n;
        }
    }
    let last = if parts.len() > 1 {
        parts[parts.len() - 1]
    } else {
        ""
    };
    let lang = match last {
        "sh" | "bash" | "zsh" => "shellscript",
        "h" => "c",
        "hpp" => "cpp",
        "cs" => "csharp",
        "rb" => "ruby",
        "kt" => "kotlin",
        "yml" => "yaml",
        l => l,
    };
    let known = [
        "json",
        "go",
        "css",
        "toml",
        "svg",
        "html",
        "xml",
        "sql",
        "shellscript",
        "java",
        "c",
        "cpp",
        "csharp",
        "ruby",
        "php",
        "swift",
        "kotlin",
        "lua",
        "r",
        "scss",
        "less",
        "yaml",
        "vue",
        "dart",
        "ini",
        "dockerfile",
    ];
    if known.contains(&lang) {
        if let Some(n) = m["languageIds"][lang].as_str() {
            return n.into();
        }
    }
    m["file"].as_str().unwrap_or("file").into()
}
pub fn folder_icon(name: &str, open: bool, light: bool) -> String {
    let m = manifest();
    let key = if open {
        "folderNamesExpanded"
    } else {
        "folderNames"
    };
    let name = name.to_lowercase();
    let val = if light {
        lookup(&m["light"][key], &name).or_else(|| lookup(&m[key], &name))
    } else {
        lookup(&m[key], &name)
    };
    val.unwrap_or_else(|| {
        m[if open { "folderExpanded" } else { "folder" }]
            .as_str()
            .unwrap_or("folder")
            .into()
    })
}
pub fn language_for_path(path: &str) -> String {
    let value: Value = serde_json::from_str(include_str!("assets/file-languages.json"))
        .expect("bundled original language index");
    let name = filename(path).to_lowercase();
    if let Some(v) = value["names"][&name].as_str() {
        return v.into();
    }
    if name.starts_with(".env") {
        return "dotenv".into();
    }
    if name.starts_with("dockerfile.") {
        return "docker".into();
    }
    let ext = extension(&name);
    value["extensions"][ext]
        .as_str()
        .or_else(|| value["index"][ext].as_str())
        .unwrap_or("text")
        .into()
}
pub fn mime_type(path: &Path) -> &'static str {
    match ext(path).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "pdf" => "application/pdf",
        "md" | "markdown" => "text/markdown",
        "txt" => "text/plain",
        "json" => "application/json",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "text/javascript",
        "ts" | "tsx" => "text/typescript",
        "py" => "text/x-python",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}
pub fn attachment(path: &Path) -> Result<Option<Value>> {
    let Ok(meta) = fs::metadata(path) else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Ok(None);
    }
    let mime = mime_type(path);
    let image = mime.starts_with("image/");
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let uri = url::Url::from_file_path(&absolute)
        .map_err(|_| anyhow::anyhow!("Invalid attachment path"))?;
    let mut v = json!({"id":uuid::Uuid::new_v4().to_string(),"name":path.file_name().unwrap_or_default().to_string_lossy(),"path":path,"uri":uri.as_str(),"kind":if image{"image"}else{"file"},"mimeType":mime,"size":meta.len()});
    if image && meta.len() <= 12 * 1024 * 1024 {
        v["data"] = json!(STANDARD.encode(fs::read(path)?));
    }
    Ok(Some(v))
}
pub fn search_files(root: &Path, query: &str, limit: usize) -> Result<Vec<Value>> {
    use std::collections::VecDeque;
    let root = PathBuf::from(root.to_string_lossy().trim());
    if !fs::metadata(&root).is_ok_and(|m| m.is_dir()) {
        return Ok(vec![]);
    }
    let query = query.trim().to_lowercase();
    let limit = limit.clamp(1, 20);
    let ignored = [
        ".git",
        ".hg",
        ".svn",
        ".next",
        ".turbo",
        ".cache",
        "node_modules",
        "dist",
        "out",
        "build",
    ];
    let mut queue = VecDeque::from([(root, String::new(), 0)]);
    let mut hits = vec![];
    let mut visited = 0;
    while !queue.is_empty() && visited < 2000 && hits.len() < limit * 4 {
        let (path, relative, depth) = queue.pop_front().unwrap();
        visited += 1;
        let mut entries = fs::read_dir(path)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .collect::<Vec<_>>();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && ignored.contains(&name.as_str()) {
                continue;
            }
            let relative = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if depth < 8 && !ignored.contains(&name.as_str()) {
                    queue.push_back((e.path(), relative, depth + 1));
                }
                continue;
            }
            if kind.is_file() && (query.is_empty() || relative.to_lowercase().contains(&query)) {
                hits.push((e.path(), relative, name));
            }
        }
    }
    hits.sort_by(|a, b| {
        let prefix = |name: &str| {
            if !query.is_empty() && name.to_lowercase().starts_with(&query) {
                0
            } else {
                1
            }
        };
        prefix(&a.2)
            .cmp(&prefix(&b.2))
            .then_with(|| collator(false).compare(&a.1, &b.1))
    });
    hits.into_iter()
        .take(limit)
        .map(|(path, _, _)| attachment(&path))
        .collect::<Result<Vec<_>>>()
        .map(|v| v.into_iter().flatten().collect())
}
pub fn related_reviews(texts: &[String]) -> Vec<Value> {
    let urls = regex::Regex::new(r#"https?://[^\s<>\"'`]+"#).unwrap();
    let pr = regex::Regex::new(r"^/(.+)/pull/(\d+)(?:/|$)").unwrap();
    let mr = regex::Regex::new(r"^/(.+)/-/merge_requests/(\d+)(?:/|$)").unwrap();
    let mut found = Vec::<Value>::new();
    for text in texts {
        for raw in urls.find_iter(text) {
            let raw = raw
                .as_str()
                .trim_end_matches([')', '.', ',', ';', ']', '}']);
            let Ok(url) = url::Url::parse(raw) else {
                continue;
            };
            if !url.username().is_empty() || url.password().is_some_and(|s| !s.is_empty()) {
                continue;
            }
            let (m, kind, part) = if let Some(m) = pr.captures(url.path()) {
                (m, "PR", "pull")
            } else if let Some(m) = mr.captures(url.path()) {
                (m, "MR", "-/merge_requests")
            } else {
                continue;
            };
            let canonical = format!(
                "{}/{}/{}/{}",
                url.origin().ascii_serialization(),
                &m[1],
                part,
                &m[2]
            );
            let value = json!({"url":canonical,"kind":kind,"repository":&m[1],"number":&m[2]});
            if let Some(i) = found.iter().position(|v| v["url"] == canonical) {
                found[i] = value;
            } else {
                found.push(value);
            }
        }
    }
    found
}

/// Original uiFsRecent: one directory, following symlinks, latest modified first.
pub fn recent(path: &std::path::Path, limit: Option<usize>) -> Vec<serde_json::Value> {
    let Ok(entries) = std::fs::read_dir(path) else {
        return vec![];
    };
    let mut rows=entries.flatten().filter(|e|{let n=e.file_name();let n=n.to_string_lossy();!n.starts_with('.')&&n!="node_modules"}).filter_map(|e|{let m=std::fs::metadata(e.path()).ok()?;let at=m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;Some(serde_json::json!({"name":e.file_name().to_string_lossy(),"path":e.path().to_string_lossy(),"isDir":m.is_dir(),"mtime":at.as_secs_f64()*1000.}))}).collect::<Vec<_>>();
    rows.sort_by(|a, b| {
        b["mtime"]
            .as_f64()
            .unwrap_or(0.)
            .total_cmp(&a["mtime"].as_f64().unwrap_or(0.))
    });
    rows.truncate(limit.unwrap_or(8));
    rows
}
