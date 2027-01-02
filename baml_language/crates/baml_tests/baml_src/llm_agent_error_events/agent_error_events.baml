// The `on_event` listener of an `ai.Agent` run that ends with an error.
//
// A run records every turn in its journal before it judges the turn: the reply
// that did not parse, the turn the model cut short, the refusal. The listener
// gets every event that is in the journal when the run ends, in journal order
// and one time each, whether the run returns or throws. There is no event for
// the failure itself: a failed run ends with the error, a good one with
// `FinalProduced`.
//
// The scripted client plays one step of its script for each turn: a text to
// answer with, a stop reason, a tool call, or a throw.
//
// Per the corpus convention every case body is a top-level `function` and the
// `test` block only asserts.

class AeeValue {
    value: int,
}

function AeeExtract_spec(text: string, own toolbox: ai.tools.Toolbox? = null) -> ai.FunctionSpec<AeeValue> {
    ai.FunctionSpec<AeeValue> {
        spec_name: "AeeExtract",
        target_function: AeeExtract,
        args: { "text": text },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: toolbox ?? ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        ${text}

        ${ctx.output_format()}
    `,
    }
}

function AeeExtract(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> AeeValue {
    AeeExtract_spec(text = text).call(client = own client, on_event = own on_event)
}

class AeeScriptedClient {
    script: string[],
    turn: baml.sync.Mutex<int>,
    with_usage: bool,

    implements ai.Client {
        function requested_model(self) -> string {
            "agent-error-events-client"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request { method: "POST", url: "https://example.invalid/agent-error-events", headers: {}, body: "{}" }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            own cur_turn = self.turn.with((t) -> {
                own cur = t;
                t += 1;
                cur
            });
            own step = self.script.at(cur_turn) ?? "throw";
            if (step == "throw") {
                throw ai.errors.InvalidRequest {
                    provider: "agent-error-events-client",
                    status_code: 400,
                    detail: "scripted failure",
                    raw_body: null,
                }
            }
            own content: ai.content.ModelBlock[] = [];
            own stop_reason: ai.content.StopReason = ai.content.StopReason.Complete;
            if (step == "max_tokens") {
                content.push(ai.content.Text { text: "{\"value\": " });
                stop_reason = ai.content.StopReason.MaxTokens;
            } else if (step == "refused") {
                content.push(ai.content.Text { text: "I will not answer that." });
                stop_reason = ai.content.StopReason.Refused;
            } else if (step == "tool") {
                own args: map<string, unknown> = { "reason": "scripted" };
                content.push(ai.content.ToolUse { id: `call_${cur_turn + 1}`, name: "aee_failing_tool", args: args });
                stop_reason = ai.content.StopReason.ToolUse;
            } else {
                content.push(ai.content.Text { text: step });
            }
            own turn = ai.ModelTurn { child_turns: [], calls: [], content: content, stop_reason: stop_reason };
            if (self.with_usage) {
                ai.internal.with_own_call(
                    own turn,
                    ai.events.ModelCall {
                        resolved_model: ai.events.ModelKey { provider: "agent-error-events-client", model: null },
                        usage: null,
                        timing: ai.events.Timing { start_time: null, duration: null, ttft: null },
                        http_request: null,
                        http_response: null,
                        sse_responses: null,
                    },
                    ai.events.Usage { input_tokens: 3, output_tokens: 5, cached_input_tokens: null, reasoning_tokens: null },
                    "agent-error-events-model",
                    null,
                )
            } else {
                turn
            }
        }
    }
}

function aee_label(event: ai.events.Event) -> string {
    match (event) {
        borrow x: ai.events.RunStarted => "RunStarted",
        borrow x: ai.events.UserMessage => "UserMessage",
        borrow x: ai.events.AssistantMessage => "AssistantMessage",
        borrow x: ai.events.ToolRequested => "ToolRequested",
        borrow x: ai.events.ToolCompleted => "ToolCompleted",
        borrow x: ai.events.ToolFailed => "ToolFailed",
        borrow x: ai.events.ModelCall => "ModelCall",
        borrow x: ai.events.FinalProduced => "FinalProduced",
    }
}

function aee_failing_tool(reason: string) -> string {
    throw baml.errors.InvalidArgument { message: `the tool failed: ${reason}` }
}

class AeeProbe {
    labels: baml.sync.Mutex<string[]>,

    implements baml.Clone {}

    function new() -> AeeProbe {
        AeeProbe { labels: baml.sync.Mutex.new<string[]>([]) }
    }

    function push(self, label: string) -> void {
        self.labels.with((ls) -> {
        ls.push(label);
        })
    }

    function join(self, sep: string) -> string {
        self.labels.with((ls) -> {
        ls.join(sep)
        })
    }
}

/// Runs the script and returns `<how the run ended>: <the labels the listener
/// got>`. A good run also checks the listener against the journal it returns.
function aee_run(
    script: string[],
    schema_attempts: int,
    max_steps: int,
    tool_errors: ai.tools.ErrorMode,
    with_usage: bool,
) -> string {
    own probe = AeeProbe.new();
    own probe_hook = probe.clone();
    own listen = (event: ai.events.Event) -> void |own probe_hook| {
        probe_hook.push(aee_label(event));
    };
    own agent = ai.Agent.new(
        client = AeeScriptedClient { script: script.clone(), turn: baml.sync.Mutex.new(0), with_usage: with_usage },
        schema_attempts = schema_attempts,
        max_steps = max_steps,
        tool_errors = tool_errors,
        on_event = own listen,
    );
    own spec = AeeExtract_spec(
        "How many?",
        toolbox = ai.tools.Toolbox.new(
            [ai.tools.tool(aee_failing_tool, name = "aee_failing_tool", description = "Always fails.")],
        ),
    );
    own ended = aee_end_of_run(agent, spec, probe);
    `${ended}: ${probe.join(",")}`
}

function aee_end_of_run(agent: ai.Agent, spec: ai.FunctionSpec<AeeValue>, probe: AeeProbe) -> string {
    own result = agent.run(spec) catch_all (e) {
        own failed: ai.errors.ParseFailed => {
            return "ParseFailed";
        },
        own failed: ai.errors.FinishReasonError => {
            return "FinishReasonError";
        },
        own failed: ai.errors.Refused => {
            return "Refused";
        },
        own failed: ai.errors.InvalidRequest => {
            return "InvalidRequest";
        },
        own failed: ai.errors.ToolFailedError => {
            return "ToolFailedError";
        },
        own failed: ai.errors.StepBudgetExceeded => {
            return "StepBudgetExceeded";
        },
        _ => {
            return `other: ${e.to_string()}`;
        },
    };
    own journal = result.journal.entries().map((event) -> { aee_label(event) });
    if (journal.join(",") == probe.join(",")) {
        `value ${result.value.value}`
    } else {
        `the listener and the journal differ: ${journal.join(",")}`
    }
}

function aee_text_run(script: string[], schema_attempts: int) -> string {
    aee_run(script, schema_attempts, 12, ai.tools.ErrorMode.Report, false)
}

test "a good run delivers the journal and ends with FinalProduced" {
    assert.equal(aee_text_run([`{"value": 1}`], 1), "value 1: RunStarted,AssistantMessage,FinalProduced")
}

test "a reply that does not parse is delivered before ParseFailed" {
    assert.equal(aee_text_run(["prose"], 1), "ParseFailed: RunStarted,AssistantMessage")
}

test "every failed schema attempt is delivered, with its correction request" {
    assert.equal(
        aee_text_run(["prose", "more prose", "still prose"], 3),
        "ParseFailed: RunStarted,AssistantMessage,UserMessage,AssistantMessage,UserMessage,AssistantMessage",
    );
    // A repaired run delivers the failed attempt once, and matches its journal.
    assert.equal(
        aee_text_run(["prose", `{"value": 2}`], 2),
        "value 2: RunStarted,AssistantMessage,UserMessage,AssistantMessage,FinalProduced",
    )
}

test "a cut-short turn and a refusal are delivered before their errors" {
    assert.equal(aee_text_run(["max_tokens"], 2), "FinishReasonError: RunStarted,AssistantMessage");
    assert.equal(aee_text_run(["refused"], 2), "Refused: RunStarted,AssistantMessage")
}

test "the usage of a failed turn is delivered with it" {
    assert.equal(
        aee_run(["prose"], 1, 12, ai.tools.ErrorMode.Report, true),
        "ParseFailed: RunStarted,AssistantMessage,ModelCall",
    )
}

test "a client that throws leaves the earlier attempts delivered" {
    // The first attempt is on the record when the second invocation throws.
    assert.equal(aee_text_run(["prose", "throw"], 2), "InvalidRequest: RunStarted,AssistantMessage,UserMessage");
    // Nothing but the start of the run is on the record when the first throws.
    assert.equal(aee_text_run(["throw"], 2), "InvalidRequest: RunStarted")
}

test "a tool failure that ends the run is delivered once" {
    assert.equal(
        aee_run(["tool"], 2, 12, ai.tools.ErrorMode.Raise, false),
        "ToolFailedError: RunStarted,AssistantMessage,ToolRequested,ToolFailed",
    )
}

test "a run that spends its steps has delivered every step" {
    assert.equal(
        aee_run(["tool", "tool"], 2, 2, ai.tools.ErrorMode.Report, false),
        "StepBudgetExceeded: RunStarted,AssistantMessage,ToolRequested,ToolFailed,AssistantMessage,ToolRequested,ToolFailed",
    )
}
