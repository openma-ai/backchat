//! Native port of schedule-trigger/store/service/engine. Original behavior is the oracle.
use anyhow::{Context, Result, bail};
use chrono::{DateTime, LocalResult, Offset, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use croner::Cron;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    future::Future,
    path::Path,
    str::FromStr,
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScheduleTrigger {
    At {
        at: String,
    },
    Interval {
        #[serde(rename = "everyMs")]
        every_ms: i64,
    },
    Cron {
        expression: String,
        timezone: String,
    },
    Rrule {
        rule: String,
        timezone: String,
    },
}
/// Strictly after the supplied instant. RRULE intentionally uses the original
/// floating-wall-clock conversion, including its three-step DST adjustment.
pub fn next_schedule_run(
    trigger: &ScheduleTrigger,
    after: i64,
    anchor: Option<i64>,
) -> Result<Option<i64>> {
    let anchor = anchor.unwrap_or(after);
    match trigger {
        ScheduleTrigger::At { at } => Ok(DateTime::parse_from_rfc3339(at)
            .ok()
            .map(|d| d.timestamp_millis())
            .filter(|d| *d > after)),
        ScheduleTrigger::Interval { every_ms } => {
            if *every_ms <= 0 {
                return Ok(None);
            }
            let elapsed = (after as i128 - anchor as i128).max(0);
            let next = anchor as i128 + (elapsed / (*every_ms as i128) + 1) * (*every_ms as i128);
            Ok(i64::try_from(next).ok())
        }
        ScheduleTrigger::Cron {
            expression,
            timezone,
        } => {
            if expression.split_whitespace().count() != 5 {
                bail!("Cron expressions must contain five fields");
            }
            let tz: Tz = timezone
                .parse()
                .map_err(|_| anyhow::anyhow!("Invalid time zone specified: {timezone}"))?;
            let date = DateTime::<Utc>::from_timestamp_millis(after)
                .context("Invalid date")?
                .with_timezone(&tz);
            let cron = Cron::from_str(expression)?;
            let next = cron.find_next_occurrence(&date, false)?;
            // cron-parser moves a nonexistent fixed local time through the DST gap,
            // preserving its minute; croner returns the first existent gap boundary.
            if !cron.is_time_matching(&next)? {
                let intended = cron.find_next_occurrence(&date.naive_local().and_utc(), false)?;
                if matches!(
                    tz.from_local_datetime(&intended.naive_utc()),
                    LocalResult::None
                ) {
                    return Ok(Some(
                        intended.timestamp_millis()
                            - i64::from(date.offset().fix().local_minus_utc()) * 1000,
                    ));
                }
            }
            Ok(Some(next.timestamp_millis()))
        }
        ScheduleTrigger::Rrule { rule, timezone } => {
            let source = rule.trim();
            if source.is_empty() {
                bail!("RRULE is required");
            }
            let tz: Tz = timezone
                .parse()
                .map_err(|_| anyhow::anyhow!("Invalid time zone specified: {timezone}"))?;
            let has_start = source.lines().any(|l| {
                let l = l.to_ascii_uppercase();
                l.starts_with("DTSTART:") || l.starts_with("DTSTART;")
            });
            let body = if source
                .lines()
                .any(|l| l.to_ascii_uppercase().starts_with("RRULE:"))
            {
                source.to_owned()
            } else {
                format!("RRULE:{source}")
            };
            let serialized = if has_start {
                body
            } else {
                let local = DateTime::<Utc>::from_timestamp_millis(anchor)
                    .context("Invalid anchor")?
                    .with_timezone(&tz);
                format!("DTSTART:{}Z\n{body}", local.format("%Y%m%dT%H%M%S"))
            };
            let set: rrule::RRuleSet = match serialized.parse() {
                Ok(set) => set,
                Err(rrule::RRuleError::ValidationError(
                    rrule::ValidationError::UntilBeforeStart { .. },
                )) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let after_floating = floating(after, tz)?;
            let boundary = rrule::Tz::UTC
                .timestamp_millis_opt(after_floating + 1)
                .single()
                .context("Invalid RRULE boundary")?;
            let occurrence = set.after(boundary).all(1).dates.into_iter().next();
            if let Some(date) = occurrence {
                let target = date.timestamp_millis();
                let mut candidate = target;
                for _ in 0..3 {
                    let correction = target - floating(candidate, tz)?;
                    candidate += correction;
                    if correction == 0 {
                        break;
                    }
                }
                Ok(Some(candidate))
            } else {
                Ok(None)
            }
        }
    }
}
fn floating(at: i64, tz: Tz) -> Result<i64> {
    let local = DateTime::<Utc>::from_timestamp_millis(at)
        .context("Invalid date")?
        .with_timezone(&tz);
    Ok(local
        .naive_local()
        .and_utc()
        .with_nanosecond(0)
        .unwrap()
        .timestamp_millis())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleInfo {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub trigger: ScheduleTrigger,
    pub target: String,
    pub status: String,
    pub notification_policy: String,
    pub source_session_id: String,
    pub agent_id: String,
    pub cwd: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateScheduleInput {
    pub name: String,
    pub prompt: String,
    pub trigger: ScheduleTrigger,
    pub target: String,
    pub source_session_id: String,
    pub agent_id: String,
    pub cwd: String,
    pub notification_policy: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateScheduleInput {
    pub id: String,
    pub name: Option<String>,
    pub prompt: Option<String>,
    pub trigger: Option<ScheduleTrigger>,
    pub target: Option<String>,
    pub status: Option<String>,
    pub notification_policy: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRunInfo {
    pub id: String,
    pub schedule_id: String,
    pub scheduled_for: i64,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub status: String,
    pub session_id: Option<String>,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimedRun {
    pub schedule: ScheduleInfo,
    pub run: ScheduleRunInfo,
}
pub struct ScheduleStore {
    db: Connection,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}
impl ScheduleStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_clock(path, Arc::new(|| Utc::now().timestamp_millis()))
    }
    pub fn open_with_clock(
        path: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(include_str!("schedule_schema.sql"))?;
        Ok(Self { db, clock })
    }
    fn now(&self) -> i64 {
        (self.clock)()
    }
    pub fn create(&self, input: &CreateScheduleInput) -> Result<ScheduleInfo> {
        let at = self.now();
        let next = next_schedule_run(&input.trigger, at, Some(at))?
            .context("Schedule has no future run")?;
        let name = input.name.trim();
        let prompt = input.prompt.trim();
        if name.is_empty()
            || prompt.is_empty()
            || input.source_session_id.is_empty()
            || input.agent_id.is_empty()
        {
            bail!("Schedule name, prompt, source task, and harness are required");
        }
        validate_target(&input.target)?;
        let policy = input.notification_policy.as_deref().unwrap_or("always");
        validate_policy(policy)?;
        let row = ScheduleInfo {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            prompt: prompt.into(),
            trigger: input.trigger.clone(),
            target: input.target.clone(),
            status: "active".into(),
            notification_policy: policy.into(),
            source_session_id: input.source_session_id.clone(),
            agent_id: input.agent_id.clone(),
            cwd: input.cwd.clone(),
            created_at: at,
            updated_at: at,
            next_run_at: Some(next),
            last_run_at: None,
        };
        self.db.execute("INSERT INTO schedules(id,name,prompt,trigger_json,target,status,notification_policy,source_session_id,agent_id,cwd,created_at,updated_at,next_run_at,last_run_at)VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![row.id,row.name,row.prompt,serde_json::to_string(&row.trigger)?,row.target,row.status,row.notification_policy,row.source_session_id,row.agent_id,row.cwd,row.created_at,row.updated_at,row.next_run_at,row.last_run_at])?;
        Ok(row)
    }
    pub fn list(&self) -> Result<Vec<ScheduleInfo>> {
        let mut q = self
            .db
            .prepare_cached("SELECT * FROM schedules ORDER BY created_at DESC")?;
        Ok(q.query_map([], schedule_from_row)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn get(&self, id: &str) -> Result<Option<ScheduleInfo>> {
        Ok(self
            .db
            .query_row(
                "SELECT * FROM schedules WHERE id=?",
                [id],
                schedule_from_row,
            )
            .optional()?)
    }
    pub fn update(&self, input: &UpdateScheduleInput) -> Result<ScheduleInfo> {
        let mut row = self
            .get(&input.id)?
            .with_context(|| format!("Unknown schedule: {}", input.id))?;
        let at = self.now();
        if let Some(v) = &input.trigger {
            row.trigger = v.clone();
        }
        if let Some(v) = &input.status {
            if !matches!(v.as_str(), "active" | "paused") {
                bail!("Invalid schedule status");
            }
            row.status = v.clone();
        }
        row.next_run_at = if row.status == "active" {
            Some(
                next_schedule_run(&row.trigger, at, Some(at))?
                    .context("Schedule has no future run")?,
            )
        } else {
            None
        };
        if let Some(v) = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            row.name = v.into();
        }
        if let Some(v) = input
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            row.prompt = v.into();
        }
        if let Some(v) = &input.target {
            validate_target(v)?;
            row.target = v.clone();
        }
        if let Some(v) = &input.notification_policy {
            validate_policy(v)?;
            row.notification_policy = v.clone();
        }
        row.updated_at = at;
        self.db.execute("UPDATE schedules SET name=?,prompt=?,trigger_json=?,target=?,status=?,notification_policy=?,updated_at=?,next_run_at=? WHERE id=?",params![row.name,row.prompt,serde_json::to_string(&row.trigger)?,row.target,row.status,row.notification_policy,row.updated_at,row.next_run_at,row.id])?;
        Ok(row)
    }
    pub fn due(&self, at: Option<i64>) -> Result<Vec<ScheduleInfo>> {
        let mut q=self.db.prepare_cached("SELECT * FROM schedules WHERE status='active' AND next_run_at IS NOT NULL AND next_run_at<=? ORDER BY next_run_at ASC")?;
        Ok(
            q.query_map([at.unwrap_or_else(|| self.now())], schedule_from_row)?
                .collect::<rusqlite::Result<_>>()?,
        )
    }
    pub fn begin_run(&mut self, id: &str, at: Option<i64>) -> Result<Option<ClaimedRun>> {
        let at = at.unwrap_or_else(|| self.now());
        let Some(mut row) = self.get(id)? else {
            return Ok(None);
        };
        let Some(scheduled) = row
            .next_run_at
            .filter(|n| *n <= at && row.status == "active")
        else {
            return Ok(None);
        };
        let next = next_schedule_run(&row.trigger, scheduled.max(at), Some(row.created_at))?;
        let status = if next.is_none() {
            "completed"
        } else {
            "active"
        };
        let run = ScheduleRunInfo {
            id: Uuid::new_v4().to_string(),
            schedule_id: id.into(),
            scheduled_for: scheduled,
            started_at: at,
            finished_at: None,
            status: "running".into(),
            session_id: None,
            error: None,
        };
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let advanced=tx.execute("UPDATE schedules SET status=?,updated_at=?,next_run_at=?,last_run_at=? WHERE id=? AND status='active' AND next_run_at=?",params![status,at,next,scheduled,id,scheduled])?;
        if advanced != 1 {
            tx.rollback()?;
            return Ok(None);
        }
        tx.execute("INSERT INTO schedule_runs(id,schedule_id,scheduled_for,started_at,finished_at,status,session_id,error)VALUES(?,?,?,?,?,?,?,?)",params![run.id,run.schedule_id,run.scheduled_for,run.started_at,run.finished_at,run.status,run.session_id,run.error])?;
        tx.commit()?;
        row.status = status.into();
        row.updated_at = at;
        row.next_run_at = next;
        row.last_run_at = Some(scheduled);
        Ok(Some(ClaimedRun { schedule: row, run }))
    }
    pub fn finish_run(
        &self,
        id: &str,
        status: &str,
        session_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        if !matches!(status, "succeeded" | "failed") {
            bail!("Invalid run result");
        }
        self.db.execute("UPDATE schedule_runs SET status=?,session_id=?,error=?,finished_at=? WHERE id=? AND status='running'",params![status,session_id,error,self.now(),id])?;
        Ok(())
    }
    pub fn list_runs(&self, id: &str) -> Result<Vec<ScheduleRunInfo>> {
        let mut q = self.db.prepare_cached(
            "SELECT * FROM schedule_runs WHERE schedule_id=? ORDER BY started_at DESC",
        )?;
        Ok(q.query_map([id], run_from_row)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn delete(&self, id: &str) -> Result<()> {
        self.db.execute("DELETE FROM schedules WHERE id=?", [id])?;
        Ok(())
    }
    pub fn delete_by_source_session(&self, id: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM schedules WHERE source_session_id=?", [id])?;
        Ok(())
    }
    pub fn owned(&self, task_id: &str, id: &str) -> Result<ScheduleInfo> {
        self.get(id)?
            .filter(|s| s.source_session_id == task_id)
            .with_context(|| format!("Schedule {id} does not belong to task {task_id}"))
    }
    pub fn list_owned(&self, task_id: &str) -> Result<Vec<ScheduleInfo>> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|s| s.source_session_id == task_id)
            .collect())
    }
    pub fn update_owned(&self, task_id: &str, input: &UpdateScheduleInput) -> Result<ScheduleInfo> {
        self.owned(task_id, &input.id)?;
        self.update(input)
    }
    pub fn delete_owned(&self, task_id: &str, id: &str) -> Result<()> {
        self.owned(task_id, id)?;
        self.delete(id)
    }
    pub fn next_delay(&self, at: i64) -> Result<Option<Duration>> {
        Ok(self
            .list()?
            .iter()
            .filter(|s| s.status == "active")
            .filter_map(|s| s.next_run_at)
            .min()
            .map(
                |n| Duration::from_millis((n as i128 - at as i128).clamp(0, 2_147_483_647) as u64),
            ))
    }
}
fn schedule_from_row(r: &Row<'_>) -> rusqlite::Result<ScheduleInfo> {
    let trigger: String = r.get("trigger_json")?;
    let trigger = serde_json::from_str(&trigger).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(ScheduleInfo {
        id: r.get("id")?,
        name: r.get("name")?,
        prompt: r.get("prompt")?,
        trigger,
        target: r.get("target")?,
        status: r.get("status")?,
        notification_policy: r.get("notification_policy")?,
        source_session_id: r.get("source_session_id")?,
        agent_id: r.get("agent_id")?,
        cwd: r.get("cwd")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        next_run_at: r.get("next_run_at")?,
        last_run_at: r.get("last_run_at")?,
    })
}
fn run_from_row(r: &Row<'_>) -> rusqlite::Result<ScheduleRunInfo> {
    Ok(ScheduleRunInfo {
        id: r.get("id")?,
        schedule_id: r.get("schedule_id")?,
        scheduled_for: r.get("scheduled_for")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
        status: r.get("status")?,
        session_id: r.get("session_id")?,
        error: r.get("error")?,
    })
}
fn validate_target(v: &str) -> Result<()> {
    if !matches!(v, "current_task" | "new_task") {
        bail!("Invalid schedule target");
    }
    Ok(())
}
fn validate_policy(v: &str) -> Result<()> {
    if !matches!(v, "always" | "failures" | "never") {
        bail!("Invalid notification policy");
    }
    Ok(())
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleNotification {
    pub title: String,
    pub body: String,
    pub schedule_id: String,
    pub session_id: Option<String>,
}
/// Caller owns wake/reschedule and delivers real session execution; run_due never
/// fabricates a successful turn. Concurrent due schedules are actually run together.
pub struct ScheduleEngine {
    pub store: Arc<Mutex<ScheduleStore>>,
    running: Mutex<HashSet<String>>,
}
impl ScheduleEngine {
    pub fn new(store: ScheduleStore) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            running: Mutex::new(HashSet::new()),
        }
    }
    pub async fn run_due<F, Fut, N>(&self, at: i64, execute: F, notify: N) -> Result<()>
    where
        F: Fn(ScheduleInfo) -> Fut,
        Fut: Future<Output = Result<String>>,
        N: Fn(ScheduleNotification),
    {
        let due = self.store.lock().unwrap().due(Some(at))?;
        let mut pending = vec![];
        for schedule in due {
            let mut running = self.running.lock().unwrap();
            if running.contains(&schedule.id) {
                continue;
            }
            let claimed = self
                .store
                .lock()
                .unwrap()
                .begin_run(&schedule.id, Some(at))?;
            let Some(claimed) = claimed else {
                continue;
            };
            running.insert(schedule.id.clone());
            drop(running);
            pending.push((schedule, claimed.run));
        }
        // Futures are polled together without spawning: execution can borrow the owning runtime.
        let futures = pending
            .into_iter()
            .map(|(schedule, run)| {
                let execute = &execute;
                let notify = &notify;
                async move {
                    let outcome = execute(schedule.clone()).await;
                    let result = match outcome {
                        Ok(session) => {
                            let result = self.store.lock().unwrap().finish_run(
                                &run.id,
                                "succeeded",
                                Some(&session),
                                None,
                            );
                            if result.is_ok() && schedule.notification_policy == "always" {
                                notify(ScheduleNotification {
                                    title: schedule.name.clone(),
                                    body: "Scheduled task completed".into(),
                                    schedule_id: schedule.id.clone(),
                                    session_id: Some(session),
                                });
                            }
                            result
                        }
                        Err(error) => {
                            let message = error.to_string();
                            let result = self.store.lock().unwrap().finish_run(
                                &run.id,
                                "failed",
                                None,
                                Some(&message),
                            );
                            if result.is_ok() && schedule.notification_policy != "never" {
                                notify(ScheduleNotification {
                                    title: format!("{} failed", schedule.name),
                                    body: message,
                                    schedule_id: schedule.id.clone(),
                                    session_id: None,
                                });
                            }
                            result
                        }
                    };
                    self.running.lock().unwrap().remove(&schedule.id);
                    result
                }
            })
            .collect::<Vec<_>>();
        for result in futures_util::future::join_all(futures).await {
            result?;
        }
        Ok(())
    }
}
pub fn scheduled_task_start(
    schedule: &ScheduleInfo,
    native_session_id: Option<&str>,
    new_id: &str,
) -> Value {
    let is_new = schedule.target == "new_task";
    let id = if is_new {
        new_id
    } else {
        &schedule.source_session_id
    };
    let mut v = json!({"session_id":id,"agent_id":schedule.agent_id});
    if !schedule.cwd.is_empty() {
        v["cwd"] = json!(schedule.cwd);
    }
    if is_new {
        v["workspace_mode"] = json!(if schedule.cwd.is_empty() {
            "managed"
        } else {
            "project"
        });
    } else if let Some(native) = native_session_id.filter(|v| !v.is_empty()) {
        v["resume"] = json!({"acp_session_id":native});
    }
    v
}
pub fn wrap_scheduled_task_prompt(id: Option<&str>, name: &str, prompt: &str) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let id = id
        .filter(|s| !s.is_empty())
        .map(|v| format!("id=\"{}\" ", escape(v)))
        .unwrap_or_default();
    format!(
        "<scheduled_task {id}name=\"{}\">{prompt}</scheduled_task>",
        escape(name)
    )
}
