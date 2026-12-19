function _configured(value: string) -> string? {
    if (value.trim() == "") {
        null
    } else {
        value
    }
}

rust function _sanitize_text(text: string) -> string throws never

rust function _sanitize_request_header(name: string, value: string) -> string throws never

function _merge_json(base: baml.json.json, patch: baml.json.json) -> baml.json.json {
    match (patch) {
        let patch_object: map<string, baml.json.json> => {
            let out: map<string, baml.json.json> = {};
            match (base) {
                let base_object: map<string, baml.json.json> => {
                    for (let (let key, let entry_value) in base_object.entries()) {
                        let _ = out.set(key, entry_value);
                    }
                    null
                },
                _ => null,
            };
            for (let (let key, let value) in patch_object.entries()) {
                match (value) {
                    null => {
                        let _ = out.delete(key);
                        null
                    },
                    _ => {
                        let _ = out.set(key, _merge_json(out.get(key), value));
                        null
                    },
                };
            }
            out
        },
        _ => patch,
    }
}

function _wire_blocks(
    content: root.content.ModelBlock[],
    keep_reasoning: bool,
) -> root.content.ModelBlock[] {
    let out: root.content.ModelBlock[] = [];
    for (let block in content) {
        match (block) {
            let text: root.content.Text => {
                if (text.text.trim() != "") {
                    out.push(text);
                }
                null
            },
            let reasoning: root.content.Reasoning => {
                if (keep_reasoning) {
                    out.push(reasoning);
                }
                null
            },
            let use: root.content.ToolUse => {
                out.push(use);
                null
            },
            let media: root.content.Media => null,
        };
    }
    out
}

function _flush_orphaned_calls(out: root.events.Event[], pending: string[]) -> void {
    for (let id in pending) {
        out.push(root.events.ToolFailed {
            id: id,
            message: "No result provided",
        });
    }
    pending.clear();
}

function _resolve_pending_call(pending: string[], id: string) -> void {
    if let index: int = pending.index_of(id) {
        let _ = pending.remove_at(index);
    }
}
