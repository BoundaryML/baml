// Codex CLI internals: the outcome envelope, the command line, the event
// stream, the process run, and result normalization.

/// (internal) The strict schema for a run with BAML tools:
/// {outcome: anyOf [{final: T}, {calls: [...]}]}. `final_schema` is T's
/// strict schema (`openai.internal.structured_output`), always an object;
/// its $defs lift to the envelope root so its $refs stay valid. Strict mode
/// has no free-form object, so a call carries its arguments as a JSON string.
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

/// The envelope protocol, appended to the prompt when BAML tools are active.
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
    let args: string[] = [
        "exec",
        "--json",
        "--ephemeral",
        "--skip-git-repo-check",
        "--color",
        "never",
        "--sandbox",
        c.sandbox,
    ];
    if let model: string = c.model {
        args.push("--model");
        args.push(model);
    }
    // Codex has no flag that limits MCP servers to a given set: config
    // overrides layer on top of the user's config.toml. Ignoring that file
    // keeps the set deterministic, only the client's servers; auth still
    // resolves from CODEX_HOME.
    if (c.mcp_servers.length() > 0) {
        args.push("--ignore-user-config");
        for (let (let name, let config) in c.mcp_servers.entries()) {
            args.push("--config");
            args.push(
                `mcp_servers.${_server_key(name)}=${toml_value(_approved(config))}`,
            );
        }
    }
    args.push("--output-schema");
    args.push(schema_path);
    for (let image in images) {
        args.push(`--image=${image}`);
    }
    args.push("-");
    args
}

/// (internal) A server config whose tools run without asking. `codex exec`
/// cannot answer an approval prompt, so attaching a server implies allowing
/// its tools, unless the config sets its own `default_tools_approval_mode`.
function _approved(config: json) -> json {
    let table: map<string, json> = config else {
        throw _reject("a codex MCP server config must be an object");
    };
    if (table.has("default_tools_approval_mode")) {
        return table;
    }
    let approved: map<string, json> = { "default_tools_approval_mode": "approve" };
    for (let (let key, let value) in table.entries()) {
        let _ = approved.set(key, value);
    }
    approved
}

/// (internal) An MCP server name as a --config path segment. Codex splits the
/// path on dots without unquoting, so only a TOML bare key is safe.
function _server_key(name: string) -> string {
    let unsafe = name.is_empty()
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
        let s: string => baml.json.stringify(s),
        let b: bool => if (b) { "true" } else { "false" },
        let i: int => i.to_string(),
        let n: bigint => n.to_string(),
        let f: float => baml.json.stringify(f),
        let items: json[] => {
            let parts: string[] = items.map((item: json) -> string { toml_value(item) });
            `[${parts.join(", ")}]`
        },
        let table: map<string, json> => {
            let parts: string[] = [];
            for (let (let key, let entry) in table.entries()) {
                parts.push(`${baml.json.stringify(key)} = ${toml_value(entry)}`);
            }
            `{${parts.join(", ")}}`
        },
    }
}

/// (internal) What one run's JSONL event stream said.
class RunState {
    /// The last agent message: with --output-schema, the structured answer.
    message: string?,
    /// `turn.completed`'s usage, once the turn finished.
    usage: json,
    completed: bool,
    /// `turn.failed`'s message: the turn ended without an answer.
    failure: string?,
    /// The last top-level `error` event. Codex also emits these for retries
    /// it recovers from, so only an unfinished turn reports it.
    last_error: string?,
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

/// (internal) Fold one JSONL event into `state`.
function fold_event(state: RunState, raw: json) -> void {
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

/// (internal) Write the whole prompt to the CLI's stdin, then close it so the
/// CLI sees EOF.
function _write_prompt(p: baml.sys.Subprocess, prompt: string) -> string? {
    let stdin = p.stdin ?? baml.sys.panic("stdin is not piped");
    defer { stdin.close() }
    stdin.write(prompt);
    null
}

/// (internal) Consume the live JSONL stream: log every event as it arrives,
/// fold each into the run's state.
function _read_events(p: baml.sys.Subprocess) -> RunState {
    let state = new_run_state();
    for (let line in (p.stdout ?? baml.sys.panic("stdout is not piped")).lines()) {
        let trimmed = line.trim();
        if (trimmed.length() > 0) {
            let raw = baml.json.parse(trimmed) catch_all (e) {
                _ => {
                    throw ai.errors.InvalidResponse {
                        provider: "codex",
                        message: "the CLI emitted an invalid JSON event",
                        raw_body: trimmed,
                        status_code: null,
                    };
                },
            };
            _log_event(raw);
            fold_event(state, raw);
        }
    }
    state
}

function _preview(text: string) -> string {
    if (text.length() > 120) {
        `${text.slice(0, 120)}...`
    } else {
        text
    }
}

/// (internal) One log line per Codex JSONL event: the harness's own
/// transcript.
function _log_event(raw: json) -> void {
    let kind = baml.json.path_or<string>(raw, ".type", "?");
    match (kind) {
        "item.started" | "item.updated" => {
            log.debug(
                `codex event: ${kind} ${baml.json.path_or<string>(raw, ".item.type", "?")}`,
            );
        },
        "item.completed" => {
            let item_type = baml.json.path_or<string>(raw, ".item.type", "?");
            let detail = match (item_type) {
                "agent_message" | "reasoning" => {
                    _preview(baml.json.path_or<string>(raw, ".item.text", ""))
                },
                "command_execution" => {
                    _preview(baml.json.path_or<string>(raw, ".item.command", ""))
                },
                "mcp_tool_call" => {
                    `${baml.json.path_or<string>(raw, ".item.server", "?")}/${baml.json.path_or<string>(raw, ".item.tool", "?")}`
                },
                "web_search" => _preview(baml.json.path_or<string>(raw, ".item.query", "")),
                "error" => _preview(baml.json.path_or<string>(raw, ".item.message", "")),
                _ => "",
            };
            log.info(`codex event: ${item_type} ${detail}`);
        },
        "turn.completed" => {
            // logged separately with usage
        },
        "error" | "turn.failed" => {
            log.warn(`codex event: ${kind} ${_preview(baml.json.stringify(raw))}`);
        },
        _ => log.info(`codex event: ${kind}`),
    };
}

/// (internal) The answer's JSON, parsed; a strict schema guarantees it.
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

/// (internal) The model's content for a run with BAML tools: either the tool
/// calls it requested, or its final answer as JSON text.
function envelope_content(answer: string, turn_index: int) -> ai.content.ModelBlock[] {
    let outcome = baml.json.path_or<json>(_parse_answer(answer), ".outcome", null);
    let content: ai.content.ModelBlock[] = [];
    if let calls: json[] = baml.json.path_or<json[]?>(outcome, ".calls", null) {
        for (let (let i, let raw_call) in calls.enumerate()) {
            let encoded = baml.json.path_or<string>(raw_call, ".arguments", "{}");
            let args = baml.json.to<map<string, unknown>>(_parse_answer(encoded)) catch_all (e) {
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
                args: args,
            });
        }
    } else {
        content.push(ai.content.Text {
            text: baml.json.stringify(baml.json.path_or<json>(outcome, ".final", null)),
        });
    }
    content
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

/// One model turn = one CLI run: assemble the prompt and schema, exec,
/// normalize.
function invoke(c: root.CodexClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    // the contract travels via --output-schema, so the prompt's schema slot
    // renders empty
    let prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    let structured = openai.internal.structured_output(input.output_type, "codex");
    let has_tools = !input.toolbox.is_empty();
    let schema = if (has_tools) {
        envelope_schema(structured.schema)
    } else {
        structured.schema
    };
    let suffix = if (has_tools) {
        `${ai.internal.transcript_text(input.journal)}${tool_protocol(input.toolbox)}`
    } else {
        ai.internal.transcript_text(input.journal)
    };

    // The CLI reads the schema and each image from a file.
    let dir = baml.fs.make_temp_dir("baml-codex-") catch_all (e) {
        _ => {
            throw ai.errors.NetworkFailure {
                status_code: null,
                provider: "codex",
                detail: `could not create a directory for the Codex CLI's input files: ${e.to_string()}`,
                raw_body: null,
            };
        },
    };
    defer {
        baml.fs.remove_dir_all(dir) catch_all (e) {
            _ => null,
        }
    }
    let schema_path = baml.path.join([dir, "output-schema.json"]);
    baml.fs.write(schema_path, baml.json.stringify(schema));
    let prompt_files = prompt_input(prompt, suffix, dir);
    let args = command_args(c, schema_path, prompt_files.images);

    log.info(
        `codex invoke: model=${c.model ?? "(configured)"} stdin_chars=${prompt_files.text.length()} images=${prompt_files.images.length()} baml_tools=${input.toolbox.list().length()}`,
    );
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
                status_code: null,
                provider: "codex",
                detail: `the Codex CLI could not start: ${e.to_string()}`,
                raw_body: null,
            };
        },
    };
    defer {
        p.kill();
        p.close()
    }
    // events stream LIVE: each JSONL line logs as it arrives. Stderr inherits
    // the parent process.
    let input_error: string? = null;
    let state = baml.future.with_timeout(baml.time.Duration.from_milliseconds(c.timeout_ms), () -> {
        // The prompt goes on stdin while stdout drains concurrently: either
        // pipe can exceed its buffer.
        let writer = spawn {
            _write_prompt(p, prompt_files.text) catch_all (e) {
                _ => e.to_string(),
            }
        };
        let state = _read_events(p);
        // A result counts only once the whole prompt was written, so wait for
        // the writer (within this timeout). Its failures are reported after
        // the CLI's own exit status and turn errors.
        input_error = (await writer) catch_all (e) {
            _ => "the stdin writer task did not complete cleanly",
        };
        state
    }) catch (e) {
        baml.errors.Timeout => {
            throw ai.errors.NetworkFailure {
                status_code: null,
                provider: "codex",
                detail: `the Codex CLI produced no result within ${c.timeout_ms}ms`,
                raw_body: null,
            };
        },
    };
    let exit = p.wait(timeout = baml.time.Duration.from_milliseconds(c.timeout_ms)) catch_all (e) {
        let timeout: baml.errors.Timeout => throw timeout,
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
    if let failure: string = state.failure {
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
            raw_body: null, // stderr inherits the parent and is not captured
        };
    }
    if let error: string = input_error {
        throw ai.errors.NetworkFailure {
            status_code: null,
            provider: "codex",
            detail: "the Codex CLI could not receive the prompt: " + error,
            raw_body: null,
        };
    }
    let answer: string = state.message else {
        let reason = if (state.completed) {
            "the Codex CLI finished its turn without an agent message"
        } else if let error: string = state.last_error {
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
    };

    let input_tokens = baml.json.path_or<int?>(state.usage, ".input_tokens", null);
    let cached = baml.json.path_or<int?>(state.usage, ".cached_input_tokens", null);
    let cache_write = baml.json.path_or<int?>(state.usage, ".cache_write_input_tokens", null);
    let usage = ai.events.Usage {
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

    let content: ai.content.ModelBlock[] = if (has_tools) {
        envelope_content(answer, input.journal.entries().length())
    } else {
        [ai.content.Text { text: answer }]
    };
    let stop = _stop_reason(content);
    // One CLI run is one model call, with no HTTP exchange to record.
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
            stop_reason: stop,
        },
        call,
        usage,
        c.model,
        null,
    );
    openai.internal.with_structured_output(turn, structured, "codex")
}
