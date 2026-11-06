PRAGMA foreign_keys = ON;
      CREATE TABLE IF NOT EXISTS tasks (
        id TEXT PRIMARY KEY, scope TEXT NOT NULL, remote_id TEXT NOT NULL,
        data TEXT NOT NULL, cursor INTEGER NOT NULL DEFAULT 0, UNIQUE(scope, remote_id)
      );
      CREATE TABLE IF NOT EXISTS events (
        task_id TEXT NOT NULL REFERENCES tasks(id), key TEXT NOT NULL, seq INTEGER,
        data TEXT NOT NULL, PRIMARY KEY(task_id, key), UNIQUE(task_id, seq)
      );
      CREATE TABLE IF NOT EXISTS operations (
        task_id TEXT NOT NULL REFERENCES tasks(id), id TEXT NOT NULL, event TEXT NOT NULL,
        state TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY(task_id, id)
      );
      CREATE TABLE IF NOT EXISTS preferences (
        task_id TEXT PRIMARY KEY REFERENCES tasks(id), pinned_at INTEGER, archived_at INTEGER
      );
      UPDATE operations SET state = 'uncertain' WHERE state = 'pending';
