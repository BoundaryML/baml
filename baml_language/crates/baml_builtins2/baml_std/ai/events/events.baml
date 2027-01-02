class RunStarted {
    spec_name: string,
    arguments: map<string, unknown>,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            own cloned: map<string, unknown> = baml.internal.clone_unknown_map(self.arguments);
            RunStarted {
                spec_name: self.spec_name,
                arguments: own cloned,
            }
        }
    }
}

/// A user turn: text and media, in order. The runner records the opening
/// turn; a runner that observes its environment appends more mid-run (a
/// screenshot after a tool ran, a document the host attaches), and every
/// client lowers the turn at its position in the journal.
class UserMessage {
    content: root.content.Block[],
    /// Merged verbatim into inference requests' `message` objects.
    metadata: map<string, baml.json.json>,

    implements baml.Clone {}

    function new(text: string) -> UserMessage {
        UserMessage {
            content: [root.content.Text { text: text }],
            metadata: {},
        }
    }

    /// A turn from ordinary values: text, the `image` / `audio` / `video` /
    /// `pdf` primitives, or blocks already built (see `ai.content.blocks`).
    function of(
        own items: (string | image | audio | video | pdf | root.content.Text | root.content.Media)[],
        own metadata: map<string, baml.json.json> = {},
    ) -> UserMessage {
        UserMessage {
            content: root.content.blocks(own items),
            metadata: own metadata,
        }
    }

    /// The `Text` blocks joined; a media block contributes a `[image]`-style
    /// placeholder.
    function text(self) -> string {
        root.content.text(self.content)
    }
}

class AssistantMessage {
    content: root.content.ModelBlock[],
    resolved_model: ModelKey?,
    requested_model: string?,
    implements baml.Clone {}
}

class ToolRequested {
    id: string,
    name: string,
    args: map<string, unknown>,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            own cloned: map<string, unknown> = baml.internal.clone_unknown_map(self.args);
            ToolRequested {
                id: self.id,
                name: self.name,
                args: own cloned,
            }
        }
    }
}

/// A tool's result: its output text, plus any media the tool produced (a
/// screenshot from a computer-use tool, a rendered chart).
class ToolCompleted {
    id: string,
    content: root.content.Block[],

    implements baml.Clone {}

    /// `output` is the tool's result serialized as JSON text.
    function new(id: string, output: string) -> ToolCompleted {
        ToolCompleted {
            id: id,
            content: [root.content.Text { text: output }],
        }
    }

    /// A result from ordinary values: text, the `image` / `audio` / `video` /
    /// `pdf` primitives, or blocks already built (see `ai.content.blocks`).
    function of(
        id: string,
        own items: (string | image | audio | video | pdf | root.content.Text | root.content.Media)[],
    ) -> ToolCompleted {
        ToolCompleted {
            id: id,
            content: root.content.blocks(own items),
        }
    }

    /// The `Text` blocks joined — the tool's text output; a media block
    /// contributes a `[image]`-style placeholder.
    function text(self) -> string {
        root.content.text(self.content)
    }
}

class ToolFailed {
    id: string,
    message: string,
    implements baml.Clone {}
}

/// The tokens a model call reported. Every count is null when the provider
/// did not report it, which is not the same as reporting zero.
class Usage {
    input_tokens: int?,
    output_tokens: int?,
    cached_input_tokens: int?,
    reasoning_tokens: int?,
    /// Tokens written to the provider's prompt cache, billed above the
    /// input rate. Null when the provider reports none.
    cache_write_input_tokens: int?,
    /// Input tokens billed at the full rate: `input_tokens` without cache
    /// reads and writes, whichever way the provider counts them. Null when
    /// the provider cannot tell.
    uncached_input_tokens: int?,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            Usage {
                input_tokens: self.input_tokens,
                output_tokens: self.output_tokens,
                cached_input_tokens: self.cached_input_tokens,
                reasoning_tokens: self.reasoning_tokens,
                cache_write_input_tokens: self.cache_write_input_tokens,
                uncached_input_tokens: self.uncached_input_tokens,
            }
        }
    }
}

/// Who answered and billed: the client's provider id (`"anthropic"`,
/// `"openrouter"`, ...) and the model the response reported, which can be
/// more specific than the one requested (a dated snapshot, the model a router
/// chose). Falls back to the requested model when the response names none;
/// null for a call no response answered.
class ModelKey {
    provider: string,
    model: string?,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            ModelKey {
                provider: self.provider,
                model: self.model,
            }
        }
    }
}

// Usage lists stand in for `map<ModelKey, Usage>` until SDK generators and
// the bridge wire format support non-string map keys; they are string-keyed
// today, so a class-keyed map cannot reach host SDKs.

/// One model's usage: the counts its calls reported, summed.
class ModelUsage {
    resolved_model: ModelKey,
    mut usage: Usage,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            ModelUsage {
                resolved_model: self.resolved_model.clone(),
                usage: self.usage.clone(),
            }
        }
    }
}

/// The usage `calls` reported, summed per model, in the order models first
/// appear. A turn's total is `call_usage(turn.all_calls())`.
function call_usage(calls: ModelCall[]) -> ModelUsage[] {
    own out: ModelUsage[] = [];
    for (borrow call in calls) {
        if borrow u: Usage = call.usage {
            merge_usage(mut out, [
                ModelUsage {
                    resolved_model: call.resolved_model.clone(),
                    usage: u.clone(),
                },
            ]);
        }
    }
    out
}

/// The usage `usage` lists for `model`, or null when it lists none.
function usage_for(usage: ModelUsage[], model: ModelKey) -> Usage? {
    for (borrow entry in usage) {
        if (entry.resolved_model == model) {
            return entry.usage.clone();
        }
    }
    null
}

/// Add every entry of `from` into `into`, summing the counts of a model both
/// list. A nullable count stays null only when both sides are null. `into`
/// keeps one entry per model, in the order models first appear.
function merge_usage(mut into: ModelUsage[], from: ModelUsage[]) -> void {
    for (borrow added in from) {
        own found = false;
        own i = 0;
        own n = into.length();
        while (i < n) {
            if (into[i].resolved_model == added.resolved_model) {
                into[i].usage = _sum_usage(into[i].usage, added.usage);
                found = true;
                break;
            }
            i += 1;
        }
        if (!found) {
            into.push(ModelUsage {
                resolved_model: added.resolved_model.clone(),
                usage: added.usage.clone(),
            });
        }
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
    implements baml.Clone {}
}

class Timing {
    start_time: baml.time.Instant?,
    mut duration: baml.time.Duration?,
    mut ttft: baml.time.Duration?,
    implements baml.Clone {}
}

/// Response snapshot; baml.http.Response holds a native body handle and
/// cannot ride events.
class HttpResponse {
    status: int,
    headers: map<string, string>,
    body: string?,
    implements baml.Clone {}
}

/// Raw SSE data field, streams only. Duplicates ai.stream.SseEvent's shape so
/// events does not depend on stream.
class SseEventRecord {
    event: string?,
    data: string?,
    id: string?,
    implements baml.Clone {}
}

class ModelCall {
    mut resolved_model: ModelKey,
    mut usage: Usage?,
    mut timing: Timing,
    // The request as sent; only when capture_wire. It carried credentials, so
    // credential headers and URL secrets are redacted (see
    // `ai.wire.redact_request_headers` and `ai.wire.redact_url_secrets`).
    // Null for a call that is not an HTTP request.
    http_request: baml.http.Request?,
    http_response: HttpResponse?,
    mut sse_responses: SseEventRecord[]?,
    implements baml.Clone {}
}

type Event = RunStarted
    | UserMessage
    | AssistantMessage
    | ToolRequested
    | ToolCompleted
    | ToolFailed
    | ModelCall
    | FinalProduced;

/// Wrap a listener so a listener error can never fail or alter a run.
/// A null listener stays null; callers `if let` and skip emission entirely.
/// `E` accepts fallible listeners (host callables included); the wrapper
/// swallows whatever they throw, hence the `throws never` on the returned type.
function guard<E>(own listener: ((Event) -> void throws E)?) -> ((Event) -> void throws never)? {
    if own cb: (Event) -> void throws E = listener {
        (e: Event) -> void |own cb| {
            cb(e) catch_all (err) {
                _ => {},
            }
        }
    } else {
        null
    }
}
