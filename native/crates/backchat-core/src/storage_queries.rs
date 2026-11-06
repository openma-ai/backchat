// SQL statements preserved verbatim from the original store.
const GET_SESSION: &str = r#"SELECT * FROM sessions WHERE id = ?"#;
const UPSERT: &str = r#"
      INSERT INTO sessions (
        id, agent_id, cwd, acp_session_id, title, last_used_at, created_at,
        pair_id, project_id, additional_directories_json, workspace_id,
        parent_session_id, fork_kind
      )
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(id) DO UPDATE SET
        agent_id       = excluded.agent_id,
        cwd            = excluded.cwd,
        acp_session_id = CASE WHEN excluded.acp_session_id != ''
                              THEN excluded.acp_session_id
                              ELSE sessions.acp_session_id END,
        title          = CASE WHEN excluded.title != ''
                              AND sessions.title_manually_set = 0
                              THEN excluded.title
                              ELSE sessions.title END,
        last_used_at   = excluded.last_used_at,
        pair_id        = COALESCE(excluded.pair_id, sessions.pair_id),
        project_id     = COALESCE(excluded.project_id, sessions.project_id),
        additional_directories_json = COALESCE(
          excluded.additional_directories_json,
          sessions.additional_directories_json
        ),
        workspace_id   = COALESCE(excluded.workspace_id, sessions.workspace_id),
        parent_session_id = COALESCE(excluded.parent_session_id, sessions.parent_session_id),
        fork_kind      = COALESCE(excluded.fork_kind, sessions.fork_kind)
    "#;
const TOUCH: &str = r#"UPDATE sessions SET last_used_at = ? WHERE id = ?"#;
const SET_TITLE: &str = r#"UPDATE sessions SET title = ? WHERE id = ? AND title_manually_set = 0"#;
const RENAME_TITLE: &str = r#"UPDATE sessions SET title = ?, title_manually_set = 1 WHERE id = ?"#;
const ARCHIVE: &str = r#"UPDATE sessions SET archived_at = ? WHERE id = ?"#;
const UNARCHIVE: &str = r#"UPDATE sessions SET archived_at = NULL WHERE id = ?"#;
const PIN: &str = r#"UPDATE sessions SET pinned_at = ? WHERE id = ?"#;
const UNPIN: &str = r#"UPDATE sessions SET pinned_at = NULL WHERE id = ?"#;
const LIST_FOR_SIDEBAR: &str = r#"
      SELECT * FROM sessions
      WHERE archived_at IS NULL AND pair_id IS NULL
      ORDER BY
        CASE WHEN pinned_at IS NOT NULL THEN 0 ELSE 1 END,
        CASE WHEN pinned_at IS NOT NULL THEN pinned_at END DESC,
        last_used_at DESC
    "#;
const LIST: &str = r#"
      SELECT * FROM sessions
      WHERE archived_at IS NULL AND pair_id IS NULL
      ORDER BY last_used_at DESC
      LIMIT ?
    "#;
const LIST_BY_PROJECT: &str = r#"
      SELECT * FROM sessions
      WHERE archived_at IS NULL AND project_id = ?
    "#;
const LIST_BY_WORKSPACE: &str = r#"
      SELECT * FROM sessions
      WHERE archived_at IS NULL AND workspace_id = ?
    "#;
const LIST_ARCHIVED: &str = r#"
      SELECT * FROM sessions
      WHERE archived_at IS NOT NULL
      ORDER BY archived_at DESC
    "#;
const DELETE_ROW: &str = r#"DELETE FROM sessions WHERE id = ?"#;
const APPEND_EVENT: &str = r#"INSERT INTO events (session_id, type, data, ts)
       VALUES (?, ?, CAST(? AS TEXT), ?)
       ON CONFLICT DO NOTHING"#;
const SESSION_EVENT_COUNT: &str = r#"SELECT COUNT(*) AS count FROM events WHERE session_id = ?"#;
const LOAD_HISTORY: &str = r#"SELECT * FROM events WHERE session_id = ? ORDER BY seq ASC"#;
const LOAD_HISTORY_TAIL: &str = r#"SELECT * FROM events WHERE session_id = ? ORDER BY seq DESC LIMIT ?"#;
const LOAD_HISTORY_BEFORE: &str = r#"SELECT * FROM events WHERE session_id = ? AND seq < ? ORDER BY seq DESC LIMIT ?"#;
const TURN_START_AT_OR_BEFORE: &str = r#"
      SELECT seq, type FROM events
      WHERE session_id = ? AND seq <= ?
        AND (type = 'user_prompt' OR (
          type = 'openma_event'
          AND json_extract(data, '$.type') = 'user.message'
          AND json_extract(data, '$.data.input_kind') = 'prompt'))
      ORDER BY seq DESC LIMIT 2
    "#;
const LOAD_HISTORY_RANGE: &str = r#"SELECT * FROM events WHERE session_id = ? AND seq >= ? AND seq < ? ORDER BY seq ASC"#;
const HAS_ROWS_BETWEEN: &str = r#"SELECT 1 FROM events WHERE session_id = ? AND seq > ? AND seq < ? LIMIT 1"#;
const COUNT_ROWS_BETWEEN: &str = r#"SELECT COUNT(*) AS count FROM events WHERE session_id = ? AND seq >= ? AND seq < ?"#;
const SAVE_SIDE_WORKSPACE: &str = r#"
      INSERT INTO side_workspaces (task_id, state_json, updated_at)
      VALUES (?, ?, ?)
      ON CONFLICT(task_id) DO UPDATE SET
        state_json = excluded.state_json,
        updated_at = excluded.updated_at
    "#;
const LIST_SIDE_WORKSPACES: &str = r#"SELECT * FROM side_workspaces ORDER BY updated_at ASC"#;
const DELETE_SIDE_WORKSPACE: &str = r#"DELETE FROM side_workspaces WHERE task_id = ?"#;
const SAVE_PROJECT: &str = r#"
      INSERT INTO projects (
        id, name, source_folders_json, primary_folder, created_at, updated_at
      )
      VALUES (?, ?, ?, ?, ?, ?)
      ON CONFLICT(id) DO UPDATE SET
        name = excluded.name,
        source_folders_json = excluded.source_folders_json,
        primary_folder = excluded.primary_folder,
        updated_at = excluded.updated_at
    "#;
const GET_PROJECT: &str = r#"SELECT * FROM projects WHERE id = ?"#;
const LIST_PROJECTS: &str = r#"SELECT * FROM projects ORDER BY updated_at DESC"#;
const UNLINK_PROJECT_SESSIONS: &str = r#"UPDATE sessions SET project_id = NULL WHERE project_id = ?"#;
const DELETE_PROJECT: &str = r#"DELETE FROM projects WHERE id = ?"#;
const SAVE_WORKSPACE: &str = r#"
      INSERT INTO workspaces (
        id, project_id, name, kind, branch, root_dir, source_directories_json,
        roots_json, worktrees_json, created_by_session_id, created_at, updated_at
      )
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(id) DO UPDATE SET
        project_id = excluded.project_id,
        name = excluded.name,
        kind = excluded.kind,
        branch = excluded.branch,
        root_dir = excluded.root_dir,
        source_directories_json = excluded.source_directories_json,
        roots_json = excluded.roots_json,
        worktrees_json = excluded.worktrees_json,
        updated_at = excluded.updated_at
    "#;
const GET_WORKSPACE: &str = r#"SELECT * FROM workspaces WHERE id = ?"#;
const LIST_WORKSPACES: &str = r#"SELECT * FROM workspaces ORDER BY updated_at DESC"#;
const LIST_WORKSPACES_FOR_PROJECT: &str = r#"SELECT * FROM workspaces WHERE project_id = ? ORDER BY updated_at DESC"#;
const DELETE_WORKSPACE: &str = r#"DELETE FROM workspaces WHERE id = ?"#;
const SET_SESSION_WORKSPACE: &str = r#"UPDATE sessions SET workspace_id = ? WHERE id = ?"#;
const SET_EXTERNAL_CLIENT: &str = r#"UPDATE sessions SET external_client = ? WHERE id = ?"#;
const SET_PERMISSION_POLICY: &str = r#"UPDATE sessions SET permission_policy = ? WHERE id = ?"#;
const INSERT_EXTERNAL_COORDINATOR: &str = r#"
      INSERT INTO external_coordinators (id, project_id, name, created_at)
      VALUES (?, ?, ?, ?)
    "#;
const GET_EXTERNAL_COORDINATOR_BY_NAME: &str = r#"
      SELECT * FROM external_coordinators WHERE project_id = ? AND name = ?
    "#;
const GET_EXTERNAL_COORDINATOR_BY_ID: &str = r#"
      SELECT * FROM external_coordinators WHERE id = ?
    "#;
const LIST_EXTERNAL_COORDINATORS: &str = r#"
      SELECT * FROM external_coordinators ORDER BY created_at ASC
    "#;
const LIST_EXTERNAL_COORDINATORS_FOR_PROJECT: &str = r#"
      SELECT * FROM external_coordinators WHERE project_id = ? ORDER BY created_at ASC
    "#;
const DELETE_EXTERNAL_COORDINATOR: &str = r#"DELETE FROM external_coordinators WHERE id = ?"#;
const DELETE_EXTERNAL_COORDINATORS_FOR_PROJECT: &str = r#"
      DELETE FROM external_coordinators WHERE project_id = ?
    "#;
const INSERT_EXTERNAL_TASK: &str = r#"
      INSERT INTO external_tasks (
        id, project_id, coordinator_id, coordinator_name, command_id,
        type, text, worker_id, status, created_at
      )
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    "#;
const GET_EXTERNAL_TASK_BY_COMMAND: &str = r#"
      SELECT * FROM external_tasks WHERE command_id = ?
    "#;
const GET_EXTERNAL_TASK_BY_ID: &str = r#"SELECT * FROM external_tasks WHERE id = ?"#;
const SET_EXTERNAL_TASK_STATUS: &str = r#"UPDATE external_tasks SET status = ? WHERE id = ?"#;
const INSERT_EXTERNAL_TASK_NOTE: &str = r#"
      INSERT INTO external_task_notes (task_id, kind, text, created_at)
      VALUES (?, ?, ?, ?)
    "#;
const LIST_EXTERNAL_TASK_NOTES: &str = r#"
      SELECT * FROM external_task_notes WHERE task_id = ? ORDER BY id ASC
    "#;
const LIST_EXTERNAL_TASKS: &str = r#"
      SELECT * FROM external_tasks ORDER BY created_at ASC
    "#;
const LIST_EXTERNAL_TASKS_FOR_PROJECT: &str = r#"
      SELECT * FROM external_tasks WHERE project_id = ? ORDER BY created_at ASC
    "#;
const LIST_EXTERNAL_TASKS_FOR_COORDINATOR: &str = r#"
      SELECT * FROM external_tasks WHERE coordinator_id = ?
    "#;
const DELETE_EXTERNAL_TASKS_FOR_COORDINATOR: &str = r#"
      DELETE FROM external_tasks WHERE coordinator_id = ?
    "#;
const DELETE_EXTERNAL_TASKS_FOR_PROJECT: &str = r#"
      DELETE FROM external_tasks WHERE project_id = ?
    "#;
const LIST_SESSIONS_FOR_EXTERNAL_CLIENT: &str = r#"
      SELECT * FROM sessions
      WHERE project_id = ? AND external_client = ?
    "#;
const CLEAR_SESSIONS_WORKSPACE: &str = r#"UPDATE sessions SET workspace_id = NULL WHERE workspace_id = ?"#;
const COUNT_SESSIONS_FOR_WORKSPACE: &str = r#"SELECT COUNT(*) AS n FROM sessions WHERE workspace_id = ?"#;
const UPSERT_PAIR: &str = r#"
      INSERT INTO pair_sessions (id, title, workspace_cwd, created_at, last_used_at)
      VALUES (?, ?, ?, ?, ?)
      ON CONFLICT(id) DO UPDATE SET
        title         = CASE WHEN excluded.title != ''
                             THEN excluded.title
                             ELSE pair_sessions.title END,
        workspace_cwd = excluded.workspace_cwd,
        last_used_at  = excluded.last_used_at
    "#;
const TOUCH_PAIR: &str = r#"UPDATE pair_sessions SET last_used_at = ? WHERE id = ?"#;
const SET_PAIR_TITLE_IF_EMPTY: &str = r#"UPDATE pair_sessions SET title = ? WHERE id = ? AND (title IS NULL OR title = '')"#;
const PIN_PAIR: &str = r#"UPDATE pair_sessions SET pinned_at = ? WHERE id = ?"#;
const UNPIN_PAIR: &str = r#"UPDATE pair_sessions SET pinned_at = NULL WHERE id = ?"#;
const ARCHIVE_PAIR: &str = r#"UPDATE pair_sessions SET archived_at = ? WHERE id = ?"#;
const UNARCHIVE_PAIR: &str = r#"UPDATE pair_sessions SET archived_at = NULL WHERE id = ?"#;
const GET_PAIR: &str = r#"SELECT * FROM pair_sessions WHERE id = ?"#;
const LIST_PAIRS: &str = r#"
      SELECT * FROM pair_sessions
      WHERE archived_at IS NULL
      ORDER BY last_used_at DESC
    "#;
const LIST_PAIR_MEMBERS: &str = r#"SELECT * FROM sessions WHERE pair_id = ? ORDER BY created_at ASC"#;
const EXTERNAL_COORDINATORS_SQL: &str = r#"
  CREATE TABLE external_coordinators (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE(project_id, name)
  );
  CREATE INDEX IF NOT EXISTS external_coordinators_project_idx
    ON external_coordinators(project_id);
"#;
const EXTERNAL_TASKS_SQL: &str = r#"
  CREATE TABLE IF NOT EXISTS external_tasks (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    coordinator_id TEXT NOT NULL,
    coordinator_name TEXT NOT NULL,
    command_id TEXT NOT NULL UNIQUE,
    type TEXT NOT NULL,
    text TEXT NOT NULL,
    worker_id TEXT,
    status TEXT NOT NULL,
    created_at INTEGER NOT NULL
  );
  CREATE INDEX IF NOT EXISTS external_tasks_project_idx
    ON external_tasks(project_id);
  CREATE INDEX IF NOT EXISTS external_tasks_coordinator_idx
    ON external_tasks(coordinator_id);
  CREATE TABLE IF NOT EXISTS external_task_notes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    text TEXT NOT NULL,
    created_at INTEGER NOT NULL
  );
  CREATE INDEX IF NOT EXISTS external_task_notes_task_idx
    ON external_task_notes(task_id, id);
"#;
