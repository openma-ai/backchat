PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;

      CREATE TABLE IF NOT EXISTS schedules (
        id                  TEXT PRIMARY KEY,
        name                TEXT NOT NULL,
        prompt              TEXT NOT NULL,
        trigger_json        TEXT NOT NULL,
        target              TEXT NOT NULL,
        status              TEXT NOT NULL,
        notification_policy TEXT NOT NULL,
        source_session_id   TEXT NOT NULL,
        agent_id            TEXT NOT NULL,
        cwd                 TEXT NOT NULL,
        created_at          INTEGER NOT NULL,
        updated_at          INTEGER NOT NULL,
        next_run_at         INTEGER,
        last_run_at         INTEGER
      );
      CREATE INDEX IF NOT EXISTS schedules_due_idx
        ON schedules(status, next_run_at);
      CREATE TABLE IF NOT EXISTS schedule_runs (
        id            TEXT PRIMARY KEY,
        schedule_id   TEXT NOT NULL,
        scheduled_for INTEGER NOT NULL,
        started_at    INTEGER NOT NULL,
        finished_at   INTEGER,
        status        TEXT NOT NULL,
        session_id    TEXT,
        error         TEXT,
        FOREIGN KEY (schedule_id) REFERENCES schedules(id) ON DELETE CASCADE
      );
      CREATE INDEX IF NOT EXISTS schedule_runs_schedule_idx
        ON schedule_runs(schedule_id, started_at DESC);
    
