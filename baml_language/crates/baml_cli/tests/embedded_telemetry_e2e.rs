//! Pack/generate verify exclusive environment write access and embed the original API key.
#[path = "../../btel_bcs/tests/support/mod.rs"]
mod cloud_protocol;
mod common;
use std::{
    path::Path,
    process::{Command, Output},
};

use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{body_json, header, method, path, path_regex},
};

fn cli(project: &Path, api: &str, args: &[&str]) -> Output {
    Command::new(common::baml_cli())
        .args(["--agent-skill-check", "off"])
        .args(args)
        .current_dir(project)
        .env("BOUNDARY_API_URL", api)
        .env("BOUNDARY_API_KEY", "bdry_secret_builder_do_not_embed")
        .env("BAML_WRAPPER_BOUNDARY_API_KEY", "bdry_secret_embedded")
        .env(
            "BOUNDARY_PROJECT",
            "ambient/project_must_not_override_manifest",
        )
        .env("BAML_HOME", common::shared_baml_home())
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .output()
        .unwrap()
}
fn succeeded(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
fn verification_response() -> Value {
    json!({
        "id":"key_embed", "name":"Embedded key", "apiKeyType":"public",
        "organization":{"id":"org_publisher","slug":"publisher"},
        "project":{"id":"project_app","name":"app"},
        "ingestEnvironments":[{"id":"env_opaque","name":"staging","projectId":"project_app","organizationId":"org_publisher"}],
        "permissions":{"ingest":[{"kind":"environment","environmentId":"env_opaque"}],"query":[],"personalEnvironments":"creator_only"}
    })
}
async fn embedding_api(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/v1/auth/verify"))
        .and(body_json(json!({"fullResponse":true})))
        .and(header("authorization", "Bearer bdry_secret_embedded"))
        .respond_with(ResponseTemplate::new(200).set_body_json(verification_response()))
        .mount(server)
        .await;
    // A build registers where its artifact records (BEP-088).
    Mock::given(method("POST"))
        .and(path("/v1/builds"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status":"already_present"})))
        .mount(server)
        .await;
}

/// Every build the headers of the recordings uploaded in `requests` name.
fn recorded_builds(requests: &[Request]) -> Vec<Vec<u8>> {
    use prost::Message as _;
    let mut builds: Vec<Vec<u8>> = requests
        .iter()
        .filter(|request| request.method == "PUT")
        .filter_map(|request| {
            btel_core::upload::envelope::UploadEnvelope::decode(request.body.as_slice())
                .ok()?
                .recording_file
        })
        .filter_map(|bytes| {
            let header = btel_recorder::proto::RecordingFile::decode(bytes.as_slice())
                .unwrap()
                .header?;
            Some(header.build?.build_id)
        })
        .collect();
    builds.sort();
    builds.dedup();
    builds
}

/// What `server` received from a `baml pack` or `baml generate`: the key
/// verification and the build registration.
///
/// Tests count these exactly, so they leave out everything else. A mock
/// server listens on a port the OS picks, and the OS hands a port back out
/// once the server that had it stops. A program another test started can
/// still be sending to it then. CI has seen one such request arrive where the
/// CLI sends none (`malformed_publisher_settings_fail_before_writing_an_artifact`
/// fails on its manifest before any HTTP) and one as a third where two were
/// due (`generate_embeds_named_api_key_and_plain_generate_omits_it`).
async fn cli_requests(server: &MockServer) -> Vec<Request> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|request| {
            request.method == "POST"
                && matches!(request.url.path(), "/v1/auth/verify" | "/v1/builds")
        })
        .collect()
}

/// The one build `requests` registered, sent with `key`.
fn registered_build(requests: &[Request], key: &str) -> Value {
    let [build] = requests
        .iter()
        .filter(|request| request.url.path() == "/v1/builds")
        .collect::<Vec<_>>()[..]
    else {
        panic!("one build registers");
    };
    assert_eq!(build.headers["authorization"], format!("Bearer {key}"));
    serde_json::from_slice(&build.body).unwrap()
}
/// The build the program `baml generate` embedded under `project` carries.
fn embedded_build(project: &Path) -> Option<btel_types::BuildRecord> {
    let bytes = std::fs::read(project.join("generated/baml_sdk/src/_inlinedbaml.bin")).unwrap();
    let program: bex_vm_types::Program =
        baml_artifact::decode(baml_artifact::ArtifactKind::Program, &bytes).unwrap();
    program.build().cloned()
}

/// `embedded` is the build BCS was sent as `registered`: the generated
/// client's recordings name the build that is registered.
fn assert_embeds_registered_build(embedded: &btel_types::BuildRecord, registered: &Value) {
    let registered = &registered["build"];
    assert_eq!(hex::encode(embedded.build_id), registered["build_id"]);
    assert_eq!(embedded.origin.as_str(), registered["origin"]);
    assert_eq!(
        embedded.timestamp_unix_ns.to_string(),
        registered["timestamp_ns"]
    );
    assert_eq!(hex::encode(embedded.source_hash), registered["source_hash"]);
    assert_eq!(
        hex::encode(embedded.compilation_unit_hash),
        registered["compilation_unit_hash"]
    );
    assert_eq!(embedded.git.is_some(), !registered["git"].is_null());
}

async fn ingest_api(server: &MockServer) {
    let base = server.uri();
    Mock::given(method("POST"))
        .and(path_regex(r"/uploads:prepare$"))
        .respond_with(move |request: &Request| {
            ResponseTemplate::new(200).set_body_json(cloud_protocol::response(request, &base, &[]))
        })
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path_regex(r"/heartbeat$"))
        .respond_with(ResponseTemplate::new(204))
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path_regex(r"^/put/"))
        .respond_with(ResponseTemplate::new(200))
        .mount(server)
        .await;
}
fn manifest(overrides: &str) -> String {
    format!(
        r#"[package]
name = "embedded-test"
[boundary]
project = "publisher/app"
[pack.build]
embed_telemetry_env = "staging"
embed_telemetry_api_key_from_env_var = "BAML_WRAPPER_BOUNDARY_API_KEY"
[bridge.build]
embed_telemetry_env = "staging"
embed_telemetry_api_key_from_env_var = "BAML_WRAPPER_BOUNDARY_API_KEY"
[generator.rust]
output_type = "rust"
output_dir = "generated"
naming_convention = "preserve-case"
{overrides}
"#
    )
}

#[tokio::test]
async fn boolean_env_var_mappings_are_rejected_before_pack_or_generate_output() {
    let server = MockServer::start().await;
    for (command, table) in [("pack", "pack"), ("generate", "bridge")] {
        for embed in [false, true] {
            for (bindings, field, message) in [
                (
                    "BAML_TELEMETRY = false",
                    "BAML_TELEMETRY",
                    "must be a valid environment-variable name",
                ),
                (
                    "BOUNDARY_PROJECT = false\nBOUNDARY_API_KEY = false",
                    "BOUNDARY_PROJECT and BOUNDARY_API_KEY",
                    "must be distinct valid environment-variable names",
                ),
                (
                    "BOUNDARY_PROJECT = false\nBOUNDARY_API_KEY = \"ACME_KEY\"",
                    "BOUNDARY_PROJECT and BOUNDARY_API_KEY",
                    "must be distinct valid environment-variable names",
                ),
                (
                    "BOUNDARY_PROJECT = \"ACME_PROJECT\"\nBOUNDARY_API_KEY = false",
                    "BOUNDARY_PROJECT and BOUNDARY_API_KEY",
                    "must be distinct valid environment-variable names",
                ),
            ] {
                let temp = tempfile::tempdir().unwrap();
                common::write_project(temp.path(), "function main() -> int { 7 }\n");
                std::fs::write(
                    temp.path().join("baml.toml"),
                    manifest(&format!("[{table}.env_var_names]\n{bindings}")),
                )
                .unwrap();
                let mut args = vec![command];
                if command == "pack" {
                    args.extend(["main", "-o", "out"]);
                }
                if embed {
                    args.push("--embed-telemetry");
                }
                let output = cli(temp.path(), &server.uri(), &args);
                assert!(!output.status.success(), "{command}/{embed}: {output:?}");
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(
                    stderr.contains(&format!("{table}.env_var_names.{field} {message}")),
                    "{command}/{embed}: {stderr}"
                );
                assert!(!temp.path().join("out").exists());
                assert!(!temp.path().join("generated").exists());
                assert!(cli_requests(&server).await.is_empty());
            }
        }
    }
}

#[tokio::test]
async fn embedding_rejects_cli_variable_names_before_contacting_bcs() {
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(temp.path().join("baml.toml"), manifest("")).unwrap();
    let server = MockServer::start().await;
    for command in ["pack", "generate"] {
        for extra in [
            vec!["--embed-telemetry", "BAML_WRAPPER_BOUNDARY_API_KEY"],
            vec!["--embed-telemetry=BAML_WRAPPER_BOUNDARY_API_KEY"],
        ] {
            let mut args = vec![command];
            if command == "pack" {
                args.extend(["main", "-o", "out"]);
            }
            args.extend(extra);
            let output = cli(temp.path(), &server.uri(), &args);
            assert!(!output.status.success(), "{output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains("unexpected") || stderr.contains("unrecognized subcommand"),
                "{stderr}"
            );
            assert!(cli_requests(&server).await.is_empty());
            assert!(!temp.path().join("out").exists());
            assert!(!temp.path().join("generated").exists());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn embedding_rejects_unverified_keys_and_legacy_or_malformed_responses() {
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(temp.path().join("baml.toml"), manifest("")).unwrap();
    let server = MockServer::start().await;
    for command in ["pack", "generate"] {
        let args = if command == "pack" {
            vec!["pack", "main", "--embed-telemetry", "-o", "out"]
        } else {
            vec!["generate", "--embed-telemetry"]
        };
        for (status, body) in [
            (
                401,
                json!({"code":"UNAUTHORIZED","retryable":false,"message":"Refused bdry_secret_embedded"}),
            ),
            (
                503,
                json!({"code":"AUTHORIZATION_STATE_PENDING","retryable":true}),
            ),
            (204, Value::Null),
            (200, json!({})),
        ] {
            server.reset().await;
            let response = if status == 204 {
                ResponseTemplate::new(status)
            } else {
                ResponseTemplate::new(status).set_body_json(body)
            };
            Mock::given(method("POST"))
                .and(path("/v1/auth/verify"))
                .and(body_json(json!({"fullResponse":true})))
                .and(header("authorization", "Bearer bdry_secret_embedded"))
                .respond_with(response)
                .mount(&server)
                .await;
            let output = cli(temp.path(), &server.uri(), &args);
            assert!(!output.status.success(), "{command}/{status}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("API-key verification failed"), "{stderr}");
            assert!(!stderr.contains("bdry_secret_embedded"));
            let requests = cli_requests(&server).await;
            assert_eq!(requests.len(), 1);
            assert_eq!(
                serde_json::from_slice::<Value>(&requests[0].body).unwrap(),
                json!({"fullResponse":true})
            );
            assert!(!temp.path().join("out").exists());
            assert!(!temp.path().join("generated").exists());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn embedding_rejects_ownership_permissions_and_inconsistent_environment_metadata() {
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(temp.path().join("baml.toml"), manifest("")).unwrap();
    let server = MockServer::start().await;
    let mut cases = Vec::new();
    for (pointer, value) in [
        ("/organization/slug", json!(null)),
        ("/organization/slug", json!("other")),
        ("/organization/id", json!("")),
        ("/project/name", json!("other")),
        ("/project/name", json!("bdry_secret_embedded")),
        ("/project/id", json!("")),
        ("/ingestEnvironments", json!([])),
        ("/ingestEnvironments/0/name", json!("production")),
        ("/ingestEnvironments/0/id", json!("wrong")),
        ("/ingestEnvironments/0/projectId", json!("other")),
        ("/ingestEnvironments/0/organizationId", json!("other")),
        ("/permissions/ingest", json!([])),
        (
            "/permissions/ingest",
            json!([{"kind":"project","projectId":"project_app"}]),
        ),
        (
            "/permissions/ingest",
            json!([{"kind":"organization","orgId":"org_publisher"}]),
        ),
        (
            "/permissions/ingest",
            json!([{"kind":"environment","environmentId":"other"}]),
        ),
        (
            "/permissions/ingest",
            json!([{"kind":"environment","environmentId":"env_opaque"},{"kind":"environment","environmentId":"other"}]),
        ),
        (
            "/permissions/query",
            json!([{"kind":"organization","orgId":"org_publisher"}]),
        ),
    ] {
        let mut body = verification_response();
        *body.pointer_mut(pointer).unwrap() = value;
        cases.push(body);
    }
    for target in [
        json!({"kind":"organization","orgId":"org_publisher"}),
        json!({"kind":"project","projectId":"project_app"}),
        json!({"kind":"environment","environmentId":"env_opaque"}),
    ] {
        for read_only in [false, true] {
            let mut body = verification_response();
            body["permissions"]["query"] = json!([target]);
            if read_only {
                body["permissions"]["ingest"] = json!([]);
            }
            cases.push(body);
        }
    }
    let mut body = verification_response();
    body["permissions"]["mint"] = json!([]);
    cases.push(body);
    let mut body = verification_response();
    body.as_object_mut().unwrap().remove("ingestEnvironments");
    cases.push(body);
    for command in ["pack", "generate"] {
        for body in &cases {
            server.reset().await;
            Mock::given(path("/v1/auth/verify"))
                .and(body_json(json!({"fullResponse":true})))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .expect(1)
                .mount(&server)
                .await;
            let args = if command == "pack" {
                vec!["pack", "main", "--embed-telemetry", "-o", "out"]
            } else {
                vec!["generate", "--embed-telemetry"]
            };
            let output = cli(temp.path(), &server.uri(), &args);
            assert!(!output.status.success(), "{command}: {body}");
            assert!(!String::from_utf8_lossy(&output.stderr).contains("bdry_secret_embedded"));
            assert!(!temp.path().join("out").exists());
            assert!(!temp.path().join("generated").exists());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn embedding_requires_project_and_expected_environment_before_any_http() {
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    let server = MockServer::start().await;
    for command in ["pack", "generate"] {
        let baseline: toml::Value = manifest("").parse().unwrap();
        let mut cases = Vec::new();
        for project in [
            None,
            Some(""),
            Some("publisher"),
            Some("/app"),
            Some("publisher/"),
            Some("publisher/app/extra"),
            Some("publisher /app"),
        ] {
            let mut config = baseline.clone();
            if let Some(project) = project {
                config["boundary"]["project"] = project.into();
            } else {
                config["boundary"].as_table_mut().unwrap().remove("project");
            }
            cases.push(config);
        }
        for environment in [None, Some(""), Some("  ")] {
            let mut config = baseline.clone();
            let producer = if command == "pack" { "pack" } else { "bridge" };
            let table = &mut config[producer]["build"];
            let setting = "embed_telemetry_env";
            if let Some(value) = environment {
                table[setting] = value.into();
            } else {
                table.as_table_mut().unwrap().remove(setting);
            }
            cases.push(config);
        }
        for config in cases {
            std::fs::write(
                temp.path().join("baml.toml"),
                toml::to_string(&config).unwrap(),
            )
            .unwrap();
            let args = if command == "pack" {
                vec!["pack", "main", "--embed-telemetry", "-o", "out"]
            } else {
                vec!["generate", "--embed-telemetry"]
            };
            let output = cli(temp.path(), &server.uri(), &args);
            assert!(!output.status.success(), "{command}: {config}");
            assert!(!String::from_utf8_lossy(&output.stderr).contains("bdry_secret_embedded"));
            assert!(!temp.path().join("out").exists());
            assert!(!temp.path().join("generated").exists());
        }
    }
    assert!(cli_requests(&server).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packed_api_key_is_verified_and_fixed_with_endpoint_override() {
    common::ensure_built();
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(temp.path().join("baml.toml"), manifest("")).unwrap();
    let build_server = MockServer::start().await;
    embedding_api(&build_server).await;
    succeeded(&cli(
        temp.path(),
        &build_server.uri(),
        &["pack", "main", "--embed-telemetry", "-o", "out"],
    ));
    assert_eq!(cli_requests(&build_server).await.len(), 2);
    let requests = cli_requests(&build_server).await;
    // The build registers with the key the artifact records with, never
    // the builder's own, and the binary carries its ID.
    let build = registered_build(&requests, "bdry_secret_embedded");
    assert_eq!(build["build"]["origin"], "pack");
    assert_eq!(build["target"], json!({}));
    assert_eq!(requests[0].url.path(), "/v1/auth/verify");
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[0].body).unwrap(),
        json!({"fullResponse":true})
    );

    let binary = std::fs::read(temp.path().join("out")).unwrap();
    assert!(
        binary
            .windows(b"bdry_secret_embedded".len())
            .any(|bytes| bytes == b"bdry_secret_embedded")
    );
    assert!(
        !binary
            .windows(b"bdry_secret_builder_do_not_embed".len())
            .any(|bytes| bytes == b"bdry_secret_builder_do_not_embed")
    );
    let run_server = MockServer::start().await;
    ingest_api(&run_server).await;
    let run = || {
        Command::new(temp.path().join("out"))
            .env("BOUNDARY_API_URL", run_server.uri())
            .env_remove("BAML_WRAPPER_BOUNDARY_API_KEY")
            .env("BOUNDARY_API_KEY", "bdry_secret_customer_do_not_use")
            .env("BOUNDARY_PROJECT", "customer/other-project")
            .env("BAML_TELEMETRY", "medium")
            .env("BAML_HOME", common::shared_baml_home())
            .output()
            .unwrap()
    };
    let output = run();
    succeeded(&output);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    let requests = run_server.received_requests().await.unwrap();
    assert!(requests.iter().any(|request| request.method == "PUT"));
    // The binary runs no compiler of its own, so it registers nothing: it
    // carries the build that packed it, and its recordings name that one.
    assert_eq!(
        recorded_builds(&requests),
        [hex::decode(build["build"]["build_id"].as_str().unwrap()).unwrap()]
    );
    assert!(
        requests
            .iter()
            .all(|request| request.url.path() != "/v1/builds")
    );
    for request in requests.iter().filter(|request| request.method == "POST") {
        assert_eq!(
            request.headers["authorization"],
            "Bearer bdry_secret_embedded"
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body.get("buildId"), None);
        assert_eq!(body["target"], json!({}));
    }
    assert_eq!(cli_requests(&build_server).await.len(), 2);

    run_server.reset().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503))
        .expect(4)
        .mount(&run_server)
        .await;
    let output = run();
    succeeded(&output);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("warning:"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_destination_bindings_use_caller_credentials_and_allow_local_or_off() {
    common::ensure_built();
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(
        temp.path().join("baml.toml"),
        manifest(
            r#"[pack.env_var_names]
BOUNDARY_PROJECT = "ACME_PROJECT"
BOUNDARY_API_KEY = "ACME_KEY"
BAML_TELEMETRY = "ACME_TELEMETRY"
"#,
        ),
    )
    .unwrap();
    let server = MockServer::start().await;
    embedding_api(&server).await;
    ingest_api(&server).await;
    succeeded(&cli(
        temp.path(),
        &server.uri(),
        &["pack", "main", "--embed-telemetry", "-o", "out"],
    ));
    let output = Command::new(temp.path().join("out"))
        .env("BOUNDARY_API_URL", server.uri())
        .env("BOUNDARY_API_KEY", "bdry_secret_generic_ignored")
        .env("BOUNDARY_PROJECT", "generic/ignored")
        .env("ACME_KEY", "bdry_secret_customer")
        .env("ACME_PROJECT", "customer/app")
        .env("BAML_HOME", common::shared_baml_home())
        .output()
        .unwrap();
    succeeded(&output);
    for request in server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| {
            request.method == "POST"
                && !matches!(request.url.path(), "/v1/auth/verify" | "/v1/builds")
        })
    {
        assert_eq!(
            request.headers["authorization"],
            "Bearer bdry_secret_customer"
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["target"], json!({"project":"customer/app"}));
        assert_eq!(body.get("buildId"), None);
    }
    let count = server.received_requests().await.unwrap().len();
    for (key, level) in [("local", "medium"), ("bdry_secret_invalid", "off")] {
        let output = Command::new(temp.path().join("out"))
            .env("BOUNDARY_API_URL", server.uri())
            .env("ACME_KEY", key)
            .env("ACME_TELEMETRY", level)
            .env("BAML_HOME", common::shared_baml_home())
            .output()
            .unwrap();
        succeeded(&output);
        assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");
    }
    assert_eq!(server.received_requests().await.unwrap().len(), count);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generate_embeds_named_api_key_and_plain_generate_omits_it() {
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(temp.path().join("baml.toml"), manifest("")).unwrap();
    let server = MockServer::start().await;
    embedding_api(&server).await;
    succeeded(&cli(
        temp.path(),
        &server.uri(),
        &["generate", "--embed-telemetry"],
    ));
    let inlined =
        std::fs::read_to_string(temp.path().join("generated/baml_sdk/src/_inlinedbaml.rs"))
            .unwrap();
    // Rust's emitter places the metadata in a quoted string inside Option::Some.
    let literal = inlined
        .split("::core::option::Option::Some(")
        .nth(1)
        .unwrap()
        .trim();
    let mut stream = serde_json::Deserializer::from_str(literal).into_iter::<String>();
    let metadata = stream.next().unwrap().unwrap();
    let manifest: toml::Value = metadata.parse().unwrap();
    let policy: btel_settings::artifact::ArtifactTelemetry =
        manifest["__baml_codegen"]["telemetry"]
            .clone()
            .try_into()
            .unwrap();
    assert_eq!(policy.api_url.as_deref(), Some(server.uri().as_str()));
    assert_eq!(
        policy.embedded.as_ref().unwrap().api_key.expose(),
        "bdry_secret_embedded"
    );
    let requests = cli_requests(&server).await;
    assert_eq!(requests.len(), 2);
    let build = registered_build(&requests, "bdry_secret_embedded");
    assert_eq!(build["build"]["origin"], "generate");
    // The client carries the whole build, which its runtime names in every
    // recording.
    assert_embeds_registered_build(&embedded_build(temp.path()).unwrap(), &build);
    succeeded(&cli(temp.path(), &server.uri(), &["generate"]));
    let inlined =
        std::fs::read_to_string(temp.path().join("generated/baml_sdk/src/_inlinedbaml.rs"))
            .unwrap();
    assert!(!inlined.contains("bdry_secret_embedded"));
    // A client that embeds no credential registers its build where the
    // project's own runs record: with the builder's key.
    let requests = cli_requests(&server).await;
    assert_eq!(requests.len(), 3);
    let build = registered_build(&requests[2..], "bdry_secret_builder_do_not_embed");
    assert_eq!(build["build"]["origin"], "generate");
    assert_embeds_registered_build(&embedded_build(temp.path()).unwrap(), &build);
    assert_eq!(
        build["target"],
        json!({"project": "ambient/project_must_not_override_manifest"})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_publisher_settings_fail_before_writing_an_artifact() {
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    let server = MockServer::start().await;
    for (table, key, value, expected) in [
        (
            "bridge",
            "telemetry_environment",
            "\"staging\"",
            "error: `bridge.telemetry_environment` has moved to `bridge.build.embed_telemetry_env`. Set `embed_telemetry_env` in the [bridge.build] table in baml.toml.",
        ),
        (
            "pack",
            "on_inital_telemetry_failure",
            "\"ignore\"",
            r#"error: Unknown setting `pack.on_inital_telemetry_failure` in baml.toml.

  Did you mean `pack.on_initial_telemetry_failure`?

  Valid [pack] settings:
    on_initial_telemetry_failure
    initial_telemetry_warning_message
    http_bodies
    env_var_names
    build
    gc"#,
        ),
        (
            "bridge",
            "extra",
            "true",
            r#"error: Unknown setting `bridge.extra` in baml.toml.

  Valid [bridge] settings:
    on_initial_telemetry_failure
    initial_telemetry_warning_message
    http_bodies
    env_var_names
    build"#,
        ),
        (
            "bridge.env_var_names",
            "BOUNDARY_API_KE",
            "\"CUSTOM_KEY\"",
            r#"error: Unknown setting `bridge.env_var_names.BOUNDARY_API_KE` in baml.toml.

  Did you mean `bridge.env_var_names.BOUNDARY_API_KEY`?

  Valid [bridge.env_var_names] settings:
    BAML_TELEMETRY
    BOUNDARY_PROJECT
    BOUNDARY_API_KEY"#,
        ),
        (
            "boundary",
            "api_ur",
            "\"https://api.cloud.boundaryml.com\"",
            r#"error: Unknown setting `boundary.api_ur` in baml.toml.

  Did you mean `boundary.api_url`?

  Valid [boundary] settings:
    project
    api_url
    upload_source"#,
        ),
    ] {
        let mut config: toml::Value = manifest("").parse().unwrap();
        let parsed: toml::Value = format!("[{table}]\n{key} = {value}").parse().unwrap();
        if table.ends_with(".env_var_names") {
            config["bridge"].as_table_mut().unwrap().insert(
                "env_var_names".into(),
                parsed["bridge"]["env_var_names"].clone(),
            );
        } else {
            config[table]
                .as_table_mut()
                .unwrap()
                .insert(key.into(), parsed[table][key].clone());
        }
        std::fs::write(
            temp.path().join("baml.toml"),
            toml::to_string(&config).unwrap(),
        )
        .unwrap();
        for args in [
            &["pack", "main", "--embed-telemetry", "-o", "out"][..],
            &["generate", "--embed-telemetry"][..],
        ] {
            let output = cli(temp.path(), &server.uri(), args);
            assert!(!output.status.success(), "{output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            let error = stderr
                .find("error: ")
                .unwrap_or_else(|| panic!("missing diagnostic: {stderr}"));
            assert_eq!(stderr[error..].trim(), expected);
            assert_eq!(cli_requests(&server).await.len(), 0);
            assert!(!temp.path().join("out").exists());
            assert!(!temp.path().join("generated").exists());
        }
    }
}

#[test]
fn embedding_requires_a_named_nonempty_variable_without_falling_back_to_other_credentials() {
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(temp.path().join("baml.toml"), manifest("")).unwrap();
    for command in ["pack", "generate"] {
        std::fs::write(
            temp.path().join("baml.toml"),
            manifest("").replace(
                "BAML_WRAPPER_BOUNDARY_API_KEY",
                "BAML_TEST_MISSING_EMBED_KEY",
            ),
        )
        .unwrap();
        for value in [None, Some(""), Some("  "), Some("local")] {
            let mut cli = Command::new(common::baml_cli());
            cli.args(["--agent-skill-check", "off", command]);
            if command == "pack" {
                cli.args(["main", "-o", "out"]);
            }
            cli.arg("--embed-telemetry")
                .current_dir(temp.path())
                .env("BOUNDARY_API_KEY", "bdry_secret_do_not_fall_back")
                .env_remove("BAML_TEST_MISSING_EMBED_KEY")
                .env("BAML_HOME", common::shared_baml_home())
                .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
                .env("DO_NOT_TRACK", "1");
            if let Some(value) = value {
                cli.env("BAML_TEST_MISSING_EMBED_KEY", value);
            }
            let output = cli.output().unwrap();
            assert!(!output.status.success());
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains(if value.is_none() {
                    "environment variable BAML_TEST_MISSING_EMBED_KEY is not set."
                } else if value == Some("local") {
                    "local is not a Boundary API key."
                } else {
                    "environment variable BAML_TEST_MISSING_EMBED_KEY is empty."
                }),
                "{stderr}"
            );
            assert!(!stderr.contains("bdry_secret_do_not_fall_back"));
            assert!(!temp.path().join("out").exists());
            assert!(!temp.path().join("generated").exists());
        }
        let mut config: toml::Value = manifest("").parse().unwrap();
        let table = if command == "pack" { "pack" } else { "bridge" };
        config[table]["build"]
            .as_table_mut()
            .unwrap()
            .remove("embed_telemetry_api_key_from_env_var");
        std::fs::write(
            temp.path().join("baml.toml"),
            toml::to_string(&config).unwrap(),
        )
        .unwrap();
        let mut cli = Command::new(common::baml_cli());
        cli.args(["--agent-skill-check", "off", command]);
        if command == "pack" {
            cli.args(["main", "-o", "out"]);
        }
        let output = cli
            .arg("--embed-telemetry")
            .current_dir(temp.path())
            .env("BAML_HOME", common::shared_baml_home())
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(if command == "pack" {
                "pack.build.embed_telemetry_api_key_from_env_var"
            } else {
                "bridge.build.embed_telemetry_api_key_from_env_var"
            }),
            "{stderr}"
        );
        std::fs::write(temp.path().join("baml.toml"), manifest("")).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrapper_build_embeds_named_api_key_for_both_release_variants() {
    let built = common::ensure_built();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let temp = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    embedding_api(&server).await;
    let python = if cfg!(windows) { "python" } else { "python3" };
    let build = |binary: &Path, disabled: bool, embed: bool| {
        let mut command = Command::new(python);
        command
            .arg(repo.join("baml_language/wrapper/build"))
            .arg("--cli")
            .arg(&built.baml_cli)
            .arg("--pack-host")
            .arg(&built.baml_pack_host)
            .arg("--output")
            .arg(binary)
            .env("BOUNDARY_API_URL", server.uri())
            .env("BOUNDARY_PROJECT", "publisher/app")
            .env("BOUNDARY_API_KEY", "bdry_secret_builder_do_not_embed")
            .env("BAML_WRAPPER_BOUNDARY_API_KEY", "bdry_secret_embedded")
            .env("BAML_HOME", common::shared_baml_home())
            .env("BAML_TELEMETRY", "off")
            .env("DO_NOT_TRACK", "1")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1");
        if disabled {
            command.arg("--no-self-update");
        }
        if embed {
            command.args([
                "--embed-telemetry",
                "--telemetry-project",
                "publisher/app",
                "--telemetry-environment",
                "staging",
            ]);
        }
        command.output().unwrap()
    };
    for (index, disabled) in [false, true].into_iter().enumerate() {
        let binary = temp.path().join(format!("wrapper-{index}"));
        succeeded(&build(&binary, disabled, true));
        let bytes = std::fs::read(&binary).unwrap();
        let embedded = b"bdry_secret_embedded";
        assert!(bytes.windows(embedded.len()).any(|part| part == embedded));
        let private = b"bdry_secret_builder_do_not_embed";
        assert!(!bytes.windows(private.len()).any(|part| part == private));
        let output = Command::new(&binary)
            .arg("--help")
            .env("BAML_TELEMETRY", "off")
            .env("BOUNDARY_API_URL", server.uri())
            .env("BOUNDARY_API_KEY", "bdry_secret_runtime_ignored")
            .env("DO_NOT_TRACK", "1")
            .env("BAML_HOME", temp.path().join("home"))
            .output()
            .unwrap();
        succeeded(&output);
        assert!(String::from_utf8_lossy(&output.stdout).contains("Usage: baml"));
    }
    assert_eq!(cli_requests(&server).await.len(), 2);
    succeeded(&build(&temp.path().join("offline-wrapper"), false, false));
    assert_eq!(cli_requests(&server).await.len(), 2);

    // All three identity bindings are runtime controls: use the caller's key,
    // project, and recording level instead of the embedded defaults.
    ingest_api(&server).await;
    let output = Command::new(temp.path().join("wrapper-0"))
        .arg("--help")
        .env("BAML_TELEMETRY", "medium")
        .env("BOUNDARY_API_URL", server.uri())
        .env("BOUNDARY_API_KEY", "bdry_secret_runtime_override")
        .env("BOUNDARY_PROJECT", "caller/project")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_HOME", temp.path().join("home"))
        .output()
        .unwrap();
    succeeded(&output);
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().any(|request| request.method == "POST"));
    for request in requests.iter().filter(|request| {
        request.method == "POST" && !matches!(request.url.path(), "/v1/auth/verify")
    }) {
        assert_eq!(
            request.headers["authorization"],
            "Bearer bdry_secret_runtime_override"
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["target"], json!({"project":"caller/project"}));
        assert_eq!(body.get("buildId"), None);
    }
}

#[test]
fn wrapper_boundaries_record_sanitized_errors_and_exit_status_without_inputs() {
    let built = common::ensure_built();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let binary = temp.path().join(if cfg!(windows) {
        "wrapper.exe"
    } else {
        "wrapper"
    });
    // Explicit local delivery and an isolated home keep every negative fixture
    // independent of saved credentials, embedded release keys and ambient context.
    let local = |program: &Path| {
        let mut command = Command::new(program);
        command.env_clear();
        // Windows needs SystemRoot for side-by-side assemblies; preserve only
        // OS process-launch settings, never ambient BAML or Boundary settings.
        for key in ["PATH", "SystemRoot", "WINDIR", "PATHEXT", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("BAML_HOME", home.join(".baml"))
            .env("BOUNDARY_API_KEY", "local")
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
            .env("BAML_TELEMETRY", "off")
            .env("DO_NOT_TRACK", "1")
            .current_dir(temp.path());
        command
    };
    let output = local(Path::new(if cfg!(windows) { "python" } else { "python3" }))
        .arg(repo.join("baml_language/wrapper/build"))
        .arg("--cli")
        .arg(&built.baml_cli)
        .arg("--pack-host")
        .arg(&built.baml_pack_host)
        .arg("--output")
        .arg(&binary)
        .output()
        .unwrap();
    succeeded(&output);

    // A portable child fixture returns a known nonzero result without treating
    // it as a thrown wrapper error, and leaves stdout/stderr inherited.
    let child_project = temp.path().join("child");
    std::fs::create_dir(&child_project).unwrap();
    common::write_project(
        &child_project,
        r#"
function main() -> void {
    baml.io.println("delegated-output-sentinel");
    baml.sys.exit(if (baml.sys.argv().includes("exit-zero")) { 0 } else { 7 })
}
"#,
    );
    let child = temp.path().join(if cfg!(windows) {
        "child.exe"
    } else {
        "child-bin"
    });
    succeeded(
        &local(&built.baml_cli)
            .args(["pack", "main", "--project-dir"])
            .arg(&child_project)
            .arg("--output")
            .arg(&child)
            .output()
            .unwrap(),
    );
    // A cached channel installation lets passive failures recover without any
    // downloads, while the delegated command still completes successfully.
    let managed = home.join(".baml/toolchains/0.0.79");
    std::fs::create_dir_all(managed.join("bin")).unwrap();
    std::fs::copy(
        &child,
        managed.join("bin").join(if cfg!(windows) {
            "baml-cli.exe"
        } else {
            "baml-cli"
        }),
    )
    .unwrap();
    std::fs::write(managed.join("VERSION"), "0.0.79\n").unwrap();
    std::fs::write(
        home.join(".baml/state.toml"),
        "[channels.canary]\nactive_version = \"0.0.79\"\n",
    )
    .unwrap();
    let passive_checks_disabled = "[update]\nauto_check = false\n";
    std::fs::write(home.join(".baml/config.toml"), passive_checks_disabled).unwrap();
    let missing = temp
        .path()
        .join("missing-project-sentinel")
        .display()
        .to_string();
    let sentinel_project = temp.path().join("project-sentinel");
    std::fs::create_dir(&sentinel_project).unwrap();
    let sentinel_project = sentinel_project.display().to_string();
    for (scenario, args, code) in [
        (
            "help",
            vec!["--project-dir", &sentinel_project, "--help"],
            0,
        ),
        ("parse-error", vec!["--project-dir", "--sentinel"], 2),
        ("project-error", vec!["--project-dir", &missing, "check"], 1),
        (
            "selection-error",
            vec!["check", "selection-input-sentinel"],
            1,
        ),
        (
            "command-error",
            vec!["toolchain", "status", "--sentinel-option"],
            2,
        ),
        (
            "management-error",
            vec!["toolchain", "uninstall", "bad-version-sentinel"],
            1,
        ),
        ("preflight-error", vec!["toolchain", "update"], 1),
        ("execute-error", vec!["toolchain", "uninstall", "0.0.77"], 1),
        ("list", vec!["toolchain", "list"], 0),
        ("self-update", vec!["self", "update"], 1),
        ("helper", vec!["__flush-wrapper-telemetry"], 0),
        ("delegated", vec!["check", "delegated-input-sentinel"], 7),
        ("version", vec!["--version"], 7),
        ("version-acquisition-error", vec!["--version"], 0),
        ("version-selection-error", vec!["--version"], 0),
        ("passive-errors", vec!["check", "exit-zero"], 0),
        ("high", vec!["--help"], 0),
        ("on", vec!["--help"], 0),
        ("off", vec!["--project-dir", "--sentinel"], 2),
    ] {
        let toolchain = match scenario {
            "delegated" | "version" => child.to_str().unwrap(),
            "list" | "version-acquisition-error" => "0.0.78",
            "passive-errors" => "canary",
            _ => "invalid-version-sentinel",
        };
        let level = match scenario {
            "high" | "on" | "off" => scenario,
            _ => "medium",
        };
        if scenario == "passive-errors" {
            std::fs::write(home.join(".baml/config.toml"), "bad-config-sentinel = [").unwrap();
        }
        let output = local(&binary)
            .args(args)
            .env("BAML_TELEMETRY", level)
            .env(
                "BAML_CONTEXT",
                json!({"metadata": {"scenario": scenario}}).to_string(),
            )
            .env("BAML_TOOLCHAIN", toolchain)
            .env(
                "BAML_MANIFEST_BASE_URL",
                if matches!(scenario, "delegated" | "version") {
                    // Local toolchains also check wrapper freshness now. Keep
                    // child-status fixtures independent of passive failures.
                    "http://127.0.0.1:1"
                } else {
                    "invalid://release-source"
                },
            )
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{scenario}: {output:?}");
        if scenario == "passive-errors" {
            std::fs::write(home.join(".baml/config.toml"), passive_checks_disabled).unwrap();
        }
        if matches!(scenario, "delegated" | "version" | "passive-errors") {
            assert!(String::from_utf8_lossy(&output.stdout).contains("delegated-output-sentinel"));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let signaled_child = temp.path().join("signaled-child");
        std::fs::write(&signaled_child, "#!/bin/sh\nkill -TERM $$\n").unwrap();
        std::fs::set_permissions(&signaled_child, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = local(&binary)
            .arg("check")
            .env("BAML_TOOLCHAIN", &signaled_child)
            .env("BAML_TELEMETRY", "medium")
            .env(
                "BAML_CONTEXT",
                json!({"metadata": {"scenario": "signal"}}).to_string(),
            )
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(143), "{output:?}");
        let invalid_binary = temp.path().join("launch-failure-sentinel");
        // A missing shebang interpreter guarantees a spawn error; a plain
        // invalid executable may be launched through the platform shell.
        std::fs::write(
            &invalid_binary,
            format!("#!{}\n", temp.path().join("missing-interpreter").display()),
        )
        .unwrap();
        std::fs::set_permissions(&invalid_binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (scenario, args, code) in [
            ("launch-error", vec!["check", "launch-input-sentinel"], 1),
            ("version-launch-error", vec!["--version"], 0),
        ] {
            let output = local(&binary)
                .args(args)
                .env("BAML_TOOLCHAIN", &invalid_binary)
                .env("BAML_TELEMETRY", "medium")
                .env(
                    "BAML_CONTEXT",
                    json!({"metadata": {"scenario": scenario}}).to_string(),
                )
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(code), "{scenario}: {output:?}");
        }
    }
    #[cfg(unix)]
    {
        // An unconnected datagram stdout fails with EDESTADDRREQ, keeping stderr
        // available for diagnostics. Avoid BrokenPipe: its separate structured
        // error handling must not affect this panic-capture assertion.
        let writer = std::os::unix::net::UnixDatagram::unbound().unwrap();
        let output = local(&binary)
            .arg("--help")
            .env("BAML_TELEMETRY", "medium")
            .env(
                "BAML_CONTEXT",
                json!({"metadata": {"scenario": "panic"}}).to_string(),
            )
            .stdout(std::process::Stdio::from(std::os::fd::OwnedFd::from(
                writer,
            )))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
    }
    let query = |sql: &str| {
        let output = local(&built.baml_cli)
            .args([
                "local",
                "recordings",
                "query",
                "--output-format",
                "json",
                "--project-dir",
            ])
            .arg(&home)
            .arg(sql)
            .output()
            .unwrap();
        succeeded(&output);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["rows"].take()
    };
    let spans = query("SELECT context_metadata['scenario'], span_name, status, input_args, output_value, error_value,
        baml_value_state(input_args), baml_value_state(output_value), baml_value_state(error_value),
        context_metadata['command'] FROM spans WHERE span_type = 'function'");
    let span = |scenario: &str, name: &str| {
        let rows = spans
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0] == scenario && row[1] == name)
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 1, "{scenario}/{name}: {rows:?}");
        Value::Array(rows[0].as_array().unwrap()[2..].to_vec())
    };
    let markers = query(
        "SELECT context_metadata['scenario'], context_metadata['wrapper.error.stage'],
        context_metadata['wrapper.error.category'], context_metadata['wrapper.error.disposition'],
        context_metadata['command'], context_metadata, status,
        baml_value_state(input_args), baml_value_state(output_value), baml_value_state(error_value)
        FROM spans WHERE span_name = 'user.wrapper_error'",
    );
    let assert_marker = |scenario: &str,
                         stage: &str,
                         category: &str,
                         disposition: &str,
                         count: usize| {
        let rows = markers
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| {
                row[0] == scenario && row[1] == stage && row[2] == category && row[3] == disposition
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rows.len(),
            count,
            "{scenario}/{stage}/{category}/{disposition}: {markers}"
        );
    };
    assert!(!markers.as_array().unwrap().is_empty());
    for marker in markers.as_array().unwrap() {
        let scenario = marker[0].as_str().unwrap();
        assert!(
            [
                "dispatch",
                "parse",
                "management_command",
                "preflight",
                "execute",
                "selection",
                "acquisition",
                "status_acquisition",
                "freshness",
                "refresh",
                "version",
                "self_update",
                "child_launch"
            ]
            .contains(&marker[1].as_str().unwrap()),
            "{marker}"
        );
        assert!(
            [
                "usage",
                "invalid_selection",
                "project_not_found",
                "configuration",
                "io",
                "timeout",
                "invalid_argument",
                "other"
            ]
            .contains(&marker[2].as_str().unwrap()),
            "{marker}"
        );
        assert!(
            ["propagated", "recovered", "terminal"].contains(&marker[3].as_str().unwrap()),
            "{marker}"
        );
        assert_eq!(
            marker[4],
            span(scenario, "user.dispatch")[7],
            "terminal markers restore bounded command context"
        );
        assert_eq!(marker[6], "return");
        for index in [7, 8, 9] {
            assert_eq!(marker[index], "no_value", "{marker}");
        }
        let keys = marker[5]
            .as_object()
            .unwrap()
            .keys()
            .filter(|key| key.starts_with("wrapper.error."))
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert_eq!(
            keys.len(),
            3,
            "only stage/category/disposition are added: {marker}"
        );
        for forbidden in [
            "--sentinel",
            "bad-version-sentinel",
            "invalid-version-sentinel",
            "missing-project-sentinel",
            "delegated-input-sentinel",
            "launch-input-sentinel",
            "launch-failure-sentinel",
            "bad-config-sentinel",
            "delegated-output-sentinel",
        ] {
            assert!(
                !marker[5].to_string().contains(forbidden),
                "raw diagnostic escaped into metadata: {marker}"
            );
        }
    }
    for (scenario, name, stage, category) in [
        (
            "parse-error",
            "user.WrapperInvocation.parse",
            "parse",
            "usage",
        ),
        (
            "project-error",
            "user.WrapperInvocation.parse",
            "parse",
            "invalid_argument",
        ),
        (
            "selection-error",
            "user.WrapperInvocation.selection_impl",
            "selection",
            "invalid_selection",
        ),
        (
            "command-error",
            "user.WrapperInvocation.parse",
            "parse",
            "usage",
        ),
        (
            "management-error",
            "user.management_command",
            "management_command",
            "invalid_selection",
        ),
        (
            "preflight-error",
            "user.<(user.UpdateCommand as user.ManagementCommand)>.preflight",
            "preflight",
            "invalid_selection",
        ),
        (
            "execute-error",
            "user.<(user.UninstallCommand as user.ManagementCommand)>.execute",
            "execute",
            "invalid_argument",
        ),
        (
            "self-update",
            "user.WrapperUpdater.update",
            "self_update",
            "invalid_argument",
        ),
    ] {
        let failed = span(scenario, name);
        assert_eq!(failed[0], "user_error", "{scenario}: {failed}");
        assert_eq!(
            failed[6], "no_value",
            "HTTP-body exclusion vetoes raw error snapshots"
        );
        assert_marker(scenario, stage, category, "propagated", 1);
        assert_marker(scenario, "dispatch", category, "terminal", 1);
        assert_eq!(span(scenario, "user.dispatch")[0], "user_error");
    }
    for (scenario, stage, category) in [
        (
            "version-acquisition-error",
            "acquisition",
            "invalid_argument",
        ),
        ("version-selection-error", "selection", "invalid_selection"),
    ] {
        assert_marker(scenario, stage, category, "propagated", 1);
        assert_marker(scenario, "version", category, "recovered", 1);
        assert_eq!(
            span(scenario, "user.WrapperInvocation.run_cli_version")[0],
            "user_error"
        );
        assert_eq!(span(scenario, "user.dispatch")[0], "cancel_error");
        assert_eq!(
            query(&format!(
                "SELECT DISTINCT status FROM processes WHERE context_metadata['scenario'] = '{scenario}'"
            )),
            json!([["success"]])
        );
    }
    assert_eq!(span("help", "user.WrapperInvocation.parse")[0], "return");
    assert_eq!(span("help", "user.dispatch")[0], "return");
    assert_eq!(
        span(
            "list",
            "user.<(user.ListCommand as user.ManagementCommand)>.execute"
        )[0],
        "return"
    );
    assert_eq!(span("list", "user.dispatch")[0], "return");
    assert_eq!(
        query(
            "SELECT COUNT(*) FROM spans WHERE context_metadata['scenario'] = 'list'
        AND span_name LIKE '%ensure_installed%'"
        ),
        json!([[0]])
    );
    for (scenario, command, code) in [
        ("delegated", "baml check", 7),
        ("version", "baml", 7),
        ("passive-errors", "baml check", 0),
    ] {
        let child = span(scenario, "user.run_toolchain");
        assert_eq!(child[0], "return");
        assert_eq!(child[4], "no_value");
        assert_eq!(child[2]["$class"], "baml.sys.ProcessExit");
        assert_eq!(child[2]["exit_code"], code);
        assert_eq!(child[2]["signal"], Value::Null);
        let mut fields = child[2]
            .as_object()
            .unwrap()
            .keys()
            .filter(|key| !key.starts_with('$'))
            .map(String::as_str)
            .collect::<Vec<_>>();
        fields.sort_unstable();
        assert_eq!(fields, ["exit_code", "signal"]);
        assert_eq!(child[7], command);
        let dispatch = span(scenario, "user.dispatch");
        assert_eq!(dispatch[0], "cancel_error");
        assert_eq!(dispatch[5], "no_value", "sys.exit has no returned output");
        assert_eq!(dispatch[6], "no_value", "cancellation has no error payload");
    }
    // Both the channel and wrapper check recover before and after delegation,
    // and each has an independent refresh attempt. None captures raw values.
    assert_marker(
        "passive-errors",
        "freshness",
        "invalid_argument",
        "recovered",
        4,
    );
    assert_marker(
        "passive-errors",
        "refresh",
        "invalid_argument",
        "recovered",
        2,
    );
    assert_eq!(
        span(
            "passive-errors",
            "user.ChannelSelector.refresh_channel_impl"
        )[0],
        "user_error"
    );
    assert_eq!(
        query(
            "SELECT DISTINCT status FROM processes WHERE context_metadata['scenario'] = 'passive-errors'"
        ),
        json!([["success"]])
    );
    for scenario in ["delegated", "version"] {
        assert!(
            !markers
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[0] == scenario),
            "a child exit status is not a thrown wrapper failure"
        );
    }
    // Query the entire recording: diagnostics never smuggle values into snapshots.
    assert_eq!(
        query(
            "SELECT COUNT(*) FROM spans WHERE span_type = 'function'
        AND baml_value_state(input_args) != 'no_value'"
        ),
        json!([[0]])
    );
    assert_eq!(
        query(
            "SELECT COUNT(*) FROM spans WHERE span_type = 'function'
        AND span_name != 'user.run_toolchain' AND baml_value_state(output_value) != 'no_value'"
        ),
        json!([[0]])
    );
    assert_eq!(
        query("SELECT COUNT(*) FROM spans WHERE baml_value_state(error_value) != 'no_value'"),
        json!([[0]])
    );
    assert_eq!(
        query("SELECT COUNT(*) FROM processes WHERE context_metadata['scenario'] = 'off'"),
        json!([[0]])
    );
    assert_eq!(
        query(
            "SELECT COUNT(*) FROM spans WHERE context_metadata['scenario'] = 'helper'
        AND span_name = 'user.WrapperInvocation.parse'"
        ),
        json!([[0]])
    );
    let on = span("on", "user.WrapperInvocation.parse");
    assert_eq!(on[4], "no_value");
    assert_eq!(on[5], "no_value");
    assert_eq!(on[7], "baml");
    let automatic = span("high", "user.WrapperCli.command_name");
    assert_eq!(automatic[0], "return");
    for index in [4, 5, 6] {
        assert_eq!(automatic[index], "no_value", "high does not request values");
    }
    #[cfg(unix)]
    {
        let signaled = span("signal", "user.run_toolchain");
        assert_eq!(signaled[0], "return");
        assert_eq!(signaled[2]["$class"], "baml.sys.ProcessExit");
        assert_eq!(signaled[2]["exit_code"], 143);
        assert_eq!(signaled[2]["signal"], 15);
        let dispatch = span("signal", "user.dispatch");
        assert_eq!(dispatch[0], "cancel_error");
        assert_eq!(dispatch[6], "no_value");
        assert_eq!(
            query(
                "SELECT DISTINCT status FROM processes WHERE context_metadata['scenario'] = 'signal'"
            ),
            json!([["error"]])
        );
        assert!(
            !markers
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[0] == "signal")
        );
        let panicked = span("panic", "user.dispatch");
        assert_eq!(panicked[0], "panic_error");
        assert_eq!(panicked[6], "no_value");
        assert!(
            !markers
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[0] == "panic"),
            "VM panics retain their runtime status and bypass catch handlers"
        );
        for scenario in ["launch-error", "version-launch-error"] {
            let launch = span(scenario, "user.run_toolchain");
            assert_eq!(launch[0], "user_error");
            assert_eq!(launch[5], "no_value");
            assert_eq!(launch[6], "no_value");
            assert_marker(scenario, "child_launch", "io", "propagated", 1);
        }
        assert_marker("launch-error", "dispatch", "io", "terminal", 1);
        assert_marker("version-launch-error", "version", "io", "recovered", 1);
        assert_eq!(
            query(
                "SELECT DISTINCT status FROM processes WHERE context_metadata['scenario'] = 'version-launch-error'"
            ),
            json!([["success"]])
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn embedded_and_supplied_public_keys_have_the_same_runtime_request_contract() {
    common::ensure_built();
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(
        temp.path().join("baml.toml"),
        manifest(
            r#"
[pack]
on_initial_telemetry_failure = "ignore"
[pack.env_var_names]
BOUNDARY_PROJECT = "BOUNDARY_PROJECT"
BOUNDARY_API_KEY = "BOUNDARY_API_KEY"
"#,
        ),
    )
    .unwrap();
    let server = MockServer::start().await;
    embedding_api(&server).await;
    // The build helper selects the manifest variable, with this public credential unchanged.
    let key = "bdry_public_parity";
    Mock::given(path("/v1/auth/verify"))
        .and(header("authorization", format!("Bearer {key}")))
        .and(body_json(json!({"fullResponse":true})))
        .respond_with(ResponseTemplate::new(200).set_body_json(verification_response()))
        .mount(&server)
        .await;
    let build = Command::new(common::baml_cli())
        .args([
            "--agent-skill-check",
            "off",
            "pack",
            "main",
            "--embed-telemetry",
            "-o",
            "out",
        ])
        .current_dir(temp.path())
        .env("BOUNDARY_API_URL", server.uri())
        .env("BAML_WRAPPER_BOUNDARY_API_KEY", key)
        .env("DO_NOT_TRACK", "1")
        .env("BAML_HOME", common::shared_baml_home())
        .output()
        .unwrap();
    succeeded(&build);
    for (status, code) in [
        (204, ""),
        (403, "ACCESS_REQUIRED"),
        (404, "NOT_FOUND"),
        (400, "ENVIRONMENT_REQUIRED"),
        (401, "UNAUTHORIZED"),
    ] {
        let mut contracts = Vec::new();
        for supplied in [false, true] {
            server.reset().await;
            if status == 204 {
                ingest_api(&server).await;
            } else {
                Mock::given(method("POST"))
                    .respond_with(
                        ResponseTemplate::new(status)
                            .set_body_json(json!({"code":code,"retryable":false})),
                    )
                    .mount(&server)
                    .await;
            }
            let mut command = Command::new(temp.path().join("out"));
            command
                .env("BOUNDARY_API_URL", server.uri())
                .env_remove("BOUNDARY_PROJECT")
                .env_remove("BOUNDARY_API_KEY")
                .env_remove("BAML_TELEMETRY")
                .env("BAML_HOME", common::shared_baml_home());
            if supplied {
                command.env("BOUNDARY_API_KEY", key);
            }
            let output = command.output().unwrap();
            succeeded(&output);
            assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");
            let mut contract = std::collections::BTreeMap::new();
            for request in server
                .received_requests()
                .await
                .unwrap()
                .into_iter()
                .filter(|r| r.method == "POST")
            {
                assert_eq!(request.headers["authorization"], format!("Bearer {key}"));
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                assert_eq!(body["target"], json!({}));
                assert!(body.get("buildId").is_none());
                // Compare fields and destination constraints; recording IDs and timing vary.
                let mut fields: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
                fields.sort();
                let operation = if request.url.path().ends_with("/heartbeat") {
                    "heartbeat"
                } else {
                    "prepare"
                };
                contract.insert(operation, fields);
            }
            assert!(contract.contains_key("heartbeat"));
            if status == 204 {
                assert!(contract.contains_key("prepare"));
            }
            contracts.push(contract);
        }
        assert_eq!(
            contracts[0], contracts[1],
            "credential source changed the {code} request contract"
        );
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_unicode_embedding_credentials_prevent_pack_and_sdk_output() {
    use std::os::unix::ffi::OsStringExt;
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(temp.path().join("baml.toml"), manifest("")).unwrap();
    let server = MockServer::start().await;
    for args in [
        vec!["pack", "main", "--embed-telemetry", "-o", "out"],
        vec!["generate", "--embed-telemetry"],
    ] {
        let output = Command::new(common::baml_cli())
            .args(["--agent-skill-check", "off"])
            .args(args)
            .current_dir(temp.path())
            .env("BOUNDARY_API_URL", server.uri())
            .env(
                "BAML_WRAPPER_BOUNDARY_API_KEY",
                std::ffi::OsString::from_vec(vec![0xff]),
            )
            .env("BAML_HOME", common::shared_baml_home())
            .env("DO_NOT_TRACK", "1")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("not valid Unicode"));
        assert!(!temp.path().join("out").exists());
        assert!(!temp.path().join("generated").exists());
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compilation_failure_prevents_embedded_artifact_and_sdk_output() {
    let temp = tempfile::tempdir().unwrap();
    common::write_project(
        temp.path(),
        "function main() -> int { missing_function() }\n",
    );
    std::fs::write(temp.path().join("baml.toml"), manifest("")).unwrap();
    let server = MockServer::start().await;
    embedding_api(&server).await;
    for args in [
        vec!["pack", "main", "--embed-telemetry", "-o", "out"],
        vec!["generate", "--embed-telemetry"],
    ] {
        let output = cli(temp.path(), &server.uri(), &args);
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("bdry_secret_embedded"));
        assert!(!temp.path().join("out").exists());
        assert!(!temp.path().join("generated").exists());
    }
    for request in server.received_requests().await.unwrap() {
        assert_eq!(request.url.path(), "/v1/auth/verify");
        assert_eq!(
            serde_json::from_slice::<Value>(&request.body).unwrap(),
            json!({"fullResponse":true})
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn embedding_matches_project_names_with_internal_spaces_exactly() {
    common::ensure_built();
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    std::fs::write(
        temp.path().join("baml.toml"),
        manifest("").replace("publisher/app", "publisher/App Name"),
    )
    .unwrap();
    let server = MockServer::start().await;
    let mut response = verification_response();
    response["project"]["name"] = json!("App Name");
    Mock::given(path("/v1/auth/verify"))
        .and(body_json(json!({"fullResponse":true})))
        .respond_with(ResponseTemplate::new(200).set_body_json(response))
        .expect(2)
        .mount(&server)
        .await;
    succeeded(&cli(
        temp.path(),
        &server.uri(),
        &["pack", "main", "--embed-telemetry", "-o", "out"],
    ));
    succeeded(&cli(
        temp.path(),
        &server.uri(),
        &["generate", "--embed-telemetry"],
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn embedding_matches_environment_names_in_any_ascii_case() {
    common::ensure_built();
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    // Boundary answers with an environment's name in lowercase, however the manifest spells it.
    let manifest = manifest("").replace(r#""staging""#, r#""Staging""#);
    assert_eq!(
        manifest
            .matches(r#"embed_telemetry_env = "Staging""#)
            .count(),
        2
    );
    std::fs::write(temp.path().join("baml.toml"), manifest).unwrap();
    let server = MockServer::start().await;
    Mock::given(path("/v1/auth/verify"))
        .and(body_json(json!({"fullResponse":true})))
        .respond_with(ResponseTemplate::new(200).set_body_json(verification_response()))
        .expect(2)
        .mount(&server)
        .await;
    succeeded(&cli(
        temp.path(),
        &server.uri(),
        &["pack", "main", "--embed-telemetry", "-o", "out"],
    ));
    succeeded(&cli(
        temp.path(),
        &server.uri(),
        &["generate", "--embed-telemetry"],
    ));
}

/// Execute matching packed artifacts with the actual effective control, including
/// conflicting built-in/custom values and embedded credentials.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packed_recording_opt_out_matrix() {
    common::ensure_built();
    let server = MockServer::start().await;
    embedding_api(&server).await;
    ingest_api(&server).await;
    Mock::given(method("GET"))
        .and(path("/application"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&server)
        .await;
    for policy_name in [
        "omitted",
        "standard",
        "custom",
        "embedded_omitted",
        "embedded_custom",
        "collision",
        "collision_custom",
        "subcommand",
    ] {
        let project = tempfile::tempdir().unwrap();
        common::write_project(
            project.path(),
            &format!(
                r#"
function main() -> int {{
    let span = trace.start_span("explicit");
    let value = span.run(() -> int {{
        let response = baml.http.send(baml.http.Request {{ method: "GET", url: "{}/application", headers: {{}}, body: "" }});
        assert.is_true(response.text() == "ok");
        7
    }});
    span.finish(value);
    value
}}
"#,
                server.uri()
            ),
        );
        let custom = policy_name.contains("custom");
        let collision = policy_name.starts_with("collision");
        let mut binding = String::new();
        if custom || policy_name == "standard" || collision {
            binding.push_str("[pack.env_var_names]\n");
            if custom {
                binding.push_str("BAML_TELEMETRY = \"ACME_TELEMETRY\"\n");
            } else if policy_name == "standard" {
                binding.push_str("BAML_TELEMETRY = \"BAML_TELEMETRY\"\n");
            }
            if collision {
                binding.push_str(
                    "BOUNDARY_PROJECT = \"ACME_PROJECT\"\nBOUNDARY_API_KEY = \"BAML_TELEMETRY\"\n",
                );
            }
        }
        std::fs::write(project.path().join("baml.toml"), manifest(&binding)).unwrap();
        let mut args = vec!["pack", "main", "-o", "out"];
        if policy_name == "subcommand" {
            args = vec!["pack", "-f", "main", "-o", "out"];
        }
        if policy_name.starts_with("embedded") {
            args.push("--embed-telemetry");
        }
        succeeded(&cli(project.path(), &server.uri(), &args));
        for credential in ["key", "saved", "local", "none"] {
            // With name ownership and no custom control there is intentionally
            // no environment off control; its enabled behavior is checked below.
            if policy_name == "collision" {
                continue;
            }
            for level in ["off", "0", " FaLsE ", " NO "] {
                let home = tempfile::tempdir().unwrap();
                if credential == "saved" {
                    let endpoint = bcs_api::Endpoint::parse(&server.uri()).unwrap();
                    // Write only the isolated fake endpoint fixture; never change process env.
                    common::write_saved_login(home.path(), &endpoint, "bdry_session_matrix");
                }
                let before = server.received_requests().await.unwrap().len();
                let mut command = Command::new(project.path().join("out"));
                command
                    .current_dir(project.path())
                    .env("HOME", home.path())
                    .env("USERPROFILE", home.path())
                    .env("BAML_HOME", home.path())
                    .env("BOUNDARY_API_URL", server.uri())
                    .env("BOUNDARY_PROJECT", "caller/app")
                    .env("ACME_PROJECT", "caller/app")
                    .env_remove("BOUNDARY_API_KEY")
                    .envs(match credential {
                        "key" => Some(("BOUNDARY_API_KEY", "bdry_secret_matrix")),
                        "local" => Some(("BOUNDARY_API_KEY", "local")),
                        _ => None,
                    })
                    .env(
                        "BAML_TELEMETRY",
                        if collision {
                            "bdry_secret_collision"
                        } else if custom {
                            "high"
                        } else {
                            level
                        },
                    )
                    .env("ACME_TELEMETRY", level);
                if policy_name == "subcommand" {
                    command.arg("main");
                }
                let output = command.output().unwrap();
                succeeded(&output);
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout),
                    "7\n",
                    "{policy_name}/{credential}/{level}"
                );
                assert!(
                    output.stderr.is_empty(),
                    "{policy_name}/{credential}/{level}: {output:?}"
                );
                assert!(
                    !home.path().join("btel").exists(),
                    "{policy_name}/{credential}/{level}"
                );
                let requests = server.received_requests().await.unwrap();
                let new = &requests[before..];
                assert_eq!(new.len(), 1, "{policy_name}/{credential}/{level}: {new:?}");
                assert_eq!(new[0].url.path(), "/application");
                assert_eq!(new[0].method, "GET");
            }
        }
        // Enabled controls prove the publisher mapping, application request and
        // successful cloud upload/local files still work. Renamed variables own
        // the decision even when the built-in says off.
        for local in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let before = server.received_requests().await.unwrap().len();
            let mut command = Command::new(project.path().join("out"));
            command
                .current_dir(project.path())
                .env("HOME", home.path())
                .env("USERPROFILE", home.path())
                .env("BAML_HOME", home.path())
                .env("BOUNDARY_API_URL", server.uri())
                .env("BOUNDARY_PROJECT", "caller/app")
                .env("ACME_PROJECT", "caller/app")
                .env(
                    "BOUNDARY_API_KEY",
                    if local { "local" } else { "bdry_secret_matrix" },
                )
                .env(
                    "BAML_TELEMETRY",
                    if collision {
                        if local {
                            "local"
                        } else {
                            "bdry_secret_collision"
                        }
                    } else if custom {
                        "off"
                    } else {
                        "high"
                    },
                )
                .env("ACME_TELEMETRY", "medium");
            if policy_name == "subcommand" {
                command.arg("main");
            }
            let output = command.output().unwrap();
            succeeded(&output);
            assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");
            let requests = server.received_requests().await.unwrap();
            let new = &requests[before..];
            let cloud = !local || policy_name.starts_with("embedded");
            assert_eq!(
                new.iter().any(|request| request.method == "PUT"),
                cloud,
                "{policy_name}/{local}: {new:?}"
            );
            assert_eq!(
                home.path().join("btel/recordings").exists(),
                !cloud,
                "{policy_name}/{local}"
            );
            for request in new.iter().filter(|request| request.method == "POST") {
                assert_eq!(
                    request.headers["authorization"],
                    if policy_name.starts_with("embedded") {
                        "Bearer bdry_secret_embedded"
                    } else if collision {
                        "Bearer bdry_secret_collision"
                    } else {
                        "Bearer bdry_secret_matrix"
                    }
                );
            }
        }
    }
}
