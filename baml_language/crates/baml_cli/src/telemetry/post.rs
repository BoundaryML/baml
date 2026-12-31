use std::time::Duration;

use serde_json::{Value, json};

use super::{anonymous_meta, events::TelemetryEvent, project_id, storage::Telemetry};

/// PostHog project API key (the public, write-only `phc_...` ingestion key).
/// Safe to embed in the client binary. Leave empty to disable telemetry at
/// build time (`api_key_configured` returns `false`).
const POSTHOG_API_KEY: &str = "phc_zgLi9FbzjkLLX6vDsUUixBnDsW6GbN93ohcdboSXSpGy";

const POSTHOG_HOST: &str = "https://us.i.posthog.com";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) fn send_body(body: &Value) -> bool {
    let Ok(client) = reqwest::blocking::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
    else {
        return false;
    };

    client
        .post(format!("{}/capture/", host()))
        .json(body)
        .send()
        .map(|resp| resp.status().is_success())
        .unwrap_or(false)
}

pub(crate) fn api_key_configured() -> bool {
    !POSTHOG_API_KEY.trim().is_empty()
}

pub(super) fn build_body(telemetry: &Telemetry, event: &TelemetryEvent) -> Option<Value> {
    let api_key = POSTHOG_API_KEY.trim();
    if api_key.is_empty() {
        return None;
    }
    let anonymous_id = telemetry.anonymous_id();
    if anonymous_id.is_empty() {
        return None;
    }

    let meta = anonymous_meta::get();
    let project = project_id::compute(telemetry);

    let mut properties = json!({
        "$process_person_profile": false,
        "$session_id": telemetry.session_id(),

        "project_id": project,

        "system_platform":     meta.system_platform,
        "system_architecture": meta.system_architecture,
        "cpu_count":           meta.cpu_count,
        "is_docker":           meta.is_docker,
        "is_wsl":              meta.is_wsl,
        "is_ci":               meta.is_ci,
        "ci_name":             meta.ci_name,
        "cli_version":         meta.cli_version,
        "channel":             meta.channel,
    });

    if let (Value::Object(props), Value::Object(fields)) = (&mut properties, &event.payload) {
        for (k, v) in fields {
            props.insert(k.clone(), v.clone());
        }
    }

    Some(json!({
        "api_key":     api_key,
        "event":       event.event_name,
        "distinct_id": anonymous_id,
        "properties":  properties,
    }))
}

fn host() -> &'static str {
    POSTHOG_HOST.trim_end_matches('/')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::events::TelemetryEvent;

    #[test]
    fn body_shape_is_stable() {
        let t = Telemetry::load();
        let event = TelemetryEvent::cli_invocation("fmt");
        let body = build_body(&t, &event).expect("api key is compiled in for this build");

        assert!(body["api_key"].as_str().is_some());
        assert_eq!(body["event"], "cli_invocation");
        assert!(body["distinct_id"].as_str().is_some());
        let props = body["properties"]
            .as_object()
            .expect("properties is an object");
        assert!(props.contains_key("cli_version"));
        assert!(props.contains_key("system_platform"));
        assert!(props.contains_key("project_id"));
        assert!(props.contains_key("$session_id"));
        assert_eq!(props["command"], "fmt");
    }
}
