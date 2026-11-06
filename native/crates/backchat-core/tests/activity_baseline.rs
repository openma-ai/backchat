use anyhow::Result;
use backchat_core::{activity, storage::SessionStore};
use serde_json::{Value, json};
#[test]
fn display_matches_original_activity_and_intl() -> Result<()> {
    let f: Value = serde_json::from_str(include_str!("fixtures/activity-oracle.json"))?;
    for (index, c) in f["fixtures"].as_array().unwrap().iter().enumerate() {
        let a = &c["args"];
        let zh = |i: usize| a[i] == "zh-CN";
        let actual = match c["method"].as_str().unwrap() {
            "grid" => activity::grid(a[0].as_array().unwrap(), a[1].as_str().unwrap()),
            "monthLabels" => json!(activity::month_labels(a[0].as_array().unwrap(), zh(1))),
            "level" => json!(activity::level(
                a[0].as_f64().unwrap(),
                a[1].as_f64().unwrap()
            )),
            "compact" => json!(activity::compact(a[0].as_f64().unwrap(), zh(1))),
            "number" => json!(activity::number(a[0].as_f64().unwrap())),
            "cell" => json!(format!(
                "{}: {}",
                activity::date(
                    chrono::NaiveDate::parse_from_str(a[0].as_str().unwrap(), "%Y-%m-%d")?,
                    zh(2)
                ),
                a[1]
            )),
            "unit" => json!(activity::unit(
                a[0].as_i64().unwrap(),
                a[1].as_str().unwrap(),
                a[2].as_str().unwrap()
            )),
            "harnessName" => json!(activity::harness_name(a[0].as_str().unwrap())),
            _ => unreachable!(),
        };
        assert_eq!(actual, c["result"], "case {index}: {} {a}", c["method"]);
    }
    Ok(())
}
#[test]
fn sql_statistics_match_original_sqlite_for_pairs_orphans_streaks_and_utc_leap_dates() -> Result<()>
{
    let f: Value = serde_json::from_str(include_str!("fixtures/activity-oracle.json"))?;
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("sessions.db");
    let store = SessionStore::open(&path)?;
    let db = rusqlite::Connection::open(path)?;
    // Deliberately exercise legacy orphan rows from the original query fixture.
    db.execute_batch("PRAGMA foreign_keys=OFF")?;
    for row in f["sessions"].as_array().unwrap() {
        db.execute(
            "INSERT INTO sessions(id,agent_id,pair_id,created_at,last_used_at,cwd) VALUES(?,?,?,?,?,'')",
            rusqlite::params![
                row[0].as_str(),
                row[1].as_str(),
                row[2].as_str(),
                row[3].as_i64(),
                row[4].as_i64()
            ],
        )?;
    }
    for row in f["events"].as_array().unwrap() {
        db.execute(
            "INSERT INTO events(session_id,type,ts,data) VALUES(?,?,?,'{}')",
            rusqlite::params![row[0].as_str(), row[1].as_str(), row[2].as_i64()],
        )?;
    }
    for q in f["queries"].as_array().unwrap() {
        assert_eq!(
            store.activity_stats(
                q["options"]["now"].as_i64(),
                q["options"]["days"].as_u64().map(|n| n as usize)
            )?,
            q["result"],
            "{}",
            q["options"]
        );
    }
    Ok(())
}
