// Native regression coverage for ai.Runner dispatch and TurnStream batching.

// This function only mints a spec; the tests never call the provider.
function SpecDonor_spec(x: int) -> ai.FunctionSpec<int> {
    ai.FunctionSpec<int> {
        spec_name: "SpecDonor",
        target_function: SpecDonor,
        args: { "x": x },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Echo ${x}. ${ctx.output_format()}`,
    }
}

function SpecDonor(x: int, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> int {
    SpecDonor_spec(x = x).call(client = own client, on_event = own on_event)
}

class CannedRunner {
    payload: string,

    implements ai.Runner {
        type Error = baml.errors.ParseError | baml.errors.LlmClient;

        function run<Out>(self, spec: ai.FunctionSpec<Out>) -> ai.RunResult<Out> {
            ai.RunResult {
                value: sap.parse<Out>(self.payload),
                journal: ai.Journal.new(spec),
                usage: [],
            }
        }
    }
}

function drive(
    r: ai.Runner<Error = baml.errors.ParseError | baml.errors.LlmClient>,
    spec: ai.FunctionSpec<int>,
) -> int throws baml.errors.ParseError | baml.errors.LlmClient {
    r.run(spec).value
}

function make_backlog(n: int) -> ai.stream.TurnStream {
    own pending: ai.stream.Event[] = [];
    own i = 0;
    while (i < n) {
        pending.push(ai.stream.TextDelta { text: `chunk${i};` });
        i = i + 1;
    }
    pending.push(ai.stream.TurnDone {  });
    ai.stream.TurnStream {
        _event_source: null,
        _sse: null,
        _decode: null,
        _chunks: [],
        _cursor: 0,
        _pending: pending,
        _pcursor: 0,
        _text: "",
        _stop_reason: null,
        _usage: null,
        _done: false,
        _require_terminal: null,
        _saw_terminal: false,
        _wire_call: null,
        _requested_model: null,
        _child_turns: [],
        _call_started: null,
        _ttft_from: null,
        _first_token_timeout: null,
        _stream_token_timeout: null,
        _content_deltas: 0,
        _token_waited: baml.time.Duration.from_nanoseconds(0),
        _capture_sse: false,
    }
}

test "agent_implements_runner_and_custom_runners_dispatch" {
    own out = drive(CannedRunner { payload: "7" }, SpecDonor_spec(x = 1));
    assert.equal(out, 7);

    // Static conformance: the default Agent is assignable to Runner.
    own runner: ai.Runner<
        Error = baml.errors.InvalidArgument
            | baml.errors.Timeout
            | baml.errors.UnknownError
            | reflect.errors.CompilationError
            | ai.errors.Failure
    > = ai.Agent.new();
    assert.not_null(runner)
}

test "turnstream_backlog_drains_in_one_batch_with_boundaries" {
    own stream = make_backlog(100);
    match (stream.next()) {
        borrow batch: string[] => {
            assert.equal(batch.length(), 100);
            assert.equal(batch.at(0) ?? "", "chunk0;");
            assert.equal(batch.at(99) ?? "", "chunk99;");
            null
        },
        _ => throw "expected a batch on the first pull",
    };
    match (stream.next()) {
        borrow done: ai.stream.Done => null,
        _ => throw "expected Done on the second pull",
    };
    match (stream.next()) {
        borrow done: ai.stream.Done => null,
        _ => throw "next() after Done must keep returning Done",
    }
}

test "turnstream_scripted_chunks_stay_per_chunk" {
    own stream = ai.stream.TurnStream.from_chunks(["a", "b"]);
    match (stream.next()) {
        borrow batch: string[] => assert.equal(batch, ["a"]),
        _ => throw "expected a batch",
    };
    match (stream.next()) {
        borrow batch: string[] => assert.equal(batch, ["b"]),
        _ => throw "expected a batch",
    };
    match (stream.next()) {
        borrow done: ai.stream.Done => null,
        _ => throw "expected Done",
    }
}
