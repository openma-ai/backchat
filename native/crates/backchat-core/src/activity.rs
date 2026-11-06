//! Original settings Activity grid and display semantics.
use chrono::{Datelike, NaiveDate};
use serde_json::{Value, json};

pub fn grid(days: &[Value], metric: &str) -> Value {
    if days.is_empty() {
        return json!({"weeks":[],"max":0});
    }
    let leading = days[0]["date"]
        .as_str()
        .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        .map(|d| d.weekday().num_days_from_sunday())
        .unwrap_or(0);
    let mut cells = vec![Value::Null; leading as usize];
    let mut max = 0i64;
    for day in days {
        let value = day[metric].as_i64().unwrap_or(0);
        max = max.max(value);
        let mut cell = day.clone();
        cell["value"] = json!(value);
        cells.push(cell);
    }
    while cells.len() % 7 != 0 {
        cells.push(Value::Null);
    }
    json!({"weeks":cells.chunks(7).collect::<Vec<_>>(),"max":max})
}
pub fn level(value: f64, max: f64) -> usize {
    if value <= 0. || max <= 0. {
        0
    } else if value / max <= 0.25 {
        1
    } else if value / max <= 0.5 {
        2
    } else if value / max <= 0.75 {
        3
    } else {
        4
    }
}
pub fn unit(value: i64, singular: &str, plural: &str) -> String {
    format!("{value} {}", if value == 1 { singular } else { plural })
}
pub fn harness_name(id: &str) -> String {
    match id {
        "claude-acp" => "Claude",
        "codex-acp" => "Codex",
        "gemini" => "Gemini CLI",
        "opencode" => "OpenCode",
        "cursor" => "Cursor",
        "qwen-code" => "Qwen Code",
        "github-copilot-cli" => "GitHub Copilot",
        "kilo" => "Kilo",
        "grok-build" => "Grok Build",
        "amp-acp" => "Amp",
        "goose" => "Goose",
        "cline" => "Cline",
        "auggie" => "Auggie CLI",
        "hermes" => "Hermes",
        "openclaw" => "OpenClaw",
        _ => {
            return if id.to_ascii_lowercase().ends_with("-acp") {
                id[..id.len() - 4].into()
            } else {
                id.into()
            };
        }
    }
    .into()
}
pub fn number(value: f64) -> String {
    let rounded = (value * 10.).round() / 10.;
    let plain = if rounded.fract() == 0. {
        format!("{rounded:.0}")
    } else {
        format!("{rounded:.1}")
    };
    let (whole, fraction) = plain
        .split_once('.')
        .map(|(a, b)| (a, Some(b)))
        .unwrap_or((&plain, None));
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 && c != '-' && whole.as_bytes()[i - 1] != b'-' {
            grouped.push(',')
        }
        grouped.push(c)
    }
    if let Some(f) = fraction {
        grouped.push('.');
        grouped.push_str(f)
    }
    grouped
}
pub fn compact(value: f64, zh: bool) -> String {
    let units: &[(f64, &str)] = if zh {
        &[(1e12, "万亿"), (1e8, "亿"), (1e4, "万")]
    } else {
        &[(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")]
    };
    let rounded = (value.abs() * 10.).round() / 10.;
    for (i, (scale, label)) in units.iter().enumerate() {
        if rounded >= *scale {
            let n = (value / scale * 10.).round() / 10.;
            if i > 0 && n.abs() >= units[i - 1].0 / scale {
                return format!("{}{}", number(value / units[i - 1].0), units[i - 1].1);
            }
            return format!("{}{label}", number(n));
        }
    }
    if zh {
        number(value).replace(',', "")
    } else {
        number(value)
    }
}
pub fn month_labels(weeks: &[Value], zh: bool) -> Vec<String> {
    let mut previous = String::new();
    weeks
        .iter()
        .map(|week| {
            let first = week.as_array().into_iter().flatten().find(|c| !c.is_null());
            let Some(d) = first
                .and_then(|v| v["date"].as_str())
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            else {
                return String::new();
            };
            let key = d.format("%Y-%m").to_string();
            if key == previous {
                return String::new();
            }
            previous = key;
            if zh {
                format!("{}月", d.month())
            } else {
                d.format("%b").to_string()
            }
        })
        .collect()
}
pub fn date(date: NaiveDate, zh: bool) -> String {
    if zh {
        format!("{}年{}月{}日", date.year(), date.month(), date.day())
    } else {
        date.format("%b %-d, %Y").to_string()
    }
}
