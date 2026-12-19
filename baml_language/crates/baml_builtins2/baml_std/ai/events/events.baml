class RunStarted {
    spec_name: string,
    arguments: map<string, unknown>,
}

class UserMessage {
    content: root.content.Block[],
    metadata: map<string, baml.json.json>,

    function new(text: string) -> UserMessage {
        UserMessage {
            content: [root.content.Text { text: text }],
            metadata: {},
        }
    }

    function of(
        items: (string | image | audio | video | pdf | root.content.Text | root.content.Media)[],
        metadata: map<string, baml.json.json> = {},
    ) -> UserMessage {
        UserMessage {
            content: root.content.blocks(items),
            metadata: metadata,
        }
    }

    function text(self) -> string {
        root.content.text(self.content)
    }
}

class AssistantMessage {
    content: root.content.ModelBlock[],
    resolved_model: ModelKey?,
    requested_model: string?,
}

class ToolRequested {
    id: string,
    name: string,
    args: map<string, unknown>,
}

class ToolCompleted {
    id: string,
    content: root.content.Block[],

    function new(id: string, output: string) -> ToolCompleted {
        ToolCompleted {
            id: id,
            content: [root.content.Text { text: output }],
        }
    }

    function of(
        id: string,
        items: (string | image | audio | video | pdf | root.content.Text | root.content.Media)[],
    ) -> ToolCompleted {
        ToolCompleted {
            id: id,
            content: root.content.blocks(items),
        }
    }

    function text(self) -> string {
        root.content.text(self.content)
    }
}

class ToolFailed {
    id: string,
    message: string,
}

class Usage {
    input_tokens: int?,
    output_tokens: int?,
    cached_input_tokens: int?,
    reasoning_tokens: int?,
    cache_write_input_tokens: int?,
    uncached_input_tokens: int?,
}

class ModelKey {
    provider: string,
    model: string?,
}

class ModelUsage {
    resolved_model: ModelKey,
    usage: Usage,
}

function call_usage(calls: ModelCall[]) -> ModelUsage[] {
    let out: ModelUsage[] = [];
    for (let call in calls) {
        if let u: Usage = call.usage {
            merge_usage(out, [
                ModelUsage {
                    resolved_model: call.resolved_model,
                    usage: u,
                },
            ]);
        }
    }
    out
}

function usage_for(usage: ModelUsage[], model: ModelKey) -> Usage? {
    usage.find((entry: ModelUsage) -> bool {
        entry.resolved_model == model
    })?.usage
}

function merge_usage(into: ModelUsage[], from: ModelUsage[]) -> void {
    for (let added in from) {
        let existing = into.find((entry: ModelUsage) -> bool {
            entry.resolved_model == added.resolved_model
        });
        match (existing) {
            let entry: ModelUsage => {
                entry.usage = _sum_usage(entry.usage, added.usage);
                null
            },
            null => {
                into.push(ModelUsage {
                    resolved_model: added.resolved_model,
                    usage: added.usage,
                });
                null
            },
        };
    }
}

function _sum_usage(a: Usage, b: Usage) -> Usage {
    Usage {
        input_tokens: _sum_count(a.input_tokens, b.input_tokens),
        output_tokens: _sum_count(a.output_tokens, b.output_tokens),
        cached_input_tokens: _sum_count(a.cached_input_tokens, b.cached_input_tokens),
        reasoning_tokens: _sum_count(a.reasoning_tokens, b.reasoning_tokens),
        cache_write_input_tokens: _sum_count(
            a.cache_write_input_tokens,
            b.cache_write_input_tokens,
        ),
        uncached_input_tokens: _sum_count(a.uncached_input_tokens, b.uncached_input_tokens),
    }
}

function _sum_count(a: int?, b: int?) -> int? {
    if (a == null && b == null) {
        null
    } else {
        (a ?? 0) + (b ?? 0)
    }
}

class FinalProduced {
    value_json: string,
}

class Timing {
    start_time: baml.time.Instant?,
    duration: baml.time.Duration?,
    ttft: baml.time.Duration?,
}

class HttpResponse {
    status: int,
    headers: map<string, string>,
    body: string?,
}

class SseEventRecord {
    event: string?,
    data: string?,
    id: string?,
}

class ModelCall {
    resolved_model: ModelKey,
    usage: Usage?,
    timing: Timing,
    http_request: baml.http.Request?,
    http_response: HttpResponse?,
    sse_responses: SseEventRecord[]?,
}

type Event = RunStarted
    | UserMessage
    | AssistantMessage
    | ToolRequested
    | ToolCompleted
    | ToolFailed
    | ModelCall
    | FinalProduced;

function guard<E>(listener: ((Event) -> void throws E)?) -> ((Event) -> void throws never)? {
    if let cb: (Event) -> void throws E = listener {
        (e: Event) -> void {
            cb(e) catch_all (err) {
                _ => {},
            }
        }
    } else {
        null
    }
}
