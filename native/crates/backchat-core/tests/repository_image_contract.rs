use backchat_core::{local_files, repository_image as r};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
#[test]
fn original_repository_oracle() {
    let f: Value =
        serde_json::from_str(include_str!("../../../fixtures/repository-image.json")).unwrap();
    for c in f["custom"].as_array().unwrap() {
        assert_eq!(json!(r::custom(&c["input"])), c["expected"])
    }
    for c in f["fetch"].as_array().unwrap() {
        let calls = Mutex::new(vec![]);
        let read = |name: &str, args: &[String], cwd: &std::path::Path| -> anyhow::Result<String> {
            calls
                .lock()
                .unwrap()
                .push(json!({"name":name,"args":args,"cwd":cwd}));
            if name == "git" {
                return Ok(c["remote"].as_str().unwrap().into());
            }
            if c["response"].is_null() {
                anyhow::bail!("offline")
            }
            Ok(c["response"].to_string())
        };
        assert_eq!(
            json!(r::fetch_with(std::path::Path::new("/project"), &read).unwrap()),
            c["expected"]
        );
        assert_eq!(json!(*calls.lock().unwrap()), c["calls"])
    }
}
#[test]
fn durable_cache_coalesces_and_retains_last_good() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cache.json");
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = count.clone();
    let cache = r::RepositoryImages::open(
        file.clone(),
        Some(Arc::new(move |_| {
            n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(30));
            Ok(Some(
                "https://avatars.githubusercontent.com/org?s=64".into(),
            ))
        })),
    );
    let workers = (0..12)
        .map(|_| {
            let c = cache.clone();
            std::thread::spawn(move || c.get(std::path::Path::new("/project")))
        })
        .collect::<Vec<_>>();
    for w in workers {
        assert_eq!(
            w.join().unwrap().as_deref(),
            Some("https://avatars.githubusercontent.com/org?s=64")
        )
    }
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    cache.idle();
    cache.flush().unwrap();
    let mut old: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    old["/project"]["fetched_at"] = json!(0);
    std::fs::write(&file, old.to_string()).unwrap();
    let failed = r::RepositoryImages::open(file, Some(Arc::new(|_| anyhow::bail!("offline"))));
    assert!(failed.get(std::path::Path::new("/project")).is_some());
    failed.idle();
    assert!(failed.get(std::path::Path::new("/project")).is_some())
}
#[test]
fn recent_files_follow_symlink_and_filter_original_ignored_names() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["old.txt", "new.txt", ".hidden", "node_modules"] {
        std::fs::write(dir.path().join(name), name).unwrap();
    }
    std::fs::create_dir(dir.path().join("folder")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("folder"), dir.path().join("linked")).unwrap();
    let rows = local_files::recent(dir.path(), None);
    assert_eq!(rows.len(), 4);
    assert!(
        rows.iter()
            .any(|v| v["name"] == "linked" && v["isDir"] == true)
    );
    assert_eq!(local_files::recent(dir.path(), Some(2)).len(), 2);
    assert!(local_files::recent(&dir.path().join("absent"), None).is_empty());
    for w in rows.windows(2) {
        assert!(w[0]["mtime"].as_f64().unwrap() >= w[1]["mtime"].as_f64().unwrap())
    }
}
