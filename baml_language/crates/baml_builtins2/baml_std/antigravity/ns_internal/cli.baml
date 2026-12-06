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

/// (internal) Deadline passed to `agy --print-timeout`: monotonically shorter
/// than the outer `timeout_ms` watchdog (up to 2000ms grace, capped at 20%)
/// so the CLI can emit its `print_timeout` result and tear down its own tasks
/// before the hard kill fires.
function _print_timeout_ms(timeout_ms: int) -> int {
    let grace = timeout_ms / 5;
    let bounded = if (grace > 2000) { 2000 } else { grace };
    timeout_ms - bounded
}

/// (internal) The `agy` arguments for one run. `--disable-slash-commands` is
/// always passed so prompt text is treated as data, `--print-timeout` gives
/// the CLI a short grace window to exit cleanly before the outer watchdog,
/// `settings_path` is the path to the private `--settings` file when set,
/// `--json-schema` takes a private file path so large schemas never hit argv
/// limits, and the prompt never goes on argv.
function command_args(
    c: root.AntigravityClient,
    schema_path: string,
    settings_path: string?,
) -> string[] {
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
    if let path: string = settings_path {
        args.push("--settings");
        args.push(path);
    }
    args.push("--json-schema");
    args.push(schema_path);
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

function _parse_failed(raw_output: string) -> ai.errors.ParseFailed {
    ai.errors.ParseFailed {
        provider: "antigravity",
        raw_output: raw_output,
    }
}

/// (internal) Tool-call IDs already recorded in the journal, so a subsequent
/// turn that reuses an earlier ID cannot make journal replay ambiguous.
function _used_tool_ids(journal: ai.Journal) -> map<string, bool> {
    let used: map<string, bool> = {};
    for (let entry in journal.entries()) {
        match (entry) {
            let a: ai.events.AssistantMessage => {
                for (let block in a.content) {
                    match (block) {
                        let call: ai.content.ToolUse => {
                            let _ = used.set(call.id, true);
                            null
                        },
                        _ => null,
                    };
                }
            },
            _ => null,
        };
    }
    used
}

function _unique_call_id(
    candidate: string,
    turn_index: int,
    call_index: int,
    used: map<string, bool>,
) -> string {
    if (candidate != "" && !used.has(candidate)) {
        let _ = used.set(candidate, true);
        return candidate;
    }
    let base = `antigravity_call_${turn_index}_${call_index}`;
    if (!used.has(base)) {
        let _ = used.set(base, true);
        return base;
    }
    let suffix = 1;
    while (used.has(`${base}_${suffix}`)) {
        suffix = suffix + 1;
    }
    let id = `${base}_${suffix}`;
    let _ = used.set(id, true);
    id
}

/// (internal) The model's final answer as JSON text or its requested tool calls.
/// Malformed model output throws `ParseFailed` (matching `codex`) so default
/// retry policies do not re-launch a harness CLI that may have run tools.
/// Empty or colliding call IDs (within a batch or against `prior_ids`) are
/// replaced with unique host-generated IDs so journal replay stays unambiguous.
function envelope_content(
    answer: string,
    turn_index: int,
    prior_ids: map<string, bool>? = null,
) -> ai.content.ModelBlock[] {
    let parsed = baml.json.parse(answer) catch_all (e) {
        _ => throw _parse_failed(answer),
    };
    let envelope: map<string, json> = parsed else {
        throw _parse_failed(answer);
    };
    let outcome: map<string, json> = envelope.get("outcome") else {
        throw _parse_failed(answer);
    };
    if (envelope.length() != 1 || outcome.length() != 1) {
        throw _parse_failed(answer);
    }
    if (outcome.has("final")) {
        return [
            ai.content.Text {
                text: baml.json.stringify(outcome.get("final")),
            },
        ];
    }
    let calls: json[] = outcome.get("calls") else {
        throw _parse_failed(answer);
    };
    if (calls.length() == 0) {
        throw _parse_failed(answer);
    }
    let used: map<string, bool> = {};
    if let existing: map<string, bool> = prior_ids {
        for (let (let key, let value) in existing.entries()) {
            if (value) {
                let _ = used.set(key, true);
            }
        }
    }
    let content: ai.content.ModelBlock[] = [];
    for (let (let i, let raw_call) in calls.enumerate()) {
        let call: map<string, json> = raw_call else {
            throw _parse_failed(answer);
        };
        let name: string = call.get("name") else {
            throw _parse_failed(answer);
        };
        if (name == "") {
            throw _parse_failed(answer);
        }
        let encoded: string = call.get("arguments") else {
            throw _parse_failed(answer);
        };
        let parsed_args = baml.json.parse(encoded) catch_all (e) {
            _ => throw _parse_failed(encoded),
        };
        let args: map<string, json> = parsed_args else {
            throw _parse_failed(encoded);
        };
        let candidate = match (call.get("id")) {
            let s: string => s,
            _ => "",
        };
        content.push(ai.content.ToolUse {
            id: _unique_call_id(candidate, turn_index, i, used),
            name: name,
            args: baml.json.to<map<string, unknown>>(args),
        });
    }
    content
}

class RunState {
    model: string?,
    result: map<string, json>?,
    invalid_line: string?,
}

/// (internal) A completed step in an event's log line: its type, with a
/// preview of its text delta only when `content` is set.
function _step_summary(raw: json, content: bool) -> string {
    let step = baml.json.path_or<string>(raw, ".step_update.step_type", "?");
    if (content) {
        let delta = baml.json
            .path_or<string>(raw, ".step_update.text_delta", "")
            .trim();
        if (delta != "") {
            return `${step} ${ai.internal.preview(delta)}`;
        }
    }
    step
}

/// (internal) A failed result event's log line: status and finished_reason,
/// with a preview of the error text only when `content` is set.
function _result_error_summary(result: map<string, json>, content: bool) -> string {
    let status = baml.json.path_or<string>(result, ".status", "");
    let finished = baml.json.path_or<string>(result, ".finished_reason", "");
    let base = `result status=${status} finished_reason=${finished}`;
    if (content) {
        let error = baml.json.path_or<string>(result, ".error", "");
        if (error != "") {
            return `${base} ${ai.internal.preview(error)}`;
        }
    }
    base
}

function _is_failure_status(status: string) -> bool {
    status == "ERROR" || status == "INTERRUPTED" || status == "CANCELED"
}

function _fold_event(state: RunState, raw: json, content: bool) -> void {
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
                log.info(`antigravity event: ${_step_summary(raw, content)}`);
            } else {
                log.debug(`antigravity event: step_update ${step} ${status}`);
            }
        },
        "result" => {
            if let result: map<string, json> = baml.json.path_or<json>(raw, ".result", null) {
                state.result = result;
                let status = baml.json.path_or<string>(result, ".status", "");
                let finished = baml.json.path_or<string>(result, ".finished_reason", "");
                if (_is_failure_status(status) || finished != "") {
                    log.warn(
                        `antigravity event: ${_result_error_summary(result, content)}`,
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
/// still explain a failure. `content` lets the log show previews of step text,
/// errors, and skipped non-JSON lines.
function _read_events(p: baml.sys.Subprocess, content: bool) -> RunState {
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
                    if (content) {
                        log.debug(
                            `antigravity event: non_json ${ai.internal.preview(trimmed)}`,
                        );
                    } else {
                        log.debug("antigravity event: non_json");
                    }
                    null
                },
            };
            _fold_event(state, raw, content);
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
    let suffix = ai.internal.transcript(input.journal);
    if (has_tools) {
        suffix.push(tool_protocol(input.toolbox));
    }
    let message = stdin_message(ai.internal.harness_parts(prompt, suffix));

    if (c.timeout_ms <= 0) {
        throw _reject("timeout_ms must be positive");
    }
    // The schema and any ephemeral settings travel in private files inside a
    // per-run temp directory rather than on argv, avoiding argv size limits
    // and keeping settings off the process command line.
    let dir = ai.internal.make_input_dir("antigravity");
    defer { ai.internal.remove_input_dir(dir) }
    let schema_path = baml.path.join([dir, "output-schema.json"]);
    baml.fs.write(schema_path, baml.json.stringify(schema));
    let settings_path: string? = null;
    if (c.settings.length() > 0) {
        let path = baml.path.join([dir, "settings.json"]);
        baml.fs.write(path, baml.json.stringify(c.settings));
        settings_path = path;
    }
    let args = command_args(c, schema_path, settings_path);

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
    defer { ai.internal.reap(p) }
    // The prompt goes on stdin while stdout drains: either pipe can exceed
    // its buffer. The same deadline covers both pipes and process exit, and
    // surfaces as the original Timeout so retry policies treat it as retryable.
    let (let state, let input_error, let exit) = baml.future.with_timeout(limit, () -> {
        let writer = spawn {
            _write_prompt(p, message) catch_all (e) {
                _ => e.to_string(),
            }
        };
        let state = _read_events(p, c.capture_wire);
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
    });

    // Terminal failure signals take precedence over exit code: `agy` reports
    // `finished_reason: "print_timeout"` (with exit 0 or 3) when
    // `--print-timeout` fires mid-turn, and reports `status: "ERROR" |
    // "INTERRUPTED" | "CANCELED"` or `finished_reason: "error" | "interrupted"`
    // alongside nonzero exit codes. A stale `result.error` on a clean
    // `SUCCESS` run is ignored.
    if let result: map<string, json> = state.result {
        let status = baml.json.path_or<string>(result, ".status", "");
        let finished = baml.json.path_or<string>(result, ".finished_reason", "");
        let error = baml.json.path_or<string>(result, ".error", "");
        if (finished == "print_timeout") {
            throw baml.errors.Timeout {
                message: if (error == "") {
                    `the Antigravity CLI timed out before finishing within ${c.timeout_ms}ms`
                } else {
                    error
                },
                duration: limit,
                timeout_type: "timeout_ms",
            };
        }
        if (_is_failure_status(status) || finished != "") {
            let error_type = if (finished != "") {
                finished
            } else if (status == "INTERRUPTED") {
                "interrupted"
            } else if (status == "CANCELED") {
                "canceled"
            } else {
                "error"
            };
            let fallback = if (error_type == "interrupted") {
                "the Antigravity CLI run was interrupted"
            } else if (error_type == "canceled") {
                "the Antigravity CLI run was canceled"
            } else {
                "the Antigravity CLI reported a failure"
            };
            throw ai.errors.ProviderError {
                provider: "antigravity",
                message: if (error == "") { fallback } else { error },
                error_type: error_type,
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
        envelope_content(
            answer,
            input.journal.entries().length(),
            prior_ids = _used_tool_ids(input.journal),
        )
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
