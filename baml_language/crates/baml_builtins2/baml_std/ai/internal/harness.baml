// Shared by the harness clients (`claude_code`, `codex`): coding-agent CLIs
// that run one model turn per process. Each takes a single prompt, so the
// conversation folds into one message, and BAML tools ride an `outcome` envelope in
// the CLI's structured output rather than the CLI's own tool calling.

type HarnessPart = string | root.MediaPart;

/// (internal) The prompt flattened for a CLI that takes one message: the
/// messages exactly as `prompt.text()` renders them (a `[role]` header per
/// message, a blank line between messages), then `suffix`. Media stays in
/// place; cache delimiters drop, since the CLI manages its own cache.
function harness_parts(prompt: root.Prompt, suffix: HarnessPart[]) -> HarnessPart[] {
    own out: HarnessPart[] = [];
    own first = true;
    for (own m in prompt.messages()) {
        if (!first) {
            out.push("\n\n");
        }
        first = false;
        own root.PromptMessage { role, content: _, parts, metadata: _ } = m;
        if (role != "") {
            out.push(`[${role}]\n`);
        }
        for (own part in parts) {
            match (own part) {
                own text: string => {
                    out.push(text);
                    null
                },
                own media: root.MediaPart => {
                    out.push(own media);
                    null
                },
                borrow delimiter: root.CacheDelimiter => null,
            };
        }
    }
    for (borrow part in suffix) {
        match (part) {
            borrow text: string => {
                out.push(text);
                null
            },
            borrow media: root.MediaPart => {
                out.push(_clone_media_part(media));
                null
            },
        };
    }
    out
}

/// (internal) The journal as labeled conversation text, for a CLI that takes
/// one prompt. Media a tool returned or the runner appended stays in place,
/// so the client attaches it the same way as prompt media. The CLI's own
/// session state is unused.
function transcript(j: root.Journal) -> HarnessPart[] {
    own lines: HarnessPart[][] = [];
    for (borrow e in j.entries()) {
        match (e) {
            borrow u: root.events.UserMessage => {
                lines.push(_labeled("user: ", u.content));
            },
            borrow a: root.events.AssistantMessage => {
                for (borrow b in a.content) {
                    match (b) {
                        borrow t: root.content.Text => {
                            lines.push([`assistant: ${t.text}`]);
                        },
                        borrow c: root.content.ToolUse => {
                            own call = baml.json.stringify({
                                "id": c.id,
                                "name": c.name,
                                "args": baml.json.from(c.args),
                            });
                            lines.push([`assistant tool_call: ${call}`]);
                        },
                        _ => { null },
                    };
                }
            },
            borrow done: root.events.ToolCompleted => {
                lines.push(
                    _labeled(`tool result id=${done.id} is_error=false: `, done.content),
                );
            },
            borrow failed: root.events.ToolFailed => {
                lines.push([
                    `tool result id=${failed.id} is_error=true: ${failed.message}`,
                ]);
            },
            _ => { null },
        };
    }
    own parts: HarnessPart[] = [];
    if (lines.length() == 0) {
        return parts;
    }
    parts.push("\n\nConversation so far:\n");
    own first = true;
    for (own line in lines) {
        if (!first) {
            parts.push("\n");
        }
        first = false;
        for (own part in line) {
            parts.push(own part);
        }
    }
    parts
}

function _labeled(label: string, content: root.content.Block[]) -> HarnessPart[] {
    own line: HarnessPart[] = [label];
    for (borrow block in content) {
        match (block) {
            borrow t: root.content.Text => {
                line.push(t.text);
                null
            },
            borrow m: root.content.Media => {
                line.push(_clone_media_part(m.media));
                null
            },
        };
    }
    line
}

function preview(text: string) -> string {
    if (text.length() > 120) {
        `${text.slice(0, 120)}...`
    } else {
        text
    }
}

function make_input_dir(provider: string) -> string {
    baml.fs.make_temp_dir(`baml-${provider}-`) catch_all (e) {
        _ => {
            throw root.errors.NetworkFailure {
                status_code: null,
                provider: provider,
                detail: `could not create a directory for the CLI's input files: ${e.to_string()}`,
                raw_body: null,
            };
        },
    }
}

/// (internal) Removes a run's input directory. A failure never fails the
/// turn, whose outcome is already decided, but it is logged: the files left
/// behind can hold prompt images or MCP configuration.
function remove_input_dir(dir: string) -> void {
    baml.fs.remove_dir_all(dir) catch_all (e) {
        _ => {
            log.warn(
                `could not remove the CLI input directory ${dir}: ${e.to_string()}`,
            );
            null
        },
    };
}

/// (internal) Stops a harness CLI and waits for it to exit before releasing
/// the handle, so a call that fails or times out never returns while the CLI
/// is still running. Only the direct child is signalled: work the CLI handed
/// to its own subprocesses is the CLI's to stop.
function reap(p: baml.sys.Subprocess) -> void {
    p.kill() catch_all (e) {
        _ => null,
    };
    own _ = p.wait(timeout = baml.time.Duration.from_milliseconds(5000)) catch_all (e) {
        _ => null,
    };
    p.close();
}

/// (internal) The envelope protocol, appended to the prompt when BAML tools
/// are active. `final_form` names how outcome holds the final result, and
/// `call_form` is the literal shape of a tool request. The guidance about
/// never repeating a successful call is load-bearing: each invoke is a fresh
/// CLI process, and the conversation text is the only memory it has.
function tool_protocol(tb: root.tools.Toolbox, final_form: string, call_form: string) -> string {
    own catalog: json[] = [];
    for (borrow t in tb.list()) {
        catalog.push({
            "name": t.name,
            "description": t.description,
            "parameters": baml.json.from(t.input_schema),
        });
    }
    `
        \n\nThe output contract is one object with an outcome field. Set outcome
        to either ${final_form} or a tool request. The tools in the catalog
        below are NOT installed in your environment: never attempt to invoke
        them directly, since any such attempt fails. The ONLY way to run one is to
        finish your reply with outcome set to
        ${call_form};
        the caller executes the calls and re-invokes you with their results in
        the conversation. If the Conversation so far section shows no tool
        results yet, your outcome MUST be a calls request; never invent data a
        tool can provide. After tool results appear in the conversation, use
        them; the Conversation so far section is authoritative. A tool result
        with is_error=false means that call already ran; never repeat the same
        successful tool call. Request only tools that are still necessary, or
        return the final result.

        Application tool catalog (request via outcome.calls only):
        ${baml.json.stringify(catalog)}
    `
}
