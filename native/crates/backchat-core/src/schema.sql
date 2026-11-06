-- Faithful schema from src/main/sql-store.ts. Column migrations run after this file.

    CREATE TABLE IF NOT EXISTS sessions (
      id            TEXT PRIMARY KEY,
      agent_id      TEXT NOT NULL,
      cwd           TEXT NOT NULL,
      acp_session_id TEXT NOT NULL DEFAULT '',
      title         TEXT NOT NULL DEFAULT '',
      title_manually_set INTEGER NOT NULL DEFAULT 0,
      last_used_at  INTEGER NOT NULL,
      created_at    INTEGER NOT NULL,
      archived_at   INTEGER,
      pinned_at     INTEGER,
      pair_id       TEXT,
      project_id    TEXT,
      additional_directories_json TEXT,
      workspace_id  TEXT,
      parent_session_id TEXT,
      fork_kind     TEXT
    );
    CREATE INDEX IF NOT EXISTS sessions_last_used_idx
      ON sessions(archived_at, last_used_at DESC);
    -- Indexes on pinned_at / pair_id are created after the ALTER
    -- migrations below — on a pre-existing db those columns may not
    -- exist yet, and CREATE INDEX here would abort this whole exec.

    -- pair_sessions — the "wrapper" row for a multi-agent chat. Each
    -- pair fans out the user's prompt to N sub-sessions (one row in
    -- the sessions table per member, linked via sessions.pair_id). The
    -- pair itself owns the user-facing title and the cwd policy:
    --   - workspace_cwd != ''  -> shared cwd, every member spawns there
    --   - workspace_cwd == ''  -> per-member cwd auto-allocated under
    --                            ~/.oma/sessions/<sub_id>/
    -- The pair row also acts as the sidebar entry — sub-sessions are
    -- "hidden" rows that exist only to carry events for replay.
    -- "hidden" rows that exist only to carry events for replay.
    CREATE TABLE IF NOT EXISTS pair_sessions (
      id             TEXT PRIMARY KEY,
      title          TEXT NOT NULL DEFAULT '',
      workspace_cwd  TEXT NOT NULL DEFAULT '',
      created_at     INTEGER NOT NULL,
      last_used_at   INTEGER NOT NULL,
      archived_at    INTEGER,
      pinned_at      INTEGER
    );
    CREATE INDEX IF NOT EXISTS pair_sessions_last_used_idx
      ON pair_sessions(archived_at, last_used_at DESC);

    CREATE TABLE IF NOT EXISTS events (
      seq         INTEGER PRIMARY KEY AUTOINCREMENT,
      session_id  TEXT NOT NULL,
      type        TEXT NOT NULL,
      data        TEXT NOT NULL,
      ts          INTEGER NOT NULL,
      FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
    );
    CREATE INDEX IF NOT EXISTS events_session_seq_idx
      ON events(session_id, seq);

    -- Renderer-owned task workspace for the right sidebar. The JSON is
    -- versioned and validated in the renderer; main keeps it opaque so UI
    -- migrations do not require a SQL column migration for every tab field.
    CREATE TABLE IF NOT EXISTS side_workspaces (
      task_id      TEXT PRIMARY KEY,
      state_json   TEXT NOT NULL,
      updated_at   INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS side_workspaces_updated_idx
      ON side_workspaces(updated_at DESC);

    -- A project is a durable container independent of its chats. Roots are
    -- ordered so the first path remains the primary cwd while the remaining
    -- paths become ACP additionalDirectories.
    CREATE TABLE IF NOT EXISTS projects (
      id                   TEXT PRIMARY KEY,
      name                 TEXT NOT NULL,
      source_folders_json  TEXT NOT NULL DEFAULT '[]',
      primary_folder       TEXT NOT NULL DEFAULT '',
      created_at           INTEGER NOT NULL,
      updated_at           INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS projects_updated_idx
      ON projects(updated_at DESC);

    -- Project → Workspace → Worktree. Managed and linked combinations are
    -- stored; live workspaces derive from projects and external ones from git.
    CREATE TABLE IF NOT EXISTS workspaces (
      id                      TEXT PRIMARY KEY,
      project_id              TEXT,
      name                    TEXT NOT NULL,
      kind                    TEXT NOT NULL DEFAULT 'managed',
      branch                  TEXT,
      root_dir                TEXT NOT NULL,
      source_directories_json TEXT NOT NULL DEFAULT '[]',
      roots_json              TEXT NOT NULL DEFAULT '[]',
      worktrees_json          TEXT NOT NULL DEFAULT '[]',
      created_by_session_id   TEXT,
      created_at              INTEGER NOT NULL,
      updated_at              INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS workspaces_project_idx
      ON workspaces(project_id, updated_at DESC);

    -- FTS5 virtual table for Cmd+K message search. Indexes user prompts
    -- + final assistant messages (the only event types with prose worth
    -- searching). Triggers below keep it in sync on every event insert /
    -- session delete; on first launch we'll be empty but new events
    -- populate it from then on. For historical events the user can
    -- rebuild via PRAGMA-driven re-index (out of scope for v0.1; the
    -- FTS just covers forward-going chat).
    CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
      session_id UNINDEXED,
      seq UNINDEXED,
      type UNINDEXED,
      ts UNINDEXED,
      text,
      tokenize = 'unicode61 remove_diacritics 2'
    );

    -- Auto-populate FTS from new persisted events. We only index the
    -- prose types: user_prompt, agent_message, agent_thought. Tool
    -- calls + structural events stay out of search (their JSON is
    -- noise + not useful for "find that chat where I asked X").
    DROP TRIGGER IF EXISTS events_ai_fts;
    CREATE TRIGGER events_ai_fts AFTER INSERT ON events
    WHEN new.type IN ('user_prompt', 'agent_message', 'agent_thought')
      AND json_valid(new.data)
    BEGIN
      INSERT INTO messages_fts(session_id, seq, type, ts, text)
      VALUES (new.session_id, new.seq, new.type, new.ts, json_extract(new.data, '$.text'));
    END;

    -- Canonical rows keep the OpenMA envelope in the data column; index their
    -- provider-neutral text without making the renderer understand SQL.
    -- This separate trigger is additive so existing databases retain the
    -- legacy trigger above during the migration window.
    DROP TRIGGER IF EXISTS events_ai_fts_openma;
    CREATE TRIGGER events_ai_fts_openma AFTER INSERT ON events
    WHEN new.type = 'openma_event'
      AND json_valid(new.data)
      AND json_extract(new.data, '$.type') IN (
        'agent.message',
        'agent.message_chunk',
        'agent.thinking'
      )
      AND json_extract(new.data, '$.data.text') IS NOT NULL
    BEGIN
      INSERT INTO messages_fts(session_id, seq, type, ts, text)
      VALUES (new.session_id, new.seq, new.type, new.ts, json_extract(new.data, '$.data.text'));
    END;

    -- Drop FTS rows when a session is removed (events CASCADE-delete via
    -- the FK; this trigger keeps FTS aligned). messages_fts is a virtual
    -- table so no FK; manual cleanup.
    CREATE TRIGGER IF NOT EXISTS sessions_bd_fts BEFORE DELETE ON sessions
    BEGIN
      DELETE FROM messages_fts WHERE session_id = old.id;
    END;
  
