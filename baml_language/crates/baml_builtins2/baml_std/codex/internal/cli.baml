/// (internal) The strict schema for a run with BAML tools:
/// {outcome: anyOf [{final: T}, {calls: [...]}]}. `final_schema` is T's
/// strict schema (`openai.internal.structured_output`), always an object;
/// its $defs lift to the envelope root so its $refs stay valid. Strict mode
/// has no free-form object, so a call carries its arguments as a JSON string.
function envelope_schema(own final_schema: json) -> json {
    own final_root: map<string, json> = final_schema else {
        throw _reject("the structured output schema is not an object");
    };
    own final_body: map<string, json> = {};
    own definitions: json = null;
    for (own (key, value) in final_root.entries()) {
        if (key == "$defs") {
            definitions = value;
        } else {
            own _ = final_body.set(key, own value);
        }
    }
    own call: json = {
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "name": { "type": "string" },
            "arguments": { "type": "string" },
        },
        "required": ["id", "name", "arguments"],
        "additionalProperties": false,
    };
    own final_arm: json = {
        "type": "object",
        "properties": { "final": own final_body },
        "required": ["final"],
        "additionalProperties": false,
    };
    own calls_arm: json = {
        "type": "object",
        "properties": { "calls": { "type": "array", "items": own call } },
        "required": ["calls"],
        "additionalProperties": false,
    };
    own envelope: map<string, json> = {
        "type": "object",
        "properties": { "outcome": { "anyOf": [own final_arm, own calls_arm] } },
        "required": ["outcome"],
        "additionalProperties": false,
    };
    if (definitions != null) {
        own _ = envelope.set("$defs", own definitions);
    }
    envelope
}

function tool_protocol(tb: ai.tools.Toolbox) -> string {
    ai.internal.tool_protocol(
        tb,
        `{"final": <the final result>}`,
        `{"calls": [{"id": "<unique id>", "name": "<exact tool name>", "arguments": "<the arguments object, JSON-encoded as a string>"}]}`,
    )
}

/// (internal) The `codex exec` arguments for one run. The prompt arrives on
/// stdin (the trailing `-`). The equals form of --image keeps that variadic
/// option from swallowing the `-`.
function command_args(c: root.CodexClient, schema_path: string, images: string[]) -> string[] {
    own args: string[] = [
        "exec",
        "--json",
        "--ephemeral",
        "--skip-git-repo-check",
        "--color",
        "never",
        "--sandbox",
        c.sandbox,
    ];
    if own model: string = c.model {
        args.push("--model");
        args.push(model);
    }
    // Codex has no flag that limits MCP servers to a given set: config
    // overrides layer on top of the user's config.toml. Ignoring that file
    // keeps the set deterministic, only the client's servers; auth still
    // resolves from CODEX_HOME.
    if (!c.user_config) {
        args.push("--ignore-user-config");
    }
    for (own (name, config) in c.mcp_servers.entries()) {
        args.push("--config");
        args.push(
            `mcp_servers.${_server_key(name)}=${toml_value(_approved(own config))}`,
        );
    }
    args.push("--output-schema");
    args.push(schema_path);
    for (borrow image in images) {
        args.push(`--image=${image}`);
    }
    args.push("-");
    args
}

/// (internal) A server config whose tools run without asking. `codex exec`
/// cannot answer an approval prompt, so attaching a server implies allowing
/// its tools, unless the config sets its own `default_tools_approval_mode`.
function _approved(own config: json) -> json {
    own table: map<string, json> = config else {
        throw _reject("a codex MCP server config must be an object");
    };
    if (table.has("default_tools_approval_mode")) {
        return table;
    }
    own approved: map<string, json> = { "default_tools_approval_mode": "approve" };
    for (own (key, value) in table.entries()) {
        own _ = approved.set(key, own value);
    }
    approved
}

/// (internal) An MCP server name as a --config path segment. Codex splits the
/// path on dots without unquoting, so only a TOML bare key is safe.
function _server_key(name: string) -> string {
    own unsafe = name.is_empty()
        || name.chars().some((ch: string) -> bool {
            !(ch.is_ascii_alphanumeric() || ch == "_" || ch == "-")
        });
    if (unsafe) {
        throw _reject(
            `codex MCP server name "${name}" must contain only ASCII letters, digits, "_" and "-"`,
        );
    }
    name
}

/// (internal) `value` as a TOML inline value, the form a --config override
/// takes. JSON string escapes are all valid TOML basic-string escapes, so
/// strings and keys reuse the JSON encoding. TOML has no null.
function toml_value(value: json) -> string {
    match (value) {
        null => throw _reject("codex MCP server config cannot hold null: TOML has no null"),
        borrow s: string => baml.json.stringify(s),
        borrow b: bool => if (b) { "true" } else { "false" },
        borrow i: int => i.to_string(),
        borrow n: bigint => n.to_string(),
        borrow f: float => baml.json.stringify(f),
        borrow items: json[] => {
            own parts: string[] = items.map((item: json) -> string { toml_value(item) });
            `[${parts.join(", ")}]`
        },
        borrow table: map<string, json> => {
            own parts: string[] = [];
            for (own (key, entry) in table.entries()) {
                parts.push(`${baml.json.stringify(key)} = ${toml_value(entry)}`);
            }
            `{${parts.join(", ")}}`
        },
    }
}

class RunState {
    mut message: string?,
    mut usage: json,
    mut completed: bool,
    mut failure: string?,
    /// The last top-level `error` event. Codex also emits these for retries
    /// it recovers from, so only an unfinished turn reports it.
    mut last_error: string?,
}

function new_run_state() -> RunState {
    RunState {
        message: null,
        usage: null,
        completed: false,
        failure: null,
        last_error: null,
    }
}

function fold_event(mut state: RunState, raw: json) -> void {
    match (baml.json.path_or<string>(raw, ".type", "")) {
        "item.completed" => {
            if (baml.json.path_or<string>(raw, ".item.type", "") == "agent_message") {
                state.message = baml.json.path_or<string>(raw, ".item.text", "");
            }
        },
        "turn.completed" => {
            state.completed = true;
            state.usage = baml.json.path_or<json>(raw, ".usage", null);
        },
        "turn.failed" => {
            state.failure = baml.json
                .path_or<string>(raw, ".error.message", "the turn failed without a message");
        },
        "error" => {
            state.last_error = baml.json.path_or<string>(raw, ".message", "unknown error");
        },
        _ => null,
    };
}

function _write_prompt(p: baml.sys.Subprocess, prompt: string) -> string? {
    borrow stdin = p.stdin ?? baml.sys.panic("stdin is not piped");
    defer { stdin.close() }
    stdin.write(prompt);
    null
}

function _read_events(p: baml.sys.Subprocess, content: bool) -> RunState {
    own state = new_run_state();
    for (own line in (p.stdout ?? baml.sys.panic("stdout is not piped")).lines()) {
        own trimmed = line.trim();
        if (trimmed.length() > 0) {
            own raw = baml.json.parse(trimmed) catch_all (e) {
                _ => {
                    throw ai.errors.InvalidResponse {
                        provider: "codex",
                        message: "the CLI emitted an invalid JSON event",
                        raw_body: trimmed,
                        status_code: null,
                    };
                },
            };
            _log_event(raw, content);
            fold_event(mut state, raw);
        }
    }
    state
}

function _log_event(raw: json, content: bool) -> void {
    own kind = baml.json.path_or<string>(raw, ".type", "?");
    match (kind) {
        "item.started" | "item.updated" => {
            log.debug(
                `codex event: ${kind} ${baml.json.path_or<string>(raw, ".item.type", "?")}`,
            );
        },
        "item.completed" => log.info(`codex event: ${_item_summary(raw, content)}`),
        "turn.completed" => {},
        "error" | "turn.failed" => {
            if (content) {
                log.warn(
                    `codex event: ${kind} ${ai.internal.preview(baml.json.stringify(raw))}`,
                );
            } else {
                log.warn(`codex event: ${kind}`);
            }
        },
        _ => log.info(`codex event: ${kind}`),
    };
}

function _item_summary(raw: json, content: bool) -> string {
    own item_type = baml.json.path_or<string>(raw, ".item.type", "?");
    own field = match (item_type) {
        "agent_message" | "reasoning" => ".item.text",
        "command_execution" => ".item.command",
        "web_search" => ".item.query",
        "error" => ".item.message",
        "mcp_tool_call" => {
            return `${item_type} ${baml.json.path_or<string>(raw, ".item.server", "?")}/${baml.json.path_or<string>(raw, ".item.tool", "?")}`;
        },
        _ => {
            return item_type;
        },
    };
    if (content) {
        `${item_type} ${ai.internal.preview(baml.json.path_or<string>(raw, field, ""))}`
    } else {
        item_type
    }
}

function _parse_answer(text: string) -> json {
    baml.json.parse(text) catch_all (e) {
        _ => {
            throw ai.errors.ParseFailed {
                provider: "codex",
                raw_output: text,
            };
        },
    }
}

function envelope_content(answer: string, turn_index: int) -> ai.content.ModelBlock[] {
    own outcome = baml.json.path_or<json>(_parse_answer(answer), ".outcome", null);
    own content: ai.content.ModelBlock[] = [];
    if own calls: json[] = baml.json.path_or<json[]?>(outcome, ".calls", null) {
        for (own (i, raw_call) in calls.enumerate()) {
            own encoded = baml.json.path_or<string>(raw_call, ".arguments", "{}");
            own args = baml.json.to<map<string, unknown>>(_parse_answer(encoded)) catch_all (e) {
                _ => {
                    throw ai.errors.ParseFailed {
                        provider: "codex",
                        raw_output: encoded,
                    };
                },
            };
            content.push(ai.content.ToolUse {
                id: baml.json.path_or<string>(raw_call, ".id", `codex_call_${turn_index}_${i}`),
                name: baml.json.path_or<string>(raw_call, ".name", ""),
                args: own args,
            });
        }
    } else {
        content.push(ai.content.Text {
            text: baml.json.stringify(baml.json.path_or<json>(outcome, ".final", null)),
        });
    }
    content
}

function _stop_reason(content: ai.content.ModelBlock[]) -> ai.content.StopReason {
    for (borrow block in content) {
        match (block) {
            borrow call: ai.content.ToolUse => {
                return ai.content.StopReason.ToolUse;
            },
            _ => null,
        };
    }
    ai.content.StopReason.Complete
}

function invoke(c: root.CodexClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    own prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    own structured = openai.internal.structured_output(input.output_type, "codex");
    own has_tools = !input.toolbox.is_empty();
    own schema_json = if (has_tools) {
        baml.json.stringify(envelope_schema(structured.schema.clone()))
    } else {
        baml.json.stringify(structured.schema)
    };
    own suffix = ai.internal.transcript(input.journal);
    if (has_tools) {
        suffix.push(tool_protocol(input.toolbox));
    }

    own dir = ai.internal.make_input_dir("codex");
    defer { ai.internal.remove_input_dir(dir) }
    own schema_path = baml.path.join([dir, "output-schema.json"]);
    baml.fs.write(schema_path, schema_json);
    own prompt_files = prompt_input(ai.internal.harness_parts(prompt, suffix), dir);
    own args = command_args(c, schema_path, prompt_files.images);

    log.info(
        `codex invoke: model=${c.model ?? "(default)"} stdin_chars=${prompt_files.text.length()} images=${prompt_files.images.length()} baml_tools=${input.toolbox.list().length()}`,
    );
    own started = baml.time.Instant.now();
    own p = baml.sys.subprocess(
        c.executable,
        args = args,
        stdin = "pipe",
        stdout = "pipe",
        cwd = c.cwd,
        input = null,
    ) catch_all (e) {
        _ => {
            throw ai.errors.NetworkFailure {
                status_code: null,
                provider: "codex",
                detail: `the Codex CLI could not start: ${e.to_string()}`,
                raw_body: null,
            };
        },
    };
    defer { ai.internal.reap(p) }
    own (state, input_error) = baml.future.with_timeout(
        baml.time.Duration.from_milliseconds(c.timeout_ms),
        () -> {
            scope {
                // The prompt goes on stdin while stdout drains concurrently: either
                // pipe can exceed its buffer.
                own writer = spawn {
                    _write_prompt(p, prompt_files.text) catch_all (e) {
                        _ => e.to_string(),
                    }
                };
                own state = _read_events(p, c.capture_wire);
                // A result counts only once the whole prompt was written, so wait for
                // the writer (within this timeout). Its failures are reported after
                // the CLI's own exit status and turn errors.
                own write_error: string? = (await writer) catch_all (e) {
                    _ => "the stdin writer task did not complete cleanly",
                };
                (state, write_error)
            }
        },
    );
    own exit = p.wait(timeout = baml.time.Duration.from_milliseconds(c.timeout_ms)) catch_all (e) {
        own timeout: baml.errors.Timeout => throw timeout,
        _ => {
            throw ai.errors.NetworkFailure {
                status_code: null,
                provider: "codex",
                detail: `the Codex CLI did not terminate cleanly: ${e.to_string()}`,
                raw_body: null,
            };
        },
    };
    // A failed turn also exits nonzero; its message says more than the code.
    if own failure: string = state.failure {
        throw ai.errors.ProviderError {
            provider: "codex",
            message: failure,
            error_type: "turn.failed",
            error_code: null,
            raw_body: failure,
            status_code: null,
        };
    }
    if (!exit.ok()) {
        throw ai.errors.InvalidRequest {
            provider: "codex",
            status_code: null,
            detail: `the Codex CLI exited with code ${exit.exit_code}`,
            raw_body: null,
        };
    }
    if own error: string = input_error {
        throw ai.errors.NetworkFailure {
            status_code: null,
            provider: "codex",
            detail: "the Codex CLI could not receive the prompt: " + error,
            raw_body: null,
        };
    }
    // Only turn.completed confirms the answer: a stream can carry a message
    // and then fail before the turn ends.
    if (!state.completed) {
        own reason = if own error: string = state.last_error {
            `the Codex CLI stream ended before its turn completed: ${error}`
        } else {
            "the Codex CLI stream ended before its turn completed"
        };
        throw ai.errors.InvalidResponse {
            provider: "codex",
            message: reason,
            raw_body: null,
            status_code: null,
        };
    }
    own answer: string = state.message else {
        throw ai.errors.InvalidResponse {
            provider: "codex",
            message: "the Codex CLI finished its turn without an agent message",
            raw_body: null,
            status_code: null,
        };
    };

    own input_tokens = baml.json.path_or<int?>(state.usage, ".input_tokens", null);
    own cached = baml.json.path_or<int?>(state.usage, ".cached_input_tokens", null);
    own cache_write = baml.json.path_or<int?>(state.usage, ".cache_write_input_tokens", null);
    own usage = ai.events.Usage {
        input_tokens: input_tokens,
        output_tokens: baml.json.path_or<int?>(state.usage, ".output_tokens", null),
        cached_input_tokens: cached,
        reasoning_tokens: baml.json.path_or<int?>(state.usage, ".reasoning_output_tokens", null),
        cache_write_input_tokens: cache_write,
        uncached_input_tokens: ai.internal
            .uncached_input_tokens(input_tokens, cached, cache_write = cache_write),
    };
    log.info(
        `codex result: input_tokens=${input_tokens ?? 0} output_tokens=${usage.output_tokens ?? 0}`,
    );

    own content: ai.content.ModelBlock[] = if (has_tools) {
        envelope_content(answer, input.journal.entries().length())
    } else {
        [ai.content.Text { text: answer }]
    };
    own stop = _stop_reason(content);
    own elapsed = started.elapsed();
    own call = ai.events.ModelCall {
        resolved_model: ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        usage: null,
        timing: ai.events.Timing {
            start_time: own started,
            duration: own elapsed,
            ttft: null,
        },
        http_request: null,
        http_response: null,
        sse_responses: null,
    };
    own turn = ai.internal.with_own_call(
        own ai.ModelTurn {
            calls: [],
            child_turns: [],
            content: own content,
            stop_reason: stop,
        },
        own call,
        own usage,
        c.model,
        null,
    );
    openai.internal.with_structured_output(own turn, structured, "codex")
}
