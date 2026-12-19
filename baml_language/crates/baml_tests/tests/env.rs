#![allow(unsafe_code)]

use baml_tests::baml_test;
use bex_engine::BexExternalValue;

#[tokio::test]
async fn env_get_or_panic_existing_var() {
    unsafe { std::env::set_var("BAML_TEST_ENV_PANIC", "panic_value") };
    let output = baml_test!(
        r#"
            function main() -> string {
                baml.env.get_or_panic("BAML_TEST_ENV_PANIC")
            }
        "#
    );

    insta::assert_snapshot!(output.bytecode, @r#"
    function main() -> string {
        load_const "BAML_TEST_ENV_PANIC"
        call baml.env.get_or_panic
        return
    }
    "#);
    assert_eq!(
        output.result,
        Ok(BexExternalValue::String("panic_value".to_string().into()))
    );
}

#[tokio::test]
async fn env_get_existing_var() {
    unsafe { std::env::set_var("BAML_TEST_ENV_GET", "hello_env") };
    let output = baml_test!(
        r#"
            function main() -> string? {
                baml.env.get("BAML_TEST_ENV_GET")
            }
        "#
    );

    insta::assert_snapshot!(output.bytecode, @r#"
    function main() -> string | null {
        load_const "BAML_TEST_ENV_GET"
        sys_op baml.env.get
        return
    }
    "#);
    assert_eq!(
        output.result,
        Ok(BexExternalValue::String("hello_env".to_string().into()))
    );
}

#[tokio::test]
async fn env_sugar_existing_var() {
    unsafe { std::env::set_var("BAML_TEST_SUGAR_VAR", "sugar_value") };
    let output = baml_test!(
        r#"
            function main() -> string {
                env.BAML_TEST_SUGAR_VAR.get_or_panic()
            }
        "#
    );

    assert_eq!(
        output.result,
        Ok(BexExternalValue::String("sugar_value".to_string().into()))
    );
}

#[tokio::test]
async fn env_sugar_is_a_late_bound_ref() {
    unsafe { std::env::set_var("BAML_TEST_SUGAR_REF_VAR", "never-captured") };
    let output = baml_test!(
        r#"
            function main() -> string {
                env.BAML_TEST_SUGAR_REF_VAR.name
            }
        "#
    );

    insta::assert_snapshot!(output.bytecode, @r#"
    function main() -> string {
        load_const "BAML_TEST_SUGAR_REF_VAR"
        call baml.env.ref
        load_field_local .name
        return
    }
    "#);
    assert_eq!(
        output.result,
        Ok(BexExternalValue::String(
            "BAML_TEST_SUGAR_REF_VAR".to_string().into()
        ))
    );
}

fn result_headers(
    result: Result<BexExternalValue, impl std::fmt::Debug>,
) -> indexmap::IndexMap<String, BexExternalValue> {
    match result {
        Ok(BexExternalValue::Map { entries, .. }) => entries,
        other => panic!("expected Ok(Map), got: {other:?}"),
    }
}

#[tokio::test]
async fn runtime_constructed_openai_client_defaults_api_key_from_env() {
    unsafe { std::env::set_var("OPENAI_API_KEY", "sk-from-env") };
    let output = baml_test!(
        r#"
            function EnvPrompt() -> string {
                client: "openai/gpt-4o-mini"
                tools: []
                prompt: `Say hi`
            }

            function main() -> map<string, string> {
                let spec = EnvPrompt@spec();
                let input = ai.ModelTurnInput {
                    prompt: spec.prompt_template,
                    journal: ai.Journal { log: [] },
                    toolbox: ai.tools.Toolbox.new([]),
                    output_type: string.type(),
                };
                openai.internal.render(
                    openai.ResponsesClient.new(model = "gpt-4o"),
                    input,
                ).headers
            }
        "#
    );
    let headers = result_headers(output.result);
    assert_eq!(
        headers.get("authorization"),
        Some(&BexExternalValue::String("Bearer sk-from-env".into())),
        "a runtime-constructed OpenAI client should default api_key from OPENAI_API_KEY"
    );
}

#[tokio::test]
async fn anthropic_clients_default_api_key_from_env_at_runtime() {
    unsafe { std::env::set_var("ANTHROPIC_API_KEY", "sk-ant-from-env") };
    let output = baml_test!(
        r#"
            function EnvPrompt() -> string {
                client: "anthropic/claude-haiku-4-5"
                tools: []
                prompt: `Say hi`
            }

            function main() -> map<string, string> {
                let spec = EnvPrompt@spec();
                let input = ai.ModelTurnInput {
                    prompt: spec.prompt_template,
                    journal: ai.Journal { log: [] },
                    toolbox: ai.tools.Toolbox.new([]),
                    output_type: string.type(),
                };
                let runtime = anthropic.internal._request(
                    anthropic.Client.new(model = "claude-sonnet-4-20250514"),
                    input,
                    false,
                ).headers.get("x-api-key") ?? "missing";
                { "runtime": runtime }
            }
        "#
    );
    let headers = result_headers(output.result);
    let expected = BexExternalValue::String("sk-ant-from-env".into());
    assert_eq!(headers.get("runtime"), Some(&expected));
}

#[tokio::test]
async fn http_proxy_change_applies_to_next_request() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

    async fn answering(body: &str) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        server
    }
    let origin = answering("origin").await;
    let proxy = answering("proxy").await;
    let program = format!(
        r#"function main() -> string {{ baml.http.fetch("{}/").text() }}"#,
        origin.uri()
    );
    let body = |text: &str| BexExternalValue::String(text.to_string().into());

    unsafe {
        for var in [
            "HTTP_PROXY",
            "http_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
            "REQUEST_METHOD",
        ] {
            std::env::remove_var(var);
        }
    }
    assert_eq!(baml_test!(&program).result, Ok(body("origin")));
    unsafe { std::env::set_var("HTTP_PROXY", proxy.uri()) };
    assert_eq!(baml_test!(&program).result, Ok(body("proxy")));
    unsafe { std::env::remove_var("HTTP_PROXY") };
    assert_eq!(baml_test!(&program).result, Ok(body("origin")));
}
