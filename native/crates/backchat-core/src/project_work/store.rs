use super::*;
use rusqlite::{Connection, OptionalExtension, params};
pub(super) struct Store {
    pub db: Connection,
    pub inbox: Connection,
}
impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        let db = Connection::open(root.join("projects.db"))?;
        let inbox = Connection::open(root.join("project-inbox.db"))?;
        db.execute_batch("PRAGMA busy_timeout=5000;PRAGMA journal_mode=WAL;PRAGMA synchronous=FULL;CREATE TABLE IF NOT EXISTS openmatter_store_records(kind TEXT NOT NULL,id TEXT NOT NULL,scope_id TEXT,parent_id TEXT,unique_key TEXT,data TEXT NOT NULL,PRIMARY KEY(kind,id),UNIQUE(kind,unique_key));CREATE INDEX IF NOT EXISTS openmatter_store_scope ON openmatter_store_records(kind,scope_id);CREATE INDEX IF NOT EXISTS openmatter_store_parent ON openmatter_store_records(kind,parent_id);CREATE TABLE IF NOT EXISTS openmatter_store_leases(kind TEXT NOT NULL,id TEXT NOT NULL,token TEXT NOT NULL,owner_id TEXT NOT NULL,expires_ms INTEGER NOT NULL,revision INTEGER NOT NULL,attempt INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(kind,id));CREATE TABLE IF NOT EXISTS openmatter_store_bindings(binding_key TEXT PRIMARY KEY,session_id TEXT NOT NULL);CREATE TABLE IF NOT EXISTS openmatter_project_config(project_id TEXT PRIMARY KEY,data TEXT NOT NULL);CREATE TABLE IF NOT EXISTS openmatter_project_commands(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,data TEXT NOT NULL,state TEXT NOT NULL,error TEXT);CREATE INDEX IF NOT EXISTS openmatter_project_commands_project ON openmatter_project_commands(project_id,state);CREATE TABLE IF NOT EXISTS backchat_project_cloud(project_id TEXT PRIMARY KEY,data TEXT NOT NULL);CREATE TABLE IF NOT EXISTS backchat_project_dispatch(turn_id TEXT PRIMARY KEY);CREATE TABLE IF NOT EXISTS openmatter_goal_turn_audit(goal_id TEXT NOT NULL,turn_id TEXT NOT NULL,empty INTEGER NOT NULL,PRIMARY KEY(goal_id,turn_id));")?;
        crate::project_workspace::initialize(&db)?;
        inbox.execute_batch("PRAGMA busy_timeout=5000;PRAGMA journal_mode=WAL;PRAGMA synchronous=FULL;CREATE TABLE IF NOT EXISTS openmatter_inbox(id TEXT PRIMARY KEY,idempotency_key TEXT NOT NULL UNIQUE,integration_id TEXT NOT NULL,event_type TEXT NOT NULL,body_json TEXT NOT NULL,received_at TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('pending','leased','completed')),available_at_ms INTEGER NOT NULL,attempt INTEGER NOT NULL DEFAULT 0,lease_token TEXT,lease_owner TEXT,lease_expires_at_ms INTEGER,last_error TEXT);CREATE INDEX IF NOT EXISTS openmatter_inbox_claimable ON openmatter_inbox(state,available_at_ms,lease_expires_at_ms,received_at);")?;
        Ok(Self { db, inbox })
    }
    pub fn get(&self, kind: &str, id: &str) -> Result<Option<Value>> {
        let s: Option<String> = self
            .db
            .query_row(
                "SELECT data FROM openmatter_store_records WHERE kind=? AND id=?",
                params![kind, id],
                |r| r.get(0),
            )
            .optional()?;
        s.map(|s| serde_json::from_str(&s).map_err(Into::into))
            .transpose()
    }
    pub fn by_key(&self, kind: &str, key: &str) -> Result<Option<Value>> {
        let s: Option<String> = self
            .db
            .query_row(
                "SELECT data FROM openmatter_store_records WHERE kind=? AND unique_key=?",
                params![kind, key],
                |r| r.get(0),
            )
            .optional()?;
        s.map(|s| serde_json::from_str(&s).map_err(Into::into))
            .transpose()
    }
    pub fn rows(&self, kind: &str, scope: Option<&str>) -> Result<Vec<Value>> {
        let mut q=self.db.prepare("SELECT data FROM openmatter_store_records WHERE kind=? AND (? IS NULL OR scope_id=?) ORDER BY rowid")?;
        q.query_map(params![kind, scope, scope], |r| r.get::<_, String>(0))?
            .map(|s| Ok(serde_json::from_str(&s?)?))
            .collect()
    }
    pub fn put(
        &self,
        kind: &str,
        id: &str,
        value: &Value,
        scope: Option<&str>,
        parent: Option<&str>,
        key: Option<&str>,
    ) -> Result<()> {
        self.db.execute("INSERT INTO openmatter_store_records(kind,id,scope_id,parent_id,unique_key,data) VALUES(?,?,?,?,?,?) ON CONFLICT(kind,id) DO UPDATE SET data=excluded.data,scope_id=excluded.scope_id,parent_id=excluded.parent_id,unique_key=excluded.unique_key",params![kind,id,scope,parent,key,value.to_string()])?;
        Ok(())
    }
    pub fn config(&self, id: &str) -> Result<Option<Value>> {
        self.json(
            "SELECT data FROM openmatter_project_config WHERE project_id=?",
            id,
        )
        .map(|v| v.map(|v| coordinator_config(id, Some(&v))))
    }
    pub fn binding(&self, id: &str) -> Result<Option<Value>> {
        self.json(
            "SELECT data FROM backchat_project_cloud WHERE project_id=?",
            id,
        )
    }
    pub fn json(&self, sql: &str, id: &str) -> Result<Option<Value>> {
        let s: Option<String> = self.db.query_row(sql, [id], |r| r.get(0)).optional()?;
        s.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
    }
    pub fn pending(&self, id: &str) -> Result<i64> {
        self.reconcile()?;
        Ok(self.db.query_row("SELECT COUNT(*) FROM openmatter_project_commands WHERE project_id=? AND state='pending'",[id],|r|r.get(0))?)
    }
    pub fn reconcile(&self) -> Result<()> {
        let mut q=self.inbox.prepare("SELECT id,integration_id,body_json,state,last_error FROM openmatter_inbox ORDER BY received_at,id")?;
        for row in q.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })? {
            let (id, kind, body, state, error) = row?;
            let body: Value = serde_json::from_str(&body)?;
            let project = if kind == "project" {
                body["scopeId"].as_str()
            } else {
                body["source"]["conversationId"].as_str()
            }
            .unwrap_or_default();
            let command = if kind == "project" {
                body.clone()
            } else {
                let mut v = json!({"projectId":project,"commandId":id.strip_prefix(&format!("{project}:message:")).unwrap_or(&id),"type":"message","text":body["payload"]["text"]});
                for key in ["attachments", "runId"] {
                    if let Some(value) = body["payload"].get(key) {
                        v[key] = value.clone();
                    }
                }
                v
            };
            self.db.execute("INSERT INTO openmatter_project_commands VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET state=excluded.state,error=excluded.error",params![id,project,command.to_string(),if state=="completed"{"completed"}else{"pending"},error])?;
        }
        Ok(())
    }
    pub fn enqueue(
        &self,
        id: &str,
        project: &str,
        command: &Value,
        event: &Value,
        control: bool,
    ) -> Result<()> {
        let at = now();
        let mut inbox = self.inbox.unchecked_transaction()?;
        inbox.set_drop_behavior(rusqlite::DropBehavior::Rollback);
        let existing: Option<String> = inbox
            .query_row(
                "SELECT body_json FROM openmatter_inbox WHERE idempotency_key=?",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(existing) = existing {
            ensure!(
                serde_json::from_str::<Value>(&existing)? == *event,
                "Inbox idempotency collision: {id}"
            );
        } else {
            inbox.execute("INSERT INTO openmatter_inbox(id,idempotency_key,integration_id,event_type,body_json,received_at,state,available_at_ms) VALUES(?,?,?,?,?,?,'pending',?)",params![id,id,if control{"project"}else{"project-host"},event["type"].as_str().unwrap_or_default(),event.to_string(),at,chrono::Utc::now().timestamp_millis()])?;
        }
        inbox.commit()?;
        self.db.execute(
            "INSERT OR IGNORE INTO openmatter_project_commands VALUES(?,?,?,'pending',NULL)",
            params![id, project, command.to_string()],
        )?;
        Ok(())
    }
    pub fn claim(&mut self) -> Result<Vec<Claim>> {
        let tx = self
            .inbox
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let at = chrono::Utc::now().timestamp_millis();
        let mut q=tx.prepare("SELECT id,integration_id,body_json,attempt FROM openmatter_inbox WHERE (state='pending' AND available_at_ms<=?) OR (state='leased' AND lease_expires_at_ms<=?) ORDER BY received_at,id LIMIT 8")?;
        let raw = q
            .query_map(params![at, at], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(q);
        let mut claims = vec![];
        for (id, kind, body, attempt) in raw {
            let token = uuid::Uuid::new_v4().to_string();
            tx.execute("UPDATE openmatter_inbox SET state='leased',attempt=attempt+1,lease_token=?,lease_owner='project-host',lease_expires_at_ms=? WHERE id=?",params![token,at+30000,id])?;
            claims.push(Claim {
                id,
                kind,
                body: serde_json::from_str(&body)?,
                token,
                attempt: attempt + 1,
            });
        }
        tx.commit()?;
        Ok(claims)
    }
    pub fn renew(&self, claim: &Claim) -> Result<()> {
        ensure!(self.inbox.execute("UPDATE openmatter_inbox SET lease_expires_at_ms=? WHERE id=? AND lease_token=? AND state='leased' AND lease_expires_at_ms>?",params![chrono::Utc::now().timestamp_millis()+30000,claim.id,claim.token,chrono::Utc::now().timestamp_millis()])?==1,"Project command lease expired");
        Ok(())
    }
    pub fn finish(&self, claim: &Claim, error: Option<&str>) -> Result<()> {
        let at = chrono::Utc::now().timestamp_millis();
        let changed = if let Some(error) = error {
            let delay = (1000_i64 << ((claim.attempt - 1).clamp(0, 6))).min(60000);
            self.inbox.execute("UPDATE openmatter_inbox SET state='pending',available_at_ms=?,lease_token=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,last_error=? WHERE id=? AND state='leased' AND lease_token=?",params![at+delay,error,claim.id,claim.token])?
        } else {
            self.inbox.execute("UPDATE openmatter_inbox SET state='completed',lease_token=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,last_error=NULL WHERE id=? AND state='leased' AND lease_token=?",params![claim.id,claim.token])?
        };
        ensure!(changed == 1, "Project command lease lost");
        self.reconcile()?;
        Ok(())
    }
    pub fn acquire_session(&mut self, binding: &str) -> Result<String> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let at: i64 = tx.query_row(
            "SELECT CAST(unixepoch('subsec') * 1000 AS INTEGER)",
            [],
            |r| r.get(0),
        )?;
        let old:Option<(i64,i64)>=tx.query_row("SELECT expires_ms,revision FROM openmatter_store_leases WHERE kind='session' AND id=?",[binding],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        ensure!(
            old.is_none_or(|(expires, _)| expires <= at),
            "Agent session is busy: {binding}"
        );
        let token = uuid::Uuid::new_v4().to_string();
        tx.execute("INSERT INTO openmatter_store_leases(kind,id,token,owner_id,expires_ms,revision,attempt) VALUES('session',?,?,?,?,?,0) ON CONFLICT(kind,id) DO UPDATE SET token=excluded.token,owner_id=excluded.owner_id,expires_ms=excluded.expires_ms,revision=excluded.revision,attempt=0",params![binding,token,format!("backchat-native:{}",std::process::id()),at+300000,old.map(|(_,r)|r+1).unwrap_or(1)])?;
        tx.commit()?;
        Ok(token)
    }
    pub fn fence_session(&self, binding: &str, token: &str) -> Result<()> {
        let valid:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM openmatter_store_leases WHERE kind='session' AND id=? AND token=? AND expires_ms>CAST(unixepoch('subsec') * 1000 AS INTEGER))",params![binding,token],|r|r.get(0))?;
        ensure!(valid, "Invalid, expired or stale session lease: {binding}");
        Ok(())
    }
    pub fn renew_session(&self, binding: &str, token: &str) -> Result<()> {
        ensure!(self.db.execute("UPDATE openmatter_store_leases SET expires_ms=CAST(unixepoch('subsec') * 1000 AS INTEGER)+300000 WHERE kind='session' AND id=? AND token=? AND expires_ms>CAST(unixepoch('subsec') * 1000 AS INTEGER)",params![binding,token])?==1,"Invalid, expired or stale session lease: {binding}");
        Ok(())
    }
    pub fn release_session(&self, binding: &str, token: &str) -> Result<()> {
        self.db.execute("UPDATE openmatter_store_leases SET expires_ms=0 WHERE kind='session' AND id=? AND token=?",params![binding,token])?;
        Ok(())
    }
    pub fn save_session(&self, session: &Value, binding: &str, token: &str) -> Result<()> {
        self.fence_session(binding, token)?;
        let previous: Option<String> = self
            .db
            .query_row(
                "SELECT session_id FROM openmatter_store_bindings WHERE binding_key=?",
                [binding],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(previous) = previous.filter(|id| session["id"] != *id) {
            if let Some(mut old) = self.get("session", &previous)? {
                if matches!(old["state"].as_str(), Some("open" | "creating")) {
                    old["state"] = json!("closed");
                    self.put(
                        "session",
                        &previous,
                        &old,
                        old["scopeId"].as_str(),
                        Some(binding),
                        None,
                    )?;
                }
            }
        }
        let id = session["id"]
            .as_str()
            .context("Project session has no ID")?;
        self.put(
            "session",
            id,
            session,
            session["scopeId"].as_str(),
            Some(binding),
            None,
        )?;
        self.db.execute("INSERT INTO openmatter_store_bindings(binding_key,session_id) VALUES(?,?) ON CONFLICT(binding_key) DO UPDATE SET session_id=excluded.session_id",params![binding,id])?;
        Ok(())
    }
    pub fn facts(&self, id: &str) -> Result<Value> {
        let sessions = self.rows("session", Some(id))?;
        let session_ids: HashSet<_> = sessions.iter().filter_map(|s| s["id"].as_str()).collect();
        let turns: Vec<_> = self
            .rows("turn", None)?
            .into_iter()
            .filter(|v| {
                v["sessionId"]
                    .as_str()
                    .is_some_and(|s| session_ids.contains(s))
            })
            .collect();
        let turn_ids: HashSet<_> = turns.iter().filter_map(|s| s["id"].as_str()).collect();
        let contexts = self.rows("context", Some(id))?;
        let mut event_ids: HashSet<String> = contexts
            .iter()
            .chain(turns.iter())
            .filter_map(|v| v["triggerEventId"].as_str().map(String::from))
            .collect();
        let events: Vec<_> = self
            .rows("event", None)?
            .into_iter()
            .filter(|e| {
                e["source"]["conversationId"] == id
                    || e["id"].as_str().is_some_and(|s| event_ids.contains(s))
            })
            .collect();
        event_ids.extend(
            events
                .iter()
                .filter_map(|v| v["id"].as_str().map(String::from)),
        );
        let reactions: Vec<_> = self
            .rows("reaction", None)?
            .into_iter()
            .filter(|v| v["eventId"].as_str().is_some_and(|s| event_ids.contains(s)))
            .collect();
        let effects: HashSet<_> = reactions
            .iter()
            .flat_map(|v| v["effects"].as_array().into_iter().flatten())
            .filter_map(|v| v["id"].as_str())
            .collect();
        let agent_events: Vec<_> = self
            .rows("agentEvent", None)?
            .into_iter()
            .filter(|v| v["turn_id"].as_str().is_some_and(|s| turn_ids.contains(s)))
            .collect();
        let decisions: Vec<_> = self
            .rows("permission", None)?
            .into_iter()
            .filter(|v| v["turnId"].as_str().is_some_and(|s| turn_ids.contains(s)))
            .collect();
        let cancels: Vec<_> = self
            .rows("cancellation", None)?
            .into_iter()
            .filter(|v| v["turnId"].as_str().is_some_and(|s| turn_ids.contains(s)))
            .collect();
        let deliveries: Vec<_> = self
            .rows("delivery", None)?
            .into_iter()
            .filter(|v| v["effectId"].as_str().is_some_and(|s| effects.contains(s)))
            .collect();
        Ok(
            json!({"goals":self.rows("goal",Some(id))?,"contexts":contexts,"sessions":sessions,"turns":turns,"events":events,"reactions":reactions,"deliveries":deliveries,"agentEvents":agent_events,"permissionDecisions":decisions,"turnCancellationRequests":cancels}),
        )
    }
}
#[derive(Clone)]
pub(super) struct Claim {
    pub id: String,
    pub kind: String,
    pub body: Value,
    pub token: String,
    pub attempt: i64,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compatible_session_lease_fences_other_processes_and_stale_tokens() {
        let root = tempfile::tempdir().unwrap();
        let mut a = Store::open(root.path()).unwrap();
        let mut b = Store::open(root.path()).unwrap();
        let key = r#"["coordinator","project-host","p","project:p:coordinator","p"]"#;
        let first = a.acquire_session(key).unwrap();
        assert!(
            b.acquire_session(key)
                .unwrap_err()
                .to_string()
                .contains("busy")
        );
        a.renew_session(key, &first).unwrap();
        a.release_session(key, &first).unwrap();
        let second = b.acquire_session(key).unwrap();
        assert_ne!(first, second);
        assert!(a.fence_session(key, &first).is_err());
        assert!(a.renew_session(key, &first).is_err());
        a.release_session(key, &first).unwrap();
        b.fence_session(key, &second).unwrap();
        let row:(String,i64)=b.db.query_row("SELECT owner_id,revision FROM openmatter_store_leases WHERE kind='session' AND id=?",[key],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert!(row.0.starts_with("backchat-native:"));
        assert_eq!(row.1, 2);
    }
}
