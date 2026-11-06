use super::*;
use crate::{
    acp::AgentCommand,
    runtime::{Command, PermissionPolicy, SessionOptions, StartSession},
    storage::{PersistedSession, ProjectInput, SessionInput},
};
use std::time::Duration;
fn required<'a>(p: &'a Value, k: &str, label: &str) -> Result<&'a str> {
    p[k].as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(format!("{label} is required")))
}
fn optional<'a>(p: &'a Value, k: &str) -> Option<&'a str> {
    p[k].as_str().map(str::trim).filter(|s| !s.is_empty())
}
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}
fn client<'a>(p: &'a Value, c: Option<&'a str>) -> Option<&'a str> {
    optional(p, "client").or(c.map(str::trim).filter(|s| !s.is_empty()))
}
fn fields(v: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for key in keys {
        out[*key] = v[*key].clone()
    }
    out
}
const SESSION_FIELDS: &[&str] = &[
    "id",
    "title",
    "agent_id",
    "cwd",
    "project_id",
    "workspace_id",
    "external_client",
    "acp_session_id",
    "created_at",
    "last_used_at",
];
impl ControlApi {
    pub async fn call(self: &Arc<Self>, method: &str, p: &Value, c: Option<&str>) -> Result<Reply> {
        let store = self.store()?;
        let value = match method {
            "project.list" => json!(store.list_projects()?),
            "project.show" => json!(self.project(required(p, "id", "Project id")?)?),
            "project.create" => self.create_project(p)?,
            "project.remove" => {
                self.remove_project(required(p, "id", "Project id")?, p["force"] == true)
                    .await?
            }
            "workspace.list" => {
                let project = optional(p, "project_id");
                if let Some(id) = project {
                    self.project(id)?;
                }
                self.workspaces().list(project)?
            }
            "workspace.show" => self.workspaces().show(required(p, "id", "Workspace id")?)?,
            "workspace.create" => {
                let project = required(p, "project_id", "Project id")?;
                self.project(project)?;
                let branch = required(p, "branch", "Branch")?;
                let mut input = json!({"project_id":project,"name":branch,"branch":branch});
                if let Some(base) = optional(p, "base") {
                    input["base_ref"] = json!(base)
                }
                self.workspaces().create(&input)?
            }
            "workspace.remove" => {
                let id = required(p, "id", "Workspace id")?;
                if self.workspaces().resolve(id)?.is_none() {
                    return Err(err("not_found", format!("Workspace not found: {id}")));
                }
                self.workspaces().assert_removable(id, p["force"] == true)?;
                let sessions = store.list_sessions_by_workspace(id)?;
                let disposed = self.stop_sessions(sessions).await?;
                self.workspaces().delete(id, p["force"] == true)?;
                json!({"id":id,"removed":true,"disposed_sessions":disposed})
            }
            "session.list" => json!(
                store
                    .list_sessions(500)?
                    .into_iter()
                    .filter(|s| optional(p, "project_id")
                        .is_none_or(|id| s.project_id.as_deref() == Some(id))
                        && optional(p, "workspace_id")
                            .is_none_or(|id| s.workspace_id.as_deref() == Some(id))
                        && client(p, c).is_none_or(|n| s.external_client.as_deref() == Some(n)))
                    .map(|s| fields(&json!(s), SESSION_FIELDS))
                    .collect::<Vec<_>>()
            ),
            "session.start" => self.start_session(p, c).await?,
            "session.send" => return self.send_session(p).await,
            "session.status" => self.status(required(p, "id", "Session id")?).await?,
            "session.transcript" => {
                let id = required(p, "id", "Session id")?;
                self.session(id)?;
                json!({"session_id":id,"events":transcript::from_history(&store.load_history(id)?,p["since"].as_str())?})
            }
            "session.cancel" => {
                let id = required(p, "id", "Session id")?;
                self.session(id)?;
                let state = self.snapshot(id).await?;
                let turns = state.active.into_iter().collect::<Vec<_>>();
                if !turns.is_empty() {
                    self.runtime.send(Command::Cancel {
                        local_id: id.into(),
                    })?;
                }
                json!({"id":id,"cancelled":!turns.is_empty(),"turn_ids":turns})
            }
            "session.pending" => json!({"requests":self.pending(required(p,"id","Session id")?)}),
            "session.respond" => {
                self.respond(
                    required(p, "id", "Session id")?,
                    required(p, "request_id", "Request id")?,
                    required(p, "option", "Option")?,
                )?;
                json!({"ok":true})
            }
            "work.list" => self.list_work(p, c)?,
            "work.submit" => self.submit_work(p, c).await?,
            "work.steer" => {
                let task = self.owned_task(p, c)?;
                let id = task["id"].as_str().unwrap();
                if task["status"] == "cancelled" {
                    return Err(invalid(format!("Task {id} is cancelled")));
                }
                let note =
                    store.append_external_task_note(id, "steer", required(p, "text", "Text")?)?;
                let mut v = self.task_record(id)?;
                v["note"] = json!(note);
                v
            }
            "work.cancel" => {
                let task = self.owned_task(p, c)?;
                let id = task["id"].as_str().unwrap();
                store.set_external_task_status(id, "cancelled")?;
                store.append_external_task_note(
                    id,
                    "cancel",
                    optional(p, "text").unwrap_or("cancelled"),
                )?;
                let mut v = self.task_record(id)?;
                v["cancelled"] = json!(true);
                v
            }
            "work.transcript" => {
                let t = self.owned_task(p, c)?;
                let id = t["id"].as_str().unwrap();
                let mut events = vec![
                    json!({"cursor":"0","role":"user","type":"text","text":t["text"],"timestamp":transcript::timestamp(t["created_at"].as_i64().unwrap_or(0))}),
                ];
                for n in store.list_external_task_notes(id)? {
                    let mut e = json!({"cursor":n.id.to_string(),"role":if n.kind=="steer"{"user"}else{"system"},"type":if n.kind=="cancel"{"status"}else{"text"},"text":n.text,"timestamp":transcript::timestamp(n.created_at)});
                    if n.kind == "cancel" {
                        e["status"] = json!("cancelled")
                    }
                    events.push(e)
                }
                json!({"task_id":id,"project_id":t["project_id"],"client":t["coordinator_name"],"status":t["status"],"events":events})
            }
            "work.status" => {
                if client(p, c).is_some() {
                    self.list_work(p, c)?
                } else if let Some(id) = optional(p, "project_id").or(optional(p, "id")) {
                    self.project(id)?;
                    self.work.view(id).await?
                } else {
                    json!(store.list_projects()?.iter().map(|p|Ok(json!({"id":p.id,"name":p.name,"external_coordinators":store.list_external_coordinators(Some(&p.id))?}))).collect::<Result<Vec<_>>>()?)
                }
            }
            "work.view" => {
                if optional(p, "task_id").is_some() {
                    let t = self.owned_task(p, c)?;
                    self.task_record(t["id"].as_str().unwrap())?
                } else {
                    let id = required(p, "project_id", "Project id")?;
                    self.project(id)?;
                    let mut v = self.work.view(id).await?;
                    if let Some(caller) = client(p, c) {
                        self.merge_client_facts(id, caller, &mut v)?;
                        v["external_tasks"] =
                            json!(store.list_external_tasks(Some(id), Some(caller))?);
                    }
                    v
                }
            }
            "work.goal" => {
                if p.get("status").is_some()
                    && !matches!(p["status"].as_str(), Some("active" | "paused"))
                {
                    return Err(invalid("--status must be active or paused"));
                }
                let mut input = json!({"projectId":required(p,"project_id","Project id")?,"workThreadId":required(p,"thread_id","Work thread id")?});
                for key in ["objective", "status"] {
                    if p[key].is_string() {
                        input[key] = p[key].clone()
                    }
                }
                if p["clear"] == true {
                    input["clear"] = json!(true)
                }
                self.work.goal(input).await?
            }
            _ => return Err(invalid(format!("Unknown control method: {method}"))),
        };
        Ok(Reply::Json(value))
    }
    fn project(&self, id: &str) -> Result<crate::storage::ProjectInfo> {
        self.store()?
            .get_project(id)?
            .ok_or_else(|| err("not_found", format!("Project not found: {id}")))
    }
    fn session(&self, id: &str) -> Result<PersistedSession> {
        self.store()?
            .get_session(id)?
            .ok_or_else(|| err("not_found", format!("Session not found: {id}")))
    }
    fn workspaces(&self) -> crate::workspace_service::WorkspaceService {
        crate::workspace_service::WorkspaceService::new(self.root.clone())
    }
    fn create_project(&self, p: &Value) -> Result<Value> {
        let name = required(p, "name", "Project name")?;
        let folders = strings(p.get("sources").unwrap_or(&p["source_folders"]))
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        if folders.is_empty() {
            return Err(invalid("A project needs at least one source directory"));
        }
        for folder in &folders {
            if !Path::new(folder).is_absolute() {
                return Err(invalid(format!(
                    "Project source folders must be absolute: {folder}"
                )));
            }
            if !Path::new(folder).exists() {
                return Err(invalid(format!(
                    "Source directory does not exist: {folder}"
                )));
            }
        }
        let key = |folders: &[String]| {
            let mut paths = folders
                .iter()
                .map(|s| std::fs::canonicalize(s).unwrap_or(s.into()))
                .collect::<Vec<_>>();
            paths.sort();
            paths
        };
        let store = self.store()?;
        let wanted = key(&folders);
        for p in store.list_projects()? {
            if p.name == name && key(&p.source_folders) == wanted {
                let mut v = json!(p);
                v["created"] = json!(false);
                return Ok(v);
            }
        }
        let p = store.save_project(&ProjectInput {
            id: format!(
                "project-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..16]
            ),
            name: name.into(),
            source_folders: folders,
            primary_folder: p["primary_folder"].as_str().map(str::to_string),
        })?;
        let mut v = json!(p);
        v["created"] = json!(true);
        Ok(v)
    }
    async fn remove_project(&self, id: &str, force: bool) -> Result<Value> {
        self.project(id)?;
        let service = self.workspaces();
        let ws = service.list(Some(id))?;
        for w in ws
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| w["kind"] == "managed")
        {
            service.assert_removable(w["id"].as_str().unwrap(), force)?;
        }
        let ids = ws
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| w["id"].as_str().map(str::to_string))
            .collect::<Vec<_>>();
        let sessions = self.store()?.list_sessions_for_project_removal(id, &ids)?;
        let disposed = self.stop_sessions(sessions).await?;
        for w in ws
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| w["kind"] == "managed")
        {
            service.delete(w["id"].as_str().unwrap(), force)?;
        }
        self.store()?.delete_project(id)?;
        Ok(json!({"id":id,"removed":true,"disposed_sessions":disposed}))
    }
    async fn stop_sessions(&self, sessions: Vec<PersistedSession>) -> Result<Vec<String>> {
        let mut stopped = vec![];
        for row in sessions {
            let state = self.snapshot(&row.id).await?;
            if state.ready {
                let mut rx = self.runtime.subscribe();
                self.runtime.send(Command::Cancel {
                    local_id: row.id.clone(),
                })?;
                self.runtime.send(Command::Close {
                    local_id: row.id.clone(),
                })?;
                let id = row.id.clone();
                tokio::time::timeout(Duration::from_secs(10), async {
                    while let Some(e) = rx.recv().await {
                        if matches!(e,Event::Exited{local_id,..} if local_id==id) {
                            break;
                        }
                    }
                })
                .await
                .context("Timed out stopping session before removal")?;
            }
            self.store()?.archive_session(&row.id)?;
            stopped.push(row.id)
        }
        Ok(stopped)
    }
    async fn snapshot(&self, id: &str) -> Result<SessionState> {
        let mut rx = self.runtime.subscribe();
        self.runtime.send(Command::Snapshot {
            local_id: id.into(),
        })?;
        let event = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(e) = rx.recv().await {
                if matches!(&e,Event::SnapshotState{local_id,..}if local_id==id) {
                    return Some(e);
                }
            }
            None
        })
        .await
        .context("Session status timed out")?
        .context("Session event stream closed")?;
        self.observe(&event);
        Ok(self
            .sessions
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or_default())
    }
    pub async fn status(&self, id: &str) -> Result<Value> {
        let row = self.session(id)?;
        let runtime = self.snapshot(id).await?;
        let summary = transcript::summary(&self.store()?.load_history(id)?);
        let mut v = fields(&json!(row), &SESSION_FIELDS[..8]);
        v["running"] = json!(runtime.ready);
        v["busy"] = json!(runtime.active.is_some());
        v["active_turn_ids"] = json!(runtime.active.iter().collect::<Vec<_>>());
        v["last_outcome"] = if runtime.active.is_some() {
            json!("running")
        } else {
            summary["outcome"].clone()
        };
        if let Some(reply) = summary.get("reply") {
            v["last_reply"] = reply.clone()
        }
        Ok(v)
    }
    async fn start_session(&self, p: &Value, caller: Option<&str>) -> Result<Value> {
        let agent = required(p, "agent_id", "Agent id")?;
        let workspace = optional(p, "workspace_id");
        let root = optional(p, "root");
        if workspace.is_none() && root.is_none() {
            return Err(invalid("session start needs --workspace or --root"));
        }
        let policy = if let Some(v) = p.get("approve") {
            Some(
                serde_json::from_value::<PermissionPolicy>(v.clone()).map_err(|_| {
                    invalid("--approve must be ask, auto-read, auto-edit, or auto-all")
                })?,
            )
        } else {
            None
        };
        let resolved = workspace
            .map(|id| self.workspaces().resolve(id))
            .transpose()?
            .flatten();
        if workspace.is_some() && resolved.is_none() {
            return Err(err(
                "not_found",
                format!("Workspace not found: {}", workspace.unwrap()),
            ));
        }
        let mut directories = strings(&p["directories"]);
        let mapped = resolved
            .as_ref()
            .map(|w| crate::workspace_service::map_roots(w, &[]))
            .transpose()?;
        let cwd = mapped
            .as_ref()
            .and_then(|w| w["cwd"].as_str())
            .map(str::to_owned)
            .or_else(|| root.map(str::to_owned))
            .context("Workspace has no working directory")?;
        if let Some(w) = &mapped {
            let mut workspace_dirs = strings(&w["additionalDirectories"]);
            workspace_dirs.extend(directories);
            directories = workspace_dirs;
        }
        let project = optional(p, "project_id").map(str::to_owned).or_else(|| {
            resolved
                .as_ref()
                .and_then(|w| w["project_id"].as_str())
                .map(str::to_owned)
        });
        let store = self.store()?;
        if let (Some(c), Some(project)) = (caller, project.as_deref()) {
            self.project(project)?;
            store.ensure_external_coordinator(project, c)?;
        }
        let id = format!("sess-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        store.upsert_session(&SessionInput {
            id: id.clone(),
            agent_id: agent.into(),
            cwd: cwd.clone(),
            project_id: project.clone(),
            workspace_id: workspace.map(str::to_string),
            additional_directories: Some(directories.clone()),
            ..Default::default()
        })?;
        if let Some(c) = caller {
            store.set_session_external_client(&id, c)?;
        }
        if let Some(policy) = policy {
            store.set_session_permission_policy(
                &id,
                serde_json::to_value(policy)?.as_str().unwrap(),
            )?;
        }
        let row = self.session(&id)?;
        let mut ready = self.start_row(&row, policy).await?;
        let prompt = p["prompt"].as_str().unwrap_or("");
        let turn = if prompt.trim().is_empty() {
            None
        } else {
            let turn = uuid::Uuid::new_v4().to_string();
            self.prompt(&id, &turn, prompt)?;
            Some(turn)
        };
        ready["turn_id"] = json!(turn);
        ready["external_client"] = json!(caller);
        Ok(ready)
    }
    async fn start_row(
        &self,
        row: &PersistedSession,
        policy: Option<PermissionPolicy>,
    ) -> Result<Value> {
        let settings = crate::settings::SettingsStore::open(&self.root)?.snapshot();
        let agent = crate::agents::discover_agents(&self.root, &settings)
            .into_iter()
            .find(|a| a.id == row.agent_id)
            .ok_or_else(|| invalid(format!("Unknown ACP agent: {}", row.agent_id)))?;
        if !agent.installed {
            return Err(err(
                "error",
                format!("ACP agent is not installed: {}", row.agent_id),
            ));
        }
        let mut env = crate::installer::SetupService::new(self.root.clone()).spawn_env();
        env.extend(agent.env);
        let mut rx = self.runtime.subscribe();
        self.runtime.send(Command::StartConfigured {
            start: StartSession {
                local_id: row.id.clone(),
                agent: AgentCommand {
                    program: agent.command,
                    args: agent.args,
                    env,
                },
                cwd: row.cwd.clone().into(),
                acp_session_id: (!row.acp_session_id.is_empty())
                    .then(|| row.acp_session_id.clone()),
                mcp_servers: settings["mcp_servers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            },
            options: SessionOptions {
                agent_id: Some(row.agent_id.clone()),
                additional_directories: row
                    .additional_directories
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .map(PathBuf::from)
                    .collect(),
                permission_policy: policy.or_else(|| {
                    row.permission_policy
                        .as_deref()
                        .and_then(|s| serde_json::from_value(json!(s)).ok())
                }),
                ..Default::default()
            },
        })?;
        let result=tokio::time::timeout(Duration::from_secs(90),async{let mut init=Value::Null;while let Some(e)=rx.recv().await{if e.local_id()!=Some(&row.id){continue}self.observe(&e);match e{Event::Initialized{response,..}=>init=response,Event::SessionReady{session_id,response,..}=>{let caps=&init["agentCapabilities"];let mut ready=json!({"status":"ready","session_id":row.id,"acp_session_id":session_id,"agent_id":row.agent_id,"cwd":row.cwd,"additional_directories":row.additional_directories.clone().unwrap_or_default(),"config_options":response["configOptions"].as_array().cloned().unwrap_or_default(),"agent_capabilities":caps,"supports_session_list":!caps["sessionCapabilities"]["list"].is_null(),"supports_session_delete":!caps["sessionCapabilities"]["delete"].is_null(),"supports_session_resume":!caps["sessionCapabilities"]["resume"].is_null(),"supports_session_close":!caps["sessionCapabilities"]["close"].is_null(),"supports_additional_directories":!caps["sessionCapabilities"]["additionalDirectories"].is_null(),"supports_logout":!caps["auth"]["logout"].is_null(),"supports_providers":!caps["providers"].is_null(),"supports_nes":!caps["nes"].is_null(),"supports_steering":init["_meta"]["steering"]["supported"]==true});let support=crate::acp::initialized_fork_support(&init);ready["supports_session_fork"]=json!(support!=crate::acp::ForkSupport::None);ready["fork_support"]=fork_description(&init);ready["initialize_meta"]=init["_meta"].clone();ready["session_setup_meta"]=response["_meta"].clone();for (key,v) in [("project_id",row.project_id.as_ref()),("workspace_id",row.workspace_id.as_ref())]{if let Some(v)=v{ready[key]=json!(v)}}for (key,v) in [("modes",response.get("modes")),("protocol_version",init.get("protocolVersion")),("agent_info",init.get("agentInfo")),("initialize_meta",init.get("_meta")),("session_setup_meta",response.get("_meta"))]{if let Some(v)=v{ready[key]=v.clone()}}return Ok(ready)},Event::Error{error,..}=>return Err(err("error",error["message"].as_str().unwrap_or("Session start failed"))),Event::Exited{..}=>return Err(err("error","Session start was cancelled")),_=>{}}}Err(err("error","Session start was cancelled"))}).await.context("Session start timed out")?;
        result
    }
    fn prompt(&self, id: &str, turn: &str, text: &str) -> Result<()> {
        self.runtime.remember_prompt(
            id,
            turn,
            json!({"text":text,"turn_id":turn,"client_id":turn}),
        )?;
        self.runtime.send(Command::Prompt {
            local_id: id.into(),
            turn_id: turn.into(),
            prompt: vec![json!({"type":"text","text":text})],
        })
    }
    async fn send_session(self: &Arc<Self>, p: &Value) -> Result<Reply> {
        let id = required(p, "id", "Session id")?.to_owned();
        let message = required(p, "message", "Message")?.to_owned();
        let row = self.session(&id)?;
        let wait = p["wait"] == true;
        let stream = p["stream"] == true;
        let timeout = if let Some(v) = p.get("timeout") {
            let n = v
                .as_f64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
                .unwrap_or(f64::NAN);
            if !n.is_finite() || n <= 0. {
                return Err(invalid("--timeout must be a positive number of seconds"));
            }
            if !wait && !stream {
                return Err(invalid("--timeout requires --wait or --stream"));
            }
            Some(Duration::from_secs_f64(n))
        } else {
            None
        };
        if !self.snapshot(&id).await?.ready {
            self.start_row(&row, None).await?;
        }
        let turn = uuid::Uuid::new_v4().to_string();
        let mut events = self.runtime.subscribe();
        self.prompt(&id, &turn, &message)?;
        if stream {
            let (tx, rx) = mpsc::unbounded_channel();
            let id2 = id.clone();
            let turn2 = turn.clone();
            tokio::spawn(async move {
                let loop_future = async {
                    while let Some(e) = events.recv().await {
                        if e.local_id() != Some(&id2) {
                            continue;
                        }
                        for event in live::event(&e) {
                            if tx.send(event).is_err() {
                                return;
                            }
                        }
                        if matches!(&e,Event::TurnComplete{turn_id,..}if turn_id==&turn2)
                            || matches!(&e,Event::Error{turn_id,..}if turn_id.as_ref().is_none_or(|id|id==&turn2))
                        {
                            return;
                        }
                    }
                };
                if let Some(d) = timeout {
                    if tokio::time::timeout(d, loop_future).await.is_err() {
                        let _=tx.send(json!({"type":"result","session_id":id2,"turn_id":turn2,"status":"timeout","timestamp":transcript::timestamp(chrono::Utc::now().timestamp_millis())}));
                    }
                } else {
                    loop_future.await
                }
            });
            return Ok(Reply::Stream(rx));
        }
        if !wait {
            return Ok(Reply::Json(
                json!({"session_id":id,"turn_id":turn,"accepted":true,"state":"running"}),
            ));
        }
        let loop_future = async {
            while let Some(e) = events.recv().await {
                if e.local_id() != Some(&id) {
                    continue;
                }
                match e {
                    Event::TurnComplete { turn_id, .. } if turn_id == turn => return Ok(()),
                    Event::Error { turn_id, error, .. }
                        if turn_id.as_ref().is_none_or(|id| id == &turn) =>
                    {
                        return Err(err(
                            "error",
                            error["message"].as_str().unwrap_or("Prompt failed"),
                        ));
                    }
                    Event::Exited { .. } => return Err(err("error", "Agent exited")),
                    _ => {}
                }
            }
            Err(err("error", "Session event stream closed"))
        };
        let timed_out = if let Some(d) = timeout {
            match tokio::time::timeout(d, loop_future).await {
                Ok(r) => {
                    r?;
                    false
                }
                Err(_) => true,
            }
        } else {
            loop_future.await?;
            false
        };
        let status = self.status(&id).await?;
        if timed_out {
            return Err(ControlError {
                code: "timeout".into(),
                message: format!("Timed out after {}s", timeout.unwrap().as_secs_f64()),
                data: Some(
                    json!({"session_id":id,"turn_id":turn,"state":"timeout","status":status}),
                ),
            }
            .into());
        }
        Ok(Reply::Json(
            json!({"session_id":id,"turn_id":turn,"state":"complete","reply":status["last_reply"].as_str().unwrap_or(""),"status":status}),
        ))
    }
    fn pending(&self, id: &str) -> Vec<Value> {
        let map = self.sessions.lock().unwrap();
        let Some(s) = map.get(id) else { return vec![] };
        let mut out = vec![];
        for request in s.asks.values() {
            let p = &request["params"];
            let method = request["method"].as_str().unwrap_or("");
            let mut row = json!({"id":request["request_id"],"session_id":id});
            match method {
                "session/request_permission" => {
                    row["kind"] = json!("permission");
                    if let Some(title) = p["toolCall"].get("title") {
                        row["title"] = title.clone()
                    }
                    row["options"] = p["options"].clone()
                }
                "fs/write_text_file" => {
                    row["kind"] = json!("fs_write");
                    row["path"] = p["path"].clone();
                    row["title"] = p["path"].clone();
                    row["options"] = json!([{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"reject","name":"Reject","kind":"reject_once"}])
                }
                "elicitation/create" => {
                    row["kind"] = json!("elicitation");
                    row["message"] = p["message"].clone()
                }
                _ => continue,
            }
            out.push(row)
        }
        out
    }
    fn respond(&self, id: &str, request: &str, option: &str) -> Result<()> {
        let ask = self
            .sessions
            .lock()
            .unwrap()
            .get(id)
            .and_then(|s| s.asks.get(request))
            .cloned()
            .ok_or_else(|| err("not_found", format!("Request not found: {request}")))?;
        let result = match ask["method"].as_str().unwrap_or("") {
            "session/request_permission" => {
                if matches!(option, "cancel" | "reject") {
                    json!({"outcome":{"outcome":"cancelled"}})
                } else {
                    json!({"outcome":{"outcome":"selected","optionId":option}})
                }
            }
            "fs/write_text_file" => {
                json!({"approved":matches!(option,"allow"|"approve"|"allow_once")})
            }
            "elicitation/create" => {
                json!({"action":if option=="cancel"{"cancel"}else if option=="accept"&&ask["params"]["mode"]=="url"{"accept"}else{"decline"}})
            }
            _ => return Err(invalid("Unsupported broker request")),
        };
        self.runtime.send(Command::Reply {
            local_id: id.into(),
            request_id: ask["id"].clone(),
            result,
        })?;
        Ok(())
    }
    fn task_record(&self, id: &str) -> Result<Value> {
        let store = self.store()?;
        let mut v = json!(
            store
                .get_external_task(id)?
                .ok_or_else(|| err("not_found", format!("Task not found: {id}")))?
        );
        v["notes"] = json!(store.list_external_task_notes(id)?);
        Ok(v)
    }
    fn owned_task(&self, p: &Value, c: Option<&str>) -> Result<Value> {
        let id = required(p, "task_id", "Task id")?;
        let t = self.task_record(id)?;
        if optional(p, "project_id").is_some_and(|p| t["project_id"] != p)
            || client(p, c).is_some_and(|c| t["coordinator_name"] != c)
        {
            return Err(err("not_found", format!("Task not found: {id}")));
        }
        Ok(t)
    }
    fn list_work(&self, p: &Value, c: Option<&str>) -> Result<Value> {
        let project = optional(p, "project_id").or(optional(p, "id"));
        if let Some(p) = project {
            self.project(p)?;
        }
        let caller = client(p, c);
        let store = self.store()?;
        let tasks = store
            .list_external_tasks(project, caller)?
            .iter()
            .map(|t| self.task_record(&t.id))
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"project_id":project,"client":caller,"tasks":tasks}))
    }
    async fn submit_work(&self, p: &Value, c: Option<&str>) -> Result<Value> {
        let project = required(p, "project_id", "Project id")?;
        self.project(project)?;
        let kind = p["type"].as_str().unwrap_or("message");
        if !matches!(
            kind,
            "message" | "delegate" | "steer" | "cancel" | "complete"
        ) {
            return Err(invalid(format!("Unknown work command: {kind}")));
        }
        let text = p["text"].as_str().unwrap_or("");
        if text.trim().is_empty() {
            return Err(invalid("Work text is required"));
        }
        let command = optional(p, "command_id")
            .map(str::to_string)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut value = json!({"projectId":project,"commandId":command,"type":kind,"text":text});
        for (src, dst) in [("worker_id", "workerId"), ("run_id", "runId")] {
            if let Some(s) = optional(p, src) {
                value[dst] = json!(s)
            }
        }
        if let Some(c) = c.filter(|s| !s.is_empty()) {
            let store = self.store()?;
            let (coord, _) = store.ensure_external_coordinator(project, c)?;
            let task = store.insert_external_task(
                project,
                &coord,
                &command,
                kind,
                text,
                optional(p, "worker_id"),
            )?;
            return Ok(
                json!({"project_id":project,"command_id":command,"external_coordinator":coord.name,"routed":"external","task":task}),
            );
        }
        self.work.submit(value).await?;
        Ok(
            json!({"project_id":project,"command_id":command,"external_coordinator":null,"routed":"builtin"}),
        )
    }
    fn merge_client_facts(&self, project: &str, client: &str, view: &mut Value) -> Result<()> {
        let store = self.store()?;
        let mut sessions = view["facts"]["sessions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut turns = view["facts"]["turns"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for s in store.list_sessions(500)?.iter().filter(|s| {
            s.project_id.as_deref() == Some(project)
                && s.external_client.as_deref() == Some(client)
                && s.archived_at.is_none()
        }) {
            if !sessions.iter().any(|v| v["id"] == s.id) {
                sessions.push(json!({"id":s.id,"bindingKey":s.id,"agentId":s.agent_id,"authority":client,"scopeId":project,"workThreadId":crate::project_work::work_thread(project,None,Some(&format!("client:{}",s.id))),"privacyPartition":client,"driverId":"backchat-cli","generation":1,"state":"open","createdAt":transcript::timestamp(s.created_at),"lastUsedAt":transcript::timestamp(s.last_used_at)}));
            }
            let mut i = 0;
            for e in store.load_history(&s.id)? {
                if e.r#type != "user_prompt" {
                    continue;
                }
                let p = serde_json::from_str::<Value>(&e.data).unwrap_or_default();
                let text = p["text"].as_str().unwrap_or("");
                if text.trim().is_empty() {
                    continue;
                }
                let id = format!("cli-{}-{i}", s.id);
                i += 1;
                if turns.iter().any(|v| v["id"] == id) {
                    continue;
                }
                turns.push(json!({"id":id,"sessionId":s.id,"triggerEventId":e.seq.to_string(),"contextProjectionId":"","contextDigest":text.chars().take(120).collect::<String>(),"allow":[],"state":"completed","createdAt":transcript::timestamp(e.ts),"completedAt":transcript::timestamp(e.ts)}));
            }
        }
        if !view["facts"].is_object() {
            view["facts"] = json!({})
        }
        view["facts"]["sessions"] = json!(sessions);
        view["facts"]["turns"] = json!(turns);
        Ok(())
    }
}

fn fork_description(init: &Value) -> Value {
    let level = crate::acp::initialized_fork_support(init);
    let caps = &init["agentCapabilities"];
    let (reason, message, source) = if caps.is_null() {
        (
            "not-initialized",
            "This agent has not reported whether it can fork a session.",
            None,
        )
    } else if caps["sessionCapabilities"]["fork"].is_null() {
        (
            "session-fork-not-advertised",
            "This agent does not support forking a session.",
            None,
        )
    } else if caps.pointer("/_meta/jetbrains/air/fork/version") == Some(&json!(1))
        && caps.pointer("/_meta/jetbrains/air/fork/inclusive") == Some(&json!(true))
    {
        (
            "message-fork-advertised",
            "This agent can fork from a specific message.",
            Some("capability"),
        )
    } else if caps.pointer("/_meta/jetbrains/air/fork").is_some() {
        (
            "message-fork-capability-invalid",
            "This agent advertised a message fork capability this client does not recognize.",
            None,
        )
    } else if level == crate::acp::ForkSupport::Message {
        (
            "message-fork-verified-adapter",
            "This agent can fork from a specific message.",
            Some("verified-adapter"),
        )
    } else {
        (
            "message-fork-not-advertised",
            "This agent can fork the whole session but not from a specific message.",
            None,
        )
    };
    let mut out = json!({"level":level,"reason":reason,"message":message});
    if let Some(source) = source {
        out["messageFork"] = json!({"version":1,"inclusive":true,"source":source})
    }
    out
}
