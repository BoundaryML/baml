#![cfg(not(target_arch = "wasm32"))]

use bridge_cffi::baml_bridge::cffi::{
    BamlOutboundResult, CallFunctionArgs, baml_outbound_result, call_function_args::CallTarget,
};
use prost::Message;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_bridge_uses_its_project_manifest_for_recording() {
    const PROJECT_DIR: &str = "BAML_TEST_SOURCE_RECORDING_PROJECT_DIR";
    const INLINE_MANIFEST: &str = "BAML_TEST_SOURCE_INLINE_MANIFEST";
    if let Some(project_dir) = baml_env::raw_var(PROJECT_DIR) {
        let mut files = std::collections::HashMap::from([(
            "main.baml".into(),
            "function main() -> int { 7 }".into(),
        )]);
        if baml_env::raw_var(INLINE_MANIFEST).is_some() {
            files.insert(
                "baml.toml".into(),
                "[boundary]\nproject = \"acme/inline\"\n".into(),
            );
        }
        let runtime = bridge_cffi::initialize_runtime(&project_dir, files).unwrap();
        let args = CallFunctionArgs {
            call_id: bridge_cffi::new_function_call_id(),
            call_target: Some(CallTarget::FunctionName("main".into())),
            invocation: Some(Default::default()),
            ..Default::default()
        }
        .encode_to_vec();
        let request = bridge_cffi::decode_invocation_request(&args).unwrap();
        let response = bridge_cffi::execute_invocation(request).await;
        let result = BamlOutboundResult::decode(response.as_slice()).unwrap();
        assert!(matches!(
            result.result,
            Some(baml_outbound_result::Result::Ok(_))
        ));
        runtime.shutdown(None).await;
        return;
    }

    let workspace = tempfile::tempdir().unwrap();
    let project = workspace.path().join("fixture-project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(
        project.join("baml.toml"),
        "[package]\nname = \"fixture\"\n[boundary]\nproject = \"acme/manifest\"\n",
    )
    .unwrap();

    for (inline_manifest, environment_project, expected) in [
        (false, None, "acme/manifest"),
        (true, None, "acme/inline"),
        (true, Some("acme/env"), "acme/env"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "source_bridge_uses_its_project_manifest_for_recording",
            ])
            .current_dir(workspace.path())
            .env(PROJECT_DIR, &project)
            .env("BAML_HOME", workspace.path().join("baml-home"))
            .env("BAML_TELEMETRY", "medium")
            .env("BOUNDARY_API_URL", server.uri())
            .env("BOUNDARY_API_KEY", "bdry_secret_source_fixture")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env_remove("BOUNDARY_PROJECT")
            .env_remove(INLINE_MANIFEST);
        if inline_manifest {
            command.env(INLINE_MANIFEST, "1");
        }
        if let Some(project) = environment_project {
            command.env("BOUNDARY_PROJECT", project);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");

        let requests = server.received_requests().await.unwrap();
        assert!(!requests.is_empty());
        for request in requests {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body["target"], serde_json::json!({"project": expected}));
        }
    }
}
