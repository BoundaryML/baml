// Part 2 wire-record regressions: the ModelCall rides the journal to the
// listener per attempt (test 6), and a retry's failed attempts record their
// calls oldest-first (test 7).

class WireClient {
    implements ai.Client {
        function requested_model(self) -> string {
            "wire-scripted"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request { method: "POST", url: "https://example.invalid/w", headers: {}, body: "{}" }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            ai.ModelTurn {
                child_turns: [],
                calls: [
                    ai.events.ModelCall {
                        resolved_model: ai.events.ModelKey { provider: "scripted", model: null },
                        usage: null,
                        timing: ai.events.Timing {
                            start_time: baml.time.Instant.from_timestamp_milliseconds(1000n),
                            duration: baml.time.Duration.from_milliseconds(42n),
                            ttft: null,
                        },
                        http_request: null,
                        http_response: ai.events.HttpResponse { status: 200, headers: {}, body: null },
                        sse_responses: null,
                    },
                ],
                content: [ai.content.Text { text: "{\"message\": \"hi\"}" }],
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }
}

class FlakyClient {
    fails_left: baml.sync.Mutex<int>,

    implements ai.Client {
        function requested_model(self) -> string {
            "flaky"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request { method: "POST", url: "https://example.invalid/f", headers: {}, body: "{}" }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            own should_fail = self.fails_left.with((n) -> {
                if (n > 0) {
                    n -= 1;
                    true
                } else {
                    false
                }
            });
            if (should_fail) {
                throw ai.errors.classify_http("flaky", 503, "unavailable")
            }
            ai.ModelTurn {
                child_turns: [],
                calls: [],
                content: [ai.content.Text { text: "{\"message\": \"ok\"}" }],
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }
}

test "successful wire record is delivered after AssistantMessage" {
    own probe = Probe.new();
    own probe_hook = probe.clone();
    own cb = (e: ai.events.Event) -> void |own probe_hook| {
        match (e) {
            borrow c: ai.events.ModelCall => {
                probe_hook.push(`ModelCall:${c.resolved_model.provider}`);
            },
            _ => {
                probe_hook.push(label_of(e));
            },
        };
    };
    own g = Greet("world", client = WireClient {  }, on_event = own cb);
    assert.equal(g.message, "hi");
    assert.equal(probe.values(), ["RunStarted", "AssistantMessage", "ModelCall:scripted", "FinalProduced"])
}

test "a retry's failed attempts record their calls oldest first" {
    own probe = Probe.new();
    own probe_hook = probe.clone();
    own cb = (e: ai.events.Event) -> void |own probe_hook| {
        match (e) {
            borrow c: ai.events.ModelCall => {
                own status = c.http_response?.status ?? -1;
                probe_hook.push(`ModelCall:${status}`);
            },
            _ => {
                probe_hook.push(label_of(e));
            },
        };
    };
    own retry = ai.clients.Retry.new(inner = FlakyClient { fails_left: baml.sync.Mutex.new(2) }, max_attempts = 3);
    own g = Greet("world", client = own retry, on_event = own cb);
    assert.equal(g.message, "ok");
    assert.equal(
        probe.values(),
        ["RunStarted", "AssistantMessage", "ModelCall:503", "ModelCall:503", "FinalProduced"],
    )
}
