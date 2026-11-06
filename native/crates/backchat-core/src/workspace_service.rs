//! Original WorkspaceService + ManagedWorktreeStore; source repositories stay untouched.
use crate::storage::{PersistedWorkspace, ProjectInfo, ProjectInput, SessionStore};
use anyhow::{Context, Result, bail};
use base64::Engine;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

#[derive(Clone)]
pub struct WorkspaceService {
    root: PathBuf,
    managed: ManagedWorktreeStore,
}
impl WorkspaceService {
    pub fn new(root: PathBuf) -> Self {
        Self {
            managed: ManagedWorktreeStore::new(root.join("worktrees")),
            root,
        }
    }
    fn store(&self) -> Result<SessionStore> {
        SessionStore::open(self.root.join("sessions.db"))
    }
    pub fn create(&self, input: &Value) -> Result<Value> {
        let name = text(input, "name").trim();
        if name.is_empty() {
            bail!("Workspace name is required")
        }
        let db = self.store()?;
        let project = input["project_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|id| {
                db.get_project(id)?
                    .with_context(|| format!("Project not found: {id}"))
            })
            .transpose()?;
        let requested = strings(&input["source_directories"]);
        let requested = if !requested.is_empty() {
            requested
        } else if let Some(p) = &project {
            folders(p)
        } else {
            input["source_directory"]
                .as_str()
                .map(|s| vec![s.into()])
                .unwrap_or_default()
        };
        let mut sources = vec![];
        for directory in &requested {
            let found = discover_workspace_sources(Path::new(directory))?;
            if found.is_empty() {
                bail!("No Git repositories found in source folder: {directory}")
            }
            for source in found {
                push_unique(&mut sources, source)
            }
        }
        if sources.is_empty() {
            bail!("Workspace needs at least one source folder")
        }
        let owner = || -> Result<String> {
            if let Some(p) = &project {
                return Ok(p.id.clone());
            }
            let canonical = requested
                .iter()
                .map(|p| fs::canonicalize(p).map(display))
                .collect::<std::io::Result<Vec<_>>>()?;
            for p in db.list_projects()? {
                let existing = p
                    .source_folders
                    .iter()
                    .map(|f| {
                        fs::canonicalize(f)
                            .map(display)
                            .unwrap_or_else(|_| f.clone())
                    })
                    .collect::<Vec<_>>();
                if existing.len() == canonical.len()
                    && canonical.iter().all(|v| existing.contains(v))
                {
                    return Ok(p.id);
                }
            }
            let id = format!("project-{}", random(16));
            db.save_project(&ProjectInput {
                id: id.clone(),
                name: base(&canonical[0]),
                source_folders: canonical.clone(),
                primary_folder: canonical.first().cloned(),
            })?;
            Ok(id)
        };
        if let Some(checkouts) = input["checkouts"].as_array() {
            let choices = checkouts
                .iter()
                .map(|c| (text(c, "repoRoot").to_string(), text(c, "path").to_string()))
                .collect::<HashMap<_, _>>();
            if choices.len() != checkouts.len() {
                bail!("Choose one checkout per repository")
            }
            let mut trees: Vec<Value> = vec![];
            let mut roots = vec![];
            for source in &sources {
                let repo = repo_root_of(Path::new(source))
                    .with_context(|| format!("Repository not found: {source}"))?;
                let index = if let Some(i) = trees.iter().position(|t| t["repoRoot"] == repo) {
                    i
                } else {
                    let path = choices.get(&repo);
                    let selected = list_repo_worktrees(Path::new(&repo))?
                        .into_iter()
                        .find(|c| {
                            Some(text(c, "path")) == path.map(String::as_str)
                                && c["prunable"] != true
                                && Path::new(text(c, "path")).exists()
                        })
                        .with_context(|| format!("Checkout not available for {repo}"))?;
                    let i = trees.len();
                    trees.push(json!({"repoRoot":repo,"path":selected["path"],"head":selected["head"],"branch":selected["branch"]}));
                    i
                };
                let relative = Path::new(source).strip_prefix(&repo)?;
                roots.push(json!({"sourcePath":source,"effectivePath":normalize(&Path::new(text(&trees[index],"path")).join(relative)),"worktreeIndex":index}));
            }
            if trees.len() != choices.len() {
                bail!("Checkout does not belong to this project")
            }
            let branch = trees
                .first()
                .and_then(|t| t["branch"].as_str())
                .filter(|b| trees.iter().all(|t| t["branch"] == *b))
                .map(str::to_string);
            return Ok(managed_info(&db.save_workspace(&PersistedWorkspace {
                id: format!(
                        "ws-{}-{}",
                        safe_name(name)
                            .to_lowercase()
                            .chars()
                            .take(40)
                            .collect::<String>(),
                        random(8)
                    ),
                kind: "linked".into(),
                project_id: Some(owner()?),
                name: name.into(),
                branch,
                source_directories: sources,
                roots,
                worktrees: trees,
                ..Default::default()
            })?));
        }
        let explicit = text(input, "branch").trim();
        if let Some(project) = &project {
            if !explicit.is_empty() {
                if let Some(existing) = db
                    .list_workspaces(Some(&project.id))?
                    .into_iter()
                    .find(|w| w.kind == "managed" && w.branch.as_deref() == Some(explicit))
                {
                    bail!(
                        "Workspace already exists for branch {explicit}: {}",
                        existing.id
                    )
                }
            }
        }
        let slug = safe_name(name)
            .to_lowercase()
            .chars()
            .take(40)
            .collect::<String>();
        let suffix = random(4);
        let id = format!("ws-{slug}-{suffix}");
        let branch = if explicit.is_empty() {
            format!("backchat/{slug}-{suffix}")
        } else {
            explicit.into()
        };
        let prepared=self.managed.prepare(&json!({"workspaceId":id,"sourceDirectories":sources,"branch":branch,"baseRef":input["base_ref"]}))?;
        let row = db.save_workspace(&PersistedWorkspace {
            id,
            project_id: Some(owner()?),
            name: name.into(),
            branch: prepared["branch"].as_str().map(str::to_string),
            root_dir: text(&prepared, "rootDir").into(),
            source_directories: strings(&prepared["sourceDirectories"]),
            roots: array(&prepared["roots"]),
            worktrees: array(&prepared["worktrees"]),
            created_by_session_id: input["created_by_session_id"].as_str().map(str::to_string),
            ..Default::default()
        })?;
        Ok(managed_info(&row))
    }
    pub fn list(&self, project: Option<&str>) -> Result<Value> {
        self.list_scoped(project, None)
    }
    pub fn list_scoped(&self, project: Option<&str>, source: Option<&str>) -> Result<Value> {
        let db = self.store()?;
        let projects = if let Some(id) = project {
            db.get_project(id)?.into_iter().collect()
        } else if let Some(source) = source {
            vec![ProjectInfo {
                id: String::new(),
                name: base(source),
                source_folders: vec![source.into()],
                primary_folder: source.into(),
                created_at: 0,
                updated_at: 0,
            }]
        } else {
            db.list_projects()?
        };
        let mut expanded = vec![];
        for mut p in projects {
            let mut sources = vec![];
            for folder in folders(&p) {
                let found = match discover_workspace_sources(Path::new(&folder)) {
                    Ok(v) => v,
                    Err(e)
                        if e.downcast_ref::<std::io::Error>()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                    {
                        vec![]
                    }
                    Err(e) => return Err(e),
                };
                if found.is_empty() {
                    push_unique(&mut sources, folder)
                } else {
                    for f in found {
                        push_unique(&mut sources, f)
                    }
                }
            }
            p.primary_folder = sources.first().cloned().unwrap_or_default();
            p.source_folders = sources;
            expanded.push(p)
        }
        let scope = expanded
            .iter()
            .flat_map(|p| p.source_folders.clone())
            .collect::<HashSet<_>>();
        let rows = db
            .list_workspaces(project)?
            .into_iter()
            .filter(|r| {
                source.is_none()
                    || project.is_some()
                    || r.roots.iter().any(|r| {
                        scope.contains(text(r, "sourcePath"))
                            || scope.contains(text(r, "effectivePath"))
                    })
            })
            .collect::<Vec<_>>();
        let owned = rows
            .iter()
            .flat_map(|w| w.worktrees.iter().map(|t| text(t, "path").to_string()))
            .collect::<HashSet<_>>();
        let mut out = vec![];
        for p in &expanded {
            out.push(live_info(p))
        }
        for row in &rows {
            let mut info = managed_info(row);
            if row.project_id.is_none() {
                let matches = expanded
                    .iter()
                    .filter(|p| {
                        !p.id.is_empty()
                            && p.source_folders.len() == row.roots.len()
                            && p.source_folders
                                .iter()
                                .all(|f| row.roots.iter().any(|r| r["sourcePath"] == *f))
                    })
                    .collect::<Vec<_>>();
                if matches.len() == 1 {
                    info["project_id"] = json!(matches[0].id);
                }
            }
            out.push(info)
        }
        for p in &expanded {
            let mut seen = HashSet::new();
            for folder in folders(p) {
                let Some(repo) = repo_root_of(Path::new(&folder)) else {
                    continue;
                };
                if !seen.insert(repo.clone()) {
                    continue;
                }
                for entry in list_repo_worktrees(Path::new(&repo)).unwrap_or_default() {
                    let path = text(&entry, "path");
                    if entry["isMain"] == true
                        || entry["prunable"] == true
                        || owned.contains(path)
                        || within(&self.managed.root, Path::new(path))
                        || !Path::new(path).exists()
                    {
                        continue;
                    }
                    out.push(external_info(Some(p), &repo, &entry));
                }
            }
        }
        Ok(json!(out))
    }
    pub fn resolve(&self, id: &str) -> Result<Option<Value>> {
        self.resolve_for(id, None)
    }
    pub fn resolve_for(&self, id: &str, project: Option<&str>) -> Result<Option<Value>> {
        let db = self.store()?;
        if let Some(id) = id.strip_prefix("live:") {
            return Ok(db.get_project(id)?.as_ref().map(live_info));
        }
        if let Some(encoded) = id.strip_prefix("ext:") {
            let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(encoded.trim_end_matches('='))
            else {
                return Ok(None);
            };
            let path = String::from_utf8_lossy(&bytes).to_string();
            if !Path::new(&path).is_absolute() || !Path::new(&path).exists() {
                return Ok(None);
            }
            let Some(mut repo) = repo_root_of(Path::new(&path)) else {
                return Ok(None);
            };
            let project = project.map(|id| db.get_project(id)).transpose()?.flatten();
            if let Some(p) = &project {
                for folder in folders(p) {
                    if let Some(candidate) = repo_root_of(Path::new(&folder)) {
                        if list_repo_worktrees(Path::new(&candidate))
                            .unwrap_or_default()
                            .iter()
                            .any(|w| w["path"] == path)
                        {
                            repo = candidate;
                            break;
                        }
                    }
                }
            }
            let mut entry =
                head_info(Path::new(&path)).unwrap_or_else(|_| json!({"head":"","branch":null}));
            entry["path"] = json!(path);
            return Ok(Some(external_info(project.as_ref(), &repo, &entry)));
        }
        let Some(mut row) = db.get_workspace(id)? else {
            return Ok(None);
        };
        if row.kind == "linked" {
            for t in &row.worktrees {
                if !Path::new(text(t, "path")).exists() {
                    bail!("Workspace checkout no longer exists: {}", text(t, "path"))
                }
            }
        }
        if row.project_id.is_none() {
            if let Some(project) = self
                .list(None)?
                .as_array()
                .into_iter()
                .flatten()
                .find(|w| w["id"] == id)
                .and_then(|w| w["project_id"].as_str())
            {
                row.project_id = Some(project.into());
                row = db.save_workspace(&row)?;
            }
        }
        Ok(Some(managed_info(&row)))
    }
    pub fn show(&self, id: &str) -> Result<Value> {
        let mut value = self
            .resolve(id)?
            .with_context(|| format!("Workspace not found: {id}"))?;
        value["repos"]=json!(array(&value["worktrees"]).iter().map(|tree|{let live=worktree_status(Path::new(text(tree,"path"))).unwrap_or(Value::Null);json!({"repo_root":tree["repoRoot"],"path":tree["path"],"branch":live.get("branch").filter(|v|!v.is_null()).unwrap_or(&tree["branch"]),"head":live["head"].as_str().filter(|s|!s.is_empty()).unwrap_or(text(tree,"head")),"dirty":live["dirty"].as_bool().unwrap_or(false)})}).collect::<Vec<_>>());
        Ok(value)
    }
    pub fn assert_removable(&self, id: &str, force: bool) -> Result<Value> {
        if id.starts_with("live:") {
            bail!("The live workspace cannot be deleted")
        }
        if id.starts_with("ext:") {
            bail!("External worktrees are not managed by Backchat; remove them with git")
        }
        if let Some(row) = self.store()?.get_workspace(id)? {
            if !force && row.kind != "linked" {
                for tree in row.worktrees {
                    if worktree_status(Path::new(text(&tree, "path")))
                        .ok()
                        .is_some_and(|s| s["dirty"] == true)
                    {
                        bail!(
                            "Workspace {id} has uncommitted changes in {}. Re-run with --force to remove it.",
                            text(&tree, "path")
                        )
                    }
                }
            }
        }
        Ok(Value::Null)
    }
    pub fn delete(&self, id: &str, force: bool) -> Result<Value> {
        self.assert_removable(id, force)?;
        let db = self.store()?;
        if let Some(row) = db.get_workspace(id)? {
            if row.kind != "linked" {
                self.managed.remove_dir(Path::new(&row.root_dir))?
            }
            db.delete_workspace(id)?;
        }
        Ok(Value::Null)
    }
    pub fn session_count(&self, id: &str) -> Result<i64> {
        self.store()?.count_sessions_for_workspace(id)
    }
    pub fn prepare_session(&self, input: &Value) -> Result<Value> {
        let project = input["projectId"].as_str();
        let requested = strings(&input["sourceDirectories"]);
        let (existing, created) = if let Some(id) =
            input["workspaceId"].as_str().filter(|s| !s.is_empty())
        {
            (
                self.resolve_for(id, project)?
                    .with_context(|| format!("Workspace not found: {id}"))?,
                false,
            )
        } else {
            (self.create(&json!({"project_id":project,"name":input["sessionId"],"source_directories":requested,"created_by_session_id":input["sessionId"]}))?,true)
        };
        if let (Some(a), Some(b)) = (project, existing["project_id"].as_str()) {
            if a != b {
                bail!("Workspace does not belong to the selected project")
            }
        }
        let mut mapped = map_roots(&existing, &requested)?;
        mapped["workspaceId"] = if existing["kind"] == "live" {
            Value::Null
        } else {
            existing["id"].clone()
        };
        mapped["projectId"] = existing["project_id"]
            .as_str()
            .or(project)
            .map_or(Value::Null, |v| json!(v));
        mapped["created"] = json!(created);
        Ok(mapped)
    }
    pub fn migrate_legacy(&self) -> Result<Value> {
        let db = self.store()?;
        let mut adopted = 0;
        let mut removed = 0;
        for legacy in self.managed.list_legacy()? {
            let id = text(&legacy, "sessionId");
            let Some(session) = db.get_session(id)? else {
                let _ = self.managed.remove_dir(Path::new(text(&legacy, "rootDir")));
                removed += 1;
                continue;
            };
            let workspace = format!("ws-legacy-{}", safe_name(id));
            self.managed.adopt_legacy(&legacy, &workspace)?;
            let sources = strings(&legacy["sourceDirectories"]);
            db.save_workspace(&PersistedWorkspace {
                id: workspace.clone(),
                project_id: session.project_id,
                name: format!(
                    "{} · {}",
                    base(
                        sources
                            .first()
                            .map(String::as_str)
                            .unwrap_or(text(&legacy, "rootDir"))
                    ),
                    id.strip_prefix("sess-").unwrap_or(id)
                ),
                root_dir: text(&legacy, "rootDir").into(),
                source_directories: sources,
                roots: array(&legacy["roots"]),
                worktrees: array(&legacy["worktrees"]),
                created_by_session_id: Some(id.into()),
                created_at: session.created_at,
                ..Default::default()
            })?;
            db.set_session_workspace(id, Some(&workspace))?;
            adopted += 1;
        }
        Ok(json!({"adopted":adopted,"removed":removed}))
    }
}

#[derive(Clone)]
pub struct ManagedWorktreeStore {
    pub root: PathBuf,
}
impl ManagedWorktreeStore {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root: normalize(&root),
        }
    }
    pub fn prepare(&self, input: &Value) -> Result<Value> {
        if !self.root.is_absolute() {
            bail!(
                "Managed worktree root must be absolute: {}",
                self.root.display()
            )
        }
        let id = text(input, "workspaceId");
        if id.is_empty()
            || !id.as_bytes()[0].is_ascii_alphanumeric()
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            bail!("Invalid workspace id for managed worktree: {id}")
        }
        let root = self.root.join(id);
        if !within(&self.root, &root) {
            bail!("Managed worktree path escaped its root: {id}")
        }
        let mut sources = vec![];
        for raw in strings(&input["sourceDirectories"]) {
            let p = raw.trim();
            if p.is_empty() {
                continue;
            }
            if !Path::new(p).is_absolute() {
                bail!("Workspace root must be absolute: {p}")
            }
            let canonical = fs::canonicalize(p)
                .with_context(|| format!("Workspace root no longer exists: {p}"))?;
            push_unique(&mut sources, display(canonical));
        }
        if sources.is_empty() {
            bail!("Worktree workspace requires at least one source directory")
        }
        if let Some(manifest) = read_manifest(&root)? {
            if manifest["version"] != 2 {
                bail!(
                    "Managed worktree manifest predates workspaces: {}",
                    root.display()
                )
            }
            if manifest["workspaceId"] != id {
                bail!(
                    "Managed worktree manifest belongs to another workspace: {}",
                    root.display()
                )
            }
            if manifest["sourceDirectories"] != json!(sources) {
                bail!("Workspace {id} already owns worktrees for different source directories")
            }
            validate_manifest(&manifest, &root)?;
            return prepared(&manifest, &root, false);
        }
        if root.exists() {
            bail!(
                "Managed worktree directory exists without an ownership manifest: {}",
                root.display()
            )
        }
        let mut plans: Vec<Value> = vec![];
        let mut roots = vec![];
        for source in &sources {
            let repo = repo_root_of(Path::new(source)).with_context(|| {
                format!("Workspace root is not inside a Git repository: {source}")
            })?;
            let index = if let Some(i) = plans.iter().position(|p| p["repoRoot"] == repo) {
                i
            } else {
                let explicit = input["baseRefs"][&repo].as_str().or(input["baseRef"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()));
                let base = explicit.unwrap_or("HEAD");
                let head = git(
                    Path::new(&repo),
                    &[
                        "rev-parse",
                        "--verify",
                        "--end-of-options",
                        &format!("{base}^{{commit}}"),
                    ],
                )
                .map_err(|e| {
                    if explicit.is_some() {
                        anyhow::anyhow!("Unknown base ref {base}: {e}")
                    } else {
                        e
                    }
                })?;
                let i = plans.len();
                plans.push(json!({"repoRoot":repo,"head":head.trim(),"path":root.join(format!("{:02}-{}",i+1,safe_name(&base_name(Path::new(&repo)))))}));
                i
            };
            roots.push(json!({"sourcePath":source,"effectivePath":normalize(&Path::new(text(&plans[index],"path")).join(Path::new(source).strip_prefix(&repo)?)),"worktreeIndex":index}));
        }
        let branch = input["branch"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        fs::create_dir_all(&root)?;
        let mut created = vec![];
        let mut created_branches = vec![];
        let build = (|| -> Result<Value> {
            for plan in &plans {
                let repo = Path::new(text(plan, "repoRoot"));
                let path = text(plan, "path");
                if let Some(branch) = branch {
                    if git(
                        repo,
                        &[
                            "show-ref",
                            "--verify",
                            "--quiet",
                            &format!("refs/heads/{branch}"),
                        ],
                    )
                    .is_ok()
                    {
                        if let Some(base) =
                            input["baseRefs"][text(plan, "repoRoot")]
                                .as_str()
                                .or(input["baseRef"]
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty()))
                        {
                            if git(
                                repo,
                                &[
                                    "merge-base",
                                    "--is-ancestor",
                                    &format!("{base}^{{commit}}"),
                                    &format!("refs/heads/{branch}"),
                                ],
                            )
                            .is_err()
                            {
                                bail!(
                                    "Base {base} is not an ancestor of existing branch {branch} in {}",
                                    repo.display()
                                )
                            }
                        }
                        git(repo, &["worktree", "add", path, branch])?;
                    } else {
                        git(
                            repo,
                            &["worktree", "add", "-b", branch, path, text(plan, "head")],
                        )?;
                        created_branches.push(text(plan, "repoRoot").to_string());
                    }
                } else {
                    git(
                        repo,
                        &["worktree", "add", "--detach", path, text(plan, "head")],
                    )?;
                }
                created.push(plan.clone());
            }
            let mut trees = vec![];
            for plan in &plans {
                let mut tree = plan.clone();
                tree["head"] =
                    json!(git(Path::new(text(plan, "path")), &["rev-parse", "HEAD"])?.trim());
                tree["branch"] = json!(branch);
                trees.push(tree)
            }
            let manifest = json!({"version":2,"workspaceId":id,"branch":branch,"createdBranchRepos":created_branches,"sourceDirectories":sources,"roots":roots,"worktrees":trees});
            write_manifest(&root, &manifest)?;
            prepared(&manifest, &root, true)
        })();
        if build.is_err() {
            for plan in created.iter().rev() {
                remove_checkout(
                    Path::new(text(plan, "repoRoot")),
                    Path::new(text(plan, "path")),
                );
            }
            let _ = fs::remove_dir_all(&root);
        }
        build
    }
    pub fn remove_dir(&self, root: &Path) -> Result<()> {
        if !within(&self.root, root) {
            bail!(
                "Refusing to remove a directory outside the managed root: {}",
                root.display()
            )
        }
        if let Some(manifest) = read_manifest(root)? {
            for tree in array(&manifest["worktrees"]).iter().rev() {
                let path = Path::new(text(tree, "path"));
                if !within(root, path) {
                    continue;
                }
                let repo = Path::new(text(tree, "repoRoot"));
                remove_checkout(repo, path);
                if manifest["version"] == 2
                    && strings(&manifest["createdBranchRepos"])
                        .iter()
                        .any(|s| s == text(tree, "repoRoot"))
                {
                    if let Some(branch) = manifest["branch"].as_str() {
                        let _ = git(repo, &["branch", "-d", branch]);
                    }
                }
            }
        }
        if root.exists() {
            fs::remove_dir_all(root)?
        }
        Ok(())
    }
    pub fn list_legacy(&self) -> Result<Vec<Value>> {
        let mut values = vec![];
        let entries = match fs::read_dir(&self.root) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(values),
            Err(e) => return Err(e.into()),
        };
        for entry in entries.flatten() {
            if let Ok(Some(mut manifest)) = read_manifest(&entry.path()) {
                if manifest["version"] == 1 {
                    manifest["rootDir"] = json!(entry.path());
                    for tree in manifest["worktrees"].as_array_mut().into_iter().flatten() {
                        tree["branch"] = Value::Null
                    }
                    values.push(manifest)
                }
            }
        }
        Ok(values)
    }
    pub fn adopt_legacy(&self, legacy: &Value, id: &str) -> Result<()> {
        write_manifest(
            Path::new(text(legacy, "rootDir")),
            &json!({"version":2,"workspaceId":id,"branch":null,"sourceDirectories":legacy["sourceDirectories"],"roots":legacy["roots"],"worktrees":legacy["worktrees"]}),
        )
    }
}

pub fn discover_workspace_sources(directory: &Path) -> Result<Vec<String>> {
    let root = fs::canonicalize(directory)?;
    if repo_root_of(&root).is_some() {
        return Ok(vec![display(root)]);
    }
    let mut pending = VecDeque::from([root]);
    let mut sources = vec![];
    let skipped = ["node_modules", "vendor", "dist", "build", "target", "venv"];
    let mut visited = 0;
    while let Some(folder) = pending.pop_front() {
        visited += 1;
        if visited > 10000 {
            bail!("Too many folders to scan; choose a more specific project folder")
        }
        let mut entries = match fs::read_dir(&folder) {
            Ok(v) => v.collect::<std::io::Result<Vec<_>>>()?,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        if entries.iter().any(|e| e.file_name() == ".git") && repo_root_of(&folder).is_some() {
            sources.push(display(folder));
            continue;
        }
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_dir()
                && !name.starts_with('.')
                && !skipped.contains(&name.as_str())
            {
                pending.push_back(entry.path())
            }
        }
    }
    let mut selected: Vec<(String, String)> = vec![];
    for source in sources {
        let common = git(Path::new(&source), &["rev-parse", "--git-common-dir"])?;
        let common = display(fs::canonicalize(Path::new(&source).join(common.trim()))?);
        let main = list_repo_worktrees(Path::new(&source))?
            .into_iter()
            .find(|w| w["isMain"] == true)
            .map(|w| text(&w, "path").to_string());
        if let Some(item) = selected.iter_mut().find(|(key, _)| key == &common) {
            if main.as_deref() == Some(&source) {
                item.1 = source
            }
        } else {
            selected.push((common, source));
        }
    }
    Ok(selected.into_iter().map(|(_, source)| source).collect())
}
pub fn repo_root_of(path: &Path) -> Option<String> {
    git(path, &["rev-parse", "--show-toplevel"])
        .ok()
        .and_then(|s| fs::canonicalize(s.trim()).ok())
        .map(display)
}
pub fn list_repo_worktrees(repo: &Path) -> Result<Vec<Value>> {
    let _ = git(repo, &["worktree", "prune"]);
    Ok(parse_worktree_list(&git(
        repo,
        &["worktree", "list", "--porcelain"],
    )?))
}
pub fn parse_worktree_list(output: &str) -> Vec<Value> {
    let mut values = vec![];
    let mut row = json!({});
    fn flush(row: &mut Value, values: &mut Vec<Value>) {
        if row["path"].is_string() {
            row["isMain"] = json!(values.is_empty());
            if row.get("head").is_none() {
                row["head"] = json!("")
            }
            if row.get("branch").is_none() {
                row["branch"] = Value::Null
            }
            if row.get("prunable").is_none() {
                row["prunable"] = json!(false)
            }
            values.push(row.clone());
        }
        *row = json!({});
    }
    for line in output.lines().map(str::trim_end) {
        if line.is_empty() {
            flush(&mut row, &mut values)
        } else if let Some(path) = line.strip_prefix("worktree ") {
            flush(&mut row, &mut values);
            row["path"] = json!(path)
        } else if row["path"].is_string() {
            if let Some(head) = line.strip_prefix("HEAD ") {
                row["head"] = json!(head)
            } else if let Some(branch) = line.strip_prefix("branch ") {
                row["branch"] = json!(branch.strip_prefix("refs/heads/").unwrap_or(branch))
            } else if line == "detached" {
                row["branch"] = Value::Null
            } else if line.starts_with("prunable") {
                row["prunable"] = json!(true)
            }
        }
    }
    flush(&mut row, &mut values);
    values
}
pub fn worktree_status(path: &Path) -> Result<Value> {
    let mut info = head_info(path)?;
    info["dirty"] = json!(!git(path, &["status", "--porcelain"])?.trim().is_empty());
    Ok(info)
}
fn head_info(path: &Path) -> Result<Value> {
    let head = git(path, &["rev-parse", "HEAD"])?;
    let branch = git(path, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    Ok(json!({"head":head.trim(),"branch":if branch.trim()=="HEAD"{None}else{Some(branch.trim())}}))
}
fn git(path: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&output.stderr);
    let lines = err
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let error = lines
        .iter()
        .find(|s| s.to_lowercase().starts_with("fatal:") || s.to_lowercase().starts_with("error:"))
        .copied()
        .or_else(|| lines.last().copied())
        .unwrap_or("Git command failed");
    let cleaned = error
        .strip_prefix("fatal:")
        .or_else(|| error.strip_prefix("error:"))
        .unwrap_or(error)
        .trim();
    bail!("{cleaned}")
}
fn remove_checkout(repo: &Path, path: &Path) {
    if git(repo, &["worktree", "remove", "--force", &display(path)]).is_err() {
        let _ = fs::remove_dir_all(path);
        let _ = git(repo, &["worktree", "prune"]);
    }
}
fn read_manifest(root: &Path) -> Result<Option<Value>> {
    let content = match fs::read(root.join("workspace.json")) {
        Ok(v) => v,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    };
    let v: Value = serde_json::from_slice(&content)?;
    let sources = v["sourceDirectories"]
        .as_array()
        .is_some_and(|v| v.iter().all(Value::is_string));
    let roots = v["roots"].as_array().is_some_and(|r| {
        !r.is_empty()
            && r.iter().all(|r| {
                r["sourcePath"].is_string()
                    && r["effectivePath"].is_string()
                    && r["worktreeIndex"].is_i64()
            })
    });
    let trees = v["worktrees"].as_array().is_some_and(|v| {
        !v.is_empty()
            && v.iter().all(|t| {
                t["repoRoot"].is_string() && t["path"].is_string() && t["head"].is_string()
            })
    });
    let common = sources
        && roots
        && trees
        && v["roots"].as_array().map(Vec::len) == v["sourceDirectories"].as_array().map(Vec::len);
    let version = if v["version"] == 1 {
        v["sessionId"].is_string()
    } else if v["version"] == 2 {
        v["workspaceId"].is_string() && (v["branch"].is_null() || v["branch"].is_string())
    } else {
        false
    };
    if !common || !version {
        bail!("Invalid managed worktree manifest: {}", root.display())
    }
    Ok(Some(v))
}
fn validate_manifest(manifest: &Value, root: &Path) -> Result<()> {
    for tree in array(&manifest["worktrees"]) {
        let path = Path::new(text(&tree, "path"));
        if !within(root, path) {
            bail!(
                "Managed worktree manifest escaped its root: {}",
                path.display()
            )
        }
        if !path.exists() {
            bail!("Managed worktree no longer exists: {}", path.display())
        }
    }
    for r in array(&manifest["roots"]) {
        let tree = r["worktreeIndex"].as_u64().and_then(|n| {
            manifest["worktrees"]
                .as_array()
                .and_then(|a| a.get(n as usize))
        });
        let path = Path::new(text(&r, "effectivePath"));
        if !tree.is_some_and(|t| {
            normalize(Path::new(text(t, "path"))) == normalize(path)
                || within(Path::new(text(t, "path")), path)
        }) {
            bail!(
                "Managed workspace root escaped its worktree: {}",
                path.display()
            )
        }
        if !path.exists() {
            bail!(
                "Managed workspace root no longer exists: {}",
                path.display()
            )
        }
    }
    Ok(())
}
fn write_manifest(root: &Path, value: &Value) -> Result<()> {
    fs::write(
        root.join("workspace.json.tmp"),
        format!("{}\n", serde_json::to_string_pretty(value)?),
    )?;
    fs::rename(root.join("workspace.json.tmp"), root.join("workspace.json"))?;
    Ok(())
}
fn prepared(manifest: &Value, root: &Path, created: bool) -> Result<Value> {
    let paths = manifest["roots"]
        .as_array()
        .context("Workspace roots missing")?
        .iter()
        .map(|r| r["effectivePath"].clone())
        .collect::<Vec<_>>();
    Ok(
        json!({"workspaceId":manifest["workspaceId"],"rootDir":root,"branch":manifest["branch"],"sourceDirectories":manifest["sourceDirectories"],"roots":manifest["roots"],"worktrees":manifest["worktrees"],"cwd":paths.first(),"additionalDirectories":paths.get(1..).unwrap_or_default(),"created":created}),
    )
}
fn managed_info(row: &PersistedWorkspace) -> Value {
    json!({"id":row.id,"project_id":row.project_id,"name":row.name,"kind":row.kind,"branch":row.branch,"roots":row.roots,"worktrees":row.worktrees,"created_by_session_id":row.created_by_session_id,"created_at":row.created_at,"updated_at":row.updated_at})
}
fn live_info(project: &ProjectInfo) -> Value {
    let mut trees: Vec<Value> = vec![];
    let mut roots = vec![];
    for folder in folders(project) {
        let Some(repo) = repo_root_of(Path::new(&folder)) else {
            roots.push(json!({"sourcePath":folder,"effectivePath":folder,"worktreeIndex":-1}));
            continue;
        };
        let i = if let Some(i) = trees.iter().position(|t| t["repoRoot"] == repo) {
            i
        } else {
            let i = trees.len();
            let info =
                head_info(Path::new(&repo)).unwrap_or_else(|_| json!({"head":"","branch":null}));
            trees.push(
                json!({"repoRoot":repo,"path":repo,"head":info["head"],"branch":info["branch"]}),
            );
            i
        };
        roots.push(json!({"sourcePath":folder,"effectivePath":folder,"worktreeIndex":i}));
    }
    json!({"id":format!("live:{}",project.id),"project_id":project.id,"name":"main","kind":"live","branch":trees.first().map(|v|v["branch"].clone()),"roots":roots,"worktrees":trees,"created_by_session_id":null,"created_at":project.created_at,"updated_at":project.updated_at})
}
fn external_info(project: Option<&ProjectInfo>, repo: &str, entry: &Value) -> Value {
    let paths = project
        .map(folders)
        .unwrap_or_else(|| vec![text(entry, "path").into()]);
    let mut roots=paths.into_iter().map(|source|{let relative=Path::new(&source).strip_prefix(repo).ok();json!({"sourcePath":source,"effectivePath":relative.map(|r|normalize(&Path::new(text(entry,"path")).join(r))).unwrap_or_else(||PathBuf::from(&source)),"worktreeIndex":if relative.is_some(){0}else{-1}})}).collect::<Vec<_>>();
    roots.sort_by_key(|r| if r["worktreeIndex"] == 0 { 0 } else { 1 });
    json!({"id":format!("ext:{}",base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text(entry,"path"))),"project_id":project.map(|p|p.id.as_str()).filter(|s|!s.is_empty()),"name":entry["branch"].as_str().map(str::to_string).unwrap_or_else(||base(text(entry,"path"))),"kind":"external","branch":entry["branch"],"roots":roots,"worktrees":[{"repoRoot":repo,"path":entry["path"],"head":entry["head"],"branch":entry["branch"]}],"created_by_session_id":null,"created_at":0,"updated_at":0})
}
pub fn map_roots(workspace: &Value, requested: &[String]) -> Result<Value> {
    let roots = array(&workspace["roots"]);
    let mut effective = vec![];
    for source in requested {
        if let Some(value) = roots
            .iter()
            .find(|r| r["sourcePath"] == source.trim())
            .and_then(|r| r["effectivePath"].as_str())
        {
            push_unique(&mut effective, value.into());
        }
    }
    for r in roots {
        push_unique(&mut effective, text(&r, "effectivePath").into())
    }
    let cwd = effective
        .first()
        .with_context(|| format!("Workspace has no roots: {}", text(workspace, "id")))?;
    Ok(json!({"cwd":cwd,"additionalDirectories":&effective[1..]}))
}
fn folders(p: &ProjectInfo) -> Vec<String> {
    let mut values = p
        .source_folders
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let primary = p.primary_folder.trim();
    if let Some(i) = values.iter().position(|s| s == primary) {
        let first = values.remove(i);
        values.insert(0, first);
    }
    values
}
pub fn safe_name(value: &str) -> String {
    let mut out = String::new();
    let mut replacing = false;
    for c in value.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
            replacing = false
        } else if !replacing {
            out.push('-');
            replacing = true
        }
    }
    let out = out.trim_matches('-');
    if out.is_empty() {
        "repo".into()
    } else {
        out.into()
    }
}
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            _ => out.push(component.as_os_str()),
        }
    }
    out
}
pub fn within(parent: &Path, child: &Path) -> bool {
    let parent = normalize(parent);
    let child = normalize(child);
    child != parent && child.starts_with(parent)
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn array(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}
fn display(path: impl AsRef<Path>) -> String {
    path.as_ref().to_string_lossy().into_owned()
}
fn base(path: &str) -> String {
    base_name(Path::new(path))
}
fn base_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
fn random(n: usize) -> String {
    uuid::Uuid::new_v4().simple().to_string()[..n].into()
}
fn push_unique(v: &mut Vec<String>, item: String) {
    if !v.contains(&item) {
        v.push(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    fn repo(root: &Path, name: &str) -> PathBuf {
        let path = root.join(name);
        fs::create_dir_all(path.join("packages/a")).unwrap();
        fs::create_dir_all(path.join("packages/b")).unwrap();
        git(&path, &["init", "--initial-branch=main"]).unwrap();
        git(&path, &["config", "user.name", "Backchat Test"]).unwrap();
        git(&path, &["config", "user.email", "backchat@example.test"]).unwrap();
        fs::write(path.join("README.md"), "fixture\n").unwrap();
        fs::write(path.join("packages/a/file"), "a").unwrap();
        fs::write(path.join("packages/b/file"), "b").unwrap();
        git(&path, &["add", "."]).unwrap();
        git(&path, &["commit", "-m", "fixture"]).unwrap();
        path.canonicalize().unwrap()
    }
    fn root() -> TempDir {
        tempfile::tempdir().unwrap()
    }
    #[test]
    fn detached_multiple_roots_and_reuse_match_original() {
        let temp = root();
        let repo = repo(temp.path(), "repo");
        let store = ManagedWorktreeStore::new(temp.path().join("managed"));
        let input = json!({"workspaceId":"test","sourceDirectories":[repo.join("packages/a"),repo.join("packages/b"),repo.join("packages/a")]});
        let made = store.prepare(&input).unwrap();
        assert_eq!(made["worktrees"].as_array().unwrap().len(), 1);
        assert_eq!(made["roots"].as_array().unwrap().len(), 2);
        assert_eq!(made["branch"], Value::Null);
        assert_eq!(
            git(
                Path::new(text(&made, "cwd")),
                &["rev-parse", "--abbrev-ref", "HEAD"]
            )
            .unwrap()
            .trim(),
            "HEAD"
        );
        assert!(Path::new(text(&made, "cwd")).join("file").exists());
        assert_eq!(store.prepare(&input).unwrap()["created"], false);
        assert_eq!(
            git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"])
                .unwrap()
                .trim(),
            "main"
        );
        store.remove_dir(Path::new(text(&made, "rootDir"))).unwrap();
        assert!(!Path::new(text(&made, "cwd")).exists());
        assert!(repo.exists());
    }
    #[test]
    fn multi_repository_branch_cleanup_and_unmerged_commit_retention() {
        let temp = root();
        let one = repo(temp.path(), "one");
        let two = repo(temp.path(), "two");
        let store = ManagedWorktreeStore::new(temp.path().join("managed"));
        let clean=store.prepare(&json!({"workspaceId":"clean","sourceDirectories":[one,two],"branch":"backchat/clean"})).unwrap();
        assert_eq!(clean["worktrees"].as_array().unwrap().len(), 2);
        for tree in array(&clean["worktrees"]) {
            assert_eq!(
                git(
                    Path::new(text(&tree, "path")),
                    &["rev-parse", "--abbrev-ref", "HEAD"]
                )
                .unwrap()
                .trim(),
                "backchat/clean"
            );
        }
        store
            .remove_dir(Path::new(text(&clean, "rootDir")))
            .unwrap();
        assert_eq!(
            git(&one, &["branch", "--list", "backchat/clean"]).unwrap(),
            ""
        );
        let dirty = store
            .prepare(
                &json!({"workspaceId":"dirty","sourceDirectories":[one],"branch":"backchat/dirty"}),
            )
            .unwrap();
        let cwd = Path::new(text(&dirty, "cwd"));
        fs::write(cwd.join("new.txt"), "unmerged").unwrap();
        git(cwd, &["add", "."]).unwrap();
        git(cwd, &["commit", "-m", "unmerged"]).unwrap();
        store
            .remove_dir(Path::new(text(&dirty, "rootDir")))
            .unwrap();
        assert!(
            git(&one, &["branch", "--list", "backchat/dirty"])
                .unwrap()
                .contains("backchat/dirty")
        );
    }
    #[test]
    fn existing_branch_base_and_unknown_base_ref_contract() {
        let temp = root();
        let repo = repo(temp.path(), "repo");
        git(&repo, &["checkout", "-b", "feature/existing"]).unwrap();
        fs::write(repo.join("new.txt"), "feature").unwrap();
        git(&repo, &["add", "."]).unwrap();
        git(&repo, &["commit", "-m", "feature"]).unwrap();
        git(&repo, &["checkout", "main"]).unwrap();
        let store = ManagedWorktreeStore::new(temp.path().join("managed"));
        let made=store.prepare(&json!({"workspaceId":"existing","sourceDirectories":[repo],"branch":"feature/existing","baseRef":"main"})).unwrap();
        store.remove_dir(Path::new(text(&made, "rootDir"))).unwrap();
        assert!(
            git(&repo, &["branch", "--list", "feature/existing"])
                .unwrap()
                .contains("feature/existing")
        );
        fs::write(repo.join("later.txt"), "later").unwrap();
        git(&repo, &["add", "."]).unwrap();
        git(&repo, &["commit", "-m", "later"]).unwrap();
        let error=store.prepare(&json!({"workspaceId":"base","sourceDirectories":[repo],"branch":"feature/existing","baseRef":"main"})).unwrap_err().to_string();
        assert!(error.contains("not an ancestor"));
        assert!(!store.root.join("base").exists());
        let error=store.prepare(&json!({"workspaceId":"missing","sourceDirectories":[repo],"baseRef":"missing-ref"})).unwrap_err().to_string();
        assert!(error.starts_with("Unknown base ref missing-ref:"));
    }
    #[test]
    fn ownership_manifest_and_path_escape_refusals_preserve_source() {
        let temp = root();
        let repo = repo(temp.path(), "repo");
        let store = ManagedWorktreeStore::new(temp.path().join("managed"));
        fs::create_dir_all(store.root.join("owned")).unwrap();
        assert!(
            store
                .prepare(&json!({"workspaceId":"owned","sourceDirectories":[repo]}))
                .unwrap_err()
                .to_string()
                .contains("without an ownership manifest")
        );
        assert!(
            store
                .prepare(&json!({"workspaceId":"../repo","sourceDirectories":[repo]}))
                .is_err()
        );
        assert!(store.remove_dir(&repo).is_err());
        let made = store
            .prepare(&json!({"workspaceId":"escape","sourceDirectories":[repo]}))
            .unwrap();
        let path = Path::new(text(&made, "rootDir"));
        let mut manifest = read_manifest(path).unwrap().unwrap();
        manifest["roots"][0]["effectivePath"] = json!(repo);
        write_manifest(path, &manifest).unwrap();
        assert!(
            store
                .prepare(&json!({"workspaceId":"escape","sourceDirectories":[repo]}))
                .unwrap_err()
                .to_string()
                .contains("escaped its worktree")
        );
        assert!(repo.join("README.md").exists());
        store.remove_dir(path).unwrap();
    }
    #[test]
    fn failed_later_checkout_rolls_back_prior_owned_checkout() {
        let temp = root();
        let one = repo(temp.path(), "one");
        let two = repo(temp.path(), "two");
        let store = ManagedWorktreeStore::new(temp.path().join("managed"));
        git(&two, &["branch", "occupied"]).unwrap();
        let taken = temp.path().join("taken");
        git(&two, &["worktree", "add", &display(&taken), "occupied"]).unwrap();
        assert!(store.prepare(&json!({"workspaceId":"rollback","sourceDirectories":[one,two],"branch":"occupied"})).is_err());
        assert!(!store.root.join("rollback").exists());
        assert!(
            !git(&one, &["worktree", "list", "--porcelain"])
                .unwrap()
                .contains("rollback")
        );
        assert!(taken.exists());
    }
    #[test]
    fn directory_discovery_deduplicates_sibling_worktrees_and_skips_dependencies() {
        let temp = root();
        let one = repo(temp.path(), "one");
        let nested = repo(&temp.path().join("nested"), "two");
        let _dependency = repo(&temp.path().join("node_modules"), "skip");
        let checkout = temp.path().join("z-copy");
        git(
            &one,
            &["worktree", "add", "--detach", &display(&checkout), "HEAD"],
        )
        .unwrap();
        let found = discover_workspace_sources(temp.path()).unwrap();
        assert_eq!(found, vec![display(one.clone()), display(nested)]);
        assert_eq!(
            discover_workspace_sources(&one.join("packages/a")).unwrap(),
            vec![display(one.join("packages/a"))]
        );
    }
    #[test]
    fn service_live_managed_external_linked_and_dirty_refusal() {
        let temp = root();
        let repo = repo(temp.path(), "repo");
        let app = temp.path().join("app");
        let service = WorkspaceService::new(app.clone());
        let db = service.store().unwrap();
        db.save_project(&ProjectInput {
            id: "p".into(),
            name: "Project".into(),
            source_folders: vec![display(repo.clone())],
            primary_folder: Some(display(repo.clone())),
        })
        .unwrap();
        let live = service.resolve("live:p").unwrap().unwrap();
        assert_eq!(live["kind"], "live");
        assert_eq!(live["roots"][0]["effectivePath"], json!(repo));
        assert!(service.delete("live:p", true).is_err());
        let workspace=service.create(&json!({"project_id":"p","name":"Feature","branch":"feature/test","base_ref":"main"})).unwrap();
        let id = text(&workspace, "id");
        assert_eq!(workspace["kind"], "managed");
        assert!(
            service
                .create(&json!({"project_id":"p","name":"Again","branch":"feature/test"}))
                .unwrap_err()
                .to_string()
                .contains("Workspace already exists")
        );
        let cwd = Path::new(text(&workspace["roots"][0], "effectivePath"));
        fs::write(cwd.join("dirty"), "do not remove").unwrap();
        assert_eq!(service.show(id).unwrap()["repos"][0]["dirty"], true);
        assert!(
            service
                .assert_removable(id, false)
                .unwrap_err()
                .to_string()
                .contains("uncommitted changes")
        );
        assert!(cwd.join("dirty").exists());
        service.delete(id, true).unwrap();
        assert!(!cwd.exists());
        let external = temp.path().join("external");
        git(
            &repo,
            &["worktree", "add", "--detach", &display(&external), "HEAD"],
        )
        .unwrap();
        let external = external.canonicalize().unwrap();
        let list = service.list(Some("p")).unwrap();
        let ext = list
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["kind"] == "external")
            .unwrap();
        assert!(service.delete(text(ext, "id"), true).is_err());
        assert_eq!(
            service
                .resolve_for(text(ext, "id"), Some("p"))
                .unwrap()
                .unwrap()["roots"][0]["effectivePath"],
            json!(external)
        );
        let linked=service.create(&json!({"project_id":"p","name":"Linked","checkouts":[{"repoRoot":repo,"path":external}]})).unwrap();
        assert_eq!(linked["kind"], "linked");
        service.delete(text(&linked, "id"), false).unwrap();
        assert!(external.exists());
    }
    #[test]
    fn directory_owner_and_session_root_mapping() {
        let temp = root();
        let repo = repo(temp.path(), "repo");
        let service = WorkspaceService::new(temp.path().join("app"));
        let first=service.create(&json!({"name":"One","source_directories":[repo.join("packages/a"),repo.join("packages/b")]})).unwrap();
        let second=service.create(&json!({"name":"Two","source_directories":[repo.join("packages/a"),repo.join("packages/b")]})).unwrap();
        assert_eq!(first["project_id"], second["project_id"]);
        assert_eq!(service.store().unwrap().list_projects().unwrap().len(), 1);
        let mapped=service.prepare_session(&json!({"sessionId":"s","workspaceId":first["id"],"sourceDirectories":[repo.join("packages/b")]})).unwrap();
        assert_eq!(mapped["cwd"], first["roots"][1]["effectivePath"]);
        assert_eq!(
            mapped["additionalDirectories"][0],
            first["roots"][0]["effectivePath"]
        );
        assert_eq!(mapped["created"], false);
        assert!(
            service
                .prepare_session(
                    &json!({"sessionId":"s","workspaceId":first["id"],"projectId":"different"})
                )
                .unwrap_err()
                .to_string()
                .contains("does not belong")
        );
    }
    #[test]
    fn legacy_manifest_adoption_and_orphan_removal() {
        let temp = root();
        let repo = repo(temp.path(), "repo");
        let service = WorkspaceService::new(temp.path().join("app"));
        let original = service
            .managed
            .prepare(&json!({"workspaceId":"sess-old","sourceDirectories":[repo]}))
            .unwrap();
        let dir = Path::new(text(&original, "rootDir"));
        let mut legacy = read_manifest(dir).unwrap().unwrap();
        legacy["version"] = json!(1);
        legacy["sessionId"] = json!("sess-old");
        legacy.as_object_mut().unwrap().remove("workspaceId");
        write_manifest(dir, &legacy).unwrap();
        service
            .store()
            .unwrap()
            .upsert_session(&crate::storage::SessionInput {
                id: "sess-old".into(),
                agent_id: "test".into(),
                cwd: display(repo),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            service.migrate_legacy().unwrap(),
            json!({"adopted":1,"removed":0})
        );
        assert_eq!(
            service.migrate_legacy().unwrap(),
            json!({"adopted":0,"removed":0})
        );
        assert_eq!(
            read_manifest(dir).unwrap().unwrap()["workspaceId"],
            "ws-legacy-sess-old"
        );
        assert_eq!(
            service
                .store()
                .unwrap()
                .get_session("sess-old")
                .unwrap()
                .unwrap()
                .workspace_id
                .as_deref(),
            Some("ws-legacy-sess-old")
        );
        service.delete("ws-legacy-sess-old", true).unwrap();
        assert!(!dir.exists());
    }
    #[test]
    fn pure_original_porcelain_and_names() {
        let values = parse_worktree_list(
            "worktree /repo\nHEAD abc\nbranch refs/heads/main\n\nworktree /tmp/detached\nHEAD def\ndetached\n\nworktree /tmp/gone\nHEAD xyz\nbranch refs/heads/feature\nprunable gitdir file points to non-existent location\n",
        );
        assert_eq!(
            json!(values),
            json!([{"path":"/repo","head":"abc","branch":"main","isMain":true,"prunable":false},{"path":"/tmp/detached","head":"def","branch":null,"isMain":false,"prunable":false},{"path":"/tmp/gone","head":"xyz","branch":"feature","isMain":false,"prunable":true}])
        );
        for (input, expected) in [
            ("你好", "repo"),
            ("../a b", "..-a-b"),
            ("  name--ok  ", "name--ok"),
            (" a💡💡b ", "a-b"),
        ] {
            assert_eq!(safe_name(input), expected)
        }
        assert!(!within(Path::new("/owned"), Path::new("/owned/../outside")));
        assert!(within(Path::new("/owned"), Path::new("/owned/child")));
    }
}
