//! WorkThread-owned checkouts matching project-workspace.ts and registry schema.
use crate::storage::ProjectInfo;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};
pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS openmatter_project_workspaces(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,thread_id TEXT NOT NULL,spec TEXT NOT NULL,location TEXT,UNIQUE(project_id,thread_id))")?;
    Ok(())
}
pub fn list(db: &Connection, project: &str) -> Result<Vec<Value>> {
    let mut q=db.prepare("SELECT id,thread_id,spec,location FROM openmatter_project_workspaces WHERE project_id=? ORDER BY rowid")?;
    q.query_map([project],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?)))?.map(|row|{let(id,thread,spec,location)=row?;Ok(json!({"id":id,"projectId":project,"workThreadId":thread,"branch":format!("openmatter/{id}"),"spec":serde_json::from_str::<Value>(&spec)?,"location":location.map(|s|serde_json::from_str::<Value>(&s)).transpose()?}))}).collect()
}
pub fn prepare(
    db: &Connection,
    root: &Path,
    project: &ProjectInfo,
    thread: &str,
    role: &str,
    base: &str,
) -> Result<Value> {
    initialize(db)?;
    fs::create_dir_all(root)?;
    let root = root.canonicalize()?;
    let id = format!(
        "thread-{}",
        &format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!([project.id, thread]))?)
        )[..32]
    );
    let branch = format!("openmatter/{id}");
    let stored:Option<(String,Option<String>)>=db.query_row("SELECT spec,location FROM openmatter_project_workspaces WHERE project_id=? AND thread_id=?",params![project.id,thread],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let (spec, location) = if let Some((s, l)) = stored {
        (
            serde_json::from_str::<Value>(&s)?,
            l.map(|s| serde_json::from_str::<Value>(&s)).transpose()?,
        )
    } else {
        let mut sources = vec![];
        let mut seen = HashSet::new();
        if role != "coordinator" {
            for source in std::iter::once(&project.primary_folder)
                .chain(project.source_folders.iter())
                .filter(|s| !s.is_empty())
            {
                let p = fs::canonicalize(source)?;
                if seen.insert(p.clone()) {
                    sources.push(p)
                }
            }
        }
        let mut git_sources = vec![];
        let mut plain = vec![];
        let mut refs = BTreeMap::new();
        for source in &sources {
            if let Ok(repo) = git(source, &["rev-parse", "--show-toplevel"]) {
                let repo = fs::canonicalize(repo)?.to_string_lossy().into_owned();
                if !refs.contains_key(&repo) {
                    refs.insert(
                        repo.clone(),
                        git(
                            Path::new(&repo),
                            &[
                                "rev-parse",
                                "--verify",
                                "--end-of-options",
                                &format!(
                                    "{}^{{commit}}",
                                    if base.is_empty() { "HEAD" } else { base }
                                ),
                            ],
                        )?,
                    );
                }
                git_sources.push(source.clone());
            } else {
                ensure!(
                    !root.starts_with(source),
                    "Project source contains managed workspace storage; choose a narrower directory"
                );
                plain.push(source.clone());
            }
        }
        let spec = json!({"kind":"local","sources":sources,"gitSources":git_sources,"plainSources":plain,"baseRefs":refs});
        db.execute("INSERT OR IGNORE INTO openmatter_project_workspaces(id,project_id,thread_id,spec) VALUES(?,?,?,?)",params![id,project.id,thread,spec.to_string()])?;
        (spec, None)
    };
    ensure!(
        spec["kind"] == "local",
        "WorkThread belongs to another workspace provider"
    );
    let mut location = if let Some(location) = location {
        for path in std::iter::once(&location["cwd"]).chain(
            location["additionalDirectories"]
                .as_array()
                .into_iter()
                .flatten(),
        ) {
            let path = path.as_str().context("Invalid saved workspace path")?;
            ensure!(
                Path::new(path).exists(),
                "Thread workspace is missing: {path}. Restore it before resuming; a fresh checkout was not created."
            );
        }
        if spec["gitSources"].as_array().is_some_and(|a| !a.is_empty()) {
            prepare_git(&root, &id, &branch, &spec)?;
        }
        for tree in location["worktrees"].as_array().into_iter().flatten() {
            let path = Path::new(tree["path"].as_str().context("Invalid worktree path")?);
            let actual = git(path, &["branch", "--show-current"])?;
            ensure!(
                Some(actual.as_str()) == tree["branch"].as_str(),
                "Thread workspace branch changed: {}. Restore {} before resuming.",
                path.display(),
                tree["branch"]
            );
        }
        location
    } else {
        let git_manifest = if spec["gitSources"].as_array().is_some_and(|a| !a.is_empty()) {
            Some(prepare_git(&root, &id, &branch, &spec)?)
        } else {
            None
        };
        let plainroot = root.join(format!("{id}-files"));
        let mut ordinary = vec![];
        let plain = spec["plainSources"]
            .as_array()
            .context("Invalid workspace spec")?;
        if !plain.is_empty() || spec["sources"].as_array().is_none_or(|a| a.is_empty()) {
            let manifest = plainroot.join("workspace.json");
            if manifest.exists() {
                let saved: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
                ensure!(saved["id"] == id, "Invalid ordinary workspace owner");
                ordinary = saved["paths"]
                    .as_array()
                    .context("Invalid saved workspace paths")?
                    .clone();
            } else {
                let staging = root.join(format!("{id}-files.preparing"));
                if staging.exists() {
                    fs::remove_dir_all(&staging)?
                }
                fs::create_dir_all(&staging)?;
                let staged: Result<()> = (|| {
                    for (i, source) in plain.iter().enumerate() {
                        let name = format!("source-{}", i + 1);
                        copy_plain(
                            Path::new(source.as_str().context("Invalid source")?),
                            &staging.join(&name),
                        )?;
                        ordinary.push(json!(plainroot.join(name)));
                    }
                    if ordinary.is_empty() {
                        fs::create_dir_all(staging.join("work"))?;
                        ordinary.push(json!(plainroot.join("work")));
                    }
                    fs::write(
                        staging.join("workspace.json"),
                        serde_json::to_vec(&json!({"id":id,"paths":ordinary}))?,
                    )?;
                    fs::rename(&staging, &plainroot)?;
                    Ok(())
                })();
                if staged.is_err() {
                    let _ = fs::remove_dir_all(&staging);
                }
                staged?;
            }
        }
        let mut mapped = vec![];
        for source in spec["sources"].as_array().into_iter().flatten() {
            let path = git_manifest
                .as_ref()
                .and_then(|m| m["roots"].as_array())
                .and_then(|roots| roots.iter().find(|r| r["sourcePath"] == *source))
                .map(|r| r["effectivePath"].clone())
                .or_else(|| {
                    plain
                        .iter()
                        .position(|p| p == source)
                        .and_then(|i| ordinary.get(i).cloned())
                })
                .context("Workspace source mapping missing")?;
            mapped.push(path);
        }
        if mapped.is_empty() {
            mapped = ordinary;
        }
        ensure!(!mapped.is_empty(), "Workspace has no usable directory");
        let location = json!({"id":id,"cwd":mapped[0],"additionalDirectories":mapped[1..],"branch":git_manifest.as_ref().map(|m|m["branch"].clone()),"worktrees":git_manifest.as_ref().map(|m|m["worktrees"].clone()).unwrap_or(json!([]))});
        db.execute(
            "UPDATE openmatter_project_workspaces SET location=? WHERE id=?",
            params![location.to_string(), id],
        )?;
        location
    };
    let memory = root.join(format!("{id}-memory"));
    fs::create_dir_all(&memory)?;
    crate::runner_outbox::private(&memory, 0o700)?;
    location["memoryDirectory"] = json!(memory);
    let dirs = location["additionalDirectories"]
        .as_array_mut()
        .context("Invalid workspace directories")?;
    if !dirs.contains(&json!(memory)) {
        dirs.push(json!(memory));
    }
    Ok(location)
}
fn copy_plain(from: &Path, to: &Path) -> Result<()> {
    let m = fs::symlink_metadata(from)?;
    ensure!(
        !m.file_type().is_symlink(),
        "Non-Git project sources must not contain symlinks; attach their contents as resources instead"
    );
    if m.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_plain(&entry.path(), &to.join(entry.file_name()))?
        }
    } else if m.is_file() {
        fs::copy(from, to)?;
    } else {
        bail!("Project source is not a regular file or directory")
    }
    Ok(())
}
fn prepare_git(root: &Path, id: &str, branch: &str, spec: &Value) -> Result<Value> {
    let directory = root.join(id);
    let file = directory.join("workspace.json");
    let sources = spec["gitSources"]
        .as_array()
        .context("Invalid Git sources")?;
    if file.exists() {
        let saved: Value = serde_json::from_slice(&fs::read(&file)?)?;
        ensure!(
            saved["version"] == 2 && saved["workspaceId"] == id,
            "Managed worktree manifest belongs to another workspace"
        );
        ensure!(
            saved["sourceDirectories"].as_array() == Some(sources),
            "Workspace already owns worktrees for different source directories"
        );
        for tree in saved["worktrees"].as_array().into_iter().flatten() {
            let path = Path::new(tree["path"].as_str().context("Invalid worktree path")?);
            ensure!(
                path.starts_with(&directory) && path.exists(),
                "Managed worktree is missing or outside its workspace"
            );
            let common = git(path, &["rev-parse", "--git-common-dir"])?;
            let expected = git(
                Path::new(
                    tree["repoRoot"]
                        .as_str()
                        .context("Invalid repository root")?,
                ),
                &["rev-parse", "--git-common-dir"],
            )?;
            let c = resolve(path, Path::new(&common)).canonicalize()?;
            let e = resolve(
                Path::new(tree["repoRoot"].as_str().unwrap()),
                Path::new(&expected),
            )
            .canonicalize()?;
            ensure!(c == e, "Managed worktree repository identity changed");
        }
        return Ok(saved);
    }
    ensure!(
        !directory.exists(),
        "Managed worktree directory exists without an ownership manifest: {}",
        directory.display()
    );
    let mut trees: Vec<Value> = vec![];
    let mut roots = vec![];
    for source in sources {
        let source = Path::new(source.as_str().context("Invalid source path")?);
        let repo = PathBuf::from(git(source, &["rev-parse", "--show-toplevel"])?).canonicalize()?;
        let repo_s = repo.to_string_lossy().to_string();
        let index = if let Some(i) = trees.iter().position(|v| v["repoRoot"] == repo_s) {
            i
        } else {
            let i = trees.len();
            let name = repo
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || "._-".contains(c) {
                        c
                    } else {
                        '-'
                    }
                })
                .collect::<String>();
            let head = spec["baseRefs"][&repo_s]
                .as_str()
                .context("Pinned repository commit missing")?;
            trees.push(json!({"repoRoot":repo_s,"path":directory.join(format!("{:02}-{name}",i+1)),"head":head,"branch":branch}));
            i
        };
        roots.push(json!({"sourcePath":source,"effectivePath":Path::new(trees[index]["path"].as_str().unwrap()).join(source.strip_prefix(&repo)?),"worktreeIndex":index}));
    }
    fs::create_dir_all(&directory)?;
    let mut created = vec![];
    let mut created_branches = vec![];
    let result: Result<Value> = (|| {
        for tree in &mut trees {
            let repo = Path::new(tree["repoRoot"].as_str().unwrap());
            let path = tree["path"].as_str().unwrap();
            let head = tree["head"].as_str().unwrap();
            if git(
                repo,
                &["show-ref", "--verify", &format!("refs/heads/{branch}")],
            )
            .is_ok()
            {
                git(repo, &["merge-base", "--is-ancestor", head, branch])
                    .context("Existing thread branch does not contain pinned base")?;
                git(repo, &["worktree", "add", path, branch])?;
            } else {
                git(repo, &["worktree", "add", "-b", branch, path, head])?;
                created_branches.push(repo.to_string_lossy().to_string());
            }
            created.push((repo.to_path_buf(), path.to_string()));
            tree["head"] = json!(git(Path::new(path), &["rev-parse", "HEAD"])?);
        }
        let manifest = json!({"version":2,"workspaceId":id,"branch":branch,"createdBranchRepos":created_branches,"sourceDirectories":sources,"roots":roots,"worktrees":trees});
        fs::write(file, serde_json::to_vec(&manifest)?)?;
        Ok(manifest)
    })();
    if result.is_err() {
        for (repo, path) in created.iter().rev() {
            let _ = git(repo, &["worktree", "remove", "--force", path]);
        }
        let _ = fs::remove_dir_all(&directory);
    }
    result
}
fn resolve(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.into()
    } else {
        base.join(path)
    }
}
fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    let result = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    Ok(String::from_utf8(result.stdout)?.trim().to_string())
}
