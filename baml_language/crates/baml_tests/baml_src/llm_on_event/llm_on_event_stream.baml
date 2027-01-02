// Offline regressions for the unified `on_event` listener on the
// streaming path. A scripted streaming client replays a fixed event sequence, so the
// settle events (AssistantMessage, then Usage) and the recovered TurnMeta
// token counts are deterministic on both drain paths.

class StreamScript {
    events: baml.sync.Mutex<(ai.stream.Event | ai.stream.Done)[]>,

    implements ai.Client {
        function requested_model(self) -> string {
            "scripted-stream"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/x",
                headers: {},
                body: "{}",
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            ai.ModelTurn {
                child_turns: [],
                calls: [],
                content: [],
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            borrow _ = input;
            own events = self.events.clone();
            ai.stream.TurnStream.from_event_source(
                () -> |own events| {
                    match (own events.with((q) -> { q.shift() })) {
                        own ev: ai.stream.Event => [ev],
                        own d: ai.stream.Done => d,
                        null => ai.stream.Done {},
                    }
                },
                call = scripted_call(),
            )
        }
    }
}

function make_script() -> StreamScript {
    StreamScript {
        events: baml.sync.Mutex.new<(ai.stream.Event | ai.stream.Done)[]>([
            ai.stream.TextDelta {
                text: "{\"message\":",
            },
            ai.stream.TextDelta { text: " \"hi\"}" },
            ai.stream.TurnMeta {
                stop_reason: ai.content.StopReason.Complete,
                usage: ai.events.Usage {
                    input_tokens: 7,
                    output_tokens: 11,
                },
            },
            ai.stream.TurnDone {},
        ]),
    }
}

test "stream drained via next delivers settle events exactly once" {
    own probe = Probe.new();
    own probe_hook = probe.clone();
    own cb = (e: ai.events.Event) -> void |own probe_hook| {
        probe_hook.push(label_of(e));
    };
    own s = Greet_stream("world", client = make_script(), on_event = own cb);
    while (true) {
        match (s.next()) {
            borrow d: ai.stream.Done => {
                break;
            },
            _ => {},
        };
    }
    // extra pulls after Done must not re-emit
    own _ = s.next();
    own f = s.final();
    assert.equal(f.message, "hi");
    assert.equal(probe.values(), [
        "RunStarted",
        "AssistantMessage",
        "ModelCall",
    ])
}

test "stream drained via final recovers streamed usage" {
    own probe = Probe.new();
    own probe_hook = probe.clone();
    own cb = (e: ai.events.Event) -> void |own probe_hook| {
        match (e) {
            borrow c: ai.events.ModelCall => {
                probe_hook.push(
                    `ModelCall:${c.resolved_model.provider}/${c.resolved_model.model ?? "-"}:${c.usage?.input_tokens ?? -1}/${c.usage?.output_tokens ?? -1}`,
                );
            },
            _ => {
                probe_hook.push(label_of(e));
            },
        };
    };
    own s = Greet_stream("world", client = make_script(), on_event = own cb);
    own f = s.final();
    assert.equal(f.message, "hi");
    assert.equal(probe.values(), [
        "RunStarted",
        "AssistantMessage",
        "ModelCall:scripted/scripted-model:7/11",
    ])
}

test "throwing listener does not alter the stream result" {
    own cb = (e: ai.events.Event) -> void {
        throw baml.errors.InvalidArgument {
            message: "listener boom",
        };
    };
    own s = Greet_stream("world", client = make_script(), on_event = own cb);
    own f = s.final();
    assert.equal(f.message, "hi")
}
