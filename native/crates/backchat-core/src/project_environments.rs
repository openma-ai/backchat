//! Local consent and pinned execution directories; exact original projects.db schema.
use crate::{
    openma_store::{OpenmaScope, desktop_task_id, runner_session_id},
    storage::ProjectInfo,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
pub type ProjectLookup = Arc<dyn Fn(&str) -> Option<ProjectInfo> + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBinding {
    pub project_id: String,
    pub environment_id: String,
    pub runtime_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BoundWorkspace {
    pub project_id: String,
    pub cwd: String,
    pub additional_directories: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunnerSession {
    #[serde(flatten)]
    pub scope: OpenmaScope,
    #[serde(flatten)]
    pub workspace: BoundWorkspace,
    pub session_id: String,
    pub local_session_id: String,
    pub task_id: String,
    pub runtime_id: String,
    pub environment_id: String,
    pub agent_id: String,
}
pub struct ProjectEnvironments {
    db: Mutex<Connection>,
    project: ProjectLookup,
}
fn key(scope: &OpenmaScope) -> Result<String> {
    ensure!(
        !scope.base_url.is_empty() && !scope.user_id.is_empty() && !scope.workspace_id.is_empty(),
        "Choose an OpenMA workspace"
    );
    Ok(json!([
        scope.base_url.strip_suffix('/').unwrap_or(&scope.base_url),
        scope.user_id,
        scope.workspace_id
    ])
    .to_string())
}
impl ProjectEnvironments {
    pub fn open(path: &Path, project: ProjectLookup) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = Connection::open(path)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS project_environments(scope TEXT NOT NULL,environment_id TEXT NOT NULL,runtime_id TEXT NOT NULL,project_id TEXT NOT NULL,PRIMARY KEY(scope,environment_id,runtime_id));CREATE TABLE IF NOT EXISTS runner_session_workspaces(scope TEXT NOT NULL,session_id TEXT NOT NULL,runtime_id TEXT NOT NULL,environment_id TEXT NOT NULL,workspace TEXT NOT NULL,PRIMARY KEY(scope,session_id));CREATE TABLE IF NOT EXISTS runner_sessions(local_id TEXT PRIMARY KEY,scope TEXT NOT NULL,session_id TEXT NOT NULL,data TEXT NOT NULL,UNIQUE(scope,session_id));")?;
        Ok(Self {
            db: Mutex::new(db),
            project,
        })
    }
    pub fn project(&self, id: &str) -> Option<ProjectInfo> {
        (self.project)(id)
    }
    fn roots(&self, id: &str) -> Result<BoundWorkspace> {
        let project = self
            .project(id)
            .context("The linked project is no longer available")?;
        let mut seen = HashSet::new();
        let mut roots = vec![project.primary_folder];
        roots.extend(project.source_folders);
        roots.retain(|root| seen.insert(root.clone()));
        ensure!(
            roots.iter().all(|root| !root.is_empty()
                && Path::new(root).is_absolute()
                && Path::new(root).parent().is_some()),
            "Choose explicit project directories before linking this environment"
        );
        Ok(BoundWorkspace {
            project_id: id.into(),
            cwd: roots.remove(0),
            additional_directories: roots,
        })
    }
    pub fn validate(&self, binding: &ProjectBinding) -> Result<()> {
        ensure!(
            !binding.environment_id.is_empty()
                && !binding.project_id.is_empty()
                && binding.runtime_id.as_deref() != Some(""),
            "Choose a project and environment"
        );
        if binding.runtime_id.is_some() {
            self.roots(&binding.project_id)?;
        } else {
            ensure!(
                self.project(&binding.project_id).is_some(),
                "The project is no longer available"
            );
        }
        Ok(())
    }
    pub fn link(&self, scope: &OpenmaScope, binding: &ProjectBinding) -> Result<()> {
        self.validate(binding)?;
        self.db.lock().unwrap().execute("INSERT INTO project_environments VALUES(?,?,?,?)ON CONFLICT(scope,environment_id,runtime_id)DO UPDATE SET project_id=excluded.project_id",params![key(scope)?,binding.environment_id,binding.runtime_id.as_deref().unwrap_or(""),binding.project_id])?;
        Ok(())
    }
    pub fn resolve(
        &self,
        scope: &OpenmaScope,
        runtime: &str,
        environment: &str,
    ) -> Result<BoundWorkspace> {
        ensure!(
            !runtime.is_empty(),
            "This environment has no linked project on this runner"
        );
        let project:String=self.db.lock().unwrap().query_row("SELECT project_id FROM project_environments WHERE scope=? AND environment_id=? AND runtime_id=?",params![key(scope)?,environment,runtime],|r|r.get(0)).optional()?.context("This environment has no linked project on this runner")?;
        self.roots(&project)
    }
    pub fn resolve_session(
        &self,
        scope: &OpenmaScope,
        runtime: &str,
        environment: &str,
        session: &str,
    ) -> Result<BoundWorkspace> {
        let scope = key(scope)?;
        let db = self.db.lock().unwrap();
        let pinned:Option<(String,String,String)>=db.query_row("SELECT runtime_id,environment_id,workspace FROM runner_session_workspaces WHERE scope=? AND session_id=?",params![scope,session],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some((old_runtime, old_environment, workspace)) = pinned {
            ensure!(
                old_runtime == runtime && old_environment == environment,
                "A task's environment cannot change"
            );
            return Ok(serde_json::from_str(&workspace)?);
        }
        ensure!(
            !runtime.is_empty(),
            "This environment has no linked project on this runner"
        );
        let project:String=db.query_row("SELECT project_id FROM project_environments WHERE scope=? AND environment_id=? AND runtime_id=?",params![scope,environment,runtime],|r|r.get(0)).optional()?.context("This environment has no linked project on this runner")?;
        let workspace = self.roots(&project)?;
        db.execute(
            "INSERT INTO runner_session_workspaces VALUES(?,?,?,?,?)",
            params![
                scope,
                session,
                runtime,
                environment,
                serde_json::to_string(&workspace)?
            ],
        )?;
        Ok(workspace)
    }
    pub fn resolve_runner_session(
        &self,
        scope: &OpenmaScope,
        runtime: &str,
        environment: &str,
        session: &str,
        agent: &str,
    ) -> Result<RunnerSession> {
        let mut scope = scope.clone();
        scope.base_url = scope
            .base_url
            .strip_suffix('/')
            .unwrap_or(&scope.base_url)
            .into();
        key(&scope)?;
        ensure!(
            !session.is_empty() && !agent.is_empty(),
            "OpenMA task identity is incomplete"
        );
        let local = runner_session_id(&scope, session);
        if let Some(previous) = self.runner_session(&local)? {
            ensure!(
                previous.runtime_id == runtime && previous.environment_id == environment,
                "A task's environment cannot change"
            );
            ensure!(
                previous.agent_id == agent,
                "A task's execution agent cannot change"
            );
            return Ok(previous);
        }
        let workspace = self.resolve_session(&scope, runtime, environment, session)?;
        let result = RunnerSession {
            task_id: desktop_task_id(&scope, session),
            scope,
            workspace,
            session_id: session.into(),
            local_session_id: local,
            runtime_id: runtime.into(),
            environment_id: environment.into(),
            agent_id: agent.into(),
        };
        self.db.lock().unwrap().execute(
            "INSERT INTO runner_sessions VALUES(?,?,?,?)",
            params![
                result.local_session_id,
                key(&result.scope)?,
                session,
                serde_json::to_string(&result)?
            ],
        )?;
        Ok(result)
    }
    pub fn runner_session(&self, local: &str) -> Result<Option<RunnerSession>> {
        let row: Option<String> = self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT data FROM runner_sessions WHERE local_id=?",
                [local],
                |r| r.get(0),
            )
            .optional()?;
        row.map(|row| Ok(serde_json::from_str(&row)?)).transpose()
    }
    pub fn paths_for_task(&self, task: &Value) -> Result<Option<Vec<PathBuf>>> {
        if task["target"]["kind"] != "runner" {
            return Ok(None);
        }
        let scope: OpenmaScope = serde_json::from_value(task.clone())?;
        let session = task["sessionId"].as_str().context("Task session missing")?;
        let Some(binding) = self.runner_session(&runner_session_id(&scope, session))? else {
            return Ok(None);
        };
        if task["target"]["runtimeId"] != binding.runtime_id
            || task["target"]["environmentId"] != binding.environment_id
        {
            return Ok(None);
        }
        let mut paths = vec![binding.workspace.cwd.into()];
        paths.extend(
            binding
                .workspace
                .additional_directories
                .into_iter()
                .map(PathBuf::from),
        );
        Ok(Some(paths))
    }
    pub fn list(&self, scope: &OpenmaScope, project: Option<&str>) -> Result<Vec<ProjectBinding>> {
        let db = self.db.lock().unwrap();
        let mut query=db.prepare("SELECT project_id,environment_id,runtime_id FROM project_environments WHERE scope=? AND (? IS NULL OR project_id=?)ORDER BY environment_id,runtime_id")?;
        query
            .query_map(params![key(scope)?, project, project], |row| {
                let runtime: String = row.get(2)?;
                Ok(ProjectBinding {
                    project_id: row.get(0)?,
                    environment_id: row.get(1)?,
                    runtime_id: if runtime.is_empty() {
                        None
                    } else {
                        Some(runtime)
                    },
                })
            })?
            .map(|r| Ok(r?))
            .collect()
    }
    pub fn unlink(
        &self,
        scope: &OpenmaScope,
        environment: &str,
        runtime: Option<&str>,
    ) -> Result<()> {
        self.db.lock().unwrap().execute(
            "DELETE FROM project_environments WHERE scope=? AND environment_id=? AND runtime_id=?",
            params![key(scope)?, environment, runtime.unwrap_or("")],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> OpenmaScope {
        OpenmaScope {
            base_url: "https://app.openma.ai".into(),
            user_id: "user".into(),
            workspace_id: "team".into(),
        }
    }
    fn project() -> ProjectInfo {
        ProjectInfo {
            id: "p".into(),
            name: "App".into(),
            source_folders: vec!["/work/app".into(), "/work/shared".into()],
            primary_folder: "/work/app".into(),
            ..Default::default()
        }
    }
    #[test]
    fn scoped_associations_pin_roots_and_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bindings.db");
        let current = Arc::new(Mutex::new(Some(project())));
        let lookup: ProjectLookup = {
            let current = current.clone();
            Arc::new(move |_| current.lock().unwrap().clone())
        };
        let store = ProjectEnvironments::open(&path, lookup.clone()).unwrap();
        let mut scopes = vec![scope(); 4];
        scopes[1].workspace_id = "other".into();
        scopes[2].user_id = "other".into();
        scopes[3].base_url = "https://self.example".into();
        let mut associations = vec![];
        for scope in &scopes {
            store
                .link(
                    scope,
                    &ProjectBinding {
                        project_id: "p".into(),
                        environment_id: "env".into(),
                        runtime_id: Some("runner".into()),
                    },
                )
                .unwrap();
            associations.push(
                store
                    .resolve_runner_session(scope, "runner", "env", "same", "codex-acp")
                    .unwrap(),
            );
        }
        assert_eq!(
            associations
                .iter()
                .map(|a| &a.local_session_id)
                .collect::<HashSet<_>>()
                .len(),
            4
        );
        drop(store);
        current.lock().unwrap().as_mut().unwrap().primary_folder = "/new/app".into();
        let store = ProjectEnvironments::open(&path, lookup).unwrap();
        for a in &associations {
            assert_ne!(a.local_session_id, a.task_id);
            assert_eq!(
                store
                    .runner_session(&a.local_session_id)
                    .unwrap()
                    .unwrap()
                    .workspace
                    .cwd,
                "/work/app"
            );
            assert!(store.runner_session(&a.task_id).unwrap().is_none());
        }
        assert_eq!(
            store
                .resolve_session(&scope(), "runner", "env", "same")
                .unwrap()
                .cwd,
            "/work/app"
        );
        assert_eq!(
            store
                .resolve_session(&scope(), "runner", "env", "new")
                .unwrap()
                .cwd,
            "/new/app"
        );
        assert!(
            store
                .resolve_runner_session(&scope(), "other", "env", "same", "codex-acp")
                .is_err()
        );
        assert!(
            store
                .resolve_runner_session(&scope(), "runner", "env", "same", "claude-acp")
                .is_err()
        );
        let task = json!({"baseUrl":scope().base_url,"userId":"user","workspaceId":"team","sessionId":"same","target":{"kind":"runner","environmentId":"env","runtimeId":"runner"}});
        assert_eq!(
            store.paths_for_task(&task).unwrap().unwrap(),
            vec![PathBuf::from("/work/app"), PathBuf::from("/work/shared")]
        );
        let mut alien = task.clone();
        alien["workspaceId"] = json!("unrelated");
        assert!(store.paths_for_task(&alien).unwrap().is_none());
        *current.lock().unwrap() = None;
        assert!(store.resolve(&scope(), "runner", "env").is_err());
        assert_eq!(
            store
                .resolve_session(&scope(), "runner", "env", "same")
                .unwrap()
                .cwd,
            "/work/app"
        );
    }
    #[test]
    fn cloud_bindings_never_grant_directory_execution_and_root_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectEnvironments::open(
            &dir.path().join("db"),
            Arc::new(|_| {
                Some(ProjectInfo {
                    primary_folder: "/".into(),
                    source_folders: vec![],
                    ..project()
                })
            }),
        )
        .unwrap();
        let binding = ProjectBinding {
            project_id: "p".into(),
            environment_id: "cloud-env".into(),
            runtime_id: None,
        };
        store.link(&scope(), &binding).unwrap();
        assert_eq!(
            store.list(&scope(), Some("p")).unwrap(),
            vec![binding.clone()]
        );
        assert!(store.resolve(&scope(), "runner", "cloud-env").is_err());
        let mut local = binding;
        local.runtime_id = Some("runner".into());
        assert!(store.link(&scope(), &local).is_err());
        store.unlink(&scope(), "cloud-env", None).unwrap();
        assert!(store.list(&scope(), None).unwrap().is_empty());
    }
}
