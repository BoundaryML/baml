/// The --json-schema contract: {outcome: T}, or {outcome: anyOf [T, calls]}
/// when BAML tools are active so one CLI run can return either the final
/// result or tool calls. The CLI hands this schema to the API as a tool input
/// schema, whose root must be an object, so T always rides the envelope even
/// when it is a scalar, list, or union. T's $defs lift to the envelope root so
/// its $refs stay valid.
function envelope_schema(output_type: reflect.Type, with_calls: bool) -> map<string, unknown> {
    // The runner parses the answer with SAP, which reads aliased names.
    own final_root = baml.json.to<map<string, unknown>>(
        baml.json.schema(output_type, naming = baml.json.Naming.Aliased),
    );
    own definitions = final_root.delete("$defs");
    own outcome = if (with_calls) {
        own any_of: map<string, unknown> = {};
        own _ = any_of.set("anyOf", [
            baml.json.from(final_root),
            baml.json.from(_calls_schema()),
        ]);
        any_of
    } else {
        final_root
    };
    own props: map<string, unknown> = {};
    own _ = props.set("outcome", own outcome);
    own envelope: map<string, unknown> = {};
    own _ = envelope.set("type", "object");
    own _ = envelope.set("properties", own props);
    own _ = envelope.set("required", ["outcome"]);
    own _ = envelope.set("additionalProperties", false);
    if (definitions != null) {
        own _ = envelope.set("$defs", own definitions);
    }
    envelope
}

function _calls_schema() -> map<string, unknown> {
    own call_props: map<string, unknown> = {};
    own _ = call_props.set("id", _type_schema("string"));
    own _ = call_props.set("name", _type_schema("string"));
    own _ = call_props.set("args", _type_schema("object"));
    own call_item: map<string, unknown> = {};
    own _ = call_item.set("type", "object");
    own _ = call_item.set("properties", own call_props);
    own _ = call_item.set("required", ["id", "name", "args"]);
    own _ = call_item.set("additionalProperties", false);
    own calls_array: map<string, unknown> = {};
    own _ = calls_array.set("type", "array");
    own _ = calls_array.set("items", own call_item);
    own calls_props: map<string, unknown> = {};
    own _ = calls_props.set("calls", own calls_array);
    own calls_schema: map<string, unknown> = {};
    own _ = calls_schema.set("type", "object");
    own _ = calls_schema.set("properties", own calls_props);
    own _ = calls_schema.set("required", ["calls"]);
    own _ = calls_schema.set("additionalProperties", false);
    calls_schema
}

function _type_schema(t: string) -> map<string, unknown> {
    own m: map<string, unknown> = {};
    own _ = m.set("type", t);
    m
}

function tool_protocol(tb: ai.tools.Toolbox) -> string {
    ai.internal.tool_protocol(
        tb,
        "the final result",
        `{"calls": [{"id": "<unique id>", "name": "<exact tool name>", "args": {...}}]}`,
    )
}

function _write_prompt(p: baml.sys.Subprocess, prompt: string) -> string? {
    borrow stdin = p.stdin ?? baml.sys.panic("stdin is not piped");
    defer { stdin.close() }
    stdin.write(prompt);
    null
}

function _read_result(p: baml.sys.Subprocess, content: bool) -> json {
    own result: json = null;
    own raw_lines: string[] = [];
    for (own line in (p.stdout ?? baml.sys.panic("stdout is not piped")).lines()) {
        raw_lines.push(line);
        own trimmed = line.trim();
        if (trimmed.length() > 0) {
            own raw = baml.json.parse(trimmed) catch_all (e) {
                _ => {
                    throw ai.errors.InvalidResponse {
                        provider: "claude-code",
                        message: "the CLI emitted an invalid JSON event",
                        raw_body: trimmed,
                        status_code: null,
                    };
                },
            };
            _log_cc_event(raw, content);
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

function _log_cc_event(raw: json, content: bool) -> void {
    own kind = baml.json.path_or<string>(raw, ".type", "?");
    match (kind) {
        "system" => {
            own subtype = baml.json.path_or<string>(raw, ".subtype", "?");
            if (subtype == "thinking_tokens") {
                // a progress counter, never content — the thinking text arrives
                // later inside the assistant message's thinking block
                own estimated = baml.json.path_or<int>(raw, ".estimated_tokens", 0);
                log.debug(`cc event: thinking ~${estimated} tokens`);
            } else {
                own model = baml.json.path_or<string>(raw, ".model", "?");
                log.info(`cc event: system/${subtype} model=${model}`);
            };
        },
        "assistant" | "user" => {
            own parts: string[] = [];
            own blocks = baml.json.path_or<json[]>(raw, ".message.content", []);
            for (borrow b in blocks) {
                parts.push(_block_summary(b, content));
            }
            log.info(`cc event: ${kind} [${parts.join(" | ")}]`);
        },
        "result" => {},
        _ => log.info(`cc event: ${kind}`),
    };
}

function _block_summary(b: json, content: bool) -> string {
    own kind = baml.json.path_or<string>(b, ".type", "?");
    match (kind) {
        "text" | "thinking" => {
            if (content) {
                `${kind}: ${ai.internal.preview(baml.json.path_or<string>(b, "." + kind, ""))}`
            } else {
                kind
            }
        },
        "tool_use" => `tool_use: ${baml.json.path_or<string>(b, ".name", "?")}`,
        _ => kind,
    }
}

function mcp_config_json(c: root.ClaudeCodeClient) -> string? {
    if (c.mcp_servers.length() == 0) {
        null
    } else {
        own wrapper: map<string, unknown> = {};
        own _ = wrapper.set("mcpServers", c.mcp_servers.clone());
        baml.json.stringify(wrapper)
    }
}

function allowed_mcp_tools(c: root.ClaudeCodeClient) -> string {
    c.mcp_servers
        .keys()
        .map((n: string) -> { `mcp__${n}` })
        .collect()
        .join(",")
}

function command_args(c: root.ClaudeCodeClient, schema: json, mcp_config: string?) -> string[] {
    own args: string[] = [];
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
    // servers (none when none are attached), never inherited user or project
    // MCP configuration. -p mode cannot answer a permission prompt, so
    // attaching a server implies allowing its tools; the equals form keeps
    // the variadic --allowedTools from swallowing whatever argument follows.
    args.push("--strict-mcp-config");
    if own path: string = mcp_config {
        args.push("--mcp-config");
        args.push(path);
        args.push(`--allowedTools=${allowed_mcp_tools(c)}`);
    }
    args.push("--json-schema");
    args.push(baml.json.stringify(schema));
    args
}

function invoke(c: root.ClaudeCodeClient, input: ai.ModelTurnInput) -> ai.ModelTurn {
    // the contract travels via --json-schema, so the prompt's schema slot
    // renders empty
    // The CLI accepts one prompt rather than a chat-message array. Keep the
    // structural prompt until this transport boundary; `stdin_message` sends
    // its readable role-headed projection as content blocks, media included.
    own prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
    own has_tools = !input.toolbox.is_empty();
    own schema = baml.json.from(envelope_schema(input.output_type, has_tools));
    own suffix = ai.internal.transcript(input.journal);
    if (has_tools) {
        suffix.push(tool_protocol(input.toolbox));
    }
    own message = stdin_message(ai.internal.harness_parts(prompt, suffix));

    // The MCP configuration travels in a private file, not argv, where other
    // local processes can read it.
    own mcp_json = mcp_config_json(c);
    own dir: string? = if (mcp_json == null) {
        null
    } else {
        ai.internal.make_input_dir("claude-code")
    };
    defer {
        if own d: string = dir {
            ai.internal.remove_input_dir(d);
        }
    }
    own mcp_config: string? = null;
    if own d: string = dir {
        own path = baml.path.join([d, "mcp.json"]);
        baml.fs.write(path, mcp_json ?? "");
        mcp_config = path;
    }

    log.info(
        `claude-code invoke: model=${c.model} stdin_chars=${message.length()} baml_tools=${input.toolbox.list().length()}`,
    );
    own args = command_args(c, schema, mcp_config);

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
                provider: "claude-code",
                detail: `the Claude Code CLI could not start: ${e.to_string()}`,
                raw_body: null,
            };
        },
    };
    defer { ai.internal.reap(p) }
    own (result, input_error) = baml.future
        .with_timeout(baml.time.Duration.from_milliseconds(c.timeout_ms), () -> {
            scope {
                // The prompt goes on stdin while stdout drains concurrently: either
                // pipe can exceed its buffer.
                own input = spawn {
                    _write_prompt(p, message) catch_all (e) {
                        _ => e.to_string(),
                    }
                };
                own result = _read_result(p, c.capture_wire);
                // A result counts only once the whole prompt was written, so wait for
                // the writer (within this timeout). Its failures are reported after
                // the CLI's own exit status and result errors.
                own input_error = (await input) catch_all (e) {
                    _ => "the stdin writer task did not complete cleanly",
                };
                (result, input_error)
            }
        });
    own exit = p.wait(timeout = baml.time.Duration.from_milliseconds(c.timeout_ms)) catch_all (e) {
        own timeout: baml.errors.Timeout => throw timeout,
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
            raw_body: null,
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
    if own error: string = input_error {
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
    own structured = baml.json.path<json>(result, ".structured_output") catch_all (e) {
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

    own usage = ai.events.Usage {
        input_tokens: baml.json.path_or<int?>(result, ".usage.input_tokens", null),
        output_tokens: baml.json.path_or<int?>(result, ".usage.output_tokens", null),
        cached_input_tokens: baml.json
            .path_or<int?>(result, ".usage.cache_read_input_tokens", null),
        reasoning_tokens: null,
    };

    own content: ai.content.ModelBlock[] = [];
    own stop: ai.content.StopReason = ai.content.StopReason.Complete;
    // Only structured_output carries the envelope; a text fallback is the
    // answer itself.
    own outcome = baml.json.path_or<json>(result, ".structured_output.outcome", own structured);
    own calls = if (has_tools) {
        baml.json.path_or<json[]?>(outcome, ".calls", null)
    } else {
        null
    };
    if own call_list: json[] = calls {
        for (own (i, raw_call) in call_list.enumerate()) {
            own id = baml.json.path_or<string>(
                raw_call,
                ".id",
                `cc_call_${input.journal.entries().length()}_${i}`,
            );
            own name = baml.json.path_or<string>(raw_call, ".name", "");
            own call_args = baml.json.to<map<string, unknown>>(
                baml.json.path_or<json>(raw_call, ".args", {}),
            ) catch_all (e) {
                _ => {
                    own empty: map<string, unknown> = {};
                    empty
                },
            };
            content.push(ai.content.ToolUse {
                id: id,
                name: name,
                args: own call_args,
            });
        }
        stop = ai.content.StopReason.ToolUse;
    } else {
        content.push(ai.content.Text {
            text: baml.json.stringify(outcome),
        });
    }
    own elapsed = started.elapsed();
    own call = ai.events.ModelCall {
        resolved_model: ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        usage: null,
        timing: ai.events.Timing {
            start_time: own started,
            duration: elapsed,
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
            content: own content,
            stop_reason: stop,
        },
        own call,
        own usage,
        c.model,
        null,
    )
}
