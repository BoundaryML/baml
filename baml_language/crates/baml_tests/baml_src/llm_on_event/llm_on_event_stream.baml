// Offline regressions for the unified `on_event` listener on the
// streaming path. A scripted streaming client replays a fixed event sequence, so the
// settle events (AssistantMessage, then Usage) and the recovered TurnMeta
// token counts are deterministic on both drain paths.

class StreamScript {
    events: (ai.stream.Event | ai.stream.Done)[],
    cursor: int,

    implements ai.Client {
        function requested_model(self) -> string {
            "scripted-stream"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            own _ = input;
            baml.http.Request { method: "POST", url: "https://example.invalid/x", headers: {}, body: "{}" }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            own _ = input;
            ai.ModelTurn { child_turns: [], calls: [], content: [], stop_reason: ai.content.StopReason.Complete }
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            own _ = input;
            ai.stream.TurnStream.from_event_source(
                () -> {
                    own e = self.events.at(self.cursor);
                    self.cursor += 1;
                    match (e) {
                        own ev: ai.stream.Event => [ev],
                        own d: ai.stream.Done => d,
                        null => ai.stream.Done {  },
                    }
                },
                call = scripted_call(),
            )
        }
    }
}

function make_script() -> StreamScript {
    StreamScript {
        events: [
            ai.stream.TextDelta { text: "{\"message\":" },
            ai.stream.TextDelta { text: " \"hi\"}" },
            ai.stream.TurnMeta {
                stop_reason: ai.content.StopReason.Complete,
                usage: ai.events.Usage { input_tokens: 7, output_tokens: 11 },
            },
            ai.stream.TurnDone {  },
        ],
        cursor: 0,
    }
}

test "stream drained via next delivers settle events exactly once" {
    own probe = Probe { labels: [] };
    own cb = (e: ai.events.Event) -> void {
        probe.labels.push(label_of(e));
    };
    own s = Greet_stream("world", client = make_script(), on_event = cb);
    while (true) {
        match (s.next()) {
            own d: ai.stream.Done => {
                break;
            },
            _ => {},
        };
    }
    // extra pulls after Done must not re-emit
    own _ = s.next();
    own f = s.final();
    assert.equal(f.message, "hi");
    assert.equal(probe.labels, ["RunStarted", "AssistantMessage", "ModelCall"])
}

test "stream drained via final recovers streamed usage" {
    own probe = Probe { labels: [] };
    own cb = (e: ai.events.Event) -> void {
        match (e) {
            own c: ai.events.ModelCall => {
                probe.labels.push(
                    `ModelCall:${c.resolved_model.provider}/${c.resolved_model.model ?? "-"}:${c.usage?.input_tokens ?? -1}/${c.usage?.output_tokens ?? -1}`,
                );
            },
            _ => {
                probe.labels.push(label_of(e));
            },
        };
    };
    own s = Greet_stream("world", client = make_script(), on_event = cb);
    own f = s.final();
    assert.equal(f.message, "hi");
    assert.equal(probe.labels, ["RunStarted", "AssistantMessage", "ModelCall:scripted/scripted-model:7/11"])
}

test "throwing listener does not alter the stream result" {
    own cb = (e: ai.events.Event) -> void {
        throw baml.errors.InvalidArgument { message: "listener boom" }
    };
    own s = Greet_stream("world", client = make_script(), on_event = cb);
    own f = s.final();
    assert.equal(f.message, "hi")
}
