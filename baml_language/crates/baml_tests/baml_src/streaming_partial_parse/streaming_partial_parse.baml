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

function ExtractNote(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Note {
    ExtractNote_spec(input = input).call(client = own client, on_event = own on_event)
}

function ExtractNote_stream(input: string, client: ai.stream.StreamingClient? = null, own on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<Note> {
    ai.stream.from_spec<Note>(ExtractNote_spec(input = input), client = client, on_event = own on_event)
}

function ExtractNote_parse(json: string) -> Note {
    sap.parse<Note>(json)
}

function ExtractNote_render_prompt(input: string) -> ai.Prompt {
    ExtractNote_spec(input = input).prompt()
}

class ChunkedStreamClient {
    chunks: string[],

    function clone(self) -> ChunkedStreamClient throws never {
        ChunkedStreamClient { chunks: self.chunks.clone() }
    }

    implements ai.Client {
        function requested_model(self) -> string {
            "chunked"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/chunked",
                headers: {},
                body: "{}",
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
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
            borrow _ = input;
            ai.stream.TurnStream.from_chunks(self.chunks.clone())
        }
    }
}

// Drains `chunks` through `ExtractNote_stream`: "<any partials>|<final title>/<final body>".
function stream_note(chunks: string[]) -> string {
    own stream = ai.stream.from_spec<Note>(
        ExtractNote_spec("x"),
        client = ChunkedStreamClient { chunks: chunks.clone() },
    );
    own titles: string[] = [];
    while own partial: Note = stream.next() {
        titles.push(partial.title);
    }
    own note = stream.final();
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
    own stream = ai.stream.from_spec<Note>(
        ExtractNote_spec("x"),
        client = ChunkedStreamClient { chunks: ["no", " json", " here"] },
    );
    own partials = 0;
    while own partial: Note = stream.next() {
        own _ = partial;
        partials += 1;
    }
    own final_outcome = stream.final().title catch_all (e) {
        _ => "final-threw",
    };
    `${partials}|${final_outcome}`
}

test "stream_still_reports_an_unparseable_final_reply" {
    assert.equal(stream_unparseable_reply(), "0|final-threw")
}

test "stream EOF settles and repeated final returns cached value" {
    own stream = ExtractNote_stream("x", client = ChunkedStreamClient { chunks: ["{\"title\": \"Hi\", \"body\": \"there\"}"] });
    while own partial: Note = stream.next() {
        own _ = partial;
    }
    assert.equal(stream._span.is_closed(), true);
    assert.equal(stream.final().title, "Hi");
    assert.equal(stream.final().body, "there");
    assert.equal(stream.final().title, "Hi");
}

function abandon_partial_stream() -> baml.sync.Mutex<ai.stream._StreamState> {
    own abandoned = ExtractNote_stream("x", client = ChunkedStreamClient { chunks: ["{"] });
    abandoned._state.clone()
}

test "stream EOF caches parse failure and cleanup closes abandonment" {
    own bad = ExtractNote_stream("x", client = ChunkedStreamClient { chunks: ["invalid"] });
    while own partial: Note = bad.next() {
        own _ = partial;
    }
    assert.equal(bad._span.is_closed(), true);
    own errors = 0;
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
    own abandoned_state = abandon_partial_stream();
    baml.sys.collect_garbage();
    assert.equal(abandoned_state.with((s) -> { s._finished }), true);
}

function make_handoff_stream() -> ai.stream.Stream<Note> {
    ExtractNote_stream("x", client = ChunkedStreamClient { chunks: ["{\"title\": \"Hi\",", "\"body\": \"there\"}"] })
}

class StreamHolder {
    stream: ai.stream.Stream<Note>,
}

test "stream handoff retains lifetime through a spawned consumer" {
    own holder = StreamHolder { stream: make_handoff_stream() };
    own original_id = holder.stream._span.id();
    own result = scope {
        own task = spawn {
            own _ = holder.stream.next();
            assert.equal(holder.stream._span.id(), original_id);
            holder.stream.final()
        };
        await task
    };
    assert.equal(result.title, "Hi");
    assert.equal(holder.stream.final().body, "there");
    assert.equal(holder.stream._span.is_closed(), true);
}


class HookCounter {
    calls: baml.sync.Mutex<int>,

    function new() -> HookCounter throws never {
        HookCounter { calls: baml.sync.Mutex.new(0) }
    }

    function clone(self) -> HookCounter throws never {
        HookCounter { calls: self.calls.clone() }
    }

    function inc(self) -> void throws never {
        self.calls.with((c) -> {
        c += 1;
        })
    }

    function get(self) -> int throws never {
        self.calls.with((c) -> {
        c
        })
    }
}

function record_entry(input: string, counter: HookCounter, client: ai.Client?, on_event: ((ai.events.Event) -> void)?, settings: trace.Settings) -> trace.Options throws never {
    counter.inc();
    trace.span(inputs = true, output = true).context(metadata = { "entry": "direct" })
}

function HookedNote_spec(input: string, counter: HookCounter) -> ai.FunctionSpec<Note> {
    ai.FunctionSpec<Note> {
        spec_name: "HookedNote",
        target_function: HookedNote,
        args: { "input": input, "counter": counter.clone() },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Summarize ${input}. ${ctx.output_format()}`,
    }
}

/// baml:$trace=record_entry
function HookedNote(input: string, counter: HookCounter, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Note {
    HookedNote_spec(input = input, counter = counter).call(client = own client, on_event = own on_event)
}

function HookedNote_stream(input: string, counter: HookCounter, client: ai.stream.StreamingClient? = null, own on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<Note> {
    ai.stream.from_spec<Note>(HookedNote_spec(input = input, counter = counter), client = client, on_event = own on_event)
}

test "hooks run only on direct and pointer calls to their target" {
    own counter = HookCounter.new();
    own provider = ChunkedStreamClient { chunks: ["{\"title\":\"Hi\",\"body\":\"there\"}"] };
    // With telemetry disabled hooks are suppressed; compare paths to the first call.
    assert.equal(HookedNote("x", counter, client = provider.clone()).title, "Hi");
    own per_call = counter.get();
    own callable = HookedNote;
    assert.equal(callable("x", counter, client = provider.clone()).title, "Hi");
    assert.equal(counter.get(), per_call * 2);
    own spec = HookedNote_spec("x", counter);
    assert.equal(spec.call(client = provider.clone()).title, "Hi");
    assert.equal(ai.Agent.new(client = provider.clone()).run(spec).value.title, "Hi");
    assert.equal(HookedNote_stream("x", counter, client = provider).final().title, "Hi");
    assert.equal(counter.get(), per_call * 2);
    assert.equal(spec.arguments().has("client"), false);
    assert.equal(spec.arguments().has("on_event"), false);
}

test "stream claims its reservation and a second stream cannot reclaim it" {
    own reserved = trace.span(inputs = true, output = true).reserve();
    own stream = ai.stream.from_spec<Note>(ExtractNote_spec("x"), client = ChunkedStreamClient {
        chunks: ["{\"title\":\"Hi\",\"body\":\"there\"}"],
    }, $trace = reserved);
    if (stream._span.id() != null) {
        assert.equal(stream._span.id(), reserved.id());
    }
    assert.equal(stream.final().title, "Hi");
    own rejected = false;
    ai.stream.from_spec<Note>(ExtractNote_spec("x"), client = ChunkedStreamClient { chunks: [] }, $trace = reserved) catch_all_panics (e) {
        _ => { rejected = true; },
    };
    assert.equal(rejected, true);
}

test "independent spec executions preserve their argument map and reservations" {
    own provider = ChunkedStreamClient { chunks: ["{\"title\":\"Hi\",\"body\":\"there\"}"] };
    own spec = ExtractNote_spec("x");
    own first = trace.span().reserve();
    assert.equal(spec.call(client = provider.clone(), $trace = first).title, "Hi");
    assert.equal(spec.call(client = provider.clone(), $trace = trace.span().reserve()).title, "Hi");
    assert.equal(ai.Agent.new(client = own provider).run(spec, $trace = trace.span().reserve()).value.title, "Hi");
    assert.equal(spec.arguments().has("client"), false);
}

class PanickingStreamClient {
    implements ai.Client {
        function requested_model(self) -> string { "panicking" }
        function provider(self) -> string { "test" }
        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/panicking",
                headers: {},
                body: "{}",
            }
        }
        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            baml.sys.panic("stream read failed")
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            borrow _ = input;
            ai.stream.TurnStream.from_event_source(() -> {
                baml.sys.panic("stream read failed")
            })
        }
    }
}

test "stream panic closes its operation and rethrows the cached panic" {
    own stream = ExtractNote_stream("panic during read", client = PanickingStreamClient {});
    own caught = 0;
    stream.next() catch_all_panics (error) {
        own panic: baml.panics.UserPanic => {
            assert.equal(panic.message, "stream read failed");
            caught += 1;
        },
        _ => {},
    };
    assert.equal(stream._span.is_closed(), true);
    stream.final() catch_all_panics (error) {
        own panic: baml.panics.UserPanic => {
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

function InvalidClientNote(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Note {
    InvalidClientNote_spec(input = input).call(client = own client, on_event = own on_event)
}

test "client resolution failure consumes its eager reservation claim" {
    own reserved = trace.span().reserve();
    own failed = false;
    ai.stream.from_spec<Note>(InvalidClientNote_spec("bad client"), $trace = reserved) catch_all (error) {
        _ => { failed = true; },
    };
    assert.equal(failed, true);
    own rejected = false;
    ExtractNote("retry", client = ChunkedStreamClient { chunks: ["{}"] }, $trace = reserved) catch_all_panics (error) {
        _ => { rejected = true; },
    };
    assert.equal(rejected, true);
}
