//! Original inline HTML directives, fragment file rules, theme document and watcher.
pub mod browser;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime},
};
#[derive(Clone, Default)]
pub struct Options {
    pub visualization_root: Option<PathBuf>,
    pub interval: Option<Duration>,
}
pub fn split(text: &str) -> Vec<Value> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r#"::(?:codex|openma)-inline-vis\{file="([a-zA-Z0-9][a-zA-Z0-9._/-]*\.html?)"\}"#,
        )
        .unwrap()
    });
    let mut out = vec![];
    let mut cursor = 0;
    for c in re.captures_iter(text) {
        let m = c.get(0).unwrap();
        let file = &c[1];
        if file
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
        {
            continue;
        }
        if m.start() > cursor {
            out.push(json!({"kind":"markdown","text":&text[cursor..m.start()]}))
        }
        out.push(json!({"kind":"visualization","file":file}));
        cursor = m.end()
    }
    if cursor < text.len() {
        out.push(json!({"kind":"markdown","text":&text[cursor..]}))
    }
    if out.is_empty() {
        out.push(json!({"kind":"markdown","text":text}))
    }
    out
}
fn validate(cwd: &Path, file: &str) -> Result<()> {
    ensure!(
        !cwd.to_string_lossy().trim().is_empty() && !file.trim().is_empty(),
        "Visualization workspace and file are required"
    );
    ensure!(
        !Path::new(file).is_absolute(),
        "Visualization files must stay inside the workspace"
    );
    ensure!(
        matches!(
            Path::new(file)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase()
                .as_str(),
            "html" | "htm"
        ),
        "Visualization files must be HTML fragments"
    );
    ensure!(
        !file
            .split(['\\', '/'])
            .any(|s| s.is_empty() || s == "." || s == ".."),
        "Visualization files must stay inside the workspace"
    );
    Ok(())
}
pub fn resolve(cwd: &Path, file: &str, options: &Options) -> Result<PathBuf> {
    validate(cwd, file)?;
    let root = cwd.canonicalize()?;
    let candidate = root.join(file);
    if let Ok(target) = candidate.canonicalize() {
        ensure!(
            target != root && target.starts_with(&root),
            "Visualization files must stay inside the workspace"
        );
        let rel = target.strip_prefix(&root).unwrap();
        ensure!(
            !rel.to_string_lossy().starts_with(".."),
            "Visualization files must stay inside the workspace"
        );
        return Ok(target);
    }
    let external = options.visualization_root.clone().unwrap_or_else(|| {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".codex/visualizations")
    });
    let mut matches = vec![];
    find(&external, &external, Path::new(file), 0, &mut matches);
    matches.sort_by(|a, b| b.1.cmp(&a.1));
    matches
        .into_iter()
        .next()
        .map(|(p, _)| p)
        .with_context(|| format!("Visualization file not found: {file}"))
}
fn find(
    root: &Path,
    path: &Path,
    suffix: &Path,
    depth: usize,
    out: &mut Vec<(PathBuf, SystemTime)>,
) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for e in entries.flatten() {
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            find(root, &e.path(), suffix, depth + 1, out)
        } else if kind.is_file()
            && e.path()
                .strip_prefix(root)
                .is_ok_and(|p| p == suffix || p.ends_with(suffix))
        {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    out.push((e.path(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
                }
            }
        }
    }
}
pub fn read(cwd: &Path, file: &str, options: &Options) -> Result<Value> {
    let path = resolve(cwd, file, options)?;
    let m = std::fs::metadata(&path)?;
    ensure!(m.is_file(), "Visualization path is not a file");
    ensure!(
        m.len() <= 2 * 1024 * 1024,
        "Visualization fragments must be 2 MB or smaller"
    );
    let bytes = std::fs::read(path)?;
    Ok(json!({"file":file,"content":String::from_utf8_lossy(&bytes)}))
}
pub struct Watch {
    stop: Arc<AtomicBool>,
    pub events: mpsc::Receiver<()>,
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed)
    }
}
pub fn watch(cwd: &Path, file: &str, options: &Options) -> Result<Watch> {
    let target = resolve(cwd, file, options)?;
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let (tx, events) = mpsc::channel();
    let interval = options
        .interval
        .unwrap_or(Duration::from_millis(120))
        .max(Duration::from_millis(50));
    std::thread::Builder::new()
        .name("backchat-visualization-watch".into())
        .spawn(move || {
            let stamp = || {
                std::fs::metadata(&target)
                    .ok()
                    .map(|m| (m.modified().ok(), m.len()))
            };
            let mut before = stamp();
            while !s.load(Ordering::Relaxed) {
                std::thread::sleep(interval);
                let after = stamp();
                if after != before {
                    before = after;
                    if tx.send(()).is_err() {
                        break;
                    }
                }
            }
        })?;
    Ok(Watch { stop, events })
}
pub fn clamp_height(n: Option<f64>) -> f64 {
    n.filter(|n| n.is_finite())
        .map(|n| n.ceil().clamp(1., 4096.))
        .unwrap_or(1.)
}
pub fn theme(tokens: &Value) -> Value {
    let v = |name: &str| tokens[name].as_str().unwrap_or("").trim();
    let fallback = |a: &str, b: &str| {
        if a.is_empty() {
            b.to_owned()
        } else {
            a.to_owned()
        }
    };
    let bg = v("--bg");
    let fg = v("--fg");
    let surface = fallback(v("--bg-surface"), bg);
    let muted = fallback(v("--fg-muted"), fg);
    let border = v("--border");
    let strong = fallback(v("--border-strong"), border);
    json!({"background":bg,"foreground":fg,"card":surface,"card-foreground":fg,"popover":surface,"popover-foreground":fg,"primary":fg,"primary-foreground":bg,"secondary":surface,"secondary-foreground":fg,"muted":surface,"muted-foreground":muted,"accent":fallback(v("--bg-bubble"),&surface),"accent-foreground":fg,"destructive":v("--danger"),"border":border,"input":border,"ring":strong,"viz-series-1":fallback(v("--brand"),fg),"viz-series-2":fallback(v("--warning"),&muted),"viz-series-3":fallback(v("--success"),&strong),"viz-series-4":fallback(v("--accent-violet"),fg),"viz-series-5":fallback(v("--info"),&muted),"viz-series-6":fallback(v("--danger"),border),"font-size-base":fallback(v("font-size"),"13px")})
}
pub fn document(fragment: &str, theme: &Value) -> String {
    let fallbacks = [
        ("background", "Canvas"),
        ("foreground", "CanvasText"),
        ("card", "var(--background)"),
        ("card-foreground", "var(--foreground)"),
        ("popover", "var(--card)"),
        ("popover-foreground", "var(--card-foreground)"),
        ("primary", "var(--foreground)"),
        ("primary-foreground", "var(--background)"),
        ("secondary", "var(--muted)"),
        ("secondary-foreground", "var(--foreground)"),
        (
            "muted",
            "color-mix(in srgb, var(--foreground) 7%, transparent)",
        ),
        (
            "muted-foreground",
            "color-mix(in srgb, var(--foreground) 62%, transparent)",
        ),
        (
            "accent",
            "color-mix(in srgb, var(--foreground) 10%, transparent)",
        ),
        ("accent-foreground", "var(--foreground)"),
        ("destructive", "#dc2626"),
        (
            "border",
            "color-mix(in srgb, var(--foreground) 14%, transparent)",
        ),
        ("input", "var(--border)"),
        (
            "ring",
            "color-mix(in srgb, var(--foreground) 35%, transparent)",
        ),
        ("viz-series-1", "var(--primary)"),
        ("viz-series-2", "var(--muted-foreground)"),
        ("viz-series-3", "var(--primary)"),
        ("viz-series-4", "var(--muted-foreground)"),
        ("viz-series-5", "var(--primary)"),
        ("viz-series-6", "var(--muted-foreground)"),
        ("font-size-base", "13px"),
    ];
    let css = fallbacks
        .iter()
        .map(|(key, fallback)| {
            let value = theme[*key].as_str().unwrap_or("").trim();
            format!(
                "--{key}:{}",
                if value.is_empty() || value.contains([';', '{', '}']) {
                    fallback
                } else {
                    value
                }
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let content=replace_js(include_str!("../assets/visualize/visualize.html"),"<!--__INLINE_VISUALIZATION_FRAGMENT__-->",fragment).replacen("<script id=\"codex-visualization-lucide\" async src=\"https://unpkg.com/lucide@1.17.0/dist/umd/lucide.js\"></script>","<script id=\"codex-visualization-lucide\" src=\"oma-mcp-app://view/__assets/lucide@1.17.0.js\"></script>",1);
    include_str!("../assets/visualize/document.html")
        .replace(
            "${visualizeBaseCss}",
            include_str!("../assets/visualize/visualize.css.txt"),
        )
        .replace("${themeCss}", &css)
        .replace("${content}", &content)
}

fn replace_js(source: &str, pattern: &str, replacement: &str) -> String {
    let Some(start) = source.find(pattern) else {
        return source.to_owned();
    };
    let end = start + pattern.len();
    let mut out = String::from(&source[..start]);
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('$') => {
                chars.next();
                out.push('$')
            }
            Some('&') => {
                chars.next();
                out.push_str(pattern)
            }
            Some('`') => {
                chars.next();
                out.push_str(&source[..start])
            }
            Some('\'') => {
                chars.next();
                out.push_str(&source[end..])
            }
            _ => out.push('$'),
        }
    }
    out.push_str(&source[end..]);
    out
}
