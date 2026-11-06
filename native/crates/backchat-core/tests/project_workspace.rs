use backchat_core::{project_workspace as work, storage::ProjectInfo};
use serde_json::json;
use std::{fs, process::Command};
fn git(path: &std::path::Path, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
#[test]
fn workthreads_pin_independent_git_and_plain_sources_without_touching_user_changes() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("source");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    fs::write(repo.join("code"), "committed").unwrap();
    git(&repo, &["add", "code"]);
    git(&repo, &["commit", "-qm", "initial"]);
    fs::write(repo.join("code"), "user dirty").unwrap();
    let plain = root.path().join("knowledge");
    fs::create_dir_all(&plain).unwrap();
    fs::write(plain.join("note"), "original").unwrap();
    let db = rusqlite::Connection::open(root.path().join("projects.db")).unwrap();
    let project = ProjectInfo {
        id: "p".into(),
        name: "Project".into(),
        primary_folder: repo.display().to_string(),
        source_folders: vec![repo.display().to_string(), plain.display().to_string()],
        ..Default::default()
    };
    let workroot = root.path().join("workspaces");
    let coordinator = work::prepare(
        &db,
        &workroot,
        &project,
        "project:p:coordinator",
        "coordinator",
        "HEAD",
    )
    .unwrap();
    assert!(coordinator["worktrees"].as_array().unwrap().is_empty());
    assert!(
        !std::path::Path::new(coordinator["cwd"].as_str().unwrap())
            .join("code")
            .exists()
    );
    let worker = work::prepare(
        &db,
        &workroot,
        &project,
        "project:p:worker:first",
        "worker",
        "HEAD",
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(std::path::Path::new(worker["cwd"].as_str().unwrap()).join("code"))
            .unwrap(),
        "committed"
    );
    assert_eq!(fs::read_to_string(repo.join("code")).unwrap(), "user dirty");
    let copied = std::path::Path::new(worker["additionalDirectories"][0].as_str().unwrap());
    assert_eq!(fs::read_to_string(copied.join("note")).unwrap(), "original");
    fs::write(copied.join("note"), "worker note").unwrap();
    fs::write(plain.join("note"), "changed source").unwrap();
    let mut changed = project.clone();
    changed.source_folders.clear();
    changed.primary_folder.clear();
    let resumed = work::prepare(
        &db,
        &workroot,
        &changed,
        "project:p:worker:first",
        "worker",
        "nonexistent-new-ref",
    )
    .unwrap();
    assert_eq!(resumed, worker);
    assert_eq!(
        fs::read_to_string(copied.join("note")).unwrap(),
        "worker note"
    );
    let list = work::list(&db, "p").unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[1]["location"]["cwd"], worker["cwd"]);
    assert!(list[1]["location"].get("memoryDirectory").is_none());
    fs::remove_dir_all(copied).unwrap();
    assert!(
        work::prepare(
            &db,
            &workroot,
            &changed,
            "project:p:worker:first",
            "worker",
            "HEAD"
        )
        .unwrap_err()
        .to_string()
        .contains("Restore it")
    );
}
#[test]
fn plain_symlinks_and_recursive_storage_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    fs::create_dir_all(&source).unwrap();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    let p = ProjectInfo {
        id: "p".into(),
        name: "P".into(),
        primary_folder: source.display().to_string(),
        source_folders: vec![source.display().to_string()],
        ..Default::default()
    };
    assert!(
        work::prepare(
            &db,
            &source.join("workspaces"),
            &p,
            "recursive",
            "worker",
            "HEAD"
        )
        .unwrap_err()
        .to_string()
        .contains("narrower")
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.path().join("target"), source.join("link")).unwrap();
        assert!(
            work::prepare(
                &db,
                &root.path().join("outside"),
                &p,
                "symlink",
                "worker",
                "HEAD"
            )
            .unwrap_err()
            .to_string()
            .contains("symlinks")
        );
    }
    assert_eq!(json!(1), json!(1));
}
