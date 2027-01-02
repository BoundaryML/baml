// Offline LLM regressions for the schema-correction budget on the real ai.Agent.
// InvalidSchemaClient always returns a complete turn that cannot parse as int.

function SchemaAttemptSpec_spec() -> ai.FunctionSpec<int> {
    ai.FunctionSpec<int> {
        spec_name: "SchemaAttemptSpec",
        target_function: SchemaAttemptSpec,
        args: {},
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Return one integer. ${ctx.output_format()}`,
    }
}

function SchemaAttemptSpec(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> int {
    SchemaAttemptSpec_spec().call(client = own client, on_event = own on_event)
}

class InvocationProbe {
    count: baml.sync.Mutex<int>,

    function new() -> InvocationProbe throws never {
        InvocationProbe { count: baml.sync.Mutex.new(0) }
    }

    function clone(self) -> InvocationProbe throws never {
        InvocationProbe { count: self.count.clone() }
    }

    function inc(self) -> void throws never {
        self.count.with((c) -> {
        c += 1;
        })
    }

    function get(self) -> int throws never {
        self.count.with((c) -> {
        c
        })
    }
}

class InvalidSchemaClient {
    probe: InvocationProbe,

    implements ai.Client {
        function requested_model(self) -> string {
            "invalid-schema-client"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/schema-attempts",
                headers: {},
                body: "{}",
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            self.probe.inc();
            ai.ModelTurn { calls: [],
                child_turns: [],
                content: [ai.content.Text { text: "schema-mismatch" }],
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }
}

function run_invalid_schema(agent: ai.Agent) -> string {
    own _ = agent.run(SchemaAttemptSpec_spec());
    "accepted"
}

function schema_attempt_validation_message(schema_attempts: int) -> string {
    own _ = ai.Agent.new(schema_attempts = schema_attempts);
    "accepted"
}

test "default Agent makes one total schema attempt" {
    own probe = InvocationProbe.new();
    own scripted = InvalidSchemaClient { probe: probe.clone() };
    own agent = ai.Agent.new(client = own scripted);

    own raw_output = run_invalid_schema(agent) catch (e) {
        ai.errors.ParseFailed => e.raw_output,
    };

    assert.equal(raw_output, "schema-mismatch");
    assert.equal(probe.get(), 1)
}

test "configured Agent makes one total schema attempt" {
    own probe = InvocationProbe.new();
    own scripted = InvalidSchemaClient { probe: probe.clone() };
    own agent = ai.Agent.new(client = own scripted, schema_attempts = 1);

    own raw_output = run_invalid_schema(agent) catch (e) {
        ai.errors.ParseFailed => e.raw_output,
    };

    assert.equal(raw_output, "schema-mismatch");
    assert.equal(probe.get(), 1)
}

test "configured Agent makes two total schema attempts" {
    own probe = InvocationProbe.new();
    own scripted = InvalidSchemaClient { probe: probe.clone() };
    own agent = ai.Agent.new(client = own scripted, schema_attempts = 2);

    own raw_output = run_invalid_schema(agent) catch (e) {
        ai.errors.ParseFailed => e.raw_output,
    };

    assert.equal(raw_output, "schema-mismatch");
    assert.equal(probe.get(), 2)
}

test "configured Agent makes three total schema attempts" {
    own probe = InvocationProbe.new();
    own scripted = InvalidSchemaClient { probe: probe.clone() };
    own agent = ai.Agent.new(client = own scripted, schema_attempts = 3);

    own raw_output = run_invalid_schema(agent) catch (e) {
        ai.errors.ParseFailed => e.raw_output,
    };

    assert.equal(raw_output, "schema-mismatch");
    assert.equal(probe.get(), 3)
}

test "Agent rejects a non-positive schema attempt count" {
    own zero_message = schema_attempt_validation_message(0) catch (e) {
        baml.errors.InvalidArgument => e.message,
    };
    own negative_message = schema_attempt_validation_message(-1) catch (e) {
        baml.errors.InvalidArgument => e.message,
    };

    assert.equal(zero_message, "Agent schema_attempts must be at least 1");
    assert.equal(negative_message, "Agent schema_attempts must be at least 1")
}

test "Agent rejects a mutated schema attempt count before invoking" {
    own probe = InvocationProbe.new();
    own event_probe = InvocationProbe.new();
    own scripted = InvalidSchemaClient { probe: probe.clone() };
    own event_probe_cb = event_probe.clone();
    own on_event = (event: ai.events.Event) -> void |own event_probe_cb| {
        borrow _ = event;
        event_probe_cb.inc();
    };
    own agent = ai.Agent {
        ...ai.Agent.new(client = own scripted, on_event = own on_event),
        schema_attempts: 0,
    };

    own message = run_invalid_schema(agent) catch (e) {
        baml.errors.InvalidArgument => e.message,
    };

    assert.equal(message, "Agent schema_attempts must be at least 1");
    assert.equal(probe.get(), 0);
    assert.equal(event_probe.get(), 0)
}

// A plain call is the default Agent, so it never re-asks: one request, and the
// ParseFailed carries that first reply. The client scripts a different reply
// per invocation, so a second request would change `raw_output`.

class SequencedReplyClient {
    probe: InvocationProbe,
    replies: string[],

    implements ai.Client {
        function requested_model(self) -> string {
            "sequenced-reply-client"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/schema-attempts",
                headers: {},
                body: "{}",
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            own reply = self.replies.at(self.probe.get()) ?? "out-of-replies";
            self.probe.inc();
            ai.ModelTurn {
                calls: [],
                child_turns: [],
                content: [ai.content.Text { text: reply }],
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }
}

function sequenced_client(probe: InvocationProbe) -> SequencedReplyClient {
    SequencedReplyClient {
        probe: probe.clone(),
        replies: ["first-mismatch", "42"],
    }
}

function direct_call_raw_output(own client: ai.Client) -> string {
    own value = SchemaAttemptSpec(client = own client);
    `accepted ${value}`
}

function spec_call_raw_output(own client: ai.Client) -> string {
    own value = SchemaAttemptSpec_spec().call(client = own client);
    `accepted ${value}`
}

test "a spec's `.call` makes one request and throws the first reply" {
    own probe = InvocationProbe.new();
    own raw_output = direct_call_raw_output(sequenced_client(probe)) catch (e) {
        ai.errors.ParseFailed => e.raw_output,
    };

    assert.equal(raw_output, "first-mismatch");
    assert.equal(probe.get(), 1)
}

test "spec call makes one request and throws the first reply" {
    own probe = InvocationProbe.new();
    own raw_output = spec_call_raw_output(sequenced_client(probe)) catch (e) {
        ai.errors.ParseFailed => e.raw_output,
    };

    assert.equal(raw_output, "first-mismatch");
    assert.equal(probe.get(), 1)
}

test "opt-in re-ask on a spec recovers with the second reply" {
    own probe = InvocationProbe.new();
    own agent = ai.Agent.new(client = sequenced_client(probe), schema_attempts = 2);

    assert.equal(agent.run(SchemaAttemptSpec_spec()).value, 42);
    assert.equal(probe.get(), 2)
}
