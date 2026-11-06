//! Native CLI parser/client: preserves src/cli argument and Unix HTTP behavior.
use super::*;
use std::io::{BufRead, Write};
#[derive(Debug, Clone)]
pub struct Parsed {
    pub json: bool,
    pub help: bool,
    pub client: Option<String>,
    pub group: String,
    pub action: String,
    pub args: Vec<String>,
    pub flags: Value,
}
pub fn parse(argv: &[String]) -> Result<Parsed> {
    let mut flags = json!({});
    let mut positional = vec![];
    let mut client = None;
    let mut i = 0;
    while i < argv.len() {
        let token = &argv[i];
        i += 1;
        if token == "--" {
            positional.extend(argv[i..].iter().cloned());
            break;
        }
        if !token.starts_with("--") {
            positional.push(token.clone());
            continue;
        }
        let (key, inline) = token[2..]
            .split_once('=')
            .map(|(k, v)| (k, Some(v)))
            .unwrap_or((&token[2..], None));
        if key.is_empty() {
            return Err(invalid("Missing flag name"));
        }
        let boolean = matches!(
            key,
            "json" | "help" | "wait" | "stream" | "force" | "clear" | "delete-threads"
        );
        let value = if let Some(v) = inline {
            json!(v)
        } else if boolean {
            json!(true)
        } else {
            let v = argv
                .get(i)
                .filter(|s| !s.starts_with("--"))
                .ok_or_else(|| invalid(format!("Missing value for --{key}")))?;
            i += 1;
            json!(v)
        };
        if key == "client" {
            client = Some(
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string()),
            );
            continue;
        }
        if matches!(key, "source" | "dir") {
            if !flags[key].is_array() {
                flags[key] = json!([])
            }
            flags[key].as_array_mut().unwrap().push(value)
        } else {
            flags[key] = if boolean { json!(true) } else { value }
        }
    }
    Ok(Parsed {
        json: flags["json"] == true,
        help: flags["help"] == true,
        client,
        group: positional.first().cloned().unwrap_or_default(),
        action: positional.get(1).cloned().unwrap_or_default(),
        args: positional.get(2..).unwrap_or_default().to_vec(),
        flags,
    })
}
fn arg(p: &Parsed, i: usize, name: &str) -> Result<String> {
    p.args
        .get(i)
        .filter(|s| !s.is_empty())
        .cloned()
        .ok_or_else(|| invalid(format!("{name} is required")))
}
fn flag(p: &Parsed, key: &str) -> Result<String> {
    p.flags[key]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid(format!("--{key} is required")))
}
fn copy(p: &Parsed, v: &mut Value, src: &str, dst: &str) {
    if p.flags[src].is_string() {
        v[dst] = p.flags[src].clone()
    }
}
pub fn command(p: &Parsed) -> Result<(String, Value)> {
    let g = p.group.as_str();
    let mut a = p.action.as_str();
    if matches!(g, "project" | "workspace") && a == "delete" {
        a = "remove"
    }
    let method = format!("{g}.{a}");
    let mut v = json!({});
    match (g, a) {
        ("project", "list") => {}
        ("project", "show") | ("project", "remove") => {
            v["id"] = json!(arg(p, 0, "project id")?);
            if a == "remove" {
                v["force"] = json!(p.flags["force"] == true)
            }
        }
        ("project", "create") => {
            let name = flag(p, "name")?;
            if name.is_empty() {
                return Err(invalid("--name is required"));
            }
            if p.flags["source"].as_array().is_none_or(Vec::is_empty) {
                return Err(invalid("At least one --source directory is required"));
            }
            v = json!({"name":name,"sources":p.flags["source"]})
        }
        ("workspace", "list") => copy(p, &mut v, "project", "project_id"),
        ("workspace", "show") | ("workspace", "remove") => {
            v["id"] = json!(arg(p, 0, "workspace id")?);
            if a == "remove" {
                v["force"] = json!(p.flags["force"] == true)
            }
        }
        ("workspace", "create") => {
            v = json!({"project_id":flag(p,"project")?,"branch":flag(p,"branch")?});
            copy(p, &mut v, "base", "base")
        }
        ("session", "list") => {
            copy(p, &mut v, "workspace", "workspace_id");
            copy(p, &mut v, "project", "project_id")
        }
        ("session", "start") => {
            v["agent_id"] = json!(flag(p, "agent")?);
            for (src, dst) in [
                ("workspace", "workspace_id"),
                ("root", "root"),
                ("prompt", "prompt"),
                ("approve", "approve"),
                ("project", "project_id"),
            ] {
                copy(p, &mut v, src, dst)
            }
            if p.flags["dir"].is_array() {
                v["directories"] = p.flags["dir"].clone()
            }
        }
        ("session", "send") => {
            v["id"] = json!(arg(p, 0, "session id")?);
            let message = p.args.get(1..).unwrap_or_default().join(" ");
            if message.is_empty() {
                return Err(invalid("message is required"));
            }
            v["message"] = json!(message);
            v["wait"] = json!(p.flags["wait"] == true);
            v["stream"] = json!(p.flags["stream"] == true);
            copy(p, &mut v, "timeout", "timeout")
        }
        ("session", "status")
        | ("session", "transcript")
        | ("session", "cancel")
        | ("session", "pending") => {
            v["id"] = json!(arg(p, 0, "session id")?);
            if a == "transcript" {
                copy(p, &mut v, "since", "since")
            }
        }
        ("session", "respond") => {
            v = json!({"id":arg(p,0,"session id")?,"request_id":arg(p,1,"request id")?,"option":arg(p,2,"option")?})
        }
        ("work", "list") | ("work", "status") => {
            if let Some(id) = p.args.first().filter(|s| !s.is_empty()) {
                v["id"] = json!(id)
            }
            copy(p, &mut v, "project", "project_id")
        }
        ("work", "submit") => {
            v = json!({"project_id":flag(p,"project")?,"text":flag(p,"text")?});
            for (src, dst) in [("type", "type"), ("worker", "worker_id"), ("run", "run_id")] {
                copy(p, &mut v, src, dst)
            }
        }
        ("work", "view") => {
            if p.flags["task"].is_string() {
                copy(p, &mut v, "task", "task_id");
                copy(p, &mut v, "project", "project_id")
            } else {
                v["project_id"] = json!(flag(p, "project")?)
            }
        }
        ("work", "steer") | ("work", "cancel") | ("work", "transcript") => {
            v = json!({"project_id":flag(p,"project")?,"task_id":flag(p,"task")?});
            if a == "steer" {
                v["text"] = json!(flag(p, "text")?)
            } else if a == "cancel" {
                copy(p, &mut v, "text", "text")
            }
        }
        ("work", "goal") => {
            v = json!({"project_id":flag(p,"project")?,"thread_id":flag(p,"thread")?});
            for key in ["status", "objective"] {
                copy(p, &mut v, key, key)
            }
            if p.flags["clear"] == true {
                v["clear"] = json!(true)
            }
        }
        _ => {
            return Err(invalid(format!(
                "Unknown command: {}",
                if g.is_empty() && a.is_empty() {
                    "(none)".into()
                } else {
                    [g, a]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                }
            )));
        }
    }
    Ok((method, v))
}
fn s(v: &Value, k: &str) -> String {
    v[k].as_str().map(str::to_owned).unwrap_or_else(|| {
        if v[k].is_null() {
            "undefined".into()
        } else {
            v[k].to_string()
        }
    })
}
pub fn format_text(method: &str, v: &Value) -> String {
    let list = v.as_array();
    match method {
        "project.list" if list.is_some() => {
            let a = list.unwrap();
            if a.is_empty() {
                "No projects.".into()
            } else {
                a.iter()
                    .map(|p| {
                        format!(
                            "{}\t{}\t{}",
                            s(p, "id"),
                            s(p, "name"),
                            s(p, "primary_folder")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "project.remove" | "workspace.remove" => format!("removed {}", s(v, "id")),
        "project.show" | "project.create" => format!(
            "{}\t{}\n{}",
            s(v, "id"),
            s(v, "name"),
            v["source_folders"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        "workspace.list" if list.is_some() => {
            let a = list.unwrap();
            if a.is_empty() {
                "No workspaces.".into()
            } else {
                a.iter()
                    .map(|w| {
                        format!(
                            "{}\t{}\t{}\t{}",
                            s(w, "id"),
                            s(w, "kind"),
                            w["branch"].as_str().unwrap_or(""),
                            s(w, "name")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "workspace.show" | "workspace.create" => {
            let mut lines = vec![format!(
                "{}\t{}\t{}",
                s(v, "id"),
                v["kind"].as_str().unwrap_or("managed"),
                v["branch"].as_str().unwrap_or("")
            )];
            for r in v
                .get("repos")
                .filter(|v| v.is_array())
                .unwrap_or(&v["worktrees"])
                .as_array()
                .into_iter()
                .flatten()
            {
                lines.push(format!(
                    "{}\t{}\t{}\tdirty={}",
                    r["path"]
                        .as_str()
                        .or(r["repo_root"].as_str())
                        .unwrap_or("undefined"),
                    r["branch"].as_str().unwrap_or(""),
                    r["head"].as_str().unwrap_or(""),
                    if r["dirty"] == true { "yes" } else { "no" }
                ))
            }
            lines.join("\n")
        }
        "work.list" | "work.status" if v["tasks"].is_array() => {
            let a = v["tasks"].as_array().unwrap();
            if a.is_empty() {
                "No tasks.".into()
            } else {
                a.iter()
                    .map(|t| {
                        format!(
                            "{}\t{}\t{}\t{}",
                            s(t, "id"),
                            s(t, "status"),
                            s(t, "coordinator_name"),
                            s(t, "text")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "work.submit" if v["routed"] == "external" => format!(
            "{}\t{}\t{}",
            v["task"]["id"]
                .as_str()
                .or(v["command_id"].as_str())
                .unwrap_or("undefined"),
            s(v, "external_coordinator"),
            v["task"]["text"].as_str().unwrap_or("")
        ),
        _ => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}
pub fn run(argv: &[String]) -> i32 {
    let parsed = match parse(argv).and_then(|p| {
        if p.help || argv.is_empty() {
            return Ok((p, None));
        }
        let call = command(&p)?;
        Ok((p, Some(call)))
    }) {
        Ok(p) => p,
        Err(e) => {
            if argv.iter().any(|s| s == "--json") {
                eprintln!(
                    "{}",
                    json!({"ok":false,"error":{"code":"invalid_args","message":e.to_string()}})
                )
            } else {
                eprintln!("{e}")
            }
            return 5;
        }
    };
    let (p, call) = parsed;
    let Some((method, params)) = call else {
        print!("{}", include_str!("help.txt"));
        return 0;
    };
    let path = socket_path(&crate::settings::storage_root());
    let result = (|| -> Result<Value> {
        let client = reqwest::blocking::Client::builder()
            .unix_socket(path.clone())
            .no_proxy()
            .build()?;
        let mut body = json!({"method":method,"params":params});
        if let Some(c) = p
            .client
            .as_ref()
            .filter(|s| !s.is_empty())
            .cloned()
            .or_else(|| {
                std::env::var("BACKCHAT_CLIENT")
                    .ok()
                    .filter(|s| !s.is_empty())
            })
        {
            body["client"] = json!(c)
        }
        let response=client.post("http://localhost/v1/call").json(&body).send().map_err(|e|if e.is_connect(){err("app_not_running",format!("Backchat is not running. Start the app and try again.\nControl socket: {}",path.display()))}else{e.into()})?;
        if response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.contains("ndjson"))
        {
            let mut events = vec![];
            for line in std::io::BufReader::new(response).lines() {
                let line = line?;
                if line.trim().is_empty() {
                    continue;
                }
                let value: Value = serde_json::from_str(&line)?;
                if params["stream"] == true {
                    println!("{value}");
                    let _ = std::io::stdout().flush();
                }
                events.push(value)
            }
            if let Some(last) = events.last() {
                if last["status"] == "timeout"
                    || last["type"] == "result" && last["status"] == "error"
                {
                    return Err(ControlError {
                        code: if last["status"] == "timeout" {
                            "timeout"
                        } else {
                            "error"
                        }
                        .into(),
                        message: if last["status"] == "timeout" {
                            "Timed out"
                        } else {
                            last["message"].as_str().unwrap_or("Session error")
                        }
                        .into(),
                        data: Some(json!({"events":events})),
                    }
                    .into());
                }
            }
            return Ok(json!({"events":events}));
        }
        let body: Value = response.json()?;
        if body["ok"] == true {
            Ok(body["result"].clone())
        } else {
            Err(ControlError {
                code: body["error"]["code"].as_str().unwrap_or("error").into(),
                message: body["error"]["message"]
                    .as_str()
                    .unwrap_or("Control request failed")
                    .into(),
                data: body.get("result").cloned(),
            }
            .into())
        }
    })();
    match result {
        Ok(v) => {
            if params["stream"] != true {
                println!(
                    "{}",
                    if p.json {
                        serde_json::to_string_pretty(&v).unwrap()
                    } else {
                        format_text(&method, &v)
                    }
                )
            }
            0
        }
        Err(e) => {
            let code = classify(&e);
            let data = e
                .downcast_ref::<ControlError>()
                .and_then(|e| e.data.clone());
            if p.json || data.is_some() {
                let mut v = json!({"ok":false,"error":{"code":code,"message":e.to_string()}});
                if let Some(d) = data {
                    v["result"] = d
                }
                println!("{}", serde_json::to_string_pretty(&v).unwrap())
            }
            if !p.json {
                eprintln!("{e}")
            }
            exit_code(&code)
        }
    }
}
