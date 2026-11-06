//! Read-only Git state and review discovery, matching git-environment.ts/git-reviews.ts.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path, time::Duration};
use tokio::process::Command;
async fn command(program: &str, args: &[&str], cwd: &Path, review: bool) -> Result<String> {
    let mut command = Command::new(program);
    command.args(args).current_dir(cwd).kill_on_drop(true);
    if review {
        command
            .env("GH_PROMPT_DISABLED", "1")
            .env("GLAB_NO_PROMPT", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0");
    }
    let output = if review {
        tokio::time::timeout(Duration::from_secs(8), command.output()).await??
    } else {
        command.output().await?
    };
    ensure!(
        output.status.success(),
        "{program} exited with {}",
        output.status
    );
    ensure!(
        output.stdout.len() <= if review { 2 } else { 4 } * 1024 * 1024,
        "{program} output exceeded the maximum buffer"
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
async fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    Ok(command("git", args, cwd, false).await?.trim().to_string())
}
pub fn numstat(value: &str) -> Vec<Value> {
    value.split('\n').filter(|l|!l.is_empty()).filter_map(|line|{let mut f=line.split('\t');let inserted=f.next()?;let deleted=f.next()?;let path=f.collect::<Vec<_>>().join("\t");if path.is_empty(){return None}Some(json!({"path":path,"insertions":inserted.parse::<f64>().ok().filter(|n|n.is_finite()).unwrap_or(0.),"deletions":deleted.parse::<f64>().ok().filter(|n|n.is_finite()).unwrap_or(0.)}))}).collect()
}
pub async fn read_git_environment(cwd: &Path) -> Option<Value> {
    let result:Result<Value>=async{let(head,branch,remote,status,diff)=tokio::join!(git(cwd,&["rev-parse","HEAD"]),git(cwd,&["rev-parse","--abbrev-ref","HEAD"]),git(cwd,&["remote","get-url","origin"]),command("git",&["status","--porcelain=v1","-z"],cwd,false),git(cwd,&["diff","HEAD","--numstat"]));let head=head?;let branch=branch.unwrap_or_else(|_|"HEAD".into());let changes:Vec<_>=status?.split('\0').filter(|s|!s.is_empty()).map(|entry|{let code=entry.chars().take(2).collect::<String>();let code=if code.trim().is_empty(){"M"}else{code.trim()};let path=entry.chars().skip(3).collect::<String>();let path=path.rsplit(" -> ").next().unwrap_or(&path);json!({"path":path,"status":code})}).collect();let mut files=numstat(&diff.unwrap_or_default());let mut seen:HashSet<String>=files.iter().filter_map(|v|v["path"].as_str().map(str::to_owned)).collect();for change in &changes{if change["status"]=="??"&&seen.insert(change["path"].as_str().unwrap_or("").into()){files.push(json!({"path":change["path"],"insertions":1,"deletions":0}));}}let mut result=json!({"cwd":cwd,"head":head,"branch":if branch=="HEAD"{Value::Null}else{json!(branch)},"changes":changes,"insertions":sum(&files,"insertions"),"deletions":sum(&files,"deletions")});if let Ok(remote)=remote{if !remote.is_empty(){result["remote"]=json!(remote)}}Ok(result)}.await;
    result.ok()
}
fn sum(files: &[Value], key: &str) -> Value {
    let n = files
        .iter()
        .map(|v| v[key].as_f64().unwrap_or(0.))
        .sum::<f64>();
    if n.fract() == 0. && n.abs() <= i64::MAX as f64 {
        json!(n as i64)
    } else {
        json!(n)
    }
}
pub async fn compare_git_branches(cwd: &Path, base: &str, head: &str) -> Result<Value> {
    let range = format!("{base}...{head}");
    let files = numstat(&git(cwd, &["diff", &range, "--numstat"]).await?);
    Ok(
        json!({"baseBranch":base,"headBranch":head,"insertions":sum(&files,"insertions"),"deletions":sum(&files,"deletions"),"files":files}),
    )
}
pub fn check_state(value: &Value) -> &'static str {
    match value.as_str().unwrap_or("").to_lowercase().as_str() {
        "failure" | "failed" | "error" | "cancelled" | "canceled" | "timed_out"
        | "action_required" | "startup_failure" => "failed",
        "pending"
        | "queued"
        | "running"
        | "in_progress"
        | "created"
        | "waiting_for_resource"
        | "preparing"
        | "manual"
        | "scheduled"
        | "requested"
        | "waiting" => "pending",
        "success" | "passed" | "neutral" | "skipped" => "passed",
        _ => "unknown",
    }
}
pub fn parse_review(item: &Value, kind: &str) -> Option<Value> {
    if !item.is_object() {
        return None;
    }
    let raw = item["state"].as_str().unwrap_or("").to_lowercase();
    let state = if raw == "opened" {
        "open"
    } else {
        raw.as_str()
    };
    if !["open", "merged", "closed"].contains(&state) {
        return None;
    }
    let number = item[if kind == "PR" { "number" } else { "iid" }].as_f64()?;
    if number < 1. || number.fract() != 0. || number > 9007199254740991. {
        return None;
    }
    let address = if kind == "PR" {
        item.get("url")
            .filter(|v| !v.is_null())
            .unwrap_or(&item["html_url"])
    } else {
        &item["web_url"]
    }
    .as_str()?;
    let url = url::Url::parse(address).ok()?;
    if !["http", "https"].contains(&url.scheme())
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let suffix = format!(
        "{}{number}",
        if kind == "PR" {
            "/pull/"
        } else {
            "/-/merge_requests/"
        }
    );
    if !url.path().ends_with(&suffix) {
        return None;
    }
    let decision = item["reviewDecision"].as_str().unwrap_or("").to_lowercase();
    let review = match decision.as_str() {
        "approved" => "approved",
        "changes_requested" => "changes_requested",
        _ if decision == "review_required" || item["detailed_merge_status"] == "not_approved" => {
            "required"
        }
        _ => "unknown",
    };
    let checks = if kind == "MR" {
        let pipeline = item
            .get("head_pipeline")
            .filter(|v| !v.is_null())
            .unwrap_or(&item["pipeline"]);
        check_state(&pipeline["status"])
    } else {
        let checks: Vec<_> = item["statusCheckRollup"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| {
                check_state(
                    c.get("conclusion")
                        .filter(|v| truthy(v))
                        .or_else(|| c.get("state").filter(|v| truthy(v)))
                        .unwrap_or(&c["status"]),
                )
            })
            .collect();
        if checks.contains(&"failed") {
            "failed"
        } else if checks.contains(&"pending") {
            "pending"
        } else if !checks.is_empty() && checks.iter().all(|s| *s == "passed") {
            "passed"
        } else {
            "unknown"
        }
    };
    Some(
        json!({"kind":kind,"number":number as u64,"url":format!("{}{}",url.origin().ascii_serialization(),url.path()),"title":item["title"].as_str().unwrap_or(""),"state":state,"draft":item["isDraft"]==true||item["draft"]==true||item["work_in_progress"]==true,"checks":checks,"review":review}),
    )
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.),
        _ => true,
    }
}
const PR_FIELDS: &str = "number,url,title,state,isDraft,statusCheckRollup,reviewDecision";
async fn review_json(cwd: &Path, program: &str, args: &[&str]) -> Value {
    command(program, args, cwd, true)
        .await
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}
pub async fn read_git_reviews(cwd: &Path) -> Vec<Value> {
    let remote = command("git", &["remote", "get-url", "origin"], cwd, true)
        .await
        .unwrap_or_default();
    let remote = remote.trim();
    if remote.is_empty() {
        return vec![];
    }
    let host = if remote.contains("://") {
        url::Url::parse(remote)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default()
    } else {
        remote
            .split_once(':')
            .map(|(host, _)| host.rsplit('@').next().unwrap_or(host).to_string())
            .unwrap_or_default()
    };
    if host.is_empty() || host == "bitbucket.org" {
        return vec![];
    }
    if host != "github.com" {
        let result = review_json(cwd, "glab", &["mr", "view", "--output", "json"]).await;
        if let Some(mr) = parse_review(&result, "MR") {
            return vec![mr];
        }
        if !result.is_null() {
            return vec![];
        }
    }
    if let Some(pr) = parse_review(
        &review_json(cwd, "gh", &["pr", "view", "--json", PR_FIELDS]).await,
        "PR",
    ) {
        return vec![pr];
    }
    let head = command("git", &["rev-parse", "HEAD"], cwd, true)
        .await
        .unwrap_or_default();
    let head = head.trim();
    if !(40..=64).contains(&head.len()) || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return vec![];
    }
    let repo = review_json(
        cwd,
        "gh",
        &["repo", "view", "--json", "nameWithOwner,parent"],
    )
    .await;
    let mut seen = HashSet::new();
    for name in [&repo["parent"]["nameWithOwner"], &repo["nameWithOwner"]]
        .iter()
        .filter_map(|v| v.as_str())
    {
        if !seen.insert(name) || !valid_repo(name) {
            continue;
        }
        let path = format!("repos/{name}/commits/{head}/pulls");
        let items = review_json(cwd, "gh", &["api", &path]).await;
        let reviews: Vec<_> = items
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| parse_review(v, "PR"))
            .filter(|r| r["state"] == "open")
            .collect();
        if !reviews.is_empty() {
            let mut out = vec![];
            for item in reviews {
                out.push(
                    parse_review(
                        &review_json(
                            cwd,
                            "gh",
                            &[
                                "pr",
                                "view",
                                item["url"].as_str().unwrap(),
                                "--json",
                                PR_FIELDS,
                            ],
                        )
                        .await,
                        "PR",
                    )
                    .unwrap_or(item),
                );
            }
            return out;
        }
    }
    vec![]
}
fn valid_repo(s: &str) -> bool {
    let Some((owner, repo)) = s.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !repo.is_empty()
        && owner
            .bytes()
            .chain(repo.bytes())
            .all(|c| c.is_ascii_alphanumeric() || [b'_', b'.', b'-'].contains(&c))
}
