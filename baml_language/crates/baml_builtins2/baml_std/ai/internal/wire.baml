function _configured(value: string) -> string? {
    if (value.trim() == "") {
        null
    } else {
        value
    }
}

/// (internal) `text` with the credentials it may quote replaced by `REDACTED`:
/// in every URL its userinfo, fragment and credential-named query values, and
/// outside a URL the value of every credential-named assignment (`api_key=`,
/// `"api_key": "…"`, `Authorization: Bearer …`).
rust function _sanitize_text(text: string) -> string throws never

/// (internal) A request header's value as it may appear in a captured request:
/// `REDACTED` for a credential-named header, else as itself.
rust function _sanitize_request_header(name: string, value: string) -> string throws never

function _merge_json(base: baml.json.json, patch: baml.json.json) -> baml.json.json {
    match (patch) {
        own patch_object: map<string, baml.json.json> => {
            own out: map<string, baml.json.json> = {};
            match (base) {
                own base_object: map<string, baml.json.json> => {
                    // copy first so the base key order is preserved: `set` on an
                    // existing key keeps that key's original position.
                    for (own (key, entry_value) in base_object.entries()) {
                        own _ = out.set(key, entry_value);
                    }
                    null
                },
                _ => null,
            };
            for (own (key, value) in patch_object.entries()) {
                match (value) {
                    null => {
                        own _ = out.delete(key);
                        null
                    },
                    _ => {
                        own _ = out.set(key, _merge_json(out.get(key), value));
                        null
                    },
                };
            }
            out
        },
        _ => patch,
    }
}

/// (internal) The blocks of one assistant turn that can still go on the wire.
/// Reasoning survives only for the client that produced it; empty and
/// whitespace-only text blocks are dropped (Anthropic rejects them outright,
/// and no provider needs them).
function _wire_blocks(
    content: root.content.ModelBlock[],
    keep_reasoning: bool,
) -> root.content.ModelBlock[] {
    own out: root.content.ModelBlock[] = [];
    for (own block in content) {
        match (block) {
            own text: root.content.Text => {
                if (text.text.trim() != "") {
                    out.push(text);
                }
                null
            },
            own reasoning: root.content.Reasoning => {
                if (keep_reasoning) {
                    out.push(reasoning);
                }
                null
            },
            own use: root.content.ToolUse => {
                out.push(use);
                null
            },
            // A generated media output is a product of the turn, not
            // replayable model input; clients decide how (whether) to
            // re-present it.
            own media: root.content.Media => null,
        };
    }
    out
}

/// (internal) Close every tool call still awaiting a result, in request order, and reset
/// the pending list. `out` and `pending` are mutated in place. The repair is a
/// FAILED result rather than a successful empty one: the model must be able to
/// tell that the call did not run.
function _flush_orphaned_calls(out: root.events.Event[], pending: string[]) -> void {
    for (own id in pending) {
        out.push(root.events.ToolFailed {
            id: id,
            message: "No result provided",
        });
    }
    pending.clear();
}

function _resolve_pending_call(pending: string[], id: string) -> void {
    if own index: int = pending.index_of(id) {
        own _ = pending.remove_at(index);
    }
}
