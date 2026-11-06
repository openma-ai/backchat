//! Original runner-outbox SQLite schema: persist before send, remove only scoped ACKs.
use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{path::Path, sync::Mutex};
pub struct RunnerOutbox {
    db: Mutex<Connection>,
    scope: String,
}
impl RunnerOutbox {
    pub fn open(path: &Path, scope: String) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            private(parent, 0o700)?;
        }
        let db = Connection::open(path)?;
        private(path, 0o600)?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;CREATE TABLE IF NOT EXISTS streams(id TEXT PRIMARY KEY,scope TEXT NOT NULL,tenant TEXT NOT NULL,session TEXT NOT NULL,head INTEGER NOT NULL DEFAULT 0,UNIQUE(scope,tenant,session));CREATE TABLE IF NOT EXISTS frames(stream TEXT NOT NULL REFERENCES streams(id),seq INTEGER NOT NULL,body TEXT NOT NULL,UNIQUE(stream,seq));")?;
        Ok(Self {
            db: Mutex::new(db),
            scope,
        })
    }
    pub fn append(&self, frame: &Value) -> Result<Value> {
        let tenant = frame["tenant_id"]
            .as_str()
            .context("Output workspace missing")?;
        let session = frame["session_id"]
            .as_str()
            .context("Output session missing")?;
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO streams(id,scope,tenant,session)VALUES(?,?,?,?)",
            params![
                uuid::Uuid::new_v4().to_string(),
                self.scope,
                tenant,
                session
            ],
        )?;
        let(id,seq):(String,i64)=tx.query_row("UPDATE streams SET head=head+1 WHERE scope=? AND tenant=? AND session=? RETURNING id,head",params![self.scope,tenant,session],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let mut result = frame.clone();
        result["delivery"] = json!({"stream_id":id,"seq":seq});
        tx.execute(
            "INSERT INTO frames VALUES(?,?,?)",
            params![id, seq, serde_json::to_string(&result)?],
        )?;
        tx.commit()?;
        Ok(result)
    }
    pub fn pending(&self) -> Result<Vec<Value>> {
        let db = self.db.lock().unwrap();
        let mut q=db.prepare("SELECT body FROM frames JOIN streams ON streams.id=frames.stream WHERE streams.scope=? ORDER BY frames.rowid")?;
        let rows = q.query_map([&self.scope], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    pub fn acknowledge(&self, frame: &Value, legacy: bool) -> Result<()> {
        let d = &frame["delivery"];
        let (Some(stream), Some(seq), Some(tenant), Some(session)) = (
            d["stream_id"].as_str(),
            d["seq"]
                .as_i64()
                .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991),
            frame["tenant_id"].as_str(),
            frame["session_id"].as_str(),
        ) else {
            return Ok(());
        };
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM frames WHERE seq<=? AND stream IN(SELECT id FROM streams WHERE id=? AND scope=? AND tenant=? AND session=? AND head>=?)",params![seq,stream,self.scope,tenant,session,seq])?;
        if legacy {
            tx.execute("DELETE FROM streams WHERE id=? AND scope=? AND tenant=? AND session=? AND head=? AND NOT EXISTS(SELECT 1 FROM frames WHERE stream=streams.id)",params![stream,self.scope,tenant,session,seq])?;
        }
        tx.commit()?;
        Ok(())
    }
}
pub(crate) fn private(path: &Path, mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durable_scoped_ack_and_legacy_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private/outbox.db");
        let outbox = RunnerOutbox::open(&path, "scope".into()).unwrap();
        let first=outbox.append(&json!({"type":"session.event","tenant_id":"a","session_id":"s","event":{"text":"one"}})).unwrap();
        let second = outbox
            .append(&json!({"type":"session.complete","tenant_id":"a","session_id":"s"}))
            .unwrap();
        let other = outbox
            .append(&json!({"type":"session.event","tenant_id":"b","session_id":"s"}))
            .unwrap();
        assert_eq!(
            first["delivery"]["stream_id"],
            second["delivery"]["stream_id"]
        );
        assert_ne!(
            first["delivery"]["stream_id"],
            other["delivery"]["stream_id"]
        );
        drop(outbox);
        let outbox = RunnerOutbox::open(&path, "scope".into()).unwrap();
        assert_eq!(
            outbox.pending().unwrap(),
            vec![first.clone(), second.clone(), other.clone()]
        );
        let mut invalid = first.clone();
        invalid["tenant_id"] = json!("b");
        outbox.acknowledge(&invalid, false).unwrap();
        invalid = first.clone();
        invalid["delivery"]["seq"] = json!(1000);
        outbox.acknowledge(&invalid, false).unwrap();
        assert_eq!(outbox.pending().unwrap().len(), 3);
        let other_scope = RunnerOutbox::open(&path, "other".into()).unwrap();
        other_scope.acknowledge(&second, false).unwrap();
        assert!(other_scope.pending().unwrap().is_empty());
        outbox.acknowledge(&first, false).unwrap();
        outbox.acknowledge(&first, false).unwrap();
        assert_eq!(outbox.pending().unwrap(), vec![second.clone(), other]);
        outbox.acknowledge(&second, true).unwrap();
        let reset = outbox
            .append(&json!({"type":"session.event","tenant_id":"a","session_id":"s"}))
            .unwrap();
        assert_eq!(reset["delivery"]["seq"], 1);
        assert_ne!(
            reset["delivery"]["stream_id"],
            first["delivery"]["stream_id"]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
