//! Port of src/shared/agent-interaction.ts. Negotiated transport wins over names.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    #[default]
    Submit,
    Queue,
    Steer,
    Interrupt,
    Collect,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    TurnEnd,
    LlmBoundary,
    Interrupt,
    Collect,
    Unsupported,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub llm_boundary: bool,
    pub interrupt: bool,
    pub collect: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub agent_id: String,
    pub source: String,
    pub intent: Intent,
    pub requested_delivery: Delivery,
    pub effective_delivery: Delivery,
    pub degraded: bool,
}
pub fn decide(agent_id: Option<&str>, intent: Intent, transport: Capabilities) -> Decision {
    use Delivery::*;
    let id = agent_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("*");
    let (source, submit, steer, interrupt, collect) = match id {
        "codex-acp" => (
            "codex_product",
            TurnEnd,
            LlmBoundary,
            Unsupported,
            Unsupported,
        ),
        "claude-acp" => (
            "claude_code_product",
            LlmBoundary,
            LlmBoundary,
            Unsupported,
            Unsupported,
        ),
        "gemini" => (
            "gemini_cli_product",
            TurnEnd,
            Unsupported,
            Unsupported,
            Unsupported,
        ),
        "hermes" => (
            "hermes_product",
            Interrupt,
            LlmBoundary,
            Interrupt,
            Unsupported,
        ),
        "openclaw" => (
            "openclaw_product",
            LlmBoundary,
            LlmBoundary,
            Interrupt,
            Collect,
        ),
        "pi-acp" => (
            "pi_product",
            LlmBoundary,
            LlmBoundary,
            Unsupported,
            Unsupported,
        ),
        _ => (
            "generic_acp_v1",
            TurnEnd,
            Unsupported,
            Unsupported,
            Unsupported,
        ),
    };
    let requested = match intent {
        Intent::Submit => submit,
        Intent::Queue => TurnEnd,
        Intent::Steer if transport.llm_boundary => LlmBoundary,
        Intent::Steer => steer,
        Intent::Interrupt => interrupt,
        Intent::Collect => collect,
    };
    let effective = match requested {
        LlmBoundary if !transport.llm_boundary => TurnEnd,
        Interrupt if !transport.interrupt => Unsupported,
        Collect if !transport.collect => Unsupported,
        other => other,
    };
    Decision {
        agent_id: id.into(),
        source: source.into(),
        intent,
        requested_delivery: requested,
        effective_delivery: effective,
        degraded: requested != Unsupported && effective != Unsupported && requested != effective,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negotiated_unknown_agent_can_steer() {
        let d = decide(
            Some("custom"),
            Intent::Steer,
            Capabilities {
                llm_boundary: true,
                ..Default::default()
            },
        );
        assert_eq!(d.effective_delivery, Delivery::LlmBoundary);
        assert!(!d.degraded);
    }
    #[test]
    fn pi_submit_degrades_to_queue_without_steering() {
        let d = decide(Some("pi-acp"), Intent::Submit, Capabilities::default());
        assert_eq!(d.effective_delivery, Delivery::TurnEnd);
        assert!(d.degraded);
        let d = decide(Some("hermes"), Intent::Submit, Capabilities::default());
        assert_eq!(d.effective_delivery, Delivery::Unsupported);
        assert!(!d.degraded);
    }
}
