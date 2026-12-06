// Shared by the harness clients (`claude_code`, `codex`): coding-agent CLIs
// that run one model turn per process. Each takes a single prompt, so the
// conversation folds into text, and BAML tools ride an `outcome` envelope in
// the CLI's structured output rather than the CLI's own tool calling.

/// (internal) The journal as labeled text, for a CLI that takes one prompt.
/// The CLI's own session state is unused.
function transcript_text(j: root.Journal) -> string {
    let lines: string[] = [];
    for (let e in j.entries()) {
        match (e) {
            // The CLI takes text only: `text()` renders a media block as a
            // readable `[image]`-style placeholder.
            let u: root.events.UserMessage => {
                lines.push(`user: ${u.text()}`);
            },
            let a: root.events.AssistantMessage => {
                for (let b in a.content) {
                    match (b) {
                        let t: root.content.Text => {
                            lines.push(`assistant: ${t.text}`);
                        },
                        let c: root.content.ToolUse => {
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
            let done: root.events.ToolCompleted => {
                lines.push(`tool result id=${done.id} is_error=false: ${done.text()}`);
            },
            let failed: root.events.ToolFailed => {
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

/// (internal) The envelope protocol, appended to the prompt when BAML tools
/// are active. `final_form` names how outcome holds the final result, and
/// `call_form` is the literal shape of a tool request. The guidance about
/// never repeating a successful call is load-bearing: each invoke is a fresh
/// CLI process, and the conversation text is the only memory it has.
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
