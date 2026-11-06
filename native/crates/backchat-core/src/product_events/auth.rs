use serde_json::{Value, json};
fn texts(v: &Value, depth: u32, out: &mut Vec<String>) {
    if depth > 6 {
        return;
    }
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => {
            for v in a {
                texts(v, depth + 1, out)
            }
        }
        Value::Object(o) => {
            for (k, v) in o {
                out.push(k.clone());
                texts(v, depth + 1, out)
            }
        }
        _ => {}
    }
}
fn test(pattern: &str, text: &str) -> bool {
    regex::RegexBuilder::new(&pattern.replace(r"\b", r"(?-u:\b)"))
        .case_insensitive(true)
        .build()
        .unwrap()
        .is_match(text)
}
fn sanitize(s: &str) -> String {
    let s = regex::Regex::new(r"(?i)(?-u:\b)Bearer\s+\S+")
        .unwrap()
        .replace_all(s, "Bearer [redacted]");
    let s = regex::Regex::new(r"(?-u:\b)sk-[A-Za-z0-9_-]{8,}(?-u:\b)")
        .unwrap()
        .replace_all(&s, "sk-[redacted]");
    let s = regex::Regex::new(r"(?i)(?-u:\b)(api[\s_-]*key|token|secret)\s*[=:]\s*\S+")
        .unwrap()
        .replace_all(&s, "$1=[redacted]");
    String::from_utf16_lossy(&s.encode_utf16().take(4000).collect::<Vec<_>>())
}
fn short(s: &str) -> String {
    let s = sanitize(s);
    let s = s.trim();
    let units: Vec<_> = s.encode_utf16().collect();
    if units.len() <= 300 {
        s.into()
    } else {
        format!("{}…", String::from_utf16_lossy(&units[..299]))
    }
}
pub(super) fn inspect(error: &Value) -> Value {
    if !error.is_object() {
        return json!({"terminal":false,"authUnavailable":false,"quotaUnavailable":false,"retriesExhausted":false});
    }
    let patterns: Value =
        serde_json::from_str(include_str!("../../assets/auth-patterns.json")).unwrap();
    let mut evidence = vec![];
    texts(error, 0, &mut evidence);
    let codes = error["codexErrorInfo"]
        .as_object()
        .into_iter()
        .flat_map(|o| o.values())
        .filter_map(|v| v["httpStatusCode"].as_u64())
        .collect::<Vec<_>>();
    let auth = evidence
        .iter()
        .any(|s| test(patterns["AUTH_UNAVAILABLE_RE"].as_str().unwrap(), s))
        || codes.contains(&401);
    let quota = evidence
        .iter()
        .any(|s| test(patterns["QUOTA_UNAVAILABLE_RE"].as_str().unwrap(), s))
        || codes.contains(&402);
    let last = regex::Regex::new(r"(?-u:\b)(\d{1,2})\s*/\s*(\d{1,2})(?-u:\b)").unwrap();
    let retries = evidence.iter().any(|s| {
        test(patterns["RETRY_EXHAUSTED_RE"].as_str().unwrap(), s)
            || last.captures_iter(s).any(|c| c[1] == c[2])
    });
    let mut result = json!({"terminal":error["willRetry"]!=true||auth||quota||retries,"authUnavailable":auth,"quotaUnavailable":quota,"retriesExhausted":retries});
    let message = error["message"].as_str();
    let detail = error["additionalDetails"].as_str();
    let explanation = if auth || quota {
        detail.or(message)
    } else {
        message.or(detail)
    };
    if let Some(s) = explanation.map(short).filter(|s| !s.is_empty()) {
        result["message"] = json!(s);
    }
    if let Some(s) = detail.or(message).map(short).filter(|s| !s.is_empty()) {
        result["notice"] = json!(s);
    }
    result
}

pub fn is_authentication_required(error: &Value, agent: Option<&str>) -> bool {
    if let Some(message) = error.as_str() {
        return authentication_failure_message(message);
    }
    if !error.is_object() {
        return false;
    }
    if error["code"] == -32000 {
        return true;
    }
    if agent == Some("codex-acp") && error["code"] == -32603 {
        let info = &error["data"]["codexErrorInfo"];
        if info == "unauthorized"
            || [
                "httpConnectionFailed",
                "responseStreamConnectionFailed",
                "responseStreamDisconnected",
                "responseTooManyFailedAttempts",
            ]
            .iter()
            .any(|key| info[key]["httpStatusCode"] == 401)
        {
            return true;
        }
    }
    error["message"]
        .as_str()
        .is_some_and(authentication_failure_message)
}
pub fn authentication_failure_message(message: &str) -> bool {
    let patterns: Value =
        serde_json::from_str(include_str!("../../assets/auth-patterns.json")).unwrap();
    ["AUTH_FAILURE_RE", "AUTH_UNAVAILABLE_RE"]
        .iter()
        .any(|key| test(patterns[key].as_str().unwrap(), message))
}
pub fn sanitize_message(message: &str) -> String {
    sanitize(message)
}
pub fn session_error_details(error: &Value) -> Option<Value> {
    let message = error["message"].as_str()?;
    let mut out = json!({"message":sanitize(message)});
    if error["code"].is_number() {
        out["code"] = error["code"].clone();
    }
    if let Some(data) = error.get("data") {
        out["data"] = sanitize_data(data, 0);
    }
    Some(out)
}
fn sanitize_data(value: &Value, depth: u8) -> Value {
    match value {
        Value::String(text) => json!(sanitize(text)),
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        _ if depth >= 8 => json!("[truncated]"),
        Value::Array(rows) => Value::Array(
            rows.iter()
                .take(100)
                .map(|v| sanitize_data(v, depth + 1))
                .collect(),
        ),
        Value::Object(fields) => {
            let secret=regex::Regex::new(r"(?i)^(?:authorization|(?:access|refresh|id)?[_-]?token|api[_-]?key|secret|password)$").unwrap();
            Value::Object(
                fields
                    .iter()
                    .take(100)
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            if secret.is_match(k) {
                                json!("[redacted]")
                            } else {
                                sanitize_data(v, depth + 1)
                            },
                        )
                    })
                    .collect(),
            )
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_auth_error_boundaries() {
        let rows: Vec<Value> =
            serde_json::from_str(include_str!("../../../../fixtures/auth-errors-oracle.json"))
                .unwrap();
        for (index, row) in rows.iter().enumerate() {
            let a = &row["args"][0];
            let actual = match row["name"].as_str().unwrap() {
                "isAuthenticationRequiredError" => {
                    json!(is_authentication_required(a, row["args"][1].as_str()))
                }
                "isAuthenticationFailureMessage" => {
                    json!(a.as_str().is_some_and(authentication_failure_message))
                }
                "sanitizeAuthenticationMessage" => json!(sanitize_message(a.as_str().unwrap())),
                "sessionErrorDetails" => session_error_details(a).unwrap_or(Value::Null),
                _ => unreachable!(),
            };
            assert_eq!(actual, row["result"], "auth case {index}");
        }
    }
}
