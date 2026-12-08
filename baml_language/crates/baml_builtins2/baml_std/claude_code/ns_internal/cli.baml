// Claude Code CLI internals: prompt assembly, the outcome envelope, the
// process run, and result normalization.

/// The journal as labeled text. Claude Code's -p mode takes one prompt, so
/// the conversation folds into it; the CLI's own session state is unused.
function transcript_text(j: ai.Journal) -> string {
    let lines: string[] = [];
    for (let e in j.entries()) {
        match (e) {
            // The CLI takes text only: `text()` renders a media block as a
            // readable `[image]`-style placeholder.
            let u: ai.events.UserMessage => {
                lines.push(`user: ${u.text()}`);
            },
            let a: ai.events.AssistantMessage => {
                for (let b in a.content) {
                    match (b) {
                        let t: ai.content.Text => {
                            lines.push(`assistant: ${t.text}`);
                        },
                        let c: ai.content.ToolUse => {
                            let call = baml.json.stringify({
                                "id": c.id,
                                "name": c.name,
                                "args": baml.json.from(c.args),
                            });
                            lines.push(`assistant tool_call: ${call}`);
                        },
                        _ => { null },
                    };
                }
            },
            let done: ai.events.ToolCompleted => {
                lines.push(`tool result id=${done.id} is_error=false: ${done.text()}`);
            },
            let failed: ai.events.ToolFailed => {
                lines.push(
                    `tool result id=${failed.id} is_error=true: ${failed.message}`,
                );
            },
            _ => { null },
        };
    }
    if (lines.length() == 0) {
        ""
    } else {
        `\n\nConversation so far:\n${lines.join("\n")}`
    }
}

/// The --json-schema contract: {outcome: T}, or {outcome: anyOf [T, calls]}
/// when BAML tools are active so one CLI run can return either the final
/// result or tool calls. The CLI hands this schema to the API as a tool input
/// schema, whose root must be an object, so T always rides the envelope even
/// when it is a scalar, list, or union. T's $defs lift to the envelope root so
/// its $refs stay valid.
function envelope_schema(output_type: reflect.Type, with_calls: bool) -> map<string, unknown> {
    // The runner parses the answer with SAP, which reads aliased names.
    let final_root = baml.json.to<map<string, unknown>>(
        baml.json.schema(output_type, naming = baml.json.Naming.Aliased),
    );
    let definitions = final_root.delete("$defs");
    let outcome = if (with_calls) {
        let any_of: map<string, unknown> = {};
        let _ = any_of.set("anyOf", [
            baml.json.from(final_root),
            baml.json.from(_calls_schema()),
        ]);
        any_of
    } else {
        final_root
    };
    let props: map<string, unknown> = {};
    let _ = props.set("outcome", outcome);
    let envelope: map<string, unknown> = {};
    let _ = envelope.set("type", "object");
    let _ = envelope.set("properties", props);
    let _ = envelope.set("required", ["outcome"]);
    let _ = envelope.set("additionalProperties", false);
    if (definitions != null) {
        let _ = envelope.set("$defs", definitions);
    }
    envelope
}

/// {calls: [{id, name, args}]}: the tool-request arm of the envelope.
function _calls_schema() -> map<string, unknown> {
    let call_props: map<string, unknown> = {};
    let _ = call_props.set("id", _type_schema("string"));
    let _ = call_props.set("name", _type_schema("string"));
    let _ = call_props.set("args", _type_schema("object"));
    let call_item: map<string, unknown> = {};
    let _ = call_item.set("type", "object");
    let _ = call_item.set("properties", call_props);
    let _ = call_item.set("required", ["id", "name", "args"]);
    let _ = call_item.set("additionalProperties", false);
    let calls_array: map<string, unknown> = {};
    let _ = calls_array.set("type", "array");
    let _ = calls_array.set("items", call_item);
    let calls_props: map<string, unknown> = {};
    let _ = calls_props.set("calls", calls_array);
    let calls_schema: map<string, unknown> = {};
    let _ = calls_schema.set("type", "object");
    let _ = calls_schema.set("properties", calls_props);
    let _ = calls_schema.set("required", ["calls"]);
    let _ = calls_schema.set("additionalProperties", false);
    calls_schema
}

function _type_schema(t: string) -> map<string, unknown> {
    let m: map<string, unknown> = {};
    let _ = m.set("type", t);
    m
}

/// The envelope protocol, appended to the prompt when BAML tools are active.
/// The guidance about never repeating a successful call is load-bearing:
/// each invoke is a fresh CLI process, and the conversation text is the only
/// memory it has.
function tool_protocol(tb: ai.tools.Toolbox) -> string {
    let catalog: json[] = [];
    for (let t in tb.list()) {
        catalog.push({
            "name": t.name,
            "description": t.description,
            "parameters": baml.json.from(t.input_schema),
        });
    }
    `
        \n\nThe output contract is one object with an outcome field. Set outcome
        to either the final result or a tool request. The tools in the catalog
        below are NOT installed in your environment — never attempt to invoke
        them directly; any such attempt fails. The ONLY way to run one is to
        finish your reply with outcome set to
        {"calls": [{"id": "<unique id>", "name": "<exact tool name>", "args": {...}}]};
        the caller executes the calls and re-invokes you with their results in
        the conversation. If the Conversation so far section shows no tool
        results yet, your outcome MUST be a calls request — never invent data a
        tool can provide. After tool results appear in the conversation, use
        them; the Conversation so far section is authoritative. A tool result
        with is_error=false means that call already ran — never repeat the same
        successful tool call. Request only tools that are still necessary, or
        return the final result.

        Application tool catalog (request via outcome.calls only):
        ${baml.json.stringify(catalog)}
    `
}

/// (internal) Write the whole prompt to the CLI's stdin, then close it so the
/// CLI sees EOF.
function _write_prompt(p: baml.sys.Subprocess, prompt: string) -> string? {
    let stdin = p.stdin ?? baml.sys.panic("stdin is not piped");
    defer { stdin.close() }
    stdin.write(prompt);
    null
}

/// (internal) Consume the live JSONL stream: log every event as it arrives, return the
/// terminal result event.
function _read_result(p: baml.sys.Subprocess) -> json {
    let result: json = null;
    let raw_lines: string[] = [];
    for (let line in (p.stdout ?? baml.sys.panic("stdout is not piped")).lines()) {
        raw_lines.push(line);
        let trimmed = line.trim();
        if (trimmed.length() > 0) {
            let raw = baml.json.parse(trimmed) catch_all (e) {
                _ => {
                    throw ai.errors.InvalidResponse {
                        provider: "claude-code",
                        message: "the CLI emitted an invalid JSON event",
                        raw_body: trimmed,
                        status_code: null,
                    };
                },
            };
            _log_cc_event(raw);
            if (baml.json.path_or<string>(raw, ".type", "") == "result") {
                result = raw;
            }
        } else {
            null
        };
    }
    if (result == null) {
        throw ai.errors.InvalidResponse {
            provider: "claude-code",
            message: "the Claude Code CLI stream ended without a result event",
            raw_body: raw_lines.join("\n"),
            status_code: null,
        };
    }
    result
}

function _preview(text: string) -> string {
    if (text.length() > 120) {
        `${text.slice(0, 120)}...`
    } else {
        text
    }
}

/// (internal) One log line per Claude Code JSONL event: the harness's own transcript.
function _log_cc_event(raw: json) -> void {
    let kind = baml.json.path_or<string>(raw, ".type", "?");
    match (kind) {
        "system" => {
            let subtype = baml.json.path_or<string>(raw, ".subtype", "?");
            if (subtype == "thinking_tokens") {
                // a progress counter, never content — the thinking text arrives
                // later inside the assistant message's thinking block
                let estimated = baml.json.path_or<int>(raw, ".estimated_tokens", 0);
                log.debug(`cc event: thinking ~${estimated} tokens`);
            } else {
                let model = baml.json.path_or<string>(raw, ".model", "?");
                log.info(`cc event: system/${subtype} model=${model}`);
            };
        },
        "assistant" | "user" => {
            let parts: string[] = [];
            let blocks = baml.json.path_or<json[]>(raw, ".message.content", []);
            for (let b in blocks) {
                let bt = baml.json.path_or<string>(b, ".type", "?");
                match (bt) {
                    "text" => {
                        parts.push(
                            `text: ${_preview(baml.json.path_or<string>(b, ".text", ""))}`,
                        )
                    },
                    "thinking" => {
                        parts.push(
                            `thinking: ${_preview(baml.json.path_or<string>(b, ".thinking", ""))}`,
                        )
                    },
                    "tool_use" => {
                        parts.push(`tool_use: ${baml.json.path_or<string>(b, ".name", "?")}`)
                    },
                    "tool_result" => parts.push("tool_result"),
                    _ => parts.push(bt),
                };
            }
            log.info(`cc event: ${kind} [${parts.join(" | ")}]`);
        },
        "result" => {
            // logged separately with cost and session
        },
        _ => log.info(`cc event: ${kind}`),
    };
}

/// The client's mcp_servers as one --mcp-config JSON string, or null when no
/// server is attached. The map is read here, at render time, so a server
/// added between turns rides the next turn's process.
function mcp_config_json(c: root.ClaudeCodeClient) -> string? {
    if (c.mcp_servers.length() == 0) {
        null
    } else {
        let wrapper: map<string, unknown> = {};
        let _ = wrapper.set("mcpServers", c.mcp_servers);
        baml.json.stringify(wrapper)
    }
}

/// One mcp__<name> entry per attached server: the --allowedTools value that
/// permits every tool the server provides.
function allowed_mcp_tools(c: root.ClaudeCodeClient) -> string {
    c.mcp_servers
        .keys()
        .map((n: string) -> { `mcp__${n}` })
        .collect()
        .join(",")
}

/// One model turn = one CLI run: assemble the prompt, exec, normalize.
function invoke(c: root.ClaudeCodeClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    // the contract travels via --json-schema, so the prompt's schema slot
    // renders empty
    // The CLI accepts one prompt rather than a chat-message array. Keep the
    // structural prompt until this transport boundary; `stdin_message` sends
    // its readable role-headed projection as content blocks, media included.
    let prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    let has_tools = !input.toolbox.is_empty();
    let schema = envelope_schema(input.output_type, has_tools);
    let suffix = if (has_tools) {
        `${transcript_text(input.journal)}${tool_protocol(input.toolbox)}`
    } else {
        transcript_text(input.journal)
    };
    let message = stdin_message(prompt, suffix);

    log.info(
        `claude-code invoke: model=${c.model} stdin_chars=${message.length()} baml_tools=${input.toolbox.list().length()}`,
    );
    let args: string[] = [];
    args.push("-p");
    // stream-json input requires stream-json output, which -p in turn only
    // emits with --verbose
    args.push("--input-format");
    args.push("stream-json");
    args.push("--output-format");
    args.push("stream-json");
    args.push("--verbose");
    args.push("--model");
    args.push(c.model);
    args.push("--permission-mode");
    args.push(c.permission_mode);
    args.push("--no-session-persistence");
    args.push("--tools");
    args.push(c.harness_tools.join(","));
    // --tools governs the built-in set only; MCP servers attach separately.
    // --strict-mcp-config keeps the set deterministic: only the client's
    // servers, never inherited user or project MCP configuration. -p mode
    // cannot answer a permission prompt, so attaching a server implies
    // allowing its tools; the equals form keeps the variadic --allowedTools
    // from swallowing whatever argument follows it.
    if let mcp: string = mcp_config_json(c) {
        args.push("--mcp-config");
        args.push(mcp);
        args.push("--strict-mcp-config");
        args.push(`--allowedTools=${allowed_mcp_tools(c)}`);
    }
    args.push("--json-schema");
    args.push(baml.json.stringify(schema));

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
                provider: "claude-code",
                detail: `the Claude Code CLI could not start: ${e.to_string()}`,
                raw_body: null,
            };
        },
    };
    defer {
        p.kill();
        p.close()
    }
    // events stream LIVE: each JSONL line logs as it arrives, and the last
    // relevant line is the result. Stderr inherits the parent process.
    let input_error: string? = null;
    let result = baml.future
        .with_timeout(baml.time.Duration.from_milliseconds(c.timeout_ms), () -> {
            // The prompt goes on stdin while stdout drains concurrently: either
            // pipe can exceed its buffer.
            let input = spawn {
                _write_prompt(p, message) catch_all (e) {
                    _ => e.to_string(),
                }
            };
            let result = _read_result(p);
            // A result counts only once the whole prompt was written, so wait for
            // the writer (within this timeout). Its failures are reported after
            // the CLI's own exit status and result errors.
            input_error = (await input) catch_all (e) {
                _ => "the stdin writer task did not complete cleanly",
            };
            result
        }) catch (e) {
            baml.errors.Timeout => {
                throw ai.errors.NetworkFailure {
                    status_code: null,
                    provider: "claude-code",
                    detail: `the Claude Code CLI produced no result within ${c.timeout_ms}ms`,
                    raw_body: null,
                };
            },
        };
    let exit = p.wait(timeout = baml.time.Duration.from_milliseconds(c.timeout_ms)) catch_all (e) {
        let timeout: baml.errors.Timeout => throw timeout,
        _ => {
            throw ai.errors.NetworkFailure {
                status_code: null,
                provider: "claude-code",
                detail: `the Claude Code CLI did not terminate cleanly: ${e.to_string()}`,
                raw_body: null,
            };
        },
    };
    if (!exit.ok()) {
        throw ai.errors.InvalidRequest {
            provider: "claude-code",
            status_code: null,
            detail: `the Claude Code CLI exited with code ${exit.exit_code}`,
            raw_body: null, // stderr inherits the parent and is not captured
        };
    }

    if (baml.json.path_or<bool>(result, ".is_error", false)) {
        throw ai.errors.ProviderError {
            provider: "claude-code",
            message: baml.json.path_or<string>(result, ".result", "the CLI reported a failure"),
            error_type: baml.json.path_or<string>(result, ".subtype", "error"),
            error_code: null,
            raw_body: baml.json.stringify(result),
            status_code: null,
        };
    }
    if let error: string = input_error {
        throw ai.errors.NetworkFailure {
            status_code: null,
            provider: "claude-code",
            detail: "the Claude Code CLI could not receive the prompt: " + error,
            raw_body: null,
        };
    }
    log.info(
        `claude-code result: subtype=${baml.json.path_or<string>(result, ".subtype", "?")} cost_usd=${baml.json.path_or<float>(result, ".total_cost_usd", 0.0)} session=${baml.json.path_or<string>(result, ".session_id", "?")}`,
    );
    let structured = baml.json.path<json>(result, ".structured_output") catch_all (e) {
        _ => {
            baml.json.parse(baml.json.path_or<string>(result, ".result", "")) catch_all (inner) {
                _ => {
                    throw ai.errors.ParseFailed {
                        provider: "claude-code",
                        raw_output: baml.json.stringify(result),
                    };
                },
            }
        },
    };

    let usage = ai.events.Usage {
        input_tokens: baml.json.path_or<int?>(result, ".usage.input_tokens", null),
        output_tokens: baml.json.path_or<int?>(result, ".usage.output_tokens", null),
        cached_input_tokens: baml.json
            .path_or<int?>(result, ".usage.cache_read_input_tokens", null),
        reasoning_tokens: null,
    };

    let content: ai.content.ModelBlock[] = [];
    let stop: ai.content.StopReason = ai.content.StopReason.Complete;
    let outcome = baml.json.path_or<json>(structured, ".outcome", structured);
    let calls = if (has_tools) {
        baml.json.path_or<json[]?>(outcome, ".calls", null)
    } else {
        null
    };
    if let call_list: json[] = calls {
        for (let (let i, let raw_call) in call_list.enumerate()) {
            let id = baml.json.path_or<string>(
                raw_call,
                ".id",
                `cc_call_${input.journal.entries().length()}_${i}`,
            );
            let name = baml.json.path_or<string>(raw_call, ".name", "");
            let call_args = baml.json.to<map<string, unknown>>(
                baml.json.path_or<json>(raw_call, ".args", {}),
            ) catch_all (e) {
                _ => {
                    let empty: map<string, unknown> = {};
                    empty
                },
            };
            content.push(ai.content.ToolUse {
                id: id,
                name: name,
                args: call_args,
            });
        }
        stop = ai.content.StopReason.ToolUse;
    } else {
        content.push(ai.content.Text {
            text: baml.json.stringify(outcome),
        });
    }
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
    ai.internal.with_own_call(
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
    )
}
