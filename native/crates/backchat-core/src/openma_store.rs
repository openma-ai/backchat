//! Durable remote task cache; port of main/openma-task-store.ts and openma-identity.ts.
use anyhow::{Context, Result, bail};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, sync::Arc};
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenmaScope {
    pub base_url: String,
    pub user_id: String,
    pub workspace_id: String,
}
pub fn scope_key(scope: &OpenmaScope) -> String {
    json!([scope.base_url, scope.user_id, scope.workspace_id]).to_string()
}
pub fn desktop_task_id(scope: &OpenmaScope, remote: &str) -> String {
    format!(
        "openma-{}",
        &format!(
            "{:x}",
            Sha256::digest(json!([scope_key(scope), remote]).to_string().as_bytes())
        )[..32]
    )
}
pub fn runner_session_id(scope: &OpenmaScope, remote: &str) -> String {
    format!("runner-{}", desktop_task_id(scope, remote))
}
fn task_scope(task: &Value) -> Result<OpenmaScope> {
    Ok(serde_json::from_value(task.clone())?)
}
fn target_key(task: &Value) -> Result<Value> {
    let t = &task["target"];
    Ok(json!([
        scope_key(&task_scope(task)?),
        task["sessionId"],
        t["kind"],
        t["agentId"],
        t["environmentId"],
        t["runtimeId"]
    ]))
}
fn required<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("Missing {key}"))
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PreferencesPatch {
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}
pub struct OpenmaTaskStore {
    db: Connection,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}
impl OpenmaTaskStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_clock(path, Arc::new(|| Utc::now().timestamp_millis()))
    }
    pub fn open_with_clock(
        path: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Self> {
        let path = path.as_ref();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let db = Connection::open(path)?;
        db.execute_batch(include_str!("openma_schema.sql"))?;
        Ok(Self { db, clock })
    }
    pub fn save(&self, task: &Value) -> Result<()> {
        let id = required(task, "id")?;
        let previous = self.get(id)?;
        if let Some(p) = &previous {
            if target_key(p)? != target_key(task)? {
                bail!("A task's execution target cannot change");
            }
        }
        let mut remote = task.as_object().context("Invalid task")?.clone();
        for k in ["pinnedAt", "archivedAt", "revision"] {
            remote.remove(k);
        }
        let revision = previous
            .as_ref()
            .and_then(|p| p["revision"].as_i64())
            .unwrap_or(0)
            + 1;
        remote.insert("revision".into(), json!(revision));
        let cursor = previous
            .as_ref()
            .and_then(|p| p["afterSeq"].as_i64())
            .or_else(|| task["afterSeq"].as_i64())
            .unwrap_or(0);
        self.db.execute(
            "INSERT INTO tasks VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET data=excluded.data",
            params![
                id,
                scope_key(&task_scope(task)?),
                required(task, "sessionId")?,
                serde_json::to_string(&remote)?,
                cursor
            ],
        )?;
        Ok(())
    }
    pub fn get(&self, id: &str) -> Result<Option<Value>> {
        let row: Option<(String, i64)> = self
            .db
            .query_row("SELECT data,cursor FROM tasks WHERE id=?", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let Some((data, cursor)) = row else {
            return Ok(None);
        };
        let mut v: Value = serde_json::from_str(&data)?;
        v["afterSeq"] = json!(cursor);
        let preferences: Option<(Option<i64>, Option<i64>)> = self
            .db
            .query_row(
                "SELECT pinned_at,archived_at FROM preferences WHERE task_id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((p, a)) = preferences {
            v["pinnedAt"] = json!(p);
            v["archivedAt"] = json!(a);
        }
        Ok(Some(v))
    }
    pub fn set_preferences(
        &self,
        id: &str,
        patch: &PreferencesPatch,
        at: Option<i64>,
    ) -> Result<()> {
        let task = self.get(id)?.context("OpenMA task does not exist")?;
        let at = at.unwrap_or_else(|| (self.clock)());
        let pin = match patch.pinned {
            None => task["pinnedAt"].as_i64(),
            Some(true) => Some(task["pinnedAt"].as_i64().unwrap_or(at)),
            Some(false) => None,
        };
        let archive = match patch.archived {
            None => task["archivedAt"].as_i64(),
            Some(true) => Some(task["archivedAt"].as_i64().unwrap_or(at)),
            Some(false) => None,
        };
        let tx = self.db.unchecked_transaction()?;
        tx.execute("INSERT INTO preferences VALUES(?,?,?) ON CONFLICT(task_id) DO UPDATE SET pinned_at=excluded.pinned_at,archived_at=excluded.archived_at",params![id,pin,archive])?;
        tx.execute("UPDATE tasks SET data=json_set(data,'$.revision',COALESCE(json_extract(data,'$.revision'),0)+1) WHERE id=?",[id])?;
        tx.commit()?;
        Ok(())
    }
    pub fn list(&self, scope: &OpenmaScope) -> Result<Vec<Value>> {
        let mut q = self
            .db
            .prepare_cached("SELECT id FROM tasks WHERE scope=?")?;
        let ids = q
            .query_map([scope_key(scope)], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut tasks = ids
            .into_iter()
            .map(|id| self.get(&id)?.context("Missing indexed task"))
            .collect::<Result<Vec<_>>>()?;
        tasks.sort_by_key(|t| std::cmp::Reverse(t["updatedAt"].as_i64().unwrap_or(0)));
        Ok(tasks)
    }
    pub fn append(&self, id: &str, event: &Value) -> Result<bool> {
        let seq = event["seq"]
            .as_i64()
            .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991);
        let event_id = event["id"].as_str().filter(|s| !s.is_empty());
        if event_id.is_none() && seq.is_none() {
            return Ok(false);
        }
        let key = if let Some(event_id) = event_id {
            format!("id:{event_id}")
        } else {
            format!("seq:{}", seq.unwrap())
        };
        let tx = self.db.unchecked_transaction()?;
        let prior:Option<(String,Option<i64>)>=tx.query_row("SELECT key,seq FROM events WHERE task_id=? AND(key=? OR(seq IS NOT NULL AND seq=?))",params![id,key,seq],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((prior_key, prior_seq)) = &prior {
            if prior_seq.is_some() && seq.is_some() && prior_seq != &seq {
                bail!("OpenMA event sequence changed");
            }
            if prior_key != &key && prior_key.starts_with("id:") && key.starts_with("id:") {
                bail!("OpenMA event sequence conflicts with another event");
            }
        }
        let enrich = prior.as_ref().is_some_and(|(k, s)| {
            (s.is_none() && seq.is_some()) || (k.starts_with("seq:") && key.starts_with("id:"))
        });
        let data = serde_json::to_string(event)?;
        let changes = if enrich {
            tx.execute(
                "UPDATE events SET key=?,seq=?,data=? WHERE task_id=? AND key=?",
                params![key, seq, data, id, prior.unwrap().0],
            )?
        } else {
            tx.execute(
                "INSERT OR IGNORE INTO events VALUES(?,?,?,?)",
                params![id, key, seq, data],
            )?
        };
        if let Some(seq) = seq {
            tx.execute(
                "UPDATE tasks SET cursor=MAX(cursor,?) WHERE id=?",
                params![seq, id],
            )?;
        }
        if let Some(event_id) = event_id {
            tx.execute("UPDATE operations SET state='reconciled' WHERE task_id=? AND json_extract(event,'$.id')=?",params![id,event_id])?;
        }
        if let Some(operation) = event["metadata"]["backchat.operation_id"].as_str() {
            tx.execute(
                "UPDATE operations SET state='reconciled' WHERE task_id=? AND id=?",
                params![id, operation],
            )?;
        }
        tx.commit()?;
        Ok(changes > 0)
    }
    pub fn events(&self, id: &str) -> Result<Vec<Value>> {
        let mut q = self.db.prepare_cached(
            "SELECT data FROM events WHERE task_id=? ORDER BY seq NULLS LAST,rowid",
        )?;
        q.query_map([id], |r| r.get::<_, String>(0))?
            .map(|r| Ok(serde_json::from_str(&r?)?))
            .collect()
    }
    pub fn begin_operation(&self, id: &str, operation: &str, event: &Value) -> Result<bool> {
        Ok(self.db.execute(
            "INSERT OR IGNORE INTO operations VALUES(?,?,?,'pending',?)",
            params![id, operation, serde_json::to_string(event)?, (self.clock)()],
        )? > 0)
    }
    pub fn reject_operation(&self, id: &str, operation: &str) -> Result<()> {
        self.remove_operation(id, operation)
    }
    pub fn remove_operation(&self, id: &str, operation: &str) -> Result<()> {
        self.db.execute(
            "DELETE FROM operations WHERE task_id=? AND id=? AND state='pending'",
            params![id, operation],
        )?;
        Ok(())
    }
    pub fn settle_operation(&self, id: &str, operation: &str, state: &str) -> Result<()> {
        if !matches!(state, "accepted" | "uncertain") {
            bail!("Invalid operation state");
        }
        self.db.execute(
            "UPDATE operations SET state=? WHERE task_id=? AND id=? AND state!='reconciled'",
            params![state, id, operation],
        )?;
        Ok(())
    }
    pub fn replace_operation(&self, id: &str, operation: &str, event: &Value) -> Result<()> {
        self.db.execute(
            "UPDATE operations SET event=? WHERE task_id=? AND id=? AND state='pending'",
            params![serde_json::to_string(event)?, id, operation],
        )?;
        Ok(())
    }
    pub fn reorder_operations(
        &self,
        id: &str,
        operations: &[String],
        at: Option<i64>,
    ) -> Result<()> {
        let at = at.unwrap_or_else(|| (self.clock)());
        for (i, operation) in operations.iter().enumerate() {
            self.db.execute(
                "UPDATE operations SET created_at=? WHERE task_id=? AND id=? AND state='pending'",
                params![at + i as i64, id, operation],
            )?;
        }
        Ok(())
    }
    pub fn operations(&self, id: &str) -> Result<Vec<Value>> {
        let mut q=self.db.prepare_cached("SELECT id,event,state,created_at FROM operations WHERE task_id=? AND state!='reconciled' ORDER BY created_at")?;
        let rows = q.query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        rows.map(|r|{let(id,event,state,at)=r?;Ok(json!({"id":id,"event":serde_json::from_str::<Value>(&event)?,"state":state,"createdAt":at}))}).collect()
    }
    pub fn search(&self, scope: &OpenmaScope, query: &str, limit: i64) -> Result<Vec<Value>> {
        let term = query.trim();
        if term.is_empty() {
            return Ok(vec![]);
        }
        let mut q = self.db.prepare_cached(include_str!("openma_search.sql"))?;
        let rows = q.query_map(
            params![
                scope_key(scope),
                scope_key(scope),
                term,
                limit.clamp(1, 100)
            ],
            |r| {
                Ok((
                    r.get::<_, String>("task_id")?,
                    r.get::<_, i64>("seq")?,
                    r.get::<_, String>("type")?,
                    r.get::<_, i64>("ts")?,
                    r.get::<_, String>("text")?,
                ))
            },
        )?;
        rows.map(|r|{let(id,seq,kind,ts,text)=r?;let chars:Vec<u16>=text.encode_utf16().collect();let lower=text.to_lowercase();let byte_offset=lower.find(&term.to_lowercase()).unwrap_or(0);let offset=lower[..byte_offset].encode_utf16().count();let len=term.encode_utf16().count();let start=offset.saturating_sub(70);let end=chars.len().min(offset+len+90);let slice=|a:usize,b:usize|String::from_utf16_lossy(&chars[a.min(chars.len())..b.min(chars.len())]);let snippet=format!("{}{}\u{2068}{}\u{2069}{}{}",if start>0{"…"}else{""},slice(start,offset),slice(offset,offset+len),slice(offset+len,end),if end<chars.len(){"…"}else{""});Ok(json!({"task":self.get(&id)?.context("Missing task")?,"seq":seq,"type":kind,"ts":ts,"snippet":snippet}))}).collect()
    }
}
