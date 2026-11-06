#![cfg(unix)]
use backchat_core::control_server::{cli, transcript};
use serde_json::{Value, json};
#[test]
fn original_control_transcript_and_cli_oracle() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/control-oracle.json")).unwrap();
    let mut failures = vec![];
    for (i, c) in cases.iter().enumerate() {
        let a = &c["args"];
        let r: Result<Value, anyhow::Error> = match c["kind"].as_str().unwrap() {
            "transcript" => transcript::from_history(
                &serde_json::from_value::<Vec<backchat_core::storage::PersistedEvent>>(
                    a[0].clone(),
                )
                .unwrap(),
                a[1].as_str(),
            )
            .map(|v| json!(v)),
            "summary" => Ok(transcript::summary(
                &serde_json::from_value::<Vec<backchat_core::storage::PersistedEvent>>(
                    a[0].clone(),
                )
                .unwrap(),
            )),
            "cli" => cli::parse(&serde_json::from_value::<Vec<String>>(a[0].clone()).unwrap())
                .and_then(|p| cli::command(&p))
                .map(|(m, p)| json!({"method":m,"params":p})),
            "format" => Ok(json!(cli::format_text(a[0].as_str().unwrap(), &a[1]))),
            _ => unreachable!(),
        };
        match r {
            Ok(v) if c.get("error").is_none() && v == c["expected"] => {}
            Err(e) if c["error"] == e.to_string() => {}
            other => failures.push(format!(
                "{i} {} expected {} actual {:?}",
                c["kind"], c, other
            )),
        }
    }
    assert!(
        failures.is_empty(),
        "{} differences:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
