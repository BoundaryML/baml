use serde::Serialize;
use serde_json::json;

use super::storage::env_is_truthy;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TelemetryEvent {
    pub event_name: &'static str,
    pub payload: serde_json::Value,
}

impl TelemetryEvent {
    pub(crate) fn cli_invocation(command: &str) -> Self {
        let robot = command == "lsp" || env_is_truthy("CI");

        Self {
            event_name: "cli_invocation",
            payload: json!({
                "command": command,
                "environment": "production",
                "robot": u8::from(robot),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_invocation_carries_command_name() {
        let e = TelemetryEvent::cli_invocation("fmt");
        assert_eq!(e.event_name, "cli_invocation");
        assert_eq!(e.payload["command"], "fmt");
    }

    #[test]
    fn lsp_marked_robot() {
        let e = TelemetryEvent::cli_invocation("lsp");
        assert_eq!(e.payload["robot"], 1);
    }

    #[test]
    fn regular_command_has_robot_field() {
        let e = TelemetryEvent::cli_invocation("fmt");
        assert!(e.payload["robot"].is_number(), "payload: {:?}", e.payload);
    }

    #[test]
    fn every_shipped_event_name_is_documented() {
        let documented: &[&str] = &["cli_invocation"];
        for event in all_shipped_events() {
            assert!(
                documented.contains(&event.event_name),
                "event {:?} is emitted but not in the documented set {documented:?} \
                 — add it here and to TELEMETRY.md",
                event.event_name,
            );
        }
    }

    fn all_shipped_events() -> Vec<TelemetryEvent> {
        vec![TelemetryEvent::cli_invocation("fmt")]
    }
}
