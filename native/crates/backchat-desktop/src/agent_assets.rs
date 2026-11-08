// Original AgentIcon brand SVGs and update control icons.
use std::borrow::Cow;
pub fn load(name: &str) -> Option<Cow<'static, [u8]>> {
    match name {
        "circle-check.svg"=>Some(Cow::Borrowed(include_bytes!("assets/agent-brand/circle-check.svg"))),
        "octagon-x.svg"=>Some(Cow::Borrowed(include_bytes!("assets/agent-brand/octagon-x.svg"))),
        "triangle-alert.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/triangle-alert.svg"
        ))),
        "gemini.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/gemini.svg"
        ))),
        "pi-acp.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/pi-acp.svg"
        ))),
        "openclaw.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/openclaw.svg"
        ))),
        "dsh-acp.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/dsh-acp.svg"
        ))),
        "opencode.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/opencode.svg"
        ))),
        "hermes.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/hermes.svg"
        ))),
        "circle-arrow-up.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/circle-arrow-up.svg"
        ))),
        "codex-acp.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/codex-acp.svg"
        ))),
        "claude-acp.svg" => Some(Cow::Borrowed(include_bytes!(
            "assets/agent-brand/claude-acp.svg"
        ))),
        _ => None,
    }
}
