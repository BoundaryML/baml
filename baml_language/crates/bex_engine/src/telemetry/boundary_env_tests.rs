use std::{process::Command, sync::Arc, time::Duration};

use btel_types::context::Context;

use super::{
    BAML_TELEMETRY_SHUTDOWN_TIMEOUT, BOUNDARY_API_KEY, Destination, TelemetryRecording,
    parse_shutdown_timeout,
};

#[test]
fn from_boundary_env() {
    const CASE: &str = "BAML_BOUNDARY_ENV_TEST_CASE";
    const URL: &str = "https://example.invalid/publisher/";
    const KEY: &str = "bml_test_key";
    let cases = [
        (Some(URL), Some(KEY), true),
        (None, Some(KEY), true),
        (Some(URL), None, false),
        (Some("not a URL"), None, true),
        (Some("http://example.invalid/"), None, true),
        (Some(""), Some(KEY), true),
        (Some("  "), Some(KEY), true),
        (Some(URL), Some(""), false),
        (Some(""), Some(""), false),
        (Some("not a URL"), Some(KEY), true),
        (Some("http://example.invalid/"), Some(KEY), true),
        // Endpoint validation happens before discovering credentials.
        (Some("http://localhost:1234/"), Some(KEY), true),
        (
            Some("https://user:pass@example.invalid/?q=1#f"),
            Some(KEY),
            true,
        ),
        (Some(URL), Some("invalid\nheader"), true),
        (Some(URL), Some("local"), true),
        (Some("not a URL"), Some("local"), true),
    ];
    let Some(case) = baml_env::raw_var(CASE) else {
        for (index, (url, key, _)) in cases.iter().enumerate() {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args([
                "--exact",
                "telemetry::boundary_env_tests::from_boundary_env",
                "--nocapture",
            ]);
            command.env(CASE, index.to_string());
            command
                .env_remove(BOUNDARY_API_KEY)
                .env_remove("BOUNDARY_API_URL")
                .env_remove("BOUNDARY_PROJECT")
                .env(
                    "BAML_HOME",
                    format!(
                        "/tmp/baml-boundary-env-tests-{}-{index}",
                        std::process::id()
                    ),
                );
            if let Some(url) = url {
                command.env("BOUNDARY_API_URL", url);
            }
            if let Some(key) = key {
                command.env(BOUNDARY_API_KEY, key);
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "case {index}:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
        }
        return;
    };

    let (url, key, enabled) = cases[case.parse::<usize>().unwrap()];
    let recording = if url == Some(URL) && key != Some("local") {
        // The supported endpoint override wins over the manifest default.
        TelemetryRecording::from_boundary_defaults(None, Some("not a URL"))
    } else {
        TelemetryRecording::from_boundary_env()
    };
    assert_eq!(recording.is_some(), enabled);
    if let Some(recording) = recording {
        if key == Some("local") {
            assert!(matches!(
                recording.destination,
                Destination::UserFiles { .. }
            ));
            assert!(TelemetryRecording::from_boundary_defaults(None, url).is_none());
            return;
        }
        if matches!(recording.destination, Destination::InvalidConfiguration(_)) {
            let Err(error) = recording.start(None, None, None, Arc::default(), &Context::default())
            else {
                panic!("invalid Boundary configuration must stop execution");
            };
            let crate::EngineError::CloudAuthorization(diagnostic) = error else {
                panic!("invalid Boundary configuration must use the shared diagnostic");
            };
            assert_eq!(diagnostic.kind.code(), "BOUNDARY_CONFIG_INVALID");
            let reason = if url == Some("not a URL") {
                "Boundary API URL must be a valid absolute URL"
            } else if url == Some("http://example.invalid/") {
                "Boundary API URL must use HTTPS, or HTTP on loopback"
            } else {
                "Boundary API URL must be a base URL without credentials, query or fragment"
            };
            assert_eq!(
                diagnostic.to_string(),
                format!(
                    r#"Boundary configuration is invalid: {reason}.

  To continue, choose one:
    • Fix BOUNDARY_API_URL or boundary.api_url in baml.toml.
    • Record locally: rerun with BOUNDARY_API_KEY=local.
    • Disable recording: rerun with BAML_TELEMETRY=off.

  Execution cancelled."#
                )
            );
            return;
        }
        let Destination::Cloud { delivery, .. } = recording.destination else {
            panic!("Boundary environment must select cloud delivery");
        };
        assert_eq!(
            delivery.prepare_base_url.as_str().trim_end_matches('/'),
            url.filter(|url| !url.trim().is_empty())
                .unwrap_or(bcs_api::auth::DEFAULT_API_URL)
                .trim_end_matches('/')
        );
        let authorization = delivery.authorization.as_ref().unwrap();
        assert_eq!(Some(authorization.authentication.bearer().expose()), key);
        assert!(delivery.bearer_token.is_none());
    }
}

#[test]
/// The shutdown-timeout parser accepts the `--shutdown-timeout` units and
/// bare `0` (drop pending uploads when draining starts), and rejects
/// everything else, including `none` (an unbounded drain).
fn shutdown_timeout_parses_like_the_flag() {
    assert_eq!(
        parse_shutdown_timeout("500ms"),
        Some(Duration::from_millis(500))
    );
    assert_eq!(parse_shutdown_timeout("15s"), Some(Duration::from_secs(15)));
    assert_eq!(parse_shutdown_timeout("2m"), Some(Duration::from_secs(120)));
    assert_eq!(parse_shutdown_timeout(" 3S "), Some(Duration::from_secs(3)));
    assert_eq!(parse_shutdown_timeout("0s"), Some(Duration::ZERO));
    assert_eq!(parse_shutdown_timeout("0"), Some(Duration::ZERO));
    for raw in [
        "", "15", "s", "1.5s", "-1s", "10h", "abc", "5 s", "none", "NONE",
    ] {
        assert_eq!(parse_shutdown_timeout(raw), None, "{raw:?}");
    }
}

#[test]
/// `BAML_TELEMETRY_SHUTDOWN_TIMEOUT` retunes cloud delivery only when it
/// parses; unset and invalid values keep the 5 second default.
fn shutdown_timeout_env() {
    const CASE: &str = "BAML_SHUTDOWN_TIMEOUT_TEST_CASE";
    const URL: &str = "https://example.invalid/publisher/";
    const KEY: &str = "bml_test_key";
    let cases: [(Option<&str>, Duration); 8] = [
        (None, Duration::from_secs(5)),
        (Some("500ms"), Duration::from_millis(500)),
        (Some("15s"), Duration::from_secs(15)),
        (Some("2m"), Duration::from_secs(120)),
        (Some("0s"), Duration::ZERO),
        (Some("0"), Duration::ZERO),
        (Some("bogus"), Duration::from_secs(5)),
        (Some("none"), Duration::from_secs(5)),
    ];
    let Some(case) = baml_env::raw_var(CASE) else {
        for (index, (value, _)) in cases.iter().enumerate() {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args([
                "--exact",
                "telemetry::boundary_env_tests::shutdown_timeout_env",
                "--nocapture",
            ]);
            command
                .env(CASE, index.to_string())
                .env_remove(BAML_TELEMETRY_SHUTDOWN_TIMEOUT)
                .env_remove("BAML_TELEMETRY")
                .env_remove(BOUNDARY_API_KEY)
                .env_remove("BOUNDARY_API_URL")
                .env_remove("BOUNDARY_PROJECT")
                .env(
                    "BAML_HOME",
                    format!(
                        "/tmp/baml-shutdown-timeout-tests-{}-{index}",
                        std::process::id()
                    ),
                );
            if let Some(value) = value {
                command.env(BAML_TELEMETRY_SHUTDOWN_TIMEOUT, value);
            }
            command.env("BOUNDARY_API_URL", URL);
            command.env(BOUNDARY_API_KEY, KEY);
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "case {index}:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
        }
        return;
    };

    let (_, expected) = cases[case.parse::<usize>().unwrap()];
    let recording = TelemetryRecording::from_boundary_env().expect("cloud recording");
    let Destination::Cloud { delivery, .. } = recording.destination else {
        panic!("Boundary environment must select cloud delivery");
    };
    assert_eq!(delivery.shutdown_timeout, expected);
}
