//! Original renderer SessionStore auth recovery and composer-harness-state precedence.
//! Auth evidence is independent from a failed turn: recovery never replays user input.
use crate::product_events::auth;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionAuthState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_required: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_retry_allowed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_logout: Option<bool>,
}
pub fn canonical_auth(value: &Value) -> Option<Value> {
    (value.is_object()
        && value["message"].is_string()
        && matches!(
            value["status"].as_str(),
            Some("configured" | "needs-auth" | "unknown")
        ))
    .then(|| value.clone())
}
impl SessionAuthState {
    /// A new actual runtime handshake clears an older auth error unless it reannounces one.
    pub fn ready(&mut self, explicit: Option<&Value>) {
        self.auth_required = Some(explicit.is_some_and(|v| v["status"] == "needs-auth"));
        self.auth = Some(explicit.cloned().unwrap_or_else(|| {
            let mut next = json!({"status":"configured","message":"ACP auth is configured."});
            if let Some(old) = &self.auth {
                for key in ["methodId", "methodName", "methods"] {
                    if let Some(value) = old.get(key).filter(|v| truthy(v)) {
                        next[key] = value.clone();
                    }
                }
            }
            next
        }));
    }
    pub fn canonical_started(&mut self, data: &Value) {
        if let Some(value) = canonical_auth(&data["auth"]) {
            self.auth_required = Some(value["status"] == "needs-auth");
            self.auth = Some(value);
        }
    }
    /// Legacy UI event classification; canonical errors first translate structured evidence.
    pub fn error(&mut self, data: &Value, agent: Option<&str>, canonical: bool) -> bool {
        let message = data["message"]
            .as_str()
            .or(data["provider_error"]["message"].as_str())
            .unwrap_or("Agent session failed");
        let explicit = if canonical {
            canonical_auth(&data["auth"])
        } else {
            data.get("auth").filter(|v| !v.is_null()).cloned()
        };
        let required = data["code"] == "auth_required"
            || auth::authentication_failure_message(message)
            || canonical
                && (explicit
                    .as_ref()
                    .is_some_and(|a| a["status"] == "needs-auth")
                    || auth::is_authentication_required(&data["error_details"], agent));
        if required {
            self.auth_required = Some(true);
            self.auth_retry_allowed = Some(false);
        }
        if let Some(value) = explicit {
            if let Some(logout) = value["supportsLogout"].as_bool() {
                self.supports_logout = Some(logout);
            }
            self.auth = Some(value);
        } else if required {
            self.auth =
                Some(json!({"status":"needs-auth","message":auth::sanitize_message(message)}));
        }
        required
    }
    /// Changing the model explicitly allows one retry to verify that model's credentials.
    pub fn config_updated(&mut self, before: &[Value], after: &[Value]) {
        let model = |values: &[Value]| {
            values
                .iter()
                .find(|v| v["category"] == "model" || v["id"] == "model")
                .map(|v| v["currentValue"].clone())
        };
        let (Some(before), Some(after)) = (model(before), model(after)) else {
            return;
        };
        if self.auth_required != Some(true)
            || !truthy(&before)
            || !truthy(&after)
            || before == after
        {
            return;
        }
        self.auth_required = Some(false);
        self.auth_retry_allowed = Some(true);
        let mut value = self
            .auth
            .clone()
            .filter(Value::is_object)
            .unwrap_or(json!({}));
        value["status"] = json!("unknown");
        value["message"] = json!("Model changed; retry to verify its credentials.");
        self.auth = Some(value);
    }
    pub fn clear(&mut self) {
        self.auth_required = Some(false);
        let mut value = self
            .auth
            .clone()
            .unwrap_or_else(|| json!({"message":"Authentication completed"}));
        if !value.is_object() {
            value = json!({});
        }
        value["status"] = json!("configured");
        self.auth = Some(value);
    }
    pub fn needed(&self, live: Option<&Value>, pending: bool) -> bool {
        if self.auth_retry_allowed == Some(true)
            || self
                .auth
                .as_ref()
                .is_some_and(|a| a["status"] == "configured")
        {
            return false;
        }
        if self.auth_required == Some(true)
            || self
                .auth
                .as_ref()
                .is_some_and(|a| a["status"] == "needs-auth")
        {
            return true;
        }
        !pending && live.is_some_and(|a| a["status"] == "needs-auth")
    }
    pub fn checking(&self, pending: bool) -> bool {
        pending
            && self.auth_required != Some(true)
            && !self
                .auth
                .as_ref()
                .is_some_and(|a| a["status"] == "needs-auth")
    }
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(v) => !v.is_empty(),
        Value::Number(v) => v.as_f64() != Some(0.),
        _ => true,
    }
}
pub fn action_disabled(
    running_disabled: bool,
    has_setup: bool,
    needs_auth: bool,
    checking: bool,
) -> bool {
    running_disabled || !has_setup || needs_auth || checking
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_original_session_store_and_composer_oracle() {
        let f: Value =
            serde_json::from_str(include_str!("../../../fixtures/session-auth.json")).unwrap();
        for (case_index, case) in f["cases"].as_array().unwrap().iter().enumerate() {
            let mut state = SessionAuthState::default();
            let mut config = vec![];
            for (index, step) in case["actions"].as_array().unwrap().iter().enumerate() {
                let event = &step["event"];
                if step["clear"] == true {
                    state.clear();
                } else if let Some(canonical)=step.get("canonical") {
                    match canonical["type"].as_str().unwrap() {"session.started"=>state.canonical_started(&canonical["data"]),"session.error"=>{state.error(&canonical["data"],Some("codex-acp"),true);},_=>unreachable!()}
                } else {
                    match event["type"].as_str().unwrap() {
                        "session.ready" => {
                            state.ready(event.get("auth"));
                            if let Some(v) = event["config_options"].as_array() {
                                config = v.clone();
                            }
                        }
                        "session.error" => {
                            state.error(event, Some("codex-acp"), false);
                        }
                        "session.event" => {
                            if let Some(v) = event["event"]["configOptions"].as_array() {
                                state.config_updated(&config, v);
                                config = v.clone();
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                let mut actual = serde_json::to_value(&state).unwrap();
                if !config.is_empty() {
                    actual["configOptions"] = json!(config);
                }
                assert_eq!(
                    actual, case["snapshots"][index],
                    "case {case_index} step {index}"
                );
            }
        }
        for case in f["precedence"].as_array().unwrap() {
            let state: SessionAuthState = serde_json::from_value(case["session"].clone()).unwrap();
            let pending = case["pending"] == true;
            assert_eq!(
                state.needed(case.get("live"), pending),
                case["needed"] == true,
                "{case}"
            );
            assert_eq!(state.checking(pending), case["checking"] == true, "{case}");
        }
        for case in f["disabled"].as_array().unwrap() {
            let i = &case["input"];
            assert_eq!(
                action_disabled(
                    i["runningActionDisabled"] == true,
                    i["hasHarnessSetup"] == true,
                    i["authNeeded"] == true,
                    i["authChecking"] == true
                ),
                case["expected"] == true
            );
        }
    }
}
