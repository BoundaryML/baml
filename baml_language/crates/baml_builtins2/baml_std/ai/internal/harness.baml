type HarnessPart = string | root.MediaPart;

function harness_parts(prompt: root.Prompt, suffix: HarnessPart[]) -> HarnessPart[] {
    let parts: HarnessPart[] = [];
    let first = true;
    for (let m in prompt.messages()) {
        if (!first) {
            parts.push("\n\n");
        }
        first = false;
        if (m.role != "") {
            parts.push(`[${m.role}]\n`);
        }
        for (let part in m.parts) {
            match (part) {
                let text: string => {
                    parts.push(text);
                    null
                },
                let media: root.MediaPart => {
                    parts.push(media);
                    null
                },
                let delimiter: root.CacheDelimiter => null,
            };
        }
    }
    for (let part in suffix) {
        parts.push(part);
    }
    parts
}

function transcript(j: root.Journal) -> HarnessPart[] {
    let lines: HarnessPart[][] = [];
    for (let e in j.entries()) {
        match (e) {
            let u: root.events.UserMessage => {
                lines.push(_labeled("user: ", u.content));
            },
            let a: root.events.AssistantMessage => {
                for (let b in a.content) {
                    match (b) {
                        let t: root.content.Text => {
                            lines.push([`assistant: ${t.text}`]);
                        },
                        let c: root.content.ToolUse => {
                            let call = baml.json.stringify({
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
            let done: root.events.ToolCompleted => {
                lines.push(
                    _labeled(`tool result id=${done.id} is_error=false: `, done.content),
                );
            },
            let failed: root.events.ToolFailed => {
                lines.push([
                    `tool result id=${failed.id} is_error=true: ${failed.message}`,
                ]);
            },
            _ => { null },
        };
    }
    let parts: HarnessPart[] = [];
    if (lines.length() == 0) {
        return parts;
    }
    parts.push("\n\nConversation so far:\n");
    let first = true;
    for (let line in lines) {
        if (!first) {
            parts.push("\n");
        }
        first = false;
        for (let part in line) {
            parts.push(part);
        }
    }
    parts
}

function _labeled(label: string, content: root.content.Block[]) -> HarnessPart[] {
    let line: HarnessPart[] = [label];
    for (let block in content) {
        match (block) {
            let t: root.content.Text => {
                line.push(t.text);
                null
            },
            let m: root.content.Media => {
                line.push(m.media);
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

function reap(p: baml.sys.Subprocess) -> void {
    p.kill() catch_all (e) {
        _ => null,
    };
    let _ = p.wait(timeout = baml.time.Duration.from_milliseconds(5000)) catch_all (e) {
        _ => null,
    };
    p.close();
}

function tool_protocol(tb: root.tools.Toolbox, final_form: string, call_form: string) -> string {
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
