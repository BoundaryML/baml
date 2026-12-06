//! The Antigravity client's prompt transport, observed at the process
//! boundary: every prompt goes to `agy` as one stream-json message on stdin,
//! and argv carries only flags. BAML cannot see a child's argv or stdin, so a
//! fake `agy` records both and the assertions run here.
//!
//! The fake fills stdout past any pipe buffer before it reads stdin, so a
//! client that wrote all of stdin before draining stdout would deadlock until
//! its timeout instead of passing.
#![cfg(unix)]

use std::{os::unix::fs::PermissionsExt as _, path::Path};

use baml_tests::baml_test;
use bex_engine::{BexExternalValue, EngineError};

const FAKE_AGY: &str = r#"#!/bin/sh
dir=$(dirname "$0")
for arg in "$@"; do printf '%s\0' "$arg"; done > "$dir/argv"
prev=""
for arg in "$@"; do
  if [ "$prev" = "--json-schema" ]; then
    printf '%s' "$arg" > "$dir/schema_path"
    if [ -f "$arg" ]; then
      cp "$arg" "$dir/schema"
    fi
  fi
  prev="$arg"
done
printf '%s\n' '{"event":"init","conversation_id":"fake","init":{"model":"offline-transport-probe","cwd":"/","permission_mode":"default"}}'
pad=$(head -c 70000 /dev/zero | tr '\0' x)
for i in 1 2 3 4; do printf '{"event":"step_update","step_update":{"step_index":%s,"state":"RUNNING","step_type":"pad","pad":"%s"}}\n' "$i" "$pad"; done
cat > "$dir/stdin"
printf '%s\n' '{"event":"result","result":{"conversation_id":"fake","status":"SUCCESS","num_turns":1,"structured_output":{"value":"seen"},"usage":{"input_tokens":1,"output_tokens":1,"thinking_tokens":0,"cache_read_tokens":0}}}'
"#;

/// Answers, closes stdout, and lingers without ever reading stdin.
const ANSWERS_WITHOUT_READING: &str = r#"#!/bin/sh
printf '%s\n' '{"event":"result","result":{"conversation_id":"fake","status":"SUCCESS","num_turns":1,"structured_output":{"value":"seen"},"usage":{"input_tokens":1,"output_tokens":1,"thinking_tokens":0,"cache_read_tokens":0}}}'
exec 1>&-
sleep 1
"#;

/// Reads the whole prompt, then reports a failed run and exits nonzero.
const REPORTS_ERROR: &str = r#"#!/bin/sh
cat > /dev/null
printf '%s\n' '{"event":"result","result":{"conversation_id":"fake","status":"ERROR","error":"quota exhausted","finished_reason":"error","num_turns":1,"usage":{"input_tokens":1,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0}}}'
exit 1
"#;

const CLIENT: &str = r#"
    function invoke_with(executable: string, input: ai.ModelTurnInput) -> string {
        let cl = antigravity.AntigravityClient.new(
            model = "offline-transport-probe",
            executable = executable,
            timeout_ms = 30000,
        );
        let turn = cl.invoke(input) catch_all (e) {
            let failure: ai.errors.ProviderError => {
                return `provider_error[${failure.provider}]: ${failure.message}`;
            },
            let failure: ai.errors.NetworkFailure => {
                return `network_failure[${failure.provider}]: ${failure.detail}`;
            },
            _ => { return `unexpected: ${e.to_string()}`; },
        };
        let parsed = turn.parsed_output ?? baml.sys.panic("no parsed output");
        match (parsed.value) {
            let s: string => s,
            _ => "not a string",
        }
    }

    function Greet(name: string) -> string {
        client: "antigravity/offline-transport-probe"
        prompt: `
          ${role("user")}
          Greet ${name}
        `
    }

    function input_of(spec: ai.FunctionSpec<string>) -> ai.ModelTurnInput {
        ai.ModelTurnInput {
            prompt: spec.prompt_template,
            journal: ai.Journal.new(spec),
            toolbox: spec.tools(),
            output_type: spec.output_type(),
        }
    }

    function main(executable: string, name: string) -> string {
        invoke_with(executable, input_of(Greet@spec(name)))
    }
"#;

fn install_fake_agy(dir: &Path, body: &str) -> String {
    let script = dir.join("agy");
    std::fs::write(&script, body).expect("write fake agy");
    let mut permissions = std::fs::metadata(&script)
        .expect("stat fake agy")
        .permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&script, permissions).expect("make fake agy executable");
    script.to_string_lossy().into_owned()
}

/// Runs `Greet(name)` through an `AntigravityClient` driving `executable`.
async fn greet_via(executable: String, name: &str) -> Result<BexExternalValue, EngineError> {
    let output = baml_test! {
        baml: CLIENT,
        args: {
            "executable" => BexExternalValue::String(executable.into()),
            "name" => BexExternalValue::String(name.into()),
        },
    };
    output.result
}

fn recorded_argv(dir: &Path) -> Vec<String> {
    let raw = std::fs::read(dir.join("argv")).expect("fake agy recorded argv");
    let body = raw.strip_suffix(b"\0").unwrap_or(&raw);
    if body.is_empty() {
        return Vec::new();
    }
    body.split(|byte| *byte == 0)
        .map(|arg| String::from_utf8(arg.to_vec()).expect("argv is UTF-8"))
        .collect()
}

fn recorded_stdin(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("stdin")).expect("fake agy recorded stdin")
}

/// Asserts argv carries only the expected flags with `--json-schema <path>`
/// last (pointing to a private file that is cleaned up after invoke) and no
/// positional prompt. Returns the recorded schema file contents, parsed.
fn assert_prompt_left_argv(dir: &Path, argv: &[String]) -> serde_json::Value {
    let [flags @ .., schema_path] = argv else {
        panic!("argv is too short: {argv:?}");
    };
    assert_eq!(
        flags,
        [
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--disable-slash-commands",
            "--print-timeout",
            "28000ms",
            "--model",
            "offline-transport-probe",
            "--sandbox",
            "--json-schema",
        ],
        "unexpected argv flags or positional prompt: {argv:?}"
    );
    assert!(
        schema_path.ends_with("output-schema.json"),
        "expected private schema file path, got: {schema_path}"
    );
    assert!(
        !Path::new(schema_path).exists(),
        "expected private schema file to be cleaned up: {schema_path}"
    );
    let raw = std::fs::read_to_string(dir.join("schema")).expect("fake agy copied schema file");
    serde_json::from_str(&raw).expect("the --json-schema file contains JSON")
}

/// The one stream-json line the fake recorded on stdin, parsed.
fn recorded_message(dir: &Path) -> serde_json::Value {
    let stdin = recorded_stdin(dir);
    assert!(stdin.ends_with('\n'), "the stream-json line is terminated");
    assert_eq!(stdin.matches('\n').count(), 1, "one stream-json line");
    let message: serde_json::Value = serde_json::from_str(stdin.trim()).expect("stdin is JSON");
    assert_eq!(message["event"], "user");
    assert_eq!(message["message"]["role"], "user");
    message
}

/// A prompt too big for argv (128 KiB per argument on Linux, 1 MiB in total on
/// macOS) and for any pipe buffer goes over stdin as one text block, while
/// stdout drains concurrently.
#[tokio::test]
async fn text_prompt_goes_to_stdin_as_stream_json() {
    let temp = tempfile::tempdir().expect("tempdir for fake agy");
    let executable = install_fake_agy(temp.path(), FAKE_AGY);
    // 1.5 MB of text: past both argv limits and every pipe buffer.
    let name = "Ada".repeat(512 * 1024);

    assert_eq!(
        greet_via(executable, &name).await,
        Ok(BexExternalValue::String("seen".into()))
    );

    let schema = assert_prompt_left_argv(temp.path(), &recorded_argv(temp.path()));
    // `agy` rejects a non-object schema root, so a string answer rides
    // `{ "value": string }`.
    assert_eq!(schema["type"], "object", "{schema}");
    assert_eq!(schema["properties"]["value"]["type"], "string", "{schema}");

    let message = recorded_message(temp.path());
    let content = message["message"]["content"]
        .as_array()
        .expect("content is an array");
    assert_eq!(content.len(), 1, "one text block");
    assert_eq!(content[0]["type"], "text");
    assert_eq!(
        content[0]["text"].as_str(),
        Some(format!("[user]\nGreet {name}").as_str())
    );
}

/// A CLI that answers, closes stdout, and exits without reading a prompt that
/// fit in the pipe buffer still completes the call: nothing waits on a reader
/// that will never come.
#[tokio::test]
async fn small_prompt_completes_when_the_cli_never_reads_it() {
    let temp = tempfile::tempdir().expect("tempdir for fake agy");
    let executable = install_fake_agy(temp.path(), ANSWERS_WITHOUT_READING);

    assert_eq!(
        greet_via(executable, "Ada").await,
        Ok(BexExternalValue::String("seen".into()))
    );
}

/// A CLI that answers without reading a prompt bigger than the pipe buffer
/// never saw all of it, so its answer must not be accepted.
#[tokio::test]
async fn large_prompt_fails_when_the_cli_never_reads_it() {
    let temp = tempfile::tempdir().expect("tempdir for fake agy");
    let executable = install_fake_agy(temp.path(), ANSWERS_WITHOUT_READING);
    let name = "Ada".repeat(512 * 1024);

    let output = greet_via(executable, &name).await;
    let Ok(BexExternalValue::String(result)) = output else {
        panic!("expected a string result, got {output:?}");
    };
    assert!(
        result.starts_with("network_failure[antigravity]: "),
        "{result}"
    );
    assert!(
        result.contains("could not receive the prompt"),
        "expected stdin-write failure detail, got: {result}"
    );
}

/// A schema larger than Linux's 128 KiB per-argument limit still starts `agy`
/// because `--json-schema` receives a private file path rather than inline JSON.
#[tokio::test]
async fn large_output_schema_goes_through_private_file_not_argv() {
    let temp = tempfile::tempdir().expect("tempdir for fake agy");
    let executable = install_fake_agy(temp.path(), FAKE_AGY);
    let huge_desc = "x".repeat(150 * 1024);
    let baml_src = format!(
        r#"
        class HugeSchema {{
            value: string @description("{huge_desc}"),
        }}

        function BigSchemaCall() -> HugeSchema {{
            client: "antigravity/offline-transport-probe"
            prompt: `${{role("user")}}Respond`
        }}

        function main(executable: string) -> string {{
            let cl = antigravity.AntigravityClient.new(
                model = "offline-transport-probe",
                executable = executable,
                timeout_ms = 30000,
            );
            let spec = BigSchemaCall@spec();
            let input = ai.ModelTurnInput {{
                prompt: spec.prompt_template,
                journal: ai.Journal.new(spec),
                toolbox: spec.tools(),
                output_type: spec.output_type(),
            }};
            let turn = cl.invoke(input);
            let parsed = turn.parsed_output ?? baml.sys.panic("no parsed output");
            let out: HugeSchema = parsed.value else {{ throw "expected HugeSchema"; }};
            out.value
        }}
        "#
    );

    let output = baml_test! {
        baml: &baml_src,
        args: {
            "executable" => BexExternalValue::String(executable.into()),
        },
    };
    assert_eq!(output.result, Ok(BexExternalValue::String("seen".into())));

    let schema = assert_prompt_left_argv(temp.path(), &recorded_argv(temp.path()));
    let raw_schema = std::fs::read_to_string(temp.path().join("schema")).expect("schema copy");
    assert!(
        raw_schema.len() > 150 * 1024,
        "expected >150 KiB schema, got {} bytes",
        raw_schema.len()
    );
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["properties"]["value"]["type"], "string");
}

/// `status: "ERROR"` is the CLI's own account of the failure, so it surfaces
/// as a `ProviderError` carrying the message, not as a bare exit code.
#[tokio::test]
async fn error_result_surfaces_as_provider_error() {
    let temp = tempfile::tempdir().expect("tempdir for fake agy");
    let executable = install_fake_agy(temp.path(), REPORTS_ERROR);

    let output = greet_via(executable, "Ada").await;
    let Ok(BexExternalValue::String(result)) = output else {
        panic!("expected a string result, got {output:?}");
    };
    assert!(
        result.starts_with("provider_error[antigravity]: "),
        "{result}"
    );
    assert!(result.contains("quota exhausted"), "{result}");
}
