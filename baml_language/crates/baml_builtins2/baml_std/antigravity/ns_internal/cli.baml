// Antigravity CLI internals: the outcome envelope, command line, stream-json
// event reader, subprocess lifecycle, and result normalization.

/// (internal) The structured output envelope for a run with BAML tools:
/// `{outcome: anyOf [{final: T}, {calls: [...]}]}`. `agy --json-schema`
/// requires an object root, so we reuse `openai.internal.structured_output`
/// for root-object wrapping/unwrapping and lift its `$defs` to the envelope
/// root so `$ref`s stay valid. Tool arguments travel as a JSON string to keep
/// every object closed (`additionalProperties: false`).
function envelope_schema(final_schema: json) -> json {
    let final_root: map<string, json> = final_schema else {
        throw _reject("the structured output schema is not an object");
    };
    let final_body: map<string, json> = {};
    let definitions: json = null;
    for (let (let key, let value) in final_root.entries()) {
        if (key == "$defs") {
            definitions = value;
        } else {
            let _ = final_body.set(key, value);
        }
    }
    let call: json = {
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "name": { "type": "string" },
            "arguments": { "type": "string" },
        },
        "required": ["id", "name", "arguments"],
        "additionalProperties": false,
    };
    let final_arm: json = {
        "type": "object",
        "properties": { "final": final_body },
        "required": ["final"],
        "additionalProperties": false,
    };
    let calls_arm: json = {
        "type": "object",
        "properties": { "calls": { "type": "array", "items": call } },
        "required": ["calls"],
        "additionalProperties": false,
    };
    let envelope: map<string, json> = {
        "type": "object",
        "properties": { "outcome": { "anyOf": [final_arm, calls_arm] } },
        "required": ["outcome"],
        "additionalProperties": false,
    };
    if (definitions != null) {
        let _ = envelope.set("$defs", definitions);
    }
    envelope
}

/// (internal) The envelope protocol, appended to the prompt when BAML tools
/// are active.
function tool_protocol(tb: ai.tools.Toolbox) -> string {
    ai.internal.tool_protocol(
        tb,
        `{"final": <the final result>}`,
        `{"calls": [{"id": "<unique id>", "name": "<exact tool name>", "arguments": "<the arguments object, JSON-encoded as a string>"}]}`,
    )
}

/// (internal) Deadline passed to `agy --print-timeout`: slightly shorter than
/// the outer `timeout_ms` watchdog so the CLI can emit its `print_timeout`
/// result and tear down its own tasks before the hard kill fires.
function _print_timeout_ms(timeout_ms: int) -> int {
    if (timeout_ms > 5000) {
        timeout_ms - 2000
    } else if (timeout_ms >= 5) {
        timeout_ms * 4 / 5
    } else {
        timeout_ms
    }
}

/// (internal) The `agy` arguments for one run. `--disable-slash-commands` is
/// always passed so prompt text is treated as data, `--print-timeout` gives
/// the CLI a short grace window to exit cleanly before the outer watchdog,
/// `--json-schema` is always last, and the prompt never goes on argv.
function command_args(c: root.AntigravityClient, schema: json) -> string[] {
    if (c.timeout_ms <= 0) {
        throw _reject("timeout_ms must be positive");
    }
    let args: string[] = [
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--disable-slash-commands",
        "--print-timeout",
        `${_print_timeout_ms(c.timeout_ms)}ms`,
    ];
    if let model: string = c.model {
        args.push("--model");
        args.push(model);
    }
    if (c.sandbox) {
        args.push("--sandbox");
    }
    if let mode: string = c.mode {
        args.push("--mode");
        args.push(mode);
    }
    if let effort: string = c.effort {
        args.push("--effort");
        args.push(effort);
    }
    for (let dir in c.add_dirs) {
        args.push("--add-dir");
        args.push(dir);
    }
    if (c.settings.length() > 0) {
        args.push("--settings");
        args.push(baml.json.stringify(c.settings));
    }
    args.push("--json-schema");
    args.push(baml.json.stringify(schema));
    args
}

function _reject(detail: string) -> ai.errors.InvalidRequest {
    ai.errors.InvalidRequest {
        provider: "antigravity",
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}

function _invalid_response(message: string, raw_body: string?) -> ai.errors.InvalidResponse {
    ai.errors.InvalidResponse {
        provider: "antigravity",
        message: message,
        raw_body: raw_body,
        status_code: null,
    }
}

/// (internal) The model's final answer as JSON text or its requested tool calls.
function envelope_content(answer: string, turn_index: int) -> ai.content.ModelBlock[] {
    let parsed = baml.json.parse(answer) catch_all (e) {
        _ => throw _invalid_response("the outcome envelope is not valid JSON", answer),
    };
    let envelope: map<string, json> = parsed else {
        throw _invalid_response("expected an outcome object", answer);
    };
    let outcome: map<string, json> = envelope.get("outcome") else {
        throw _invalid_response("expected an outcome object", answer);
    };
    if (envelope.length() != 1 || outcome.length() != 1) {
        throw _invalid_response(
            "expected exactly one of outcome.final or outcome.calls",
            answer,
        );
    }
    if (outcome.has("final")) {
        return [
            ai.content.Text {
                text: baml.json.stringify(outcome.get("final")),
            },
        ];
    }
    let calls: json[] = outcome.get("calls") else {
        throw _invalid_response("expected outcome.final or an outcome.calls array", answer);
    };
    if (calls.length() == 0) {
        throw _invalid_response("outcome.calls must contain at least one tool call", answer);
    }
    let content: ai.content.ModelBlock[] = [];
    for (let (let i, let raw_call) in calls.enumerate()) {
        let call: map<string, json> = raw_call else {
            throw _invalid_response("expected a tool call object", answer);
        };
        let name: string = call.get("name") else {
            throw _invalid_response("expected a tool call name", answer);
        };
        if (name == "") {
            throw _invalid_response("expected a non-empty tool call name", answer);
        }
        let encoded: string = call.get("arguments") else {
            throw _invalid_response("expected tool call arguments as a JSON string", answer);
        };
        let parsed_args = baml.json.parse(encoded) catch_all (e) {
            _ => throw _invalid_response("tool call arguments are not valid JSON", answer),
        };
        let args: map<string, json> = parsed_args else {
            throw _invalid_response("expected tool call arguments to encode an object", answer);
        };
        let id = match (call.get("id")) {
            let s: string => s,
            _ => "",
        };
        content.push(ai.content.ToolUse {
            id: if (id == "") {
                `antigravity_call_${turn_index}_${i}`
            } else {
                id
            },
            name: name,
            args: baml.json.to<map<string, unknown>>(args),
        });
    }
    content
}

function _preview(text: string) -> string {
    if (text.length() > 120) {
        `${text.slice(0, 120)}...`
    } else {
        text
    }
}

class RunState {
    model: string?,
    result: map<string, json>?,
    invalid_line: string?,
}

function _fold_event(state: RunState, raw: json) -> void {
    match (baml.json.path_or<string>(raw, ".event", "")) {
        "init" => {
            let model = baml.json.path_or<json>(raw, ".init.model", null);
            let event_model = match (model) {
                let name: string => name,
                _ => "",
            };
            if (event_model != "") {
                state.model = event_model;
            }
            log.info(
                `antigravity event: init model=${if (event_model == "") { "?" } else { event_model }}`,
            );
        },
        "step_update" => {
            let step = baml.json.path_or<string>(raw, ".step_update.step_type", "?");
            let status = baml.json.path_or<string>(raw, ".step_update.state", "?");
            if (status == "DONE") {
                let delta = baml.json
                    .path_or<string>(raw, ".step_update.text_delta", "")
                    .trim();
                if (delta != "") {
                    log.info(`antigravity event: ${step} ${_preview(delta)}`);
                } else {
                    log.info(`antigravity event: ${step}`);
                }
            } else {
                log.debug(`antigravity event: step_update ${step} ${status}`);
            }
        },
        "result" => {
            if let result: map<string, json> = baml.json.path_or<json>(raw, ".result", null) {
                state.result = result;
                let status = baml.json.path_or<string>(result, ".status", "");
                let finished = baml.json.path_or<string>(result, ".finished_reason", "");
                if (status == "ERROR" || finished != "") {
                    let error = baml.json.path_or<string>(result, ".error", "");
                    log.warn(
                        `antigravity event: result status=${status} finished_reason=${finished} ${_preview(error)}`,
                    );
                }
            }
        },
        let kind => {
            if (kind != "") {
                log.debug(`antigravity event: ${kind}`);
            }
        },
    };
}

/// (internal) Drain stdout to EOF. Keep draining on malformed JSON so startup
/// banners do not hide a valid result and a terminal error or exit status can
/// still explain a failure.
function _read_events(p: baml.sys.Subprocess) -> RunState {
    let state = RunState {
        model: null,
        result: null,
        invalid_line: null,
    };
    for (let line in (p.stdout ?? baml.sys.panic("stdout is not piped")).lines()) {
        let trimmed = line.trim();
        if (trimmed.length() > 0) {
            let raw = baml.json.parse(trimmed) catch_all (e) {
                _ => {
                    state.invalid_line = state.invalid_line ?? trimmed;
                    null
                },
            };
            _fold_event(state, raw);
        }
    }
    state
}

/// (internal) Write the whole prompt to stdin, then close it so the CLI sees EOF.
function _write_prompt(p: baml.sys.Subprocess, message: string) -> string? {
    let stdin = p.stdin ?? baml.sys.panic("stdin is not piped");
    defer { stdin.close() }
    stdin.write(message);
    null
}

/// (internal) A turn that requests tools stops for them; any other completes.
function _stop_reason(content: ai.content.ModelBlock[]) -> ai.content.StopReason {
    for (let block in content) {
        match (block) {
            let call: ai.content.ToolUse => {
                return ai.content.StopReason.ToolUse;
            },
            _ => null,
        };
    }
    ai.content.StopReason.Complete
}

/// One model turn = one CLI run: assemble the prompt and schema, run the
/// process, and normalize its result.
function invoke(c: root.AntigravityClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    let prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    let structured = openai.internal.structured_output(input.output_type, "antigravity");
    let has_tools = !input.toolbox.is_empty();
    let schema = if (has_tools) {
        envelope_schema(structured.schema)
    } else {
        structured.schema
    };
    let transcript = ai.internal.transcript_text(input.journal);
    let suffix = if (has_tools) {
        transcript + tool_protocol(input.toolbox)
    } else {
        transcript
    };
    let message = stdin_message(prompt, suffix);
    let args = command_args(c, schema);

    log.info(
        `antigravity invoke: model=${c.model ?? "(configured)"} stdin_chars=${message.length()} baml_tools=${input.toolbox.list().length()}`,
    );
    let limit = baml.time.Duration.from_milliseconds(c.timeout_ms);
    let started = baml.time.Instant.now();
    let p = baml.sys.subprocess(
        c.executable,
        args = args,
        stdin = "pipe",
        stdout = "pipe",
        cwd = c.cwd,
        input = null,
    ) catch_all (e) {
        _ => {
            throw ai.errors.NetworkFailure {
                provider: "antigravity",
                detail: `the Antigravity CLI could not start: ${e.to_string()}`,
                status_code: null,
                raw_body: null,
            };
        },
    };
    defer {
        let _ = p.kill() catch_all (e) {
            _ => null,
        };
        let _ = p.close() catch_all (e) {
            _ => null,
        };
    }
    // The prompt goes on stdin while stdout drains: either pipe can exceed
    // its buffer. The same deadline covers both pipes and process exit.
    let (let state, let input_error, let exit) = baml.future.with_timeout(limit, () -> {
        let writer = spawn {
            _write_prompt(p, message) catch_all (e) {
                _ => e.to_string(),
            }
        };
        let state = _read_events(p);
        let input_error = (await writer) catch_all (e) {
            _ => "the stdin writer task did not complete cleanly",
        };
        let exit = p.wait(timeout = limit) catch_all (e) {
            let timeout: baml.errors.Timeout => throw timeout,
            _ => {
                throw ai.errors.NetworkFailure {
                    provider: "antigravity",
                    detail: `the Antigravity CLI did not terminate cleanly: ${e.to_string()}`,
                    status_code: null,
                    raw_body: null,
                };
            },
        };
        (state, input_error, exit)
    }) catch (e) {
        baml.errors.Timeout => {
            throw ai.errors.NetworkFailure {
                provider: "antigravity",
                detail: `the Antigravity CLI did not finish within ${c.timeout_ms}ms`,
                status_code: null,
                raw_body: null,
            };
        },
    };

    // Terminal failure signals take precedence over exit code: `agy` reports
    // `finished_reason: "print_timeout"` with exit 0 when `--print-timeout`
    // fires mid-turn, and reports `status: "ERROR"` / `finished_reason:
    // "error" | "interrupted"` alongside nonzero exit codes. A stale
    // `result.error` on a clean `SUCCESS` run is ignored.
    if let result: map<string, json> = state.result {
        let status = baml.json.path_or<string>(result, ".status", "");
        let finished = baml.json.path_or<string>(result, ".finished_reason", "");
        let error = baml.json.path_or<string>(result, ".error", "");
        if (finished == "print_timeout") {
            throw ai.errors.NetworkFailure {
                provider: "antigravity",
                detail: if (error == "") {
                    `the Antigravity CLI timed out before finishing within ${c.timeout_ms}ms`
                } else {
                    error
                },
                status_code: null,
                raw_body: baml.json.stringify(result),
            };
        }
        if (status == "ERROR" || finished != "") {
            let fallback = if (finished == "interrupted") {
                "the Antigravity CLI run was interrupted"
            } else {
                "the Antigravity CLI reported a failure"
            };
            throw ai.errors.ProviderError {
                provider: "antigravity",
                message: if (error == "") { fallback } else { error },
                error_type: if (finished == "") { "error" } else { finished },
                error_code: null,
                raw_body: baml.json.stringify(result),
                status_code: null,
            };
        }
    }
    if (!exit.ok()) {
        throw _reject(`the Antigravity CLI exited with code ${exit.exit_code}`);
    }
    if let error: string = input_error {
        throw ai.errors.NetworkFailure {
            provider: "antigravity",
            detail: "the Antigravity CLI could not receive the prompt: " + error,
            status_code: null,
            raw_body: null,
        };
    }
    let result: map<string, json> = state.result else {
        if let line: string = state.invalid_line {
            throw _invalid_response("the Antigravity CLI emitted an invalid JSON event", line);
        }
        throw _invalid_response(
            "the Antigravity CLI stream ended without a result event",
            null,
        );
    };
    let status = baml.json.path_or<string>(result, ".status", "");
    if (status != "SUCCESS") {
        throw _invalid_response(
            `the Antigravity CLI returned unexpected status "${status}"`,
            baml.json.stringify(result),
        );
    }

    let structured_value = result.get("structured_output");
    let answer = if (structured_value != null) {
        baml.json.stringify(structured_value)
    } else {
        let response: string = result.get("response") else {
            throw _invalid_response(
                "the Antigravity CLI result had no structured output or response text",
                baml.json.stringify(result),
            );
        };
        response
    };
    let input_tokens = baml.json.path_or<int?>(result, ".usage.input_tokens", null);
    let cached = baml.json.path_or<int?>(result, ".usage.cache_read_tokens", null);
    let usage = ai.events.Usage {
        input_tokens: input_tokens,
        output_tokens: baml.json.path_or<int?>(result, ".usage.output_tokens", null),
        cached_input_tokens: cached,
        reasoning_tokens: baml.json.path_or<int?>(result, ".usage.thinking_tokens", null),
        cache_write_input_tokens: null,
        uncached_input_tokens: ai.internal.uncached_input_tokens(input_tokens, cached),
    };
    log.info(
        `antigravity result: input_tokens=${input_tokens ?? 0} output_tokens=${usage.output_tokens ?? 0}`,
    );

    let content: ai.content.ModelBlock[] = if (has_tools) {
        envelope_content(answer, input.journal.entries().length())
    } else {
        [ai.content.Text { text: answer }]
    };
    let call = ai.events.ModelCall {
        resolved_model: ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        usage: null,
        timing: ai.events.Timing {
            start_time: started,
            duration: started.elapsed(),
            ttft: null,
        },
        http_request: null,
        http_response: null,
        sse_responses: null,
    };
    let turn = ai.internal.with_own_call(
        ai.ModelTurn {
            calls: [],
            child_turns: [],
            content: content,
            stop_reason: _stop_reason(content),
        },
        call,
        usage,
        c.model,
        state.model,
    );
    openai.internal.with_structured_output(turn, structured, "antigravity")
}
