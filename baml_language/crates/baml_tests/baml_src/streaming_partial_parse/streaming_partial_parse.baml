// Offline tests for partial parsing in `ai.stream.Stream`. A partial that can't
// be parsed yet (an opening ```json fence, or prose before the JSON) is skipped,
// as in BAML v0; only the final parse reports a malformed reply.

class Note {
    title: string,
    body: string,
}

function ExtractNote_spec(input: string) -> ai.FunctionSpec<Note> {
    ai.FunctionSpec<Note> {
        spec_name: "ExtractNote",
        target_function: ExtractNote,
        args: { "input": input },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Summarize ${input}. ${ctx.output_format()}`,
    }
}

function ExtractNote(input: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> Note {
    ExtractNote_spec(input = input).call(client = client, on_event = on_event)
}

function ExtractNote_stream(input: string, client: ai.stream.StreamingClient? = null, on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<Note> {
    ai.stream.from_spec<Note>(ExtractNote_spec(input = input), client = client, on_event = on_event)
}

function ExtractNote_parse(json: string) -> Note {
    sap.parse<Note>(json)
}

function ExtractNote_render_prompt(input: string) -> ai.Prompt {
    ExtractNote_spec(input = input).prompt()
}

class ChunkedStreamClient {
    chunks: string[],

    implements ai.Client {
        function requested_model(self) -> string {
            "chunked"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            let _ = input;
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/chunked",
                headers: {},
                body: "{}",
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            let _ = input;
            ai.ModelTurn {
                child_turns: [],
                calls: [],
                content: [ai.content.Text { text: self.chunks.join("") }],
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            let _ = input;
            ai.stream.TurnStream.from_chunks(self.chunks)
        }
    }
}

// Drains `chunks` through `ExtractNote_stream`: "<any partials>|<final title>/<final body>".
function stream_note(chunks: string[]) -> string {
    let stream = ai.stream.from_spec<Note>(
        ExtractNote_spec("x"),
        client = ChunkedStreamClient { chunks: chunks },
    );
    let titles: string[] = [];
    while let partial: Note = stream.next() {
        titles.push(partial.title);
    }
    let note = stream.final();
    `${titles.length() > 0}|${note.title}/${note.body}`
}

test "stream_skips_partials_before_a_json_fence_opens" {
    assert.equal(
        stream_note(["```", "json\n", "{\"title\": \"Hi\", ", "\"body\": \"there\"}", "\n```"]),
        "true|Hi/there",
    )
}

test "stream_skips_partials_for_prose_before_the_json" {
    assert.equal(
        stream_note(["Here", " is the JSON:\n", "{\"title\": \"Hi\", ", "\"body\": \"there\"}"]),
        "true|Hi/there",
    )
}

function stream_unparseable_reply() -> string {
    let stream = ai.stream.from_spec<Note>(
        ExtractNote_spec("x"),
        client = ChunkedStreamClient { chunks: ["no", " json", " here"] },
    );
    let partials = 0;
    while let partial: Note = stream.next() {
        let _ = partial;
        partials += 1;
    }
    let final_outcome = stream.final().title catch_all (e) {
        _ => "final-threw",
    };
    `${partials}|${final_outcome}`
}

test "stream_still_reports_an_unparseable_final_reply" {
    assert.equal(stream_unparseable_reply(), "0|final-threw")
}

test "stream EOF settles and repeated final returns cached value" {
    let stream = ExtractNote_stream("x", client = ChunkedStreamClient { chunks: ["{\"title\": \"Hi\", \"body\": \"there\"}"] });
    while let partial: Note = stream.next() {
        let _ = partial;
    }
    assert.equal(stream._span.is_closed(), true);
    assert.equal(stream.final().title, "Hi");
    assert.equal(stream.final().body, "there");
    assert.equal(stream.final().title, "Hi");
}

function abandon_partial_stream() -> trace.Span {
    let abandoned = ExtractNote_stream("x", client = ChunkedStreamClient { chunks: ["{"] });
    abandoned._span
}

test "stream EOF caches parse failure and cleanup closes abandonment" {
    let bad = ExtractNote_stream("x", client = ChunkedStreamClient { chunks: ["invalid"] });
    while let partial: Note = bad.next() {
        let _ = partial;
    }
    assert.equal(bad._span.is_closed(), true);
    let errors = 0;
    bad.final() catch_all (e) {
        _ => {
            errors += 1;
        }
    };
    bad.final() catch_all (e) {
        _ => {
            errors += 1;
        }
    };
    assert.equal(errors, 2);
    let abandoned_span = abandon_partial_stream();
    baml.sys.collect_garbage();
    assert.equal(abandoned_span.is_closed(), true);
}

function make_handoff_stream() -> ai.stream.Stream<Note> {
    ExtractNote_stream("x", client = ChunkedStreamClient { chunks: ["{\"title\": \"Hi\",", "\"body\": \"there\"}"] })
}

class StreamHolder {
    stream: ai.stream.Stream<Note>,
}

test "stream handoff retains lifetime through a spawned consumer" {
    let holder = StreamHolder { stream: make_handoff_stream() };
    let original_id = holder.stream._span.id();
    let task = spawn {
        let _ = holder.stream.next();
        assert.equal(holder.stream._span.id(), original_id);
        holder.stream.final()
    };
    let result = await task;
    assert.equal(result.title, "Hi");
    assert.equal(holder.stream.final().body, "there");
    assert.equal(holder.stream._span.is_closed(), true);
}


class HookCounter {
    calls: int,
}

function record_entry(input: string, counter: HookCounter, client: ai.Client?, on_event: ((ai.events.Event) -> void)?, settings: trace.Settings) -> trace.Options throws never {
    counter.calls += 1;
    trace.span(inputs = true, output = true).context(metadata = { "entry": "direct" })
}

function HookedNote_spec(input: string, counter: HookCounter) -> ai.FunctionSpec<Note> {
    ai.FunctionSpec<Note> {
        spec_name: "HookedNote",
        target_function: HookedNote,
        args: { "input": input, "counter": counter },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Summarize ${input}. ${ctx.output_format()}`,
    }
}

/// baml:$trace=record_entry
function HookedNote(input: string, counter: HookCounter, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> Note {
    HookedNote_spec(input = input, counter = counter).call(client = client, on_event = on_event)
}

function HookedNote_stream(input: string, counter: HookCounter, client: ai.stream.StreamingClient? = null, on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<Note> {
    ai.stream.from_spec<Note>(HookedNote_spec(input = input, counter = counter), client = client, on_event = on_event)
}

test "hooks run only on direct and pointer calls to their target" {
    let counter = HookCounter { calls: 0 };
    let provider = ChunkedStreamClient { chunks: ["{\"title\":\"Hi\",\"body\":\"there\"}"] };
    // With telemetry disabled hooks are suppressed; compare paths to the first call.
    assert.equal(HookedNote("x", counter, client = provider).title, "Hi");
    let per_call = counter.calls;
    let callable = HookedNote;
    assert.equal(callable("x", counter, client = provider).title, "Hi");
    assert.equal(counter.calls, per_call * 2);
    let spec = HookedNote_spec("x", counter);
    assert.equal(spec.call(client = provider).title, "Hi");
    assert.equal(ai.Agent.new(client = provider).run(spec).value.title, "Hi");
    assert.equal(HookedNote_stream("x", counter, client = provider).final().title, "Hi");
    assert.equal(counter.calls, per_call * 2);
    assert.equal(spec.arguments().has("client"), false);
    assert.equal(spec.arguments().has("on_event"), false);
}

test "stream forwards entry reservation and raw alias cannot reclaim" {
    let reserved = trace.span(inputs = true, output = true).reserve();
    let stream = ExtractNote_stream("x", client = ChunkedStreamClient {
        chunks: ["{\"title\":\"Hi\",\"body\":\"there\"}"],
    }, $trace = reserved);
    if (stream._span.id() != null) {
        assert.equal(stream._span.id(), reserved.id());
    }
    assert.equal(stream.final().title, "Hi");
    let rejected = false;
    ExtractNote_stream("x", client = ChunkedStreamClient { chunks: [] }, $trace = reserved) catch_all_panics (e) {
        _ => { rejected = true; },
    };
    assert.equal(rejected, true);
}

test "independent spec executions preserve their argument map and reservations" {
    let provider = ChunkedStreamClient { chunks: ["{\"title\":\"Hi\",\"body\":\"there\"}"] };
    let spec = ExtractNote_spec("x");
    let first = trace.span().reserve();
    assert.equal(spec.call(client = provider, $trace = first).title, "Hi");
    assert.equal(spec.call(client = provider, $trace = trace.span().reserve()).title, "Hi");
    assert.equal(ai.Agent.new(client = provider).run(spec, $trace = trace.span().reserve()).value.title, "Hi");
    assert.equal(spec.arguments().has("client"), false);
}


test "stream panic closes its operation and rethrows the cached panic" {
    let stream = ExtractNote_stream("panic during read", client = ChunkedStreamClient {
        chunks: ["{\"title\":\"Hi\",\"body\":\"there\"}"],
    });
    stream._next_text = () -> { baml.sys.panic("stream read failed") };
    let caught = 0;
    stream.next() catch_all_panics (error) {
        let panic: baml.panics.UserPanic => {
            assert.equal(panic.message, "stream read failed");
            caught += 1;
        },
        _ => {},
    };
    assert.equal(stream._span.is_closed(), true);
    stream.final() catch_all_panics (error) {
        let panic: baml.panics.UserPanic => {
            assert.equal(panic.message, "stream read failed");
            caught += 1;
        },
        _ => {},
    };
    assert.equal(caught, 2);
}


class NonStreamingClient {
    implements ai.Client {
        function requested_model(self) -> string { "non-streaming" }
        function provider(self) -> string {
            "test"
        }
        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            baml.sys.panic("client resolution must fail before render")
        }
        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            baml.sys.panic("client resolution must fail before invoke")
        }
    }
}

function InvalidClientNote_spec(input: string) -> ai.FunctionSpec<Note> {
    ai.FunctionSpec<Note> {
        spec_name: "InvalidClientNote",
        target_function: InvalidClientNote,
        args: { "input": input },
        default_client: ai.clients.resolve(NonStreamingClient {}),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Summarize ${input}. ${ctx.output_format()}`,
    }
}

function InvalidClientNote(input: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> Note {
    InvalidClientNote_spec(input = input).call(client = client, on_event = on_event)
}

function InvalidClientNote_stream(input: string, client: ai.stream.StreamingClient? = null, on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<Note> {
    ai.stream.from_spec<Note>(InvalidClientNote_spec(input = input), client = client, on_event = on_event)
}

test "client resolution failure consumes its eager reservation claim" {
    let reserved = trace.span().reserve();
    let failed = false;
    InvalidClientNote_stream("bad client", $trace = reserved) catch_all (error) {
        _ => { failed = true; },
    };
    assert.equal(failed, true);
    let rejected = false;
    ExtractNote("retry", client = ChunkedStreamClient { chunks: ["{}"] }, $trace = reserved) catch_all_panics (error) {
        _ => { rejected = true; },
    };
    assert.equal(rejected, true);
}
