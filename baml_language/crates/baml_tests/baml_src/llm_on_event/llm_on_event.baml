// Offline regressions for the unified `on_event` listener on the direct-call
// path and the explicit Agent. A scripted client returns a canned parseable
// reply so event order and counts are deterministic.

class Greeting {
    message: string,
}

function Greet_spec(name: string) -> ai.FunctionSpec<Greeting> {
    ai.FunctionSpec<Greeting> {
        spec_name: "Greet",
        target_function: Greet,
        args: { "name": name },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Greet ${name}.

        ${ctx.output_format()}
    `,
    }
}

function Greet(name: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Greeting {
    Greet_spec(name = name).call(client = own client, on_event = own on_event)
}

function Greet_stream(name: string, client: ai.stream.StreamingClient? = null, own on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<Greeting> {
    ai.stream.from_spec<Greeting>(Greet_spec(name = name), client = client, on_event = own on_event)
}

function Greet_render_prompt(name: string) -> ai.Prompt {
    Greet_spec(name = name).prompt()
}

function Greet_build_request(name: string, client: ai.Client? = null) -> baml.http.Request {
    Greet_spec(name = name).build_request(client = client)
}

class Probe {
    labels: baml.sync.Mutex<string[]>,

    implements baml.Clone {}

    function new() -> Probe {
        Probe { labels: baml.sync.Mutex.new<string[]>([]) }
    }

    function push(self, label: string) -> void {
        self.labels.with((ls) -> {
        ls.push(label);
        })
    }

    function values(self) -> string[] {
        self.labels.with((ls) -> {
        ls.clone()
        })
    }
}

class ScriptedClient {
    implements ai.Client {
        function requested_model(self) -> string {
            "scripted"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request { method: "POST", url: "https://example.invalid/x", headers: {}, body: "{}" }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            ai.internal.with_own_call(
                ai.ModelTurn { calls: [],
                    child_turns: [],
                    content: [ai.content.Text { text: "{\"message\": \"hi\"}" }],
                    stop_reason: ai.content.StopReason.Complete,
                },
                scripted_call(),
                ai.events.Usage { input_tokens: 3, output_tokens: 5, cached_input_tokens: null, reasoning_tokens: null },
                "scripted-model",
                null,
            )
        }
    }
}

/// The record of one scripted model call, with no HTTP exchange behind it.
function scripted_call() -> ai.events.ModelCall {
    ai.events.ModelCall {
        resolved_model: ai.events.ModelKey { provider: "scripted", model: "scripted-model" },
        usage: null,
        timing: ai.events.Timing { start_time: null, duration: null, ttft: null },
        http_request: null,
        http_response: null,
        sse_responses: null,
    }
}

function label_of(e: ai.events.Event) -> string {
    match (e) {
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

test "direct call delivers events in journal order" {
    own probe = Probe.new();
    own probe_hook = probe.clone();
    own cb = (e: ai.events.Event) -> void |own probe_hook| {
        probe_hook.push(label_of(e));
    };
    own g = Greet("world", client = ScriptedClient {  }, on_event = own cb);
    assert.equal(g.message, "hi");
    assert.equal(probe.values(), ["RunStarted", "AssistantMessage", "ModelCall", "FinalProduced"])
}

test "throwing listener does not alter the direct-call result" {
    own cb = (e: ai.events.Event) -> void {
        throw baml.errors.InvalidArgument { message: "listener boom" }
    };
    own g = Greet("world", client = ScriptedClient {  }, on_event = own cb);
    assert.equal(g.message, "hi")
}

test "explicit Agent accepts and swallows a throwing listener" {
    own probe = Probe.new();
    own probe_hook = probe.clone();
    own cb = (e: ai.events.Event) -> void |own probe_hook| {
        probe_hook.push(label_of(e));
        throw baml.errors.InvalidArgument { message: "listener boom" }
    };
    own agent = ai.Agent.new(client = ScriptedClient {  }, on_event = own cb);
    own out = agent.run(Greet_spec("world"));
    assert.equal(out.value.message, "hi");
    assert.equal(probe.values(), ["RunStarted", "AssistantMessage", "ModelCall", "FinalProduced"])
}

// ─── content blocks: constructors and the text projection ────────────────────

// `new` wraps text in one block, `of` wraps bare values, `text()` joins the
// text blocks with a `[kind]` placeholder per media block.
function content_block_projections() -> string {
    own png = root.llm_mock.media_png();
    own user = ai.events.UserMessage.of(["look: ", png.clone(), " ok"]);
    own plain = ai.events.UserMessage.new("hi");
    own done = ai.events.ToolCompleted.new("t1", `{"k":1}`);
    own shot = ai.events.ToolCompleted.of("t2", [png]);
    [
        user.text(),
        user.content.length().to_string(),
        user.metadata.length().to_string(),
        plain.text(),
        done.text(),
        shot.text(),
        shot.content.length().to_string(),
    ].join("|")
}

test "content_block_projections" {
    assert.equal(content_block_projections(), `look: [image] ok|3|0|hi|{"k":1}|[image]|1`)
}

// `ai.wire.degrade_tool_media` is the Degrade every text-only-result client
// lowers through: the media a result cannot carry leaves it and follows the
// whole run of results as one user turn, the results stay contiguous, and a
// media-only result keeps a placeholder instead of becoming empty. A kind the
// client carries stays where it was.
function degraded_journal_shape(carries: string[]) -> string {
    own j = root.llm_mock.parallel_media_journal("x", root.llm_mock.media_mp3());
    own labels: string[] = [];
    own degraded = ai.wire.degrade_tool_media(j, carries);
    for (borrow e in degraded.entries()) {
        match (e) {
            borrow a: ai.events.AssistantMessage => {
                labels.push("assistant");
                null
            },
            borrow c: ai.events.ToolCompleted => {
                labels.push(`tool:${c.id}:${c.text()}:${c.content.length()}`);
                null
            },
            borrow u: ai.events.UserMessage => {
                labels.push(`user:${u.text()}:${u.content.length()}`);
                null
            },
            _ => {
                labels.push("other");
                null
            },
        };
    }
    labels.join("|")
}

test "degrade_tool_media_attaches_after_the_run_of_results" {
    assert.equal(
        degraded_journal_shape([]),
        `assistant|tool:call_media:[audio]:1|tool:call_text:sunny in SF:1|user:${root.llm_mock.degrade_note("capture")}[audio]:2`,
    )
}

test "degrade_tool_media_keeps_carried_media_in_place" {
    assert.equal(
        degraded_journal_shape(["audio"]),
        `assistant|tool:call_media:[audio]:1|tool:call_text:sunny in SF:1`,
    )
}

// The harness CLIs fold the journal into one message: every turn as labeled
// text, in order, with media kept in place for the client to attach.
function claude_code_transcript_with_media() -> string {
    ai.internal
        .transcript(root.llm_mock.media_journal("claude-code/opus", root.llm_mock.media_png()))
        .map((part: ai.internal.HarnessPart) -> string {
            match (part) {
                borrow text: string => text,
                _ => "<media>",
            }
        })
        .join("")
}

test "claude_code_transcript_with_media" {
    assert.contains(
        claude_code_transcript_with_media(),
        "tool result id=call_text is_error=false: sunny in SF\ntool result id=call_media is_error=false: captured:<media>\nuser: Screenshot after the tool ran:<media>",
    )
}

// Tool-call ids, names, and tool descriptions are arbitrary text: the Claude
// Code prompt must serialize them as JSON, not interpolate them into it.
function claude_code_tricky_echo(args: map<string, unknown>) -> string {
    "unused"
}

function claude_code_tool_catalog_json() -> json {
    own schema: map<string, unknown> = {};
    own _ = schema.set("type", "object");
    own tb = ai.tools.Toolbox.new(
        [ai.tools.raw_tool("echo", "say \"hi\"\nthen \\ stop", own schema, claude_code_tricky_echo)],
    );
    own protocol = claude_code.internal.tool_protocol(tb);
    baml.json.parse(protocol.split("(request via outcome.calls only):")[1].trim())
}

test "claude_code_tool_catalog_escapes_descriptions" {
    own catalog = claude_code_tool_catalog_json();
    assert.equal(baml.json.path<string>(catalog, "[0].name"), "echo");
    assert.equal(baml.json.path<string>(catalog, "[0].description"), "say \"hi\"\nthen \\ stop");
    assert.equal(baml.json.path<string>(catalog, "[0].parameters.type"), "object");
}

function claude_code_tool_call_json() -> json {
    own args: map<string, unknown> = {};
    own _ = args.set("q", "a \"quoted\" arg");
    own j = ai.Journal {
        log: [
            ai.events.AssistantMessage {
                content: [ai.content.ToolUse { id: "call\"1", name: "look\nup", args: args }],
                resolved_model: ai.events.ModelKey { provider: "claude-code", model: "opus" },
                requested_model: "opus",
            },
        ],
    };
    own text = ai.internal
        .transcript(j)
        .map((part: ai.internal.HarnessPart) -> string {
            match (part) {
                borrow text: string => text,
                _ => "",
            }
        })
        .join("");
    baml.json.parse(text.split("assistant tool_call: ")[1])
}

test "claude_code_transcript_escapes_tool_calls" {
    own call = claude_code_tool_call_json();
    assert.equal(baml.json.path<string>(call, ".id"), "call\"1");
    assert.equal(baml.json.path<string>(call, ".name"), "look\nup");
    assert.equal(baml.json.path<string>(call, ".args.q"), "a \"quoted\" arg");
}
