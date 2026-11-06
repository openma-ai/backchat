use anyhow::Result;
use backchat_core::{git_environment::*, task_environment::*};
use serde_json::{Value, json};
use std::path::Path;
fn normalize(v: Value) -> Value {
    match v {
        Value::Number(n) if n.is_f64() && n.as_f64().unwrap().fract() == 0. => {
            json!(n.as_f64().unwrap() as i64)
        }
        Value::Array(a) => json!(a.into_iter().map(normalize).collect::<Vec<_>>()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, normalize(v))).collect()),
        v => v,
    }
}
fn git(root: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=Oracle",
            "-c",
            "user.email=oracle@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[tokio::test]
async fn original_git_review_and_environment_oracle() -> Result<()> {
    let fixtures: Value =
        serde_json::from_str(include_str!("fixtures/git-environment-oracle.json"))?;
    let root = tempfile::tempdir()?;
    git(root.path(), &["init", "-b", "main"]);
    std::fs::write(root.path().join("tracked.txt"), "first\n")?;
    std::fs::write(root.path().join("delete.txt"), "remove\n")?;
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-m", "base"]);
    git(
        root.path(),
        &[
            "remote",
            "add",
            "origin",
            "git@example.invalid:team/repository.git",
        ],
    );
    std::fs::write(root.path().join("tracked.txt"), "first\nsecond\n")?;
    std::fs::remove_file(root.path().join("delete.txt"))?;
    std::fs::write(root.path().join("new.txt"), "new\n")?;
    for (index, f) in fixtures["fixtures"].as_array().unwrap().iter().enumerate() {
        let a = &f["args"];
        let result = match f["method"].as_str().unwrap() {
            "checkState" => json!(check_state(&a[0])),
            "review" => parse_review(&a[0], a[1].as_str().unwrap()).unwrap_or(Value::Null),
            "configuredEnvironment" => {
                configured_environment(a[0].as_str().unwrap(), a[1].as_array().unwrap())
            }
            "liveGit" => {
                let mut result = read_git_environment(root.path()).await.unwrap();
                result["cwd"] = json!("ROOT");
                result["head"] = json!("BASE");
                result
            }
            "compareGitBranches" => {
                git(root.path(), &["checkout", "-b", "feature"]);
                git(root.path(), &["add", "."]);
                git(root.path(), &["commit", "-m", "feature"]);
                compare_git_branches(root.path(), "main", "feature").await?
            }
            v => panic!("{v}"),
        };
        assert_eq!(
            normalize(result),
            f["result"],
            "fixture {index} {}",
            f["method"]
        );
    }
    Ok(())
}
