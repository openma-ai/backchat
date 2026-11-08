//! Original renderer long-frame filtering/attributes, plus native timing ingestion.
use super::Telemetry;
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
/// Original `traceLongFrames`: inclusive 100ms threshold and longest-script attribution.
pub fn attributes(entry: &Value, route: Option<&str>) -> Option<Value> {
    let duration = entry["duration"]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 100.)?;
    let scripts = entry["scripts"].as_array();
    let mut attrs = json!({"backchat.ui.frame.duration_ms":duration.round()as i64,"backchat.ui.frame.scripts":scripts.map_or(0,Vec::len)});
    if let Some(blocking) = entry["blockingDuration"].as_f64().filter(|v| v.is_finite()) {
        attrs["backchat.ui.frame.blocking_ms"] = json!(blocking.round() as i64);
    }
    let top = scripts.and_then(|rows| {
        rows.iter()
            .enumerate()
            .max_by(|(ai, a), (bi, b)| {
                a["duration"]
                    .as_f64()
                    .unwrap_or(0.)
                    .total_cmp(&b["duration"].as_f64().unwrap_or(0.))
                    .then_with(|| bi.cmp(ai))
            })
            .map(|(_, v)| v)
    });
    if let Some(top) = top {
        for (from, to) in [
            ("invokerType", "backchat.ui.frame.invoker_type"),
            ("invoker", "backchat.ui.frame.invoker"),
            ("sourceFunctionName", "code.function.name"),
        ] {
            if let Some(text) = top[from].as_str().filter(|s| !s.is_empty()) {
                attrs[to] = json!(if from == "invokerType" {
                    text.into()
                } else {
                    super::slice(text, 128)
                });
            }
        }
    }
    if let Some(route) = route.filter(|s| !s.is_empty()) {
        attrs["backchat.ui.route"] = json!(route);
    }
    Some(attrs)
}
impl Telemetry {
    /// Native input/layout/render work has no JavaScript scripts. The unchanged
    /// long-frame span label carries explicit native attribution instead.
    pub fn native_frame(
        &self,
        start: SystemTime,
        duration: Duration,
        blocking: Duration,
        tasks: u64,
        route: Option<&str>,
        function: &str,
        invoker: &str,
    ) {
        let Some(mut attrs) = attributes(
            &json!({"duration":duration.as_secs_f64()*1000.,"blockingDuration":blocking.as_secs_f64()*1000.}),
            route,
        ) else {
            return;
        };
        attrs["backchat.ui.frame.native_tasks"] = json!(tasks);
        attrs["backchat.ui.frame.invoker_type"] = json!("native");
        attrs["backchat.ui.frame.invoker"] = json!(super::slice(invoker, 128));
        attrs["code.function.name"] = json!(super::slice(function, 128));
        let start = start.duration_since(UNIX_EPOCH).unwrap_or_default();
        let end = start + duration;
        self.record(json!({"name":"ui.long_frame","scope":"backchat.renderer","kind":0,"traceId":uuid::Uuid::new_v4().simple().to_string(),"spanId":&uuid::Uuid::new_v4().simple().to_string()[..16],"traceFlags":1,"startTime":[start.as_secs(),start.subsec_nanos()],"endTime":[end.as_secs(),end.subsec_nanos()],"duration":[duration.as_secs(),duration.subsec_nanos()],"statusCode":0,"attributes":attrs,"events":[],"resource":{"service.name":"backchat-renderer","service.version":self.version}}));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_threshold_rounding_longest_script_and_route() {
        assert!(attributes(&json!({"duration":99.999}), None).is_none());
        let attrs=attributes(&json!({"duration":240.4,"blockingDuration":190.6,"scripts":[{"duration":20,"invokerType":"event-listener","invoker":"BUTTON.onclick"},{"duration":200,"invokerType":"user-callback","invoker":"FrameRequestCallback","sourceFunctionName":"pinDuringSettle"}]}),Some("/chat/$sessionId")).unwrap();
        assert_eq!(
            attrs,
            json!({"backchat.ui.frame.duration_ms":240,"backchat.ui.frame.blocking_ms":191,"backchat.ui.frame.scripts":2,"backchat.ui.frame.invoker_type":"user-callback","backchat.ui.frame.invoker":"FrameRequestCallback","code.function.name":"pinDuringSettle","backchat.ui.route":"/chat/$sessionId"})
        );
        assert_eq!(
            attributes(&json!({"duration":100}), None).unwrap(),
            json!({"backchat.ui.frame.duration_ms":100,"backchat.ui.frame.scripts":0})
        );
    }
    #[test]
    fn native_frame_keeps_local_summary_when_export_is_disabled() {
        let root = tempfile::tempdir().unwrap();
        let t = Telemetry::new(root.path(), "test", json!({}), json!({"enabled":false}));
        t.native_frame(
            UNIX_EPOCH + Duration::from_secs(1000),
            Duration::from_millis(125),
            Duration::from_millis(75),
            1,
            Some("/chat/$sessionId"),
            "gpui::Window::draw",
            "render",
        );
        t.flush();
        let rows: Vec<Value> = std::fs::read_to_string(root.path().join("logs/backchat.log"))
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        let row = rows.iter().find(|v| v["name"] == "ui.long_frame").unwrap();
        assert_eq!(row["duration_ms"], 125.);
        assert_eq!(row["attributes"]["backchat.ui.frame.scripts"], 0);
        assert_eq!(row["attributes"]["backchat.ui.frame.native_tasks"], 1);
    }
}
