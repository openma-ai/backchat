//! SQLite/session-file compatibility with Backchat's original sql-store.ts.
//! The store takes an explicit path and never selects or opens the user's data itself.
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, Params, params, types::ValueRef};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

#[allow(dead_code)]
mod queries {
    include!("storage_queries.rs");
    pub(super) fn get(name: &str) -> &'static str {
        match name {
            "GET_SESSION" => GET_SESSION,
            "UPSERT" => UPSERT,
            "TOUCH" => TOUCH,
            "SET_TITLE" => SET_TITLE,
            "RENAME_TITLE" => RENAME_TITLE,
            "ARCHIVE" => ARCHIVE,
            "UNARCHIVE" => UNARCHIVE,
            "PIN" => PIN,
            "UNPIN" => UNPIN,
            "LIST_FOR_SIDEBAR" => LIST_FOR_SIDEBAR,
            "LIST" => LIST,
            "LIST_BY_PROJECT" => LIST_BY_PROJECT,
            "LIST_BY_WORKSPACE" => LIST_BY_WORKSPACE,
            "LIST_ARCHIVED" => LIST_ARCHIVED,
            "DELETE_ROW" => DELETE_ROW,
            "APPEND_EVENT" => APPEND_EVENT,
            "SESSION_EVENT_COUNT" => SESSION_EVENT_COUNT,
            "LOAD_HISTORY" => LOAD_HISTORY,
            "LOAD_HISTORY_TAIL" => LOAD_HISTORY_TAIL,
            "LOAD_HISTORY_BEFORE" => LOAD_HISTORY_BEFORE,
            "TURN_START_AT_OR_BEFORE" => TURN_START_AT_OR_BEFORE,
            "LOAD_HISTORY_RANGE" => LOAD_HISTORY_RANGE,
            "HAS_ROWS_BETWEEN" => HAS_ROWS_BETWEEN,
            "COUNT_ROWS_BETWEEN" => COUNT_ROWS_BETWEEN,
            "SAVE_SIDE_WORKSPACE" => SAVE_SIDE_WORKSPACE,
            "LIST_SIDE_WORKSPACES" => LIST_SIDE_WORKSPACES,
            "DELETE_SIDE_WORKSPACE" => DELETE_SIDE_WORKSPACE,
            "SAVE_PROJECT" => SAVE_PROJECT,
            "GET_PROJECT" => GET_PROJECT,
            "LIST_PROJECTS" => LIST_PROJECTS,
            "UNLINK_PROJECT_SESSIONS" => UNLINK_PROJECT_SESSIONS,
            "DELETE_PROJECT" => DELETE_PROJECT,
            "SAVE_WORKSPACE" => SAVE_WORKSPACE,
            "GET_WORKSPACE" => GET_WORKSPACE,
            "LIST_WORKSPACES" => LIST_WORKSPACES,
            "LIST_WORKSPACES_FOR_PROJECT" => LIST_WORKSPACES_FOR_PROJECT,
            "DELETE_WORKSPACE" => DELETE_WORKSPACE,
            "SET_SESSION_WORKSPACE" => SET_SESSION_WORKSPACE,
            "SET_EXTERNAL_CLIENT" => SET_EXTERNAL_CLIENT,
            "SET_PERMISSION_POLICY" => SET_PERMISSION_POLICY,
            "INSERT_EXTERNAL_COORDINATOR" => INSERT_EXTERNAL_COORDINATOR,
            "GET_EXTERNAL_COORDINATOR_BY_NAME" => GET_EXTERNAL_COORDINATOR_BY_NAME,
            "GET_EXTERNAL_COORDINATOR_BY_ID" => GET_EXTERNAL_COORDINATOR_BY_ID,
            "LIST_EXTERNAL_COORDINATORS" => LIST_EXTERNAL_COORDINATORS,
            "LIST_EXTERNAL_COORDINATORS_FOR_PROJECT" => LIST_EXTERNAL_COORDINATORS_FOR_PROJECT,
            "DELETE_EXTERNAL_COORDINATOR" => DELETE_EXTERNAL_COORDINATOR,
            "DELETE_EXTERNAL_COORDINATORS_FOR_PROJECT" => DELETE_EXTERNAL_COORDINATORS_FOR_PROJECT,
            "INSERT_EXTERNAL_TASK" => INSERT_EXTERNAL_TASK,
            "GET_EXTERNAL_TASK_BY_COMMAND" => GET_EXTERNAL_TASK_BY_COMMAND,
            "GET_EXTERNAL_TASK_BY_ID" => GET_EXTERNAL_TASK_BY_ID,
            "SET_EXTERNAL_TASK_STATUS" => SET_EXTERNAL_TASK_STATUS,
            "INSERT_EXTERNAL_TASK_NOTE" => INSERT_EXTERNAL_TASK_NOTE,
            "LIST_EXTERNAL_TASK_NOTES" => LIST_EXTERNAL_TASK_NOTES,
            "LIST_EXTERNAL_TASKS" => LIST_EXTERNAL_TASKS,
            "LIST_EXTERNAL_TASKS_FOR_PROJECT" => LIST_EXTERNAL_TASKS_FOR_PROJECT,
            "LIST_EXTERNAL_TASKS_FOR_COORDINATOR" => LIST_EXTERNAL_TASKS_FOR_COORDINATOR,
            "DELETE_EXTERNAL_TASKS_FOR_COORDINATOR" => DELETE_EXTERNAL_TASKS_FOR_COORDINATOR,
            "DELETE_EXTERNAL_TASKS_FOR_PROJECT" => DELETE_EXTERNAL_TASKS_FOR_PROJECT,
            "LIST_SESSIONS_FOR_EXTERNAL_CLIENT" => LIST_SESSIONS_FOR_EXTERNAL_CLIENT,
            "CLEAR_SESSIONS_WORKSPACE" => CLEAR_SESSIONS_WORKSPACE,
            "COUNT_SESSIONS_FOR_WORKSPACE" => COUNT_SESSIONS_FOR_WORKSPACE,
            "UPSERT_PAIR" => UPSERT_PAIR,
            "TOUCH_PAIR" => TOUCH_PAIR,
            "SET_PAIR_TITLE_IF_EMPTY" => SET_PAIR_TITLE_IF_EMPTY,
            "PIN_PAIR" => PIN_PAIR,
            "UNPIN_PAIR" => UNPIN_PAIR,
            "ARCHIVE_PAIR" => ARCHIVE_PAIR,
            "UNARCHIVE_PAIR" => UNARCHIVE_PAIR,
            "GET_PAIR" => GET_PAIR,
            "LIST_PAIRS" => LIST_PAIRS,
            "LIST_PAIR_MEMBERS" => LIST_PAIR_MEMBERS,
            "EXTERNAL_COORDINATORS_SQL" => EXTERNAL_COORDINATORS_SQL,
            "EXTERNAL_TASKS_SQL" => EXTERNAL_TASKS_SQL,
            _ => unreachable!("unknown static query"),
        }
    }
}
fn sql(name: &str) -> &'static str {
    queries::get(name)
}
fn now() -> i64 {
    Utc::now().timestamp_millis()
}
const EVENT_ID: &str =
    "CASE WHEN json_valid(data) THEN json_extract(data, '$.event_id') ELSE NULL END";
const EVENT_SEQ: &str = "CASE WHEN json_valid(data) AND (json_extract(data, '$.schema_version') = 'oma.event.v1' OR json_extract(data, '$.schema') = 'oma.event.v1') AND json_type(data, '$.seq') = 'integer' THEN json_extract(data, '$.seq') ELSE NULL END";

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct PersistedSession {
    pub id: String,
    pub agent_id: String,
    pub cwd: String,
    pub acp_session_id: String,
    pub title: String,
    pub title_manually_set: i64,
    pub last_used_at: i64,
    pub created_at: i64,
    pub archived_at: Option<i64>,
    pub pinned_at: Option<i64>,
    pub project_id: Option<String>,
    pub additional_directories: Option<Vec<String>>,
    pub workspace_id: Option<String>,
    pub pair_id: Option<String>,
    pub external_client: Option<String>,
    pub permission_policy: Option<String>,
    pub parent_session_id: Option<String>,
    pub fork_kind: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionInput {
    pub id: String,
    pub agent_id: String,
    pub cwd: String,
    pub acp_session_id: Option<String>,
    pub title: Option<String>,
    pub last_used_at: Option<i64>,
    pub pair_id: Option<String>,
    pub project_id: Option<String>,
    pub additional_directories: Option<Vec<String>>,
    pub workspace_id: Option<String>,
    pub parent_session_id: Option<String>,
    pub fork_kind: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersistedEvent {
    pub seq: i64,
    pub session_id: String,
    pub r#type: String,
    pub data: String,
    pub ts: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HistoryPageOptions {
    pub before_seq: Option<i64>,
    pub limit: Option<usize>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedSideWorkspace {
    pub task_id: String,
    pub state_json: String,
    pub updated_at: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    pub source_folders: Vec<String>,
    pub primary_folder: String,
    pub created_at: i64,
    pub updated_at: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectInput {
    pub id: String,
    pub name: String,
    pub source_folders: Vec<String>,
    pub primary_folder: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedWorkspace {
    pub id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub kind: String,
    pub branch: Option<String>,
    pub root_dir: String,
    pub source_directories: Vec<String>,
    pub roots: Vec<Value>,
    pub worktrees: Vec<Value>,
    pub created_by_session_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedPairSession {
    pub id: String,
    pub title: String,
    pub workspace_cwd: String,
    pub created_at: i64,
    pub last_used_at: i64,
    pub archived_at: Option<i64>,
    pub pinned_at: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedPairGroup {
    #[serde(flatten)]
    pub pair: PersistedPairSession,
    pub members: Vec<PersistedSession>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub session_id: String,
    pub session_title: String,
    pub agent_id: String,
    pub seq: i64,
    pub r#type: String,
    pub ts: i64,
    pub snippet: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventIndexStatus {
    pub dedupe: String,
    pub duplicates: i64,
    pub build_ms: u128,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RebuildResult {
    pub pairs_imported: usize,
    pub sessions_imported: usize,
    pub events_imported: usize,
    pub diagnostics: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalCoordinator {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub created_at: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalTask {
    pub id: String,
    pub project_id: String,
    pub coordinator_id: String,
    pub coordinator_name: String,
    pub command_id: String,
    pub r#type: String,
    pub text: String,
    pub worker_id: Option<String>,
    pub status: String,
    pub created_at: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalTaskNote {
    pub id: i64,
    pub task_id: String,
    pub kind: String,
    pub text: String,
    pub created_at: i64,
}

pub struct SessionStore {
    clock: std::sync::Arc<dyn Fn() -> i64 + Send + Sync>,
    db: Connection,
    root: PathBuf,
    index_status: EventIndexStatus,
    pub rebuild_result: RebuildResult,
}
impl SessionStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_clock(path, std::sync::Arc::new(now))
    }
    /// Explicit clock supports deterministic replay and differential tests.
    pub fn open_with_clock(
        path: impl AsRef<Path>,
        clock: std::sync::Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Self> {
        let path = path.as_ref();
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        let root = if dir.file_name().is_some_and(|v| v == "indexes") {
            dir.parent().unwrap_or(dir)
        } else {
            dir
        }
        .to_path_buf();
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
        )?;
        let migration =
            rusqlite::Transaction::new_unchecked(&db, rusqlite::TransactionBehavior::Immediate)?;
        db.execute_batch(include_str!("schema.sql"))?;
        for (table, col, decl) in [
            ("workspaces", "kind", "TEXT NOT NULL DEFAULT 'managed'"),
            ("sessions", "pinned_at", "INTEGER"),
            ("sessions", "pair_id", "TEXT"),
            ("sessions", "project_id", "TEXT"),
            (
                "sessions",
                "title_manually_set",
                "INTEGER NOT NULL DEFAULT 0",
            ),
            ("sessions", "additional_directories_json", "TEXT"),
            ("sessions", "workspace_id", "TEXT"),
            ("sessions", "external_client", "TEXT"),
            ("sessions", "permission_policy", "TEXT"),
            ("sessions", "parent_session_id", "TEXT"),
            ("sessions", "fork_kind", "TEXT"),
        ] {
            if !columns(&db, table)?.contains(col) {
                db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"))?;
            }
        }
        migrate_coordinators(&db)?;
        db.execute_batch("CREATE INDEX IF NOT EXISTS sessions_pinned_idx ON sessions(archived_at,pinned_at DESC); CREATE INDEX IF NOT EXISTS sessions_pair_idx ON sessions(pair_id); CREATE INDEX IF NOT EXISTS sessions_project_idx ON sessions(project_id); CREATE INDEX IF NOT EXISTS sessions_workspace_idx ON sessions(workspace_id);")?;
        let index_status = ensure_event_indexes(&db)?;
        migration.commit()?;
        let mut store = Self {
            clock,
            db,
            root,
            index_status,
            rebuild_result: RebuildResult::default(),
        };
        store.rebuild_result = store.rebuild_from_transcripts()?;
        store.migrate_legacy_paths()?;
        store.db.execute_batch("UPDATE sessions SET title = (SELECT CASE WHEN length(json_extract(e.data,'$.text')) <= 40 THEN json_extract(e.data,'$.text') ELSE substr(json_extract(e.data,'$.text'),1,39)||'…' END FROM events e WHERE e.session_id=sessions.id AND e.type='user_prompt' AND json_extract(e.data,'$.text') IS NOT NULL AND json_extract(e.data,'$.text')!='' ORDER BY e.seq ASC LIMIT 1) WHERE (title IS NULL OR title='') AND EXISTS(SELECT 1 FROM events e WHERE e.session_id=sessions.id AND e.type='user_prompt');")?;
        Ok(store)
    }
    fn now(&self) -> i64 {
        (self.clock)()
    }
    pub fn storage_root(&self) -> &Path {
        &self.root
    }
    pub fn event_index_status(&self) -> &EventIndexStatus {
        &self.index_status
    }
    pub fn has_persisted_session(&self, id: &str) -> Result<bool> {
        Ok(self.get_session(id)?.is_some())
    }
    fn rows<T: DeserializeOwned>(&self, query: &str, params: impl Params) -> Result<Vec<T>> {
        read_rows(&self.db, query, params)
    }
    fn one<T: DeserializeOwned>(&self, query: &str, params: impl Params) -> Result<Option<T>> {
        Ok(self.rows(query, params)?.into_iter().next())
    }
    pub fn upsert_session(&self, row: &SessionInput) -> Result<()> {
        valid_id(&row.id)?;
        let dirs = row
            .additional_directories
            .as_ref()
            .map(|d| serde_json::to_string(&dedup(d.clone())))
            .transpose()?;
        let parent = row
            .parent_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let fork = row
            .fork_kind
            .as_deref()
            .filter(|s| matches!(*s, "session" | "message"));
        self.db.execute(
            sql("UPSERT"),
            params![
                row.id,
                row.agent_id,
                row.cwd,
                row.acp_session_id.as_deref().unwrap_or(""),
                row.title.as_deref().unwrap_or(""),
                row.last_used_at.unwrap_or_else(|| self.now()),
                self.now(),
                row.pair_id,
                row.project_id,
                dirs,
                row.workspace_id,
                parent,
                fork
            ],
        )?;
        self.write_session_metadata(&row.id)
    }
    pub fn get_session(&self, id: &str) -> Result<Option<PersistedSession>> {
        self.one(sql("GET_SESSION"), [id])
    }
    pub fn list_sessions(&self, limit: usize) -> Result<Vec<PersistedSession>> {
        self.rows(sql("LIST"), [limit as i64])
    }
    pub fn list_sessions_for_sidebar(&self) -> Result<Vec<PersistedSession>> {
        self.rows(sql("LIST_FOR_SIDEBAR"), [])
    }
    pub fn list_archived_sessions(&self) -> Result<Vec<PersistedSession>> {
        self.rows(sql("LIST_ARCHIVED"), [])
    }
    pub fn list_sessions_by_workspace(&self, id: &str) -> Result<Vec<PersistedSession>> {
        self.rows(sql("LIST_BY_WORKSPACE"), [id])
    }
    pub fn list_sessions_for_project_removal(
        &self,
        id: &str,
        workspace_ids: &[String],
    ) -> Result<Vec<PersistedSession>> {
        let mut rows: Vec<PersistedSession> = self.rows(sql("LIST_BY_PROJECT"), [id])?;
        let mut seen: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
        for workspace in workspace_ids {
            for row in self.list_sessions_by_workspace(workspace)? {
                if seen.insert(row.id.clone()) {
                    rows.push(row);
                }
            }
        }
        Ok(rows)
    }
    pub fn set_session_title(&self, id: &str, title: &str) -> Result<()> {
        self.db.execute(sql("SET_TITLE"), params![title, id])?;
        self.write_session_metadata(id)
    }
    pub fn rename_session(&self, id: &str, title: &str) -> Result<()> {
        let title = truncate(title.trim(), 500);
        if title.is_empty() {
            bail!("Session title is required");
        }
        self.db.execute(sql("RENAME_TITLE"), params![title, id])?;
        self.write_session_metadata(id)
    }
    pub fn set_session_title_if_empty(&self, id: &str, title: &str) -> Result<bool> {
        if !self.get_session(id)?.is_some_and(|s| s.title.is_empty()) {
            return Ok(false);
        }
        self.set_session_title(id, title)?;
        Ok(true)
    }
    pub fn touch_session(&self, id: &str) -> Result<()> {
        self.db.execute(sql("TOUCH"), params![self.now(), id])?;
        self.write_session_metadata(id)
    }
    pub fn archive_session(&self, id: &str) -> Result<()> {
        self.db.execute(sql("ARCHIVE"), params![self.now(), id])?;
        self.write_session_metadata(id)
    }
    pub fn unarchive_session(&self, id: &str) -> Result<()> {
        self.db.execute(sql("UNARCHIVE"), [id])?;
        self.write_session_metadata(id)
    }
    pub fn pin_session(&self, id: &str, at: Option<i64>) -> Result<()> {
        self.db
            .execute(sql("PIN"), params![at.unwrap_or_else(|| self.now()), id])?;
        self.write_session_metadata(id)
    }
    pub fn unpin_session(&self, id: &str) -> Result<()> {
        self.db.execute(sql("UNPIN"), [id])?;
        self.write_session_metadata(id)
    }
    pub fn set_session_workspace(&self, id: &str, workspace: Option<&str>) -> Result<()> {
        self.db
            .execute(sql("SET_SESSION_WORKSPACE"), params![workspace, id])?;
        self.write_session_metadata(id)
    }
    pub fn set_session_external_client(&self, id: &str, client: &str) -> Result<()> {
        let name = truncate(client.trim(), 80);
        if name.is_empty() {
            return Ok(());
        }
        self.db
            .execute(sql("SET_EXTERNAL_CLIENT"), params![name, id])?;
        self.write_session_metadata(id)
    }
    pub fn set_session_permission_policy(&self, id: &str, policy: &str) -> Result<()> {
        if !matches!(policy, "ask" | "auto-read" | "auto-edit" | "auto-all") {
            bail!("Invalid permission policy");
        }
        self.db
            .execute(sql("SET_PERMISSION_POLICY"), params![policy, id])?;
        self.write_session_metadata(id)
    }
    pub fn delete_session(&self, id: &str) -> Result<()> {
        if let Some(s) = self.get_session(id)? {
            valid_id(id)?;
            let dir = self.transcript_dir(s.created_at)?;
            for suffix in ["jsonl", "meta.toml"] {
                remove_if_exists(&dir.join(format!("{id}.{suffix}")))?;
            }
        }
        self.db.execute(sql("DELETE_SIDE_WORKSPACE"), [id])?;
        self.db.execute(sql("DELETE_ROW"), [id])?;
        Ok(())
    }
    pub fn save_side_workspace(&self, id: &str, state_json: &str) -> Result<()> {
        if !id.is_empty() && !state_json.is_empty() {
            self.db.execute(
                sql("SAVE_SIDE_WORKSPACE"),
                params![id, state_json, self.now()],
            )?;
        }
        Ok(())
    }
    /// Update view-owned fields in the same transaction as reading the latest artifact accumulator.
    pub fn merge_side_workspace(&self, id: &str, patch: &Value) -> Result<Value> {
        anyhow::ensure!(patch.is_object(), "Side workspace patch must be an object");
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let raw: Option<String> = tx
            .query_row(
                "SELECT state_json FROM side_workspaces WHERE task_id=?",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let mut state=raw.and_then(|s|serde_json::from_str::<Value>(&s).ok()).filter(Value::is_object).unwrap_or_else(||json!({"version":1,"tabs":[],"activeTabId":null,"activeBrowserTabId":null,"sideSessions":[],"subagents":[],"artifacts":{"files":[],"services":[],"sources":[]}}));
        for (k, v) in patch.as_object().unwrap() {
            state[k] = v.clone();
        }
        tx.execute(
            sql("SAVE_SIDE_WORKSPACE"),
            params![id, state.to_string(), self.now()],
        )?;
        tx.commit()?;
        Ok(state)
    }
    pub fn list_side_workspaces(&self) -> Result<Vec<PersistedSideWorkspace>> {
        self.rows(sql("LIST_SIDE_WORKSPACES"), [])
    }
    pub fn delete_side_workspace(&self, id: &str) -> Result<()> {
        self.db.execute(sql("DELETE_SIDE_WORKSPACE"), [id])?;
        Ok(())
    }
    pub fn save_project(&self, p: &ProjectInput) -> Result<ProjectInfo> {
        let (folders, primary) =
            normalize_project_folders(&p.source_folders, p.primary_folder.as_deref());
        self.db.execute(
            sql("SAVE_PROJECT"),
            params![
                p.id,
                p.name.trim(),
                serde_json::to_string(&folders)?,
                primary,
                self.now(),
                self.now()
            ],
        )?;
        self.get_project(&p.id)?.context("project not persisted")
    }
    pub fn get_project(&self, id: &str) -> Result<Option<ProjectInfo>> {
        self.one(sql("GET_PROJECT"), [id])
    }
    pub fn list_projects(&self) -> Result<Vec<ProjectInfo>> {
        self.rows(sql("LIST_PROJECTS"), [])
    }
    pub fn delete_project(&self, id: &str) -> Result<()> {
        for q in [
            "DELETE_EXTERNAL_TASKS_FOR_PROJECT",
            "DELETE_EXTERNAL_COORDINATORS_FOR_PROJECT",
            "UNLINK_PROJECT_SESSIONS",
            "DELETE_PROJECT",
        ] {
            self.db.execute(sql(q), [id])?;
        }
        Ok(())
    }
    pub fn save_workspace(&self, w: &PersistedWorkspace) -> Result<PersistedWorkspace> {
        let kind = if w.kind.is_empty() {
            "managed"
        } else {
            &w.kind
        };
        if !matches!(kind, "managed" | "linked") {
            bail!("Invalid workspace kind");
        }
        self.db.execute(
            sql("SAVE_WORKSPACE"),
            params![
                w.id,
                w.project_id,
                w.name.trim(),
                kind,
                w.branch,
                w.root_dir,
                serde_json::to_string(&w.source_directories)?,
                serde_json::to_string(&w.roots)?,
                serde_json::to_string(&w.worktrees)?,
                w.created_by_session_id,
                if w.created_at == 0 {
                    self.now()
                } else {
                    w.created_at
                },
                self.now()
            ],
        )?;
        self.get_workspace(&w.id)?
            .context("workspace not persisted")
    }
    pub fn get_workspace(&self, id: &str) -> Result<Option<PersistedWorkspace>> {
        self.one(sql("GET_WORKSPACE"), [id])
    }
    pub fn list_workspaces(&self, project: Option<&str>) -> Result<Vec<PersistedWorkspace>> {
        match project {
            Some(id) => self.rows(sql("LIST_WORKSPACES_FOR_PROJECT"), [id]),
            None => self.rows(sql("LIST_WORKSPACES"), []),
        }
    }
    pub fn delete_workspace(&self, id: &str) -> Result<()> {
        self.db.execute(sql("CLEAR_SESSIONS_WORKSPACE"), [id])?;
        self.db.execute(sql("DELETE_WORKSPACE"), [id])?;
        Ok(())
    }
    pub fn count_sessions_for_workspace(&self, id: &str) -> Result<i64> {
        Ok(self
            .db
            .query_row(sql("COUNT_SESSIONS_FOR_WORKSPACE"), [id], |r| r.get(0))?)
    }
    pub fn upsert_pair_session(&self, id: &str, title: &str, cwd: &str) -> Result<()> {
        valid_id(id)?;
        self.db.execute(
            sql("UPSERT_PAIR"),
            params![id, title, cwd, self.now(), self.now()],
        )?;
        self.write_pair_metadata(id)
    }
    pub fn touch_pair_session(&self, id: &str) -> Result<()> {
        self.db
            .execute(sql("TOUCH_PAIR"), params![self.now(), id])?;
        self.write_pair_metadata(id)
    }
    pub fn set_pair_title_if_empty(&self, id: &str, title: &str) -> Result<()> {
        if !title.is_empty() {
            self.db
                .execute(sql("SET_PAIR_TITLE_IF_EMPTY"), params![title, id])?;
            self.write_pair_metadata(id)?;
        }
        Ok(())
    }
    pub fn pin_pair_session(&self, id: &str, at: Option<i64>) -> Result<()> {
        self.db.execute(
            sql("PIN_PAIR"),
            params![at.unwrap_or_else(|| self.now()), id],
        )?;
        self.write_pair_metadata(id)
    }
    pub fn unpin_pair_session(&self, id: &str) -> Result<()> {
        self.db.execute(sql("UNPIN_PAIR"), [id])?;
        self.write_pair_metadata(id)
    }
    pub fn archive_pair_session(&self, id: &str) -> Result<()> {
        self.db
            .execute(sql("ARCHIVE_PAIR"), params![self.now(), id])?;
        self.write_pair_metadata(id)
    }
    pub fn unarchive_pair_session(&self, id: &str) -> Result<()> {
        self.db.execute(sql("UNARCHIVE_PAIR"), [id])?;
        self.write_pair_metadata(id)
    }
    pub fn get_pair_session(&self, id: &str) -> Result<Option<PersistedPairSession>> {
        self.one(sql("GET_PAIR"), [id])
    }
    pub fn list_pair_members(&self, id: &str) -> Result<Vec<PersistedSession>> {
        self.rows(sql("LIST_PAIR_MEMBERS"), [id])
    }
    pub fn list_pair_groups(&self) -> Result<Vec<PersistedPairGroup>> {
        let rows: Vec<PersistedPairSession> = self.rows(sql("LIST_PAIRS"), [])?;
        rows.into_iter()
            .map(|pair| {
                Ok(PersistedPairGroup {
                    members: self.list_pair_members(&pair.id)?,
                    pair,
                })
            })
            .collect()
    }
    pub fn save_pair_group(
        &self,
        id: &str,
        title: &str,
        cwd: &str,
        members: &[SessionInput],
    ) -> Result<()> {
        self.upsert_pair_session(id, title, cwd)?;
        for m in members {
            let mut m = m.clone();
            m.pair_id = Some(id.into());
            if m.cwd.is_empty() {
                m.cwd = cwd.into();
            }
            self.upsert_session(&m)?;
        }
        Ok(())
    }
    pub fn append_event(&self, id: &str, kind: &str, data: &Value) -> Result<bool> {
        if self.index_status.dedupe == "fallback" && kind == "openma_event" {
            if let Some(event_id) = data.get("event_id").and_then(Value::as_str) {
                let q = format!(
                    "SELECT COUNT(*) FROM events WHERE session_id=? AND type='openma_event' AND {EVENT_ID}=?"
                );
                if self
                    .db
                    .query_row(&q, params![id, event_id], |r| r.get::<_, i64>(0))?
                    > 0
                {
                    return Ok(false);
                }
            }
        }
        let ordinal: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM events WHERE session_id=?",
            [id],
            |r| r.get(0),
        )?;
        let ts = self.now();
        let encoded = serde_json::to_string(data)?;
        let changed = self.db.execute(
            sql("APPEND_EVENT"),
            params![id, kind, encoded.as_bytes(), ts],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let session = self
            .get_session(id)?
            .context("missing session for transcript")?;
        valid_id(id)?;
        let dir = self.transcript_dir(session.created_at)?;
        fs::create_dir_all(&dir)?;
        let line = json!({"schema_version":"backchat.session_event.v1","seq":ordinal+1,"type":kind,"ts":ts,"data":data,"source":"desktop"});
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{id}.jsonl")))?;
        serde_json::to_writer(&mut file, &line)?;
        file.write_all(b"\n")?;
        Ok(true)
    }
    /// Matches the original fixture/import API: transactional SQL only; no file mirror.
    pub fn append_events_tx(&self, id: &str, rows: &[(String, Value)]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let at = self.now();
        for (kind, data) in rows {
            let bytes = serde_json::to_vec(data)?;
            tx.execute(sql("APPEND_EVENT"), params![id, kind, bytes, at])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn load_history(&self, id: &str) -> Result<Vec<PersistedEvent>> {
        self.rows(sql("LOAD_HISTORY"), [id])
    }
    pub fn load_history_page(
        &self,
        id: &str,
        opts: &HistoryPageOptions,
    ) -> Result<Vec<PersistedEvent>> {
        let Some(limit) = opts.limit.filter(|l| *l > 0) else {
            return self.load_history(id);
        };
        let mut rows: Vec<PersistedEvent> = match opts.before_seq {
            Some(before) => self.rows(
                sql("LOAD_HISTORY_BEFORE"),
                params![id, before, limit as i64],
            )?,
            None => self.rows(sql("LOAD_HISTORY_TAIL"), params![id, limit as i64])?,
        };
        rows.reverse();
        let Some(oldest) = rows.first() else {
            return Ok(rows);
        };
        let openers: Vec<Value> =
            self.rows(sql("TURN_START_AT_OR_BEFORE"), params![id, oldest.seq])?;
        let Some(first) = openers.first() else {
            return Ok(rows);
        };
        let mut start = first["seq"].as_i64().unwrap();
        if first["type"] != "user_prompt" {
            if let Some(previous) = openers.get(1).filter(|p| p["type"] == "user_prompt") {
                let prev = previous["seq"].as_i64().unwrap();
                let between: Vec<Value> =
                    self.rows(sql("HAS_ROWS_BETWEEN"), params![id, prev, start])?;
                if between.is_empty() {
                    start = prev;
                }
            }
        }
        if start >= oldest.seq {
            return Ok(rows);
        }
        let count: i64 = self.db.query_row(
            sql("COUNT_ROWS_BETWEEN"),
            params![id, start, oldest.seq],
            |r| r.get(0),
        )?;
        if count > limit.saturating_mul(3) as i64 {
            return Ok(rows);
        }
        let mut head: Vec<PersistedEvent> =
            self.rows(sql("LOAD_HISTORY_RANGE"), params![id, start, oldest.seq])?;
        head.extend(rows);
        Ok(head)
    }
    pub fn latest_openma_event_sequence(&self, id: &str) -> Result<i64> {
        let value:Option<i64>=self.db.query_row(&format!("SELECT MAX({EVENT_SEQ}) FROM events WHERE session_id=? AND type='openma_event' AND {EVENT_SEQ}>=0"),[id],|r|r.get(0))?;
        Ok(value
            .filter(|v| *v > 0 && *v <= 9_007_199_254_740_991)
            .unwrap_or(0))
    }
    pub fn explain_event_query_plans(&self) -> Result<Value> {
        let dedupe:Vec<Value>=self.rows(&format!("EXPLAIN QUERY PLAN SELECT 1 FROM events WHERE session_id=? AND type='openma_event' AND {EVENT_ID}=? LIMIT 1"),["s","e"])?;
        let sequence:Vec<Value>=self.rows(&format!("EXPLAIN QUERY PLAN SELECT MAX({EVENT_SEQ}) FROM events WHERE session_id=? AND type='openma_event' AND {EVENT_SEQ}>=0"),["s"])?;
        Ok(
            json!({"dedupe":dedupe.into_iter().map(|v|v["detail"].clone()).collect::<Vec<_>>(),"sequence":sequence.into_iter().map(|v|v["detail"].clone()).collect::<Vec<_>>()}),
        )
    }
    pub fn search_messages(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let query = query
            .split_whitespace()
            .map(|s| format!("\"{}\"*", s.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" ");
        if query.is_empty() {
            return Ok(vec![]);
        }
        self.rows("SELECT f.session_id,f.seq,f.type,f.ts,s.title AS session_title,s.agent_id,snippet(messages_fts,4,'\u{2068}','\u{2069}','…',12) AS snippet FROM messages_fts f JOIN sessions s ON s.id=f.session_id WHERE messages_fts MATCH ? ORDER BY bm25(messages_fts),f.ts DESC LIMIT ?",params![query,limit as i64])
    }
    pub fn ensure_external_coordinator(
        &self,
        project: &str,
        name: &str,
    ) -> Result<(ExternalCoordinator, bool)> {
        let name = truncate(name.trim(), 80);
        if project.is_empty() || name.is_empty() {
            bail!("External coordinator name is required");
        }
        if let Some(c) = self.find_external_coordinator(project, &name)? {
            return Ok((c, false));
        }
        let c = ExternalCoordinator {
            id: format!("coord-{}", &Uuid::new_v4().simple().to_string()[..12]),
            project_id: project.into(),
            name,
            created_at: self.now(),
        };
        self.db.execute(
            sql("INSERT_EXTERNAL_COORDINATOR"),
            params![c.id, c.project_id, c.name, c.created_at],
        )?;
        Ok((c, true))
    }
    pub fn get_external_coordinator(&self, id: &str) -> Result<Option<ExternalCoordinator>> {
        self.one(sql("GET_EXTERNAL_COORDINATOR_BY_ID"), [id])
    }
    pub fn find_external_coordinator(
        &self,
        project: &str,
        name: &str,
    ) -> Result<Option<ExternalCoordinator>> {
        self.one(
            sql("GET_EXTERNAL_COORDINATOR_BY_NAME"),
            params![project, truncate(name.trim(), 80)],
        )
    }
    pub fn list_external_coordinators(
        &self,
        project: Option<&str>,
    ) -> Result<Vec<ExternalCoordinator>> {
        match project.filter(|s| !s.is_empty()) {
            Some(p) => self.rows(sql("LIST_EXTERNAL_COORDINATORS_FOR_PROJECT"), [p]),
            None => self.rows(sql("LIST_EXTERNAL_COORDINATORS"), []),
        }
    }
    pub fn list_sessions_for_external_coordinator(
        &self,
        c: &ExternalCoordinator,
    ) -> Result<Vec<PersistedSession>> {
        self.rows(
            sql("LIST_SESSIONS_FOR_EXTERNAL_CLIENT"),
            params![c.project_id, c.name],
        )
    }
    pub fn insert_external_task(
        &self,
        project: &str,
        c: &ExternalCoordinator,
        command_id: &str,
        kind: &str,
        text: &str,
        worker: Option<&str>,
    ) -> Result<ExternalTask> {
        if let Some(task) = self.one(sql("GET_EXTERNAL_TASK_BY_COMMAND"), [command_id])? {
            return Ok(task);
        }
        if !matches!(
            kind,
            "message" | "delegate" | "steer" | "cancel" | "complete"
        ) {
            bail!("Invalid external task type");
        }
        let t = ExternalTask {
            id: format!("task-{}", Uuid::new_v4()),
            project_id: project.into(),
            coordinator_id: c.id.clone(),
            coordinator_name: c.name.clone(),
            command_id: command_id.into(),
            r#type: kind.into(),
            text: text.into(),
            worker_id: worker.map(str::to_owned),
            status: "submitted".into(),
            created_at: self.now(),
        };
        self.db.execute(
            sql("INSERT_EXTERNAL_TASK"),
            params![
                t.id,
                t.project_id,
                t.coordinator_id,
                t.coordinator_name,
                t.command_id,
                t.r#type,
                t.text,
                t.worker_id,
                t.status,
                t.created_at
            ],
        )?;
        Ok(t)
    }
    pub fn list_external_tasks(
        &self,
        project: Option<&str>,
        client: Option<&str>,
    ) -> Result<Vec<ExternalTask>> {
        let rows: Vec<ExternalTask> = match project.filter(|s| !s.is_empty()) {
            Some(p) => self.rows(sql("LIST_EXTERNAL_TASKS_FOR_PROJECT"), [p])?,
            None => self.rows(sql("LIST_EXTERNAL_TASKS"), [])?,
        };
        let name = client.map(str::trim).filter(|s| !s.is_empty());
        Ok(rows
            .into_iter()
            .filter(|t| name.is_none_or(|n| t.coordinator_name == n))
            .collect())
    }
    pub fn get_external_task(&self, id: &str) -> Result<Option<ExternalTask>> {
        self.one(sql("GET_EXTERNAL_TASK_BY_ID"), [id])
    }
    pub fn list_external_task_notes(&self, id: &str) -> Result<Vec<ExternalTaskNote>> {
        self.rows(sql("LIST_EXTERNAL_TASK_NOTES"), [id])
    }
    pub fn append_external_task_note(
        &self,
        id: &str,
        kind: &str,
        text: &str,
    ) -> Result<ExternalTaskNote> {
        if !matches!(kind, "steer" | "cancel") {
            bail!("Invalid note kind");
        }
        let at = self.now();
        self.db.execute(
            sql("INSERT_EXTERNAL_TASK_NOTE"),
            params![id, kind, text, at],
        )?;
        Ok(ExternalTaskNote {
            id: self.db.last_insert_rowid(),
            task_id: id.into(),
            kind: kind.into(),
            text: text.into(),
            created_at: at,
        })
    }
    pub fn set_external_task_status(&self, id: &str, status: &str) -> Result<()> {
        if !matches!(status, "submitted" | "cancelled") {
            bail!("Invalid task status");
        }
        self.db
            .execute(sql("SET_EXTERNAL_TASK_STATUS"), params![status, id])?;
        Ok(())
    }
    pub fn remove_external_coordinator(&self, id: &str, delete_threads: bool) -> Result<Value> {
        let c = self
            .get_external_coordinator(id)?
            .with_context(|| format!("External coordinator not found: {id}"))?;
        let sessions = self.list_sessions_for_external_coordinator(&c)?;
        let tasks: Vec<ExternalTask> =
            self.rows(sql("LIST_EXTERNAL_TASKS_FOR_COORDINATOR"), [id])?;
        if delete_threads {
            for s in &sessions {
                self.delete_session(&s.id)?;
            }
            self.db
                .execute(sql("DELETE_EXTERNAL_TASKS_FOR_COORDINATOR"), [id])?;
        }
        self.db.execute(sql("DELETE_EXTERNAL_COORDINATOR"), [id])?;
        Ok(
            json!({"id":c.id,"project_id":c.project_id,"name":c.name,"removed":true,"sessions_deleted":if delete_threads{sessions.into_iter().map(|s|s.id).collect::<Vec<_>>()}else{vec![]},"tasks_deleted":if delete_threads{tasks.len()}else{0}}),
        )
    }
    fn transcript_dir(&self, created: i64) -> Result<PathBuf> {
        let date = DateTime::<Utc>::from_timestamp_millis(created)
            .context("invalid session creation time")?;
        Ok(self
            .root
            .join("transcripts")
            .join(date.format("%Y/%m/%d").to_string()))
    }
    fn write_session_metadata(&self, id: &str) -> Result<()> {
        let Some(s) = self.get_session(id)? else {
            return Ok(());
        };
        valid_id(id)?;
        let mut meta = json!({"schema_version":"backchat.session_meta.v1","session_id":s.id,"agent_id":s.agent_id,"acp_session_id":s.acp_session_id,"title":s.title,"title_manually_set":s.title_manually_set,"created_at":s.created_at,"last_used_at":s.last_used_at,"pair_id":s.pair_id.unwrap_or_default(),"project_id":s.project_id.unwrap_or_default(),"external_client":s.external_client.unwrap_or_default(),"permission_policy":s.permission_policy.unwrap_or_default(),"parent_session_id":s.parent_session_id.unwrap_or_default(),"fork_kind":s.fork_kind.unwrap_or_default(),"workdir":s.cwd});
        if let Some(dirs) = s.additional_directories {
            meta["additional_directories"] = json!(dirs);
        }
        let dir = self.transcript_dir(s.created_at)?;
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join(format!("{id}.meta.toml")),
            format!("{}\n", toml::to_string(&meta)?),
        )?;
        Ok(())
    }
    fn write_pair_metadata(&self, id: &str) -> Result<()> {
        let Some(p) = self.get_pair_session(id)? else {
            return Ok(());
        };
        valid_id(id)?;
        let meta = json!({"schema_version":"backchat.pair_session_meta.v1","pair_id":p.id,"title":p.title,"workspace_cwd":p.workspace_cwd,"created_at":p.created_at,"last_used_at":p.last_used_at});
        let dir = self.transcript_dir(p.created_at)?;
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join(format!("{id}.pair.meta.toml")),
            format!("{}\n", toml::to_string(&meta)?),
        )?;
        Ok(())
    }
    pub fn rebuild_from_transcripts(&self) -> Result<RebuildResult> {
        let mut result = RebuildResult::default();
        let base = self.root.join("transcripts");
        if !base.exists() {
            return Ok(result);
        }
        let mut files = vec![];
        collect_meta(&base, &mut files)?;
        files.sort();
        let tx = self.db.unchecked_transaction()?;
        for pair in [true, false] {
            for path in files
                .iter()
                .filter(|p| p.to_string_lossy().ends_with(".pair.meta.toml") == pair)
            {
                let raw: Value = match fs::read_to_string(path)
                    .map_err(anyhow::Error::from)
                    .and_then(|s| Ok(toml::from_str::<Value>(&s)?))
                {
                    Ok(v) => v,
                    Err(e) => {
                        result
                            .diagnostics
                            .push(format!("{}: invalid TOML ({e})", path.display()));
                        continue;
                    }
                };
                let schema = if pair {
                    "backchat.pair_session_meta.v1"
                } else {
                    "backchat.session_meta.v1"
                };
                if raw["schema_version"] != schema {
                    result
                        .diagnostics
                        .push(format!("{}: unsupported metadata schema", path.display()));
                    continue;
                }
                let id = string(&raw, if pair { "pair_id" } else { "session_id" });
                let agent = string(&raw, "agent_id");
                if id.is_empty() || (!pair && agent.is_empty()) {
                    result
                        .diagnostics
                        .push(format!("{}: missing required ID", path.display()));
                    continue;
                }
                if let Err(e) = valid_id(id) {
                    result.diagnostics.push(format!("{}: {e}", path.display()));
                    continue;
                }
                let created = raw["created_at"].as_i64().unwrap_or_else(|| self.now());
                let last = raw["last_used_at"].as_i64().unwrap_or(created);
                if pair {
                    result.pairs_imported+=tx.execute("INSERT OR IGNORE INTO pair_sessions(id,title,workspace_cwd,created_at,last_used_at,archived_at,pinned_at) VALUES(?,?,?,?,?,NULL,NULL)",params![id,string(&raw,"title"),string(&raw,"workspace_cwd"),created,last])?;
                    continue;
                }
                let cwd = if string(&raw, "workdir").is_empty() {
                    self.root
                        .join("sessions")
                        .join(id)
                        .to_string_lossy()
                        .into_owned()
                } else {
                    string(&raw, "workdir").into()
                };
                let dirs = raw
                    .get("additional_directories")
                    .filter(|v| v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
                    .map(serde_json::to_string)
                    .transpose()?;
                let inserted=tx.execute("INSERT OR IGNORE INTO sessions(id,agent_id,cwd,acp_session_id,title,last_used_at,created_at,archived_at,pinned_at,pair_id,additional_directories_json) VALUES(?,?,?,?,?,?,?,NULL,NULL,?,?)",params![id,agent,cwd,string(&raw,"acp_session_id"),string(&raw,"title"),last,created,nonempty(string(&raw,"pair_id")),dirs])?;
                result.sessions_imported += inserted;
                if inserted > 0 {
                    let parent = nonempty(string(&raw, "parent_session_id"));
                    let fork = nonempty(string(&raw, "fork_kind"))
                        .filter(|f| matches!(*f, "session" | "message"));
                    if parent.is_some() || fork.is_some() {
                        tx.execute(
                            "UPDATE sessions SET parent_session_id=?,fork_kind=? WHERE id=?",
                            params![parent, fork, id],
                        )?;
                    }
                }
                let count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM events WHERE session_id=?",
                    [id],
                    |r| r.get(0),
                )?;
                if count > 0 {
                    continue;
                }
                let transcript = PathBuf::from(
                    path.to_string_lossy()
                        .trim_end_matches(".meta.toml")
                        .to_string()
                        + ".jsonl",
                );
                let content = match fs::read_to_string(&transcript) {
                    Ok(s) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        result.diagnostics.push(format!(
                            "{}: missing transcript for {id}",
                            transcript.display()
                        ));
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                for (i, line) in content.lines().enumerate() {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    let event: Value = match serde_json::from_str(line) {
                        Ok(v) => v,
                        Err(e) => {
                            result.diagnostics.push(format!(
                                "{}:{}: invalid JSON ({e})",
                                transcript.display(),
                                i + 1
                            ));
                            continue;
                        }
                    };
                    if event["seq"].as_f64().unwrap_or(0.) <= 0.
                        || string(&event, "type").is_empty()
                    {
                        result.diagnostics.push(format!(
                            "{}:{}: missing seq or type",
                            transcript.display(),
                            i + 1
                        ));
                        continue;
                    }
                    let data = event.get("data").cloned().unwrap_or_else(|| json!({}));
                    let data = serde_json::to_vec(&data)?;
                    result.events_imported += tx.execute(
                        sql("APPEND_EVENT"),
                        params![
                            id,
                            string(&event, "type"),
                            data,
                            event["ts"].as_i64().unwrap_or(last)
                        ],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(result)
    }
    fn migrate_legacy_paths(&self) -> Result<()> {
        if self.root.file_name().is_none_or(|n| n != ".oma") {
            return Ok(());
        }
        let parent = self.root.parent().unwrap_or(Path::new("."));
        let old = parent
            .join(".openma/sessions")
            .to_string_lossy()
            .into_owned();
        let new = self.root.join("sessions").to_string_lossy().into_owned();
        let replace = |value: &str| -> String {
            if value == old {
                new.clone()
            } else if let Some(tail) =
                value.strip_prefix(&(old.clone() + std::path::MAIN_SEPARATOR_STR))
            {
                format!("{new}{}{tail}", std::path::MAIN_SEPARATOR)
            } else {
                value.into()
            }
        };
        let mut sessions = vec![];
        let mut pairs = vec![];
        let tx = self.db.unchecked_transaction()?;
        for v in read_rows::<Value>(&tx, "SELECT id,cwd FROM sessions", [])? {
            let id = string(&v, "id");
            let cwd = string(&v, "cwd");
            let changed = replace(cwd);
            if changed != cwd {
                tx.execute("UPDATE sessions SET cwd=? WHERE id=?", params![changed, id])?;
                sessions.push(id.to_owned());
            }
        }
        for v in read_rows::<Value>(&tx, "SELECT id,workspace_cwd FROM pair_sessions", [])? {
            let id = string(&v, "id");
            let cwd = string(&v, "workspace_cwd");
            let changed = replace(cwd);
            if changed != cwd {
                tx.execute(
                    "UPDATE pair_sessions SET workspace_cwd=? WHERE id=?",
                    params![changed, id],
                )?;
                pairs.push(id.to_owned());
            }
        }
        for v in read_rows::<Value>(&tx, "SELECT task_id,state_json FROM side_workspaces", [])? {
            if let Ok(mut state) = serde_json::from_str::<Value>(string(&v, "state_json")) {
                replace_strings(&mut state, &replace);
                let encoded = serde_json::to_string(&state)?;
                if encoded != string(&v, "state_json") {
                    tx.execute(
                        "UPDATE side_workspaces SET state_json=? WHERE task_id=?",
                        params![encoded, string(&v, "task_id")],
                    )?;
                }
            }
        }
        tx.commit()?;
        for id in sessions {
            self.write_session_metadata(&id)?;
        }
        for id in pairs {
            self.write_pair_metadata(&id)?;
        }
        Ok(())
    }
    pub fn activity_stats(&self, at: Option<i64>, days: Option<usize>) -> Result<Value> {
        let at = at.unwrap_or_else(|| self.now());
        let days = days.unwrap_or(365).max(1);
        let today = DateTime::<Utc>::from_timestamp_millis(at)
            .context("invalid activity date")?
            .date_naive();
        let first = today - Duration::days((days - 1) as i64);
        let totals:Value=self.one("SELECT COUNT(DISTINCT CASE WHEN pair_id IS NULL THEN id ELSE pair_id END) AS total_tasks,COUNT(*) AS total_runs,COUNT(DISTINCT agent_id) AS total_harnesses FROM sessions",[])?.unwrap();
        let events:Value=self.one("SELECT COALESCE(SUM(CASE WHEN type='user_prompt' THEN 1 ELSE 0 END),0) AS total_turns,COALESCE(SUM(CASE WHEN type='tool_call' THEN 1 ELSE 0 END),0) AS total_tool_calls FROM events",[])?.unwrap();
        let active:Vec<Value>=self.rows("SELECT DISTINCT date(ts / 1000,'unixepoch') AS date FROM events WHERE type='user_prompt' ORDER BY date ASC",[])?;
        let active: HashSet<_> = active.iter().filter_map(|v| v["date"].as_str()).collect();
        let mut longest = 0;
        let mut run = 0;
        let mut ordered: Vec<_> = active.iter().copied().collect();
        ordered.sort();
        let mut previous = None;
        for day in &ordered {
            let date = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")?;
            run = if previous.is_some_and(|p| p + Duration::days(1) == date) {
                run + 1
            } else {
                1
            };
            longest = longest.max(run);
            previous = Some(date);
        }
        let mut cursor = if active.contains(today.to_string().as_str()) {
            today
        } else {
            today - Duration::days(1)
        };
        let mut current = 0;
        while active.contains(cursor.to_string().as_str()) {
            current += 1;
            cursor -= Duration::days(1);
        }
        let daily_tasks:Vec<Value>=self.rows("SELECT date(created_at / 1000,'unixepoch') AS date,COUNT(DISTINCT CASE WHEN pair_id IS NULL THEN id ELSE pair_id END) AS tasks FROM sessions WHERE date(created_at / 1000,'unixepoch')>=? GROUP BY date",[first.to_string()])?;
        let daily_events:Vec<Value>=self.rows("SELECT date(ts / 1000,'unixepoch') AS date,SUM(CASE WHEN type='user_prompt' THEN 1 ELSE 0 END) AS turns,SUM(CASE WHEN type='tool_call' THEN 1 ELSE 0 END) AS tool_calls FROM events WHERE date(ts / 1000,'unixepoch')>=? GROUP BY date",[first.to_string()])?;
        let daily:Vec<_>=(0..days).map(|offset|{let date=(first+Duration::days(offset as i64)).to_string();let t=daily_tasks.iter().find(|v|v["date"]==date);let e=daily_events.iter().find(|v|v["date"]==date);json!({"date":date,"tasks":t.and_then(|v|v["tasks"].as_i64()).unwrap_or(0),"turns":e.and_then(|v|v["turns"].as_i64()).unwrap_or(0),"tool_calls":e.and_then(|v|v["tool_calls"].as_i64()).unwrap_or(0)})}).collect();
        let harnesses:Vec<Value>=self.rows("SELECT s.agent_id AS harness_id,COUNT(DISTINCT CASE WHEN s.pair_id IS NULL THEN s.id ELSE s.pair_id END) AS tasks,COUNT(DISTINCT s.id) AS runs,SUM(CASE WHEN e.type='user_prompt' THEN 1 ELSE 0 END) AS turns,SUM(CASE WHEN e.type='tool_call' THEN 1 ELSE 0 END) AS tool_calls,COUNT(DISTINCT CASE WHEN e.type='user_prompt' THEN date(e.ts / 1000,'unixepoch') END) AS active_days,COALESCE(MAX(CASE WHEN e.type IN ('user_prompt','tool_call') THEN e.ts END),MAX(s.last_used_at)) AS last_active_at FROM sessions s LEFT JOIN events e ON e.session_id=s.id GROUP BY s.agent_id ORDER BY turns DESC,tool_calls DESC,tasks DESC,harness_id ASC",[])?;
        let mut summary = totals.as_object().unwrap().clone();
        summary.extend(events.as_object().unwrap().clone());
        summary.extend(json!({"active_days":active.len(),"current_streak_days":current,"longest_streak_days":longest}).as_object().unwrap().clone());
        Ok(json!({"summary":summary,"daily":daily,"harnesses":harnesses}))
    }
}

fn read_rows<T: DeserializeOwned>(
    db: &Connection,
    query: &str,
    params: impl Params,
) -> Result<Vec<T>> {
    let mut stmt = db.prepare_cached(query)?;
    let names = stmt
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut rows = stmt.query(params)?;
    let mut result = vec![];
    while let Some(row) = rows.next()? {
        let mut obj = Map::new();
        for (i, name) in names.iter().enumerate() {
            let val = match row.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(n) => json!(n),
                ValueRef::Text(s) => Value::String(std::str::from_utf8(s)?.into()),
                ValueRef::Blob(b) => json!(b),
            };
            obj.insert(name.clone(), val);
        }
        if let Some(v) = obj.remove("additional_directories_json") {
            let parsed = v
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .filter(|v| v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
                .unwrap_or(Value::Null);
            obj.insert("additional_directories".into(), parsed);
        }
        for (key, out) in [
            ("source_folders_json", "source_folders"),
            ("source_directories_json", "source_directories"),
            ("roots_json", "roots"),
            ("worktrees_json", "worktrees"),
        ] {
            if let Some(v) = obj.remove(key) {
                let mut parsed = v
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or_else(|| json!([]));
                if key == "source_folders_json" {
                    parsed = json!(
                        parsed
                            .as_array()
                            .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
                            .unwrap_or_default()
                    );
                }
                obj.insert(out.into(), parsed);
            }
        }
        if obj.contains_key("source_folders") && obj.contains_key("primary_folder") {
            let folders: Vec<String> =
                serde_json::from_value(obj["source_folders"].clone()).unwrap_or_default();
            let (folders, primary) =
                normalize_project_folders(&folders, obj["primary_folder"].as_str());
            obj.insert("source_folders".into(), json!(folders));
            obj.insert("primary_folder".into(), json!(primary));
        }
        if let Some(v) = obj.get_mut("parent_session_id") {
            if v.as_str() == Some("") {
                *v = Value::Null;
            }
        }
        if let Some(v) = obj.get_mut("fork_kind") {
            if !matches!(v.as_str(), Some("session" | "message")) {
                *v = Value::Null;
            }
        }
        result.push(serde_json::from_value(Value::Object(obj))?);
    }
    Ok(result)
}
fn columns(db: &Connection, table: &str) -> Result<HashSet<String>> {
    let mut stmt = db.prepare(&format!("PRAGMA table_info({table})"))?;
    let values = stmt
        .query_map([], |r| r.get(1))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(values)
}
fn migrate_coordinators(db: &Connection) -> Result<()> {
    let cols = columns(db, "external_coordinators")?;
    if cols.is_empty() {
        db.execute_batch(sql("EXTERNAL_COORDINATORS_SQL"))?;
    } else if !cols.contains("name") {
        let legacy: Vec<Value> = read_rows(
            db,
            "SELECT project_id,client,updated_at FROM external_coordinators",
            [],
        )?;
        db.execute_batch("DROP TABLE external_coordinators")?;
        db.execute_batch(sql("EXTERNAL_COORDINATORS_SQL"))?;
        for row in legacy {
            let name = truncate(string(&row, "client").trim(), 80);
            let project = string(&row, "project_id");
            if project.is_empty() || name.is_empty() {
                continue;
            }
            db.execute(
                "INSERT INTO external_coordinators(id,project_id,name,created_at) VALUES(?,?,?,?)",
                params![
                    format!("coord-{}", &Uuid::new_v4().simple().to_string()[..12]),
                    project,
                    name,
                    row["updated_at"].as_i64().unwrap_or(0)
                ],
            )?;
        }
    }
    db.execute_batch(sql("EXTERNAL_TASKS_SQL"))?;
    Ok(())
}
fn ensure_event_indexes(db: &Connection) -> Result<EventIndexStatus> {
    let started = Instant::now();
    let indexes: Vec<Value> = read_rows(db, "PRAGMA index_list(events)", [])?;
    let existing = indexes
        .iter()
        .find(|v| v["name"] == "events_openma_event_id_idx");
    let mut fallback = false;
    let mut built = false;
    if let Some(i) = existing {
        fallback = i["unique"] != 1;
    } else {
        built = true;
        match db.execute_batch(&format!("CREATE UNIQUE INDEX events_openma_event_id_idx ON events(session_id,{EVENT_ID}) WHERE type='openma_event'")){Ok(())=>{},Err(rusqlite::Error::SqliteFailure(err,_))if err.code==rusqlite::ErrorCode::ConstraintViolation=>fallback=true,Err(e)=>return Err(e.into())}
    }
    let duplicates = if fallback {
        let n=db.query_row(&format!("SELECT COUNT(*) FROM(SELECT 1 FROM events WHERE type='openma_event' AND {EVENT_ID} IS NOT NULL GROUP BY session_id,{EVENT_ID} HAVING COUNT(*)>1)"),[],|r|r.get(0))?;
        db.execute_batch(&format!("CREATE INDEX IF NOT EXISTS events_openma_event_id_idx ON events(session_id,{EVENT_ID}) WHERE type='openma_event'"))?;
        n
    } else {
        0
    };
    if !indexes.iter().any(|v| v["name"] == "events_openma_seq_idx") {
        built = true;
        db.execute_batch(&format!("CREATE INDEX events_openma_seq_idx ON events(session_id,{EVENT_SEQ}) WHERE type='openma_event'"))?;
    }
    Ok(EventIndexStatus {
        dedupe: if fallback { "fallback" } else { "unique" }.into(),
        duplicates,
        build_ms: if built {
            started.elapsed().as_millis()
        } else {
            0
        },
    })
}
pub fn normalize_project_folders(
    folders: &[String],
    primary: Option<&str>,
) -> (Vec<String>, String) {
    let mut folders = dedup(
        folders
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
    );
    let primary = primary
        .map(str::trim)
        .filter(|p| folders.iter().any(|f| f == p))
        .map(str::to_owned)
        .unwrap_or_else(|| folders.first().cloned().unwrap_or_default());
    if !primary.is_empty() {
        folders.retain(|f| f != &primary);
        folders.insert(0, primary.clone());
    }
    (folders, primary)
}
fn dedup(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|v| seen.insert(v.clone()))
        .collect()
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}
fn nonempty(s: &str) -> Option<&str> {
    if s.is_empty() { None } else { Some(s) }
}
fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
fn valid_id(id: &str) -> Result<()> {
    if id.is_empty() || id == "." || id == ".." || id.contains(['/', '\\', '\0']) {
        bail!("Invalid session file identifier");
    }
    Ok(())
}
fn remove_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn collect_meta(root: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_dir() {
            collect_meta(&entry.path(), out)?;
        } else if ty.is_file() && entry.file_name().to_string_lossy().ends_with(".meta.toml") {
            out.push(entry.path());
        }
    }
    Ok(())
}
fn replace_strings(value: &mut Value, replace: &impl Fn(&str) -> String) {
    match value {
        Value::String(s) => *s = replace(s),
        Value::Array(a) => a.iter_mut().for_each(|v| replace_strings(v, replace)),
        Value::Object(o) => o.values_mut().for_each(|v| replace_strings(v, replace)),
        _ => {}
    }
}

impl SessionStore {
    /// Original workspace artifact shape; other side-tab state remains untouched.
    pub fn workspace_artifacts(&self, id: &str) -> Result<Value> {
        let raw: Option<String> = self
            .db
            .query_row(
                "SELECT state_json FROM side_workspaces WHERE task_id=?",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let state = raw
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .unwrap_or(Value::Null);
        Ok(normalized_artifacts(&state["artifacts"]))
    }
    /// Process-owned artifact updates are atomic with respect to independent windows.
    pub fn merge_workspace_artifacts(&self, id: &str, incoming: &Value) -> Result<Value> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let raw: Option<String> = tx
            .query_row(
                "SELECT state_json FROM side_workspaces WHERE task_id=?",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let mut state=raw.and_then(|s|serde_json::from_str::<Value>(&s).ok()).filter(Value::is_object).unwrap_or_else(||json!({"version":1,"tabs":[],"activeTabId":null,"activeBrowserTabId":null,"sideSessions":[],"subagents":[]}));
        let mut artifacts = normalized_artifacts(&state["artifacts"]);
        for key in ["files", "services", "sources"] {
            let existing = artifacts[key].as_array().unwrap();
            let next = incoming[key].as_array().cloned().unwrap_or_default();
            artifacts[key] = json!(crate::session_artifacts::dedupe(
                existing,
                &next,
                50,
                key == "sources"
            ));
        }
        if state["artifacts"] != artifacts {
            state["artifacts"] = artifacts.clone();
            tx.execute("INSERT INTO side_workspaces(task_id,state_json,updated_at) VALUES(?,?,?) ON CONFLICT(task_id) DO UPDATE SET state_json=excluded.state_json,updated_at=excluded.updated_at",params![id,state.to_string(),self.now()])?;
        }
        tx.commit()?;
        Ok(artifacts)
    }
}
fn normalized_artifacts(value: &Value) -> Value {
    let strings = |key: &str| {
        value[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v.is_string())
            .cloned()
            .collect::<Vec<_>>()
    };
    json!({"files":strings("files"),"services":strings("services"),"sources":value["sources"].as_array().into_iter().flatten().filter(|v|matches!(v["kind"].as_str(),Some("file"|"web"))&&v["uri"].is_string()).cloned().collect::<Vec<_>>()})
}
