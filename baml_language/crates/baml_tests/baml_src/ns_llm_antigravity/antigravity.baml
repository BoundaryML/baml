// The Antigravity client at its BAML and process boundaries. The process
// tests use a local shell fixture and register only on unix.

function AgyGreet(name: string) -> string {
    client: "antigravity/gemini-test"
    prompt: `${role("system")}Be brief.${cache({ "mode": "explicit" })}${role("user")}Greet ${name}`
}

function AgyLook(picture: image) -> string {
    client: "antigravity/gemini-test"
    prompt: `${role("user")}Look at ${picture} then answer`
}

function AgyRead(doc: pdf) -> string {
    client: "antigravity/gemini-test"
    prompt: `${role("user")}Read ${doc}`
}

class AgyAnswer {
    answer: int,
    note: string?,
}

function AgySum(a: int, b: int) -> AgyAnswer {
    client: "antigravity/gemini-test"
    prompt: `${role("user")}Add ${a} and ${b}`
}

function agy_prompt<T>(spec: ai.FunctionSpec<T>) -> ai.Prompt {
    (spec.prompt_template)(ai.internal.build_output_format(spec.output_type()))
}

function agy_input<T>(spec: ai.FunctionSpec<T>) -> ai.ModelTurnInput {
    ai.ModelTurnInput {
        prompt: spec.prompt_template,
        journal: ai.Journal.new(spec),
        toolbox: spec.tools(),
        output_type: spec.output_type(),
    }
}

test "antigravity_shorthand_builds_the_client" {
    let cl = ai.clients.resolve("antigravity/gemini-test");
    assert.equal(cl.provider(), "antigravity");
    assert.equal(cl.requested_model(), "gemini-test");
}

test "antigravity_default_model_is_left_to_agy" {
    let cl = antigravity.AntigravityClient.new();
    assert.equal(cl.requested_model(), "");
    assert.equal(cl.provider(), "antigravity");
}

function agy_preview() -> string {
    let cl = antigravity.AntigravityClient.new();
    let _ = cl.render(agy_input(AgyGreet@spec("Ada"))) catch_all (e) {
        let err: ai.errors.PreviewUnsupported => {
            return err.provider + ": " + err.detail;
        },
        _ => return e.to_string(),
    };
    "rendered"
}

test "antigravity_has_no_http_preview" {
    assert.equal(
        agy_preview(),
        "antigravity: antigravity has no HTTP request representation",
    );
}

const AGY_OBJECT_SCHEMA: json = { "type": "object" };

test "antigravity_default_command_args" {
    assert.equal(
        antigravity.internal.command_args(antigravity.AntigravityClient.new(), AGY_OBJECT_SCHEMA),
        [
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--disable-slash-commands",
            "--print-timeout",
            "238000ms",
            "--sandbox",
            "--json-schema",
            "{\"type\":\"object\"}",
        ],
    );
}

test "antigravity_full_command_args" {
    let settings: map<string, json> = { "example": { "enabled": true } };
    let cl = antigravity.AntigravityClient.new(
        model = "gemini-test",
        timeout_ms = 60000,
        mode = "auto",
        effort = "xhigh",
        add_dirs = ["/tmp/first", "/tmp/second dir"],
        settings = settings,
    );
    assert.equal(antigravity.internal.command_args(cl, AGY_OBJECT_SCHEMA), [
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--disable-slash-commands",
        "--print-timeout",
        "58000ms",
        "--model",
        "gemini-test",
        "--sandbox",
        "--mode",
        "auto",
        "--effort",
        "xhigh",
        "--add-dir",
        "/tmp/first",
        "--add-dir",
        "/tmp/second dir",
        "--settings",
        "{\"example\":{\"enabled\":true}}",
        "--json-schema",
        "{\"type\":\"object\"}",
    ]);
}

test "antigravity_sandbox_disabled_omits_flag" {
    let cl = antigravity.AntigravityClient.new(sandbox = false);
    assert.equal(antigravity.internal.command_args(cl, AGY_OBJECT_SCHEMA), [
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--disable-slash-commands",
        "--print-timeout",
        "238000ms",
        "--json-schema",
        "{\"type\":\"object\"}",
    ]);
}

function agy_timeout_error(timeout_ms: int) -> string {
    let cl =
        antigravity.AntigravityClient.new(executable = "/nonexistent/agy", timeout_ms = timeout_ms);
    let _ = cl.invoke(agy_input(AgyGreet@spec("Ada"))) catch_all (e) {
        let err: ai.errors.InvalidRequest => {
            return err.provider + ": " + err.detail;
        },
        _ => return "unexpected: " + e.to_string(),
    };
    "accepted"
}

test "antigravity_rejects_nonpositive_timeout_before_spawning" {
    assert.equal(
        agy_timeout_error(0),
        "antigravity: timeout_ms must be positive",
    );
    assert.equal(
        agy_timeout_error(-5),
        "antigravity: timeout_ms must be positive",
    );
}

test "antigravity_stdin_is_one_role_labeled_user_message" {
    let line = antigravity.internal.stdin_message(agy_prompt(AgyGreet@spec("Ada")), "\n\nsuffix");
    assert.equal(line.split("\n").length(), 2);
    assert.is_true(line.ends_with("\n"));
    let event = baml.json.parse(line);
    assert.equal(baml.json.path<string>(event, ".event"), "user");
    assert.equal(baml.json.path<string>(event, ".message.role"), "user");
    let blocks: json[] = [
        {
            "type": "text",
            "text": "[system]\nBe brief.\n\n[user]\nGreet Ada\n\nsuffix",
        },
    ];
    assert.equal(baml.json.path<json[]>(event, ".message.content"), blocks);
}

function agy_media_error<T>(spec: ai.FunctionSpec<T>) -> string {
    let _ = antigravity.internal.stdin_message(agy_prompt(spec), "") catch_all (e) {
        let err: ai.errors.InvalidRequest => {
            return err.provider + ": " + err.detail;
        },
        _ => return e.to_string(),
    };
    "accepted"
}

test "antigravity_rejects_image_prompt_input" {
    let image = baml.media.Image.from_base64("SGVsbG8=", "image/png");
    assert.equal(
        agy_media_error(AgyLook@spec(image)),
        "antigravity: antigravity does not support image prompt input",
    );
}

test "antigravity_rejects_pdf_prompt_input" {
    let doc = baml.media.Pdf.from_base64("JVBERg==", "application/pdf");
    assert.equal(
        agy_media_error(AgyRead@spec(doc)),
        "antigravity: antigravity does not support pdf prompt input",
    );
}

test "antigravity_envelope_lifts_defs_and_closes_each_object" {
    let final_schema: json = {
        "type": "object",
        "required": ["answer"],
        "additionalProperties": false,
        "properties": { "answer": { "$ref": "#/$defs/Answer" } },
        "$defs": { "Answer": { "type": "string" } },
    };
    let schema = antigravity.internal.envelope_schema(final_schema);
    let arms = baml.json.path<json[]>(schema, ".properties.outcome.anyOf");
    let final_body = baml.json.path<json>(arms[0], ".properties.final");
    let call = baml.json.path<json>(arms[1], ".properties.calls.items");
    assert.equal(baml.json.path<string>(schema, ".type"), "object");
    assert.equal(baml.json.path<string[]>(schema, ".required"), ["outcome"]);
    assert.equal(baml.json.path<bool>(schema, ".additionalProperties"), false);
    assert.equal(arms.length(), 2);
    assert.equal(baml.json.path<string[]>(arms[0], ".required"), ["final"]);
    assert.equal(
        baml.json.path<bool>(arms[0], ".additionalProperties"),
        false,
    );
    assert.equal(baml.json.path<string[]>(arms[1], ".required"), ["calls"]);
    assert.equal(
        baml.json.path<bool>(arms[1], ".additionalProperties"),
        false,
    );
    assert.equal(baml.json.path<string[]>(call, ".required"), [
        "id",
        "name",
        "arguments",
    ]);
    assert.equal(baml.json.path<bool>(call, ".additionalProperties"), false);
    assert.equal(
        baml.json.path<string>(call, ".properties.arguments.type"),
        "string",
    );
    assert.equal(
        baml.json.path<json>(schema, ".$defs"),
        baml.json.path<json>(final_schema, ".$defs"),
    );
    assert.equal(baml.json.path_or<json>(final_body, ".$defs", null), null);
    assert.equal(
        baml.json.path<string>(final_body, ".properties.answer.$ref"),
        "#/$defs/Answer",
    );
}

function agy_lookup(q: string) -> string {
    "answer for " + q
}

test "antigravity_tool_protocol_asks_for_encoded_arguments" {
    let toolbox = ai.tools.Toolbox.new([ai.tools.tool(agy_lookup, name = "lookup")]);
    let protocol = antigravity.internal.tool_protocol(toolbox);
    assert.contains(protocol, "{\"final\": <the final result>}");
    assert.contains(
        protocol,
        "\"arguments\": \"<the arguments object, JSON-encoded as a string>\"",
    );
    assert.contains(protocol, "\"name\":\"lookup\"");
}

test "antigravity_envelope_final_becomes_text" {
    let blocks =
        antigravity.internal.envelope_content("{\"outcome\":{\"final\":{\"answer\":5}}}", 0);
    let text: ai.content.Text = blocks[0] else {
        throw "expected text";
    };
    assert.equal(text.text, "{\"answer\":5}");
}

test "antigravity_envelope_calls_become_tool_uses" {
    let answer: json = {
        "outcome": {
            "calls": [
                {
                    "id": "c1",
                    "name": "lookup",
                    "arguments": "{\"q\":\"a \\\"quoted\\\" arg\"}",
                },
                { "name": "lookup", "arguments": "{}" },
            ],
        },
    };
    let blocks = antigravity.internal.envelope_content(baml.json.stringify(answer), 7);
    let first: ai.content.ToolUse = blocks[0] else {
        throw "expected tool use";
    };
    let second: ai.content.ToolUse = blocks[1] else {
        throw "expected tool use";
    };
    assert.equal(blocks.length(), 2);
    assert.equal(first.id, "c1");
    assert.equal(first.name, "lookup");
    assert.equal(first.args.get("q"), "a \"quoted\" arg");
    assert.equal(second.id, "antigravity_call_7_1");
}

function agy_envelope_error(text: string) -> string {
    let _ = antigravity.internal.envelope_content(text, 0) catch_all (e) {
        let err: ai.errors.InvalidResponse => {
            return err.provider + ": " + err.message;
        },
        _ => return e.to_string(),
    };
    "accepted"
}

test "antigravity_rejects_malformed_envelopes" {
    assert.equal(
        agy_envelope_error("{oops"),
        "antigravity: the outcome envelope is not valid JSON",
    );
    assert.equal(
        agy_envelope_error("{}"),
        "antigravity: expected an outcome object",
    );
    assert.equal(
        agy_envelope_error("{\"outcome\":{\"final\":{},\"calls\":[]}}"),
        "antigravity: expected exactly one of outcome.final or outcome.calls",
    );
    assert.equal(
        agy_envelope_error(
            "{\"outcome\":{\"calls\":[{\"id\":\"c1\",\"name\":\"lookup\",\"arguments\":\"{\"}]}}",
        ),
        "antigravity: tool call arguments are not valid JSON",
    );
    assert.equal(
        agy_envelope_error(
            "{\"outcome\":{\"calls\":[{\"id\":\"c1\",\"name\":\"lookup\",\"arguments\":\"[]\"}]}}",
        ),
        "antigravity: expected tool call arguments to encode an object",
    );
}

test "antigravity_transcript_preserves_tool_ids_and_errors" {
    let args: map<string, unknown> = { "q": "Ada" };
    let journal = ai.Journal {
        log: [
            ai.events.UserMessage.new("Look up Ada"),
            ai.events.AssistantMessage {
                content: [
                    ai.content.Text { text: "Checking." },
                    ai.content.ToolUse {
                        id: "c1",
                        name: "lookup",
                        args: args,
                    },
                ],
                resolved_model: null,
                requested_model: null,
            },
            ai.events.ToolCompleted.new("c1", "\"answer for Ada\""),
            ai.events.ToolFailed {
                id: "c2",
                message: "unavailable",
            },
        ],
    };
    let text = ai.internal.transcript_text(journal);
    assert.contains(
        text,
        "Conversation so far:\nuser: Look up Ada\nassistant: Checking.",
    );
    assert.contains(
        text,
        "assistant tool_call: {\"id\":\"c1\",\"name\":\"lookup\",\"args\":{\"q\":\"Ada\"}}",
    );
    assert.contains(text, "tool result id=c1 is_error=false: \"answer for Ada\"");
    assert.contains(text, "tool result id=c2 is_error=true: unavailable");
}

// The padded run writes enough stdout to fill the pipe before it reads a
// similarly large prompt. The two-turn run selects its reply from stdin.
const AGY_FAKE = `
    #!/bin/sh
    set -e
    dir=$(dirname "$0")
    printf '%s\n' "$@" > "$dir/argv"
    if [ -f "$dir/sleep" ]; then
      exec sleep $(cat "$dir/sleep")
    fi
    if [ -f "$dir/pad" ]; then
      pad=$(head -c 70000 /dev/zero | tr '\\0' x)
      for _ in 1 2 3 4; do printf '{"event":"pad","pad":"%s"}\n' "$pad"; done
    fi
    cat > "$dir/stdin"
    if [ -f "$dir/next_events" ] && grep -Fq 'tool result id=c1 is_error=false:' "$dir/stdin"; then
      cat "$dir/next_events"
    else
      cat "$dir/events"
    fi
    exit $(cat "$dir/exit_code")
`;

class AgyRun {
    dir: string,
    client: antigravity.AntigravityClient,
}

function agy_fake(
    events: string[],
    exit_code: int = 0,
    pad: bool = false,
    next_events: string[]? = null,
    sleep_sec: int = 0,
    timeout_ms: int = 30000,
) -> AgyRun {
    let dir = baml.fs.make_temp_dir("baml-agy-fake-");
    let script = baml.path.join([dir, "agy"]);
    let setup = () -> bool {
        baml.fs.write(script, AGY_FAKE);
        baml.fs.chmod(script, 0o700);
        baml.fs.write(baml.path.join([dir, "events"]), events.join("\n") + "\n");
        baml.fs.write(baml.path.join([dir, "exit_code"]), exit_code.to_string());
        if (pad) {
            baml.fs.write(baml.path.join([dir, "pad"]), "");
        }
        if (sleep_sec > 0) {
            baml.fs.write(baml.path.join([dir, "sleep"]), sleep_sec.to_string());
        }
        if let next: string[] = next_events {
            baml.fs.write(baml.path.join([dir, "next_events"]), next.join("\n") + "\n");
        }
        true
    };
    let _ = setup() catch_all (e) {
        _ => {
            let _ = baml.fs.remove_dir_all(dir) catch_all (cleanup_err) {
                _ => null,
            };
            throw e;
        },
    };
    AgyRun {
        dir: dir,
        client: antigravity.AntigravityClient.new(
            model = "gemini-test",
            executable = script,
            timeout_ms = timeout_ms,
        ),
    }
}

function agy_recorded(run: AgyRun, name: string) -> string {
    baml.fs.read(baml.path.join([run.dir, name]))
}

function agy_result(payload: json) -> string {
    baml.json.stringify({ "event": "result", "result": payload })
}

function agy_success(output: json) -> string {
    agy_result({ "status": "SUCCESS", "structured_output": output })
}

function agy_process_object() -> void {
    let run = agy_fake([
        "{\"event\":\"init\",\"init\":{\"model\":\"gemini-resolved\"}}",
        "{\"event\":\"init\",\"init\":{\"model\":\"\"}}",
        "{\"event\":\"step_update\",\"step_update\":{\"state\":\"DONE\",\"step_type\":\"agent_response\"}}",
        agy_result({
            "status": "SUCCESS",
            "response": "prefer structured_output",
            "structured_output": { "answer": 5, "note": null },
            "usage": {
                "input_tokens": 10,
                "output_tokens": 2,
                "cache_read_tokens": 4,
                "thinking_tokens": 1,
            },
        }),
    ]);
    defer { baml.fs.remove_dir_all(run.dir) }
    let spec = AgySum@spec(2, 3);
    let turn = run.client.invoke(agy_input(spec));
    let parsed = turn.parsed_output ?? baml.sys.panic("no parsed output");
    let answer: AgyAnswer = parsed.value else {
        throw "expected an AgyAnswer";
    };
    assert.equal(answer.answer, 5);
    assert.equal(answer.note, null);
    assert.equal(turn.requested_model, "gemini-test");
    let call = turn.calls[0];
    assert.equal(call.resolved_model.provider, "antigravity");
    assert.equal(call.resolved_model.model, "gemini-resolved");
    let usage = call.usage ?? baml.sys.panic("no usage");
    assert.equal(usage.input_tokens, 10);
    assert.equal(usage.output_tokens, 2);
    assert.equal(usage.cached_input_tokens, 4);
    assert.equal(usage.reasoning_tokens, 1);
    assert.equal(usage.cache_write_input_tokens, null);
    assert.equal(usage.uncached_input_tokens, 6);

    let argv = agy_recorded(run, "argv").trim().split("\n");
    assert.equal(argv[argv.length() - 2], "--json-schema");
    let schema = baml.json.parse(argv[argv.length() - 1]);
    assert.equal(baml.json.path<string[]>(schema, ".required"), [
        "answer",
        "note",
    ]);
    assert.equal(
        agy_recorded(run, "stdin"),
        antigravity.internal.stdin_message(agy_prompt(spec), ""),
    );
}

function agy_process_big_prompt() -> void {
    let run = agy_fake([agy_success({ "value": "hi" })], pad = true);
    defer { baml.fs.remove_dir_all(run.dir) }
    let turn = run.client.invoke(agy_input(AgyGreet@spec("Ada".repeat(400000))));
    let parsed = turn.parsed_output ?? baml.sys.panic("no parsed output");
    assert.equal(parsed.value, "hi");
    assert.equal(turn.calls[0].resolved_model.model, "gemini-test");
    assert.is_true(agy_recorded(run, "stdin").length() > 1200000);
    let argv = agy_recorded(run, "argv").trim().split("\n");
    let schema = baml.json.parse(argv[argv.length() - 1]);
    assert.equal(baml.json.path<string>(schema, ".type"), "object");
    assert.equal(
        baml.json.path<string>(schema, ".properties.value.type"),
        "string",
    );
}

function agy_process_tool_loop() -> void {
    let run = agy_fake(
        [
            agy_success({
                "outcome": {
                    "calls": [
                        { "id": "c1", "name": "lookup", "arguments": "{\"q\":\"Ada\"}" },
                    ],
                },
            }),
        ],
        next_events = [
            agy_success({ "outcome": { "final": { "answer": 7, "note": "done" } } }),
        ],
    );
    defer { baml.fs.remove_dir_all(run.dir) }
    let spec = AgySum@spec(2, 3);
    spec.toolbox = ai.tools.Toolbox.new([ai.tools.tool(agy_lookup, name = "lookup")]);
    let result = ai.Agent.new(client = run.client, max_steps = 2).run(spec);
    assert.equal(result.value.answer, 7);
    assert.equal(result.value.note, "done");
    let stdin = baml.json.parse(agy_recorded(run, "stdin"));
    let prompt = baml.json.path<string>(stdin, ".message.content[0].text");
    assert.contains(
        prompt,
        "assistant tool_call: {\"id\":\"c1\",\"name\":\"lookup\",\"args\":{\"q\":\"Ada\"}}",
    );
    assert.contains(
        prompt,
        "tool result id=c1 is_error=false: \"answer for Ada\"",
    );
    assert.contains(prompt, "Application tool catalog");
}

function agy_process_fallback(events: string[]) -> unknown {
    let run = agy_fake(events);
    defer { baml.fs.remove_dir_all(run.dir) }
    let turn = run.client.invoke(agy_input(AgyGreet@spec("Ada")));
    let parsed = turn.parsed_output ?? baml.sys.panic("no parsed output");
    parsed.value
}

function agy_process_error(
    events: string[],
    exit_code: int,
    sleep_sec: int = 0,
    timeout_ms: int = 30000,
) -> string {
    let run = agy_fake(
        events,
        exit_code = exit_code,
        sleep_sec = sleep_sec,
        timeout_ms = timeout_ms,
    );
    defer { baml.fs.remove_dir_all(run.dir) }
    let _ = run.client.invoke(agy_input(AgySum@spec(2, 3))) catch_all (e) {
        let err: ai.errors.ProviderError => {
            return "ProviderError: " + (err.error_type ?? "") + ": " + err.message;
        },
        let err: ai.errors.NetworkFailure => return "NetworkFailure: " + err.detail,
        let err: ai.errors.InvalidRequest => return "InvalidRequest: " + err.detail,
        let err: ai.errors.InvalidResponse => return "InvalidResponse: " + err.message,
        _ => return "unexpected: " + e.to_string(),
    };
    "accepted"
}

testset "antigravity_process" {
    if (baml.sys.platform() != "windows") {
        test "structured_object_reports_resolved_model_and_usage" {
            agy_process_object();
        }

        test "wrapped_primitive_and_large_prompt_share_the_process_pipes" {
            agy_process_big_prompt();
        }

        test "two_turn_tool_loop_replays_the_tool_result" {
            agy_process_tool_loop();
        }

        test "response_is_used_when_structured_output_is_omitted" {
            assert.equal(
                agy_process_fallback([
                    agy_result({
                        "status": "SUCCESS",
                        "response": "{\"value\":\"via response\"}",
                    }),
                ]),
                "via response",
            );
        }

        test "response_is_used_when_structured_output_is_null" {
            assert.equal(
                agy_process_fallback([
                    agy_result({
                        "status": "SUCCESS",
                        "structured_output": null,
                        "response": "{\"value\":\"via null fallback\"}",
                    }),
                ]),
                "via null fallback",
            );
        }

        test "non_json_stdout_line_is_ignored_when_result_arrives" {
            assert.equal(
                agy_process_fallback([
                    "warning: non-json startup banner",
                    agy_success({ "value": "after banner" }),
                ]),
                "after banner",
            );
        }

        test "stale_error_on_clean_success_is_ignored" {
            assert.equal(
                agy_process_fallback([
                    agy_result({
                        "status": "SUCCESS",
                        "error": "transient retry error",
                        "structured_output": { "value": "recovered" },
                    }),
                ]),
                "recovered",
            );
        }

        test "error_result_takes_precedence_over_nonzero_exit" {
            assert.equal(
                agy_process_error(
                    [
                        agy_result({
                            "status": "ERROR",
                            "error": "model not supported",
                            "finished_reason": "error",
                        }),
                    ],
                    1,
                ),
                "ProviderError: error: model not supported",
            );
        }

        test "error_status_without_message_uses_default_provider_error" {
            assert.equal(
                agy_process_error([agy_result({ "status": "ERROR" })], 1),
                "ProviderError: error: the Antigravity CLI reported a failure",
            );
        }

        test "interrupted_finished_reason_is_a_provider_error" {
            assert.equal(
                agy_process_error(
                    [
                        agy_result({ "status": "SUCCESS", "finished_reason": "interrupted" }),
                    ],
                    1,
                ),
                "ProviderError: interrupted: the Antigravity CLI run was interrupted",
            );
        }

        test "print_timeout_finished_reason_is_a_network_failure" {
            assert.equal(
                agy_process_error(
                    [
                        agy_result({
                            "status": "SUCCESS",
                            "finished_reason": "print_timeout",
                            "structured_output": { "answer": 5, "note": null },
                        }),
                    ],
                    0,
                    timeout_ms = 5000,
                ),
                "NetworkFailure: the Antigravity CLI timed out before finishing within 5000ms",
            );
        }

        test "missing_status_is_an_invalid_response" {
            assert.equal(
                agy_process_error(
                    [
                        agy_result({ "structured_output": { "answer": 5, "note": null } }),
                    ],
                    0,
                ),
                "InvalidResponse: the Antigravity CLI returned unexpected status \"\"",
            );
        }

        test "nonzero_exit_without_result_is_an_invalid_request" {
            assert.equal(
                agy_process_error(["{\"event\":\"init\",\"init\":{}}"], 2),
                "InvalidRequest: the Antigravity CLI exited with code 2",
            );
        }

        test "eof_without_result_is_an_invalid_response" {
            assert.equal(
                agy_process_error(["{\"event\":\"init\",\"init\":{}}"], 0),
                "InvalidResponse: the Antigravity CLI stream ended without a result event",
            );
        }

        test "slow_cli_times_out_as_network_failure" {
            assert.equal(
                agy_process_error([], 0, sleep_sec = 5, timeout_ms = 200),
                "NetworkFailure: the Antigravity CLI did not finish within 200ms",
            );
        }
    }
}
