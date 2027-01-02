// A reflected tool aligns a model's arguments to its handler's parameters.
//
// A provider hands the arguments over as parsed JSON: a class is a map, an
// enum a string, a list a list of json. `reflect.call_any` takes values of the
// parameter types, so `Tool.call` first reads the JSON as one class whose
// fields are the parameters (`sap.coerce`), under the names the tool
// schema shows. Before this, only a tool whose parameters were all scalars
// could be called from a model's output.
//
// Per the corpus convention every case body is a top-level `function` and the
// `test` block only asserts.

enum ToolArgGymType {
    COMMERCIAL,
    @sap.Alias(name = "garage-gym")
    GARAGE,
}

class ToolArgGym {
    @sap.Alias(name = "label")
    name: string,
    gym_type: ToolArgGymType,
    tags: string[],
    @sap.Skip
    notes: string,
}

class ToolArgPlan {
    title: string,
    gyms: ToolArgGym[],
}

// The same fields as `ToolArgGym`, and a different class.
class ToolArgLookalike {
    name: string,
    gym_type: ToolArgGymType,
    tags: string[],
    notes: string,
}

function tool_arg_kind(kind: ToolArgGymType) -> string {
    kind.to_string()
}

function tool_arg_lists(tags: string[], counts: map<string, int>) -> string {
    `${tags.join("+")}|${counts.get("a") ?? -1}`
}

function tool_arg_gym(gym: ToolArgGym) -> string {
    `${gym.name}|${gym.gym_type.to_string()}|${gym.tags.join("+")}|[${gym.notes}]`
}

function tool_arg_plan(plan: ToolArgPlan) -> string {
    `${plan.title}|${plan.gyms.map((gym) -> { gym.name }).join("+")}`
}

function tool_arg_scalars(q: string, n: int, x: float, on: bool, note: string?) -> string {
    `${q}|${n}|${x}|${on}|${note ?? "none"}`
}

function tool_arg_limit(q: string, limit: int = 10) -> string {
    `${q}|${limit}`
}

function tool_arg_open(n: int, extra: unknown) -> string {
    own written = baml.json.stringify(extra) catch_all (e) {
        _ => "unserializable",
    };
    `${n}|${written.length()}`
}

function tool_arg_when(at: baml.time.Instant) -> string {
    at.to_string()
}

function tool_arg_when_or_text(at: baml.time.Instant | string) -> string {
    match (at) {
        borrow instant: baml.time.Instant => `instant ${instant.to_string()}`,
        borrow text: string => `string ${text}`,
    }
}

/// The arguments as a provider hands them over: parsed JSON.
function tool_arg_from_model(text: string) -> map<string, unknown> {
    own parsed = baml.json.parse(text) catch (e) {
        _ => baml.sys.panic("the test arguments are JSON"),
    };
    baml.json.to<map<string, unknown>>(parsed) catch (e) {
        _ => baml.sys.panic("the test arguments are an object"),
    }
}

/// What a call of the reflected tool for `handler` returns, or how it fails.
function tool_arg_call(own handler: reflect.AnyFunction, own args: map<string, unknown>) -> string {
    ai.tools.tool(own handler).call(own args) catch_all (e) {
        own bad: baml.errors.InvalidArgument => `InvalidArgument: ${bad.message}`,
        _ => "another error",
    }
}

function tool_arg_model_call(own handler: reflect.AnyFunction, text: string) -> string {
    tool_arg_call(own handler, tool_arg_from_model(text))
}

test "an enum argument is read under the name the schema shows" {
    assert.equal(
        tool_arg_model_call(tool_arg_kind, `{"kind": "garage-gym"}`),
        `"GARAGE"`,
    );
    assert.equal(
        tool_arg_model_call(tool_arg_kind, `{"kind": "COMMERCIAL"}`),
        `"COMMERCIAL"`,
    )
}

test "list and map arguments take their element types" {
    assert.equal(
        tool_arg_model_call(tool_arg_lists, `{"tags": ["a", "b"], "counts": {"a": 2}}`),
        `"a+b|2"`,
    )
}

test "a class argument is read with its aliases, and its skipped field is not read" {
    assert.equal(
        tool_arg_model_call(
            tool_arg_gym,
            `{"gym": {"label": "Home", "gym_type": "garage-gym", "tags": ["barbell"], "notes": "sent"}}`,
        ),
        `"Home|GARAGE|barbell|[]"`,
    )
}

test "a class argument reaches the classes inside it" {
    assert.equal(
        tool_arg_model_call(
            tool_arg_plan,
            `{"plan": {"title": "Week", "gyms": [{"label": "Home", "gym_type": "garage-gym", "tags": []}, {"label": "Work", "gym_type": "COMMERCIAL", "tags": []}]}}`,
        ),
        `"Week|Home+Work"`,
    )
}

test "scalar arguments keep their values" {
    assert.equal(
        tool_arg_model_call(
            tool_arg_scalars,
            `{"q": "hi", "n": 3, "x": 2, "on": true, "note": null}`,
        ),
        `"hi|3|2.0|true|none"`,
    )
}

test "a defaulted parameter keeps its default when the model leaves it out" {
    assert.equal(
        tool_arg_model_call(tool_arg_limit, `{"q": "hi"}`),
        `"hi|10"`,
    );
    assert.equal(
        tool_arg_model_call(tool_arg_limit, `{"q": "hi", "limit": 3}`),
        `"hi|3"`,
    )
}

test "an unknown parameter receives the argument as it arrived" {
    assert.equal(
        tool_arg_model_call(tool_arg_open, `{"n": 7, "extra": {"a": [1, 2]}}`),
        `"7|11"`,
    )
}

// BAML code that calls a tool passes values it already holds. They go to the
// handler as they are: nothing is written out and read back.

function tool_arg_typed_value() -> string {
    own gym = ToolArgGym {
        name: "Typed",
        gym_type: ToolArgGymType.GARAGE,
        tags: ["t"],
        notes: "kept",
    };
    tool_arg_call(tool_arg_gym, { "gym": gym })
}

test "an argument that is already a value of its parameter's type is passed as it is" {
    assert.equal(tool_arg_typed_value(), `"Typed|GARAGE|t|[kept]"`)
}

// A value that is not JSON and not of the parameter's type is not converted,
// whatever its shape.

function tool_arg_lookalike() -> string {
    own other = ToolArgLookalike {
        name: "Other",
        gym_type: ToolArgGymType.GARAGE,
        tags: [],
        notes: "",
    };
    tool_arg_call(tool_arg_gym, { "gym": other })
}

class ToolArgNode {
    name: string,
    next: ToolArgNode?,
}

function tool_arg_nodes(nodes: ToolArgNode[]) -> string {
    `${nodes.length()}`
}

function tool_arg_untyped_list() -> string {
    own node = ToolArgNode {
        name: "a",
        next: null,
    };
    own untyped: unknown[] = [node];
    tool_arg_call(tool_arg_nodes, { "nodes": untyped })
}

test "a value of another class is rejected, not converted" {
    assert.is_true(
        tool_arg_lookalike().starts_with("InvalidArgument: invalid arguments for tool_arg_gym: "),
    )
}

test "a list that is not JSON and not of the parameter's type is rejected" {
    assert.is_true(
        tool_arg_untyped_list()
            .starts_with("InvalidArgument: invalid arguments for tool_arg_nodes: "),
    )
}

// An argument that does not align is an `InvalidArgument` that names the tool.
// Its text goes back to the model, so it is bounded whatever was sent.

function tool_arg_long_message() -> int {
    own long = "x".repeat(20000);
    tool_arg_call(tool_arg_kind, { "kind": long }).length()
}

test "an argument that does not align is an InvalidArgument" {
    assert.is_true(
        tool_arg_model_call(
            tool_arg_gym,
            `{"gym": {"label": "Home", "gym_type": "nowhere", "tags": []}}`,
        )
        .starts_with("InvalidArgument: invalid arguments for tool_arg_gym: "),
    );
    // The schema shows the alias, so the declared name is not read.
    assert.is_true(
        tool_arg_model_call(
            tool_arg_gym,
            `{"gym": {"name": "Home", "gym_type": "garage-gym", "tags": []}}`,
        )
        .starts_with("InvalidArgument: invalid arguments for tool_arg_gym: "),
    );
    assert.is_true(
        tool_arg_model_call(tool_arg_gym, `{}`)
            .starts_with("InvalidArgument: invalid arguments for tool_arg_gym: "),
    )
}

test "the message of a failed alignment is bounded" {
    assert.is_true(tool_arg_long_message() < 1200)
}

// The runner's path: a model's tool call reaches a handler that takes a class.

class ToolArgProbe {
    mut saved: string[],
}

class ToolArgTurnCount {
    mut turns: int,
}

class ToolArgScriptedClient {
    turns: baml.sync.Mutex<ToolArgTurnCount>,

    implements ai.Client {
        function requested_model(self) -> string {
            "tool-arguments-client"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/tool-arguments",
                headers: {},
                body: "{}",
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            own turn = self.turns.with((g) -> {
                g.turns += 1;
                g.turns
            });
            own content: ai.content.ModelBlock[] = [];
            if (turn == 1) {
                content.push(ai.content.ToolUse {
                    id: "call_1",
                    name: "save_gym",
                    args: tool_arg_from_model(
                        `{"gym": {"label": "Home", "gym_type": "garage-gym", "tags": ["barbell"]}}`,
                    ),
                });
            } else {
                content.push(ai.content.Text { text: "saved" });
            }
            ai.ModelTurn {
                child_turns: [],
                calls: [],
                content: content,
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }
}

function ToolArgSaveGym_spec(request: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ToolArgSaveGym",
        target_function: ToolArgSaveGym,
        args: { "request": request },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${request}`,
    }
}

function ToolArgSaveGym(
    request: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> string {
    ToolArgSaveGym_spec(request = request).call(client = own client, on_event = own on_event)
}

function tool_arg_agent_run() -> string {
    own probe = baml.sync.Mutex.new(ToolArgProbe { saved: [] });
    own probe_handle = probe.clone();
    own save_gym = (gym: ToolArgGym) -> string |own probe_handle| {
        probe_handle.with((g) -> {
            g.saved.push(`${gym.name}:${gym.gym_type.to_string()}`);
            "ok"
        })
    };
    own base = ToolArgSaveGym_spec("Save my home gym.");
    own ai.FunctionSpec<string> {
        spec_name,
        target_function,
        args,
        default_client,
        prompt_template,
    } = base;
    own spec = ai.FunctionSpec<string> {
        spec_name,
        target_function,
        args,
        default_client,
        toolbox: ai.tools.Toolbox.new([
            ai.tools.tool(
                own save_gym,
                name = "save_gym",
                description = "Saves a gym.",
            ),
        ]),
        prompt_template,
    };
    own reply = ai.Agent.new(client = ToolArgScriptedClient {
        turns: baml.sync.Mutex.new(ToolArgTurnCount { turns: 0 }),
    })
    .run(spec)
    .value;
    `${reply}|${probe.with((g) -> { g.saved.join(",") })}`
}

test "the agent runs a tool whose parameter is a class" {
    assert.equal(tool_arg_agent_run(), "saved|Home:GARAGE")
}

// `sap.coerce` is schema-aligned parsing for a value that is already
// parsed: it aligns, and has no text to find or repair.

function tool_arg_coerce_gym() -> string {
    own sent: baml.json.json = {
        "label": "Home",
        "gym_type": "garage-gym",
        "tags": ["barbell"],
    };
    own gym = sap.coerce<ToolArgGym>(sent) catch (e) {
        baml.errors.ParseError => {
            return "ParseError";
        },
    };
    `${gym.name}|${gym.gym_type.to_string()}|${gym.tags.join("+")}`
}

function tool_arg_coerce_mismatch() -> string {
    own sent: baml.json.json = { "label": "Home", "gym_type": "nowhere", "tags": [] };
    own gym = sap.coerce<ToolArgGym>(sent) catch (e) {
        baml.errors.ParseError => {
            return "ParseError";
        },
    };
    gym.name
}

// The type of a coercion can be data: `let type` names it.
function tool_arg_coerce_runtime_type(t: reflect.Type) -> string {
    let type T = t;
    own sent: baml.json.json = ["a", "b"];
    own aligned = sap.coerce<T>(sent) catch (e) {
        baml.errors.ParseError => {
            return "ParseError";
        },
    };
    if (aligned is string[]) {
        "string[]"
    } else {
        "another type"
    }
}

test "coerce aligns a parsed value to a type" {
    assert.equal(tool_arg_coerce_gym(), "Home|GARAGE|barbell");
    assert.equal(tool_arg_coerce_mismatch(), "ParseError");
    assert.equal(
        tool_arg_coerce_runtime_type(reflect.Type.of<string[]>()),
        "string[]",
    )
}

// A type the parser cannot model is a thrown `ParseError` from `coerce`, where
// `parse` panics: a caller that holds its type as data gets an answer.

type ToolArgHandler = (string) -> string throws never;

class ToolArgSkipsImage {
    label: string,
    @sap.Skip
    picture: image,
}

function tool_arg_coerce_unmodelled() -> string {
    [
        tool_arg_coerce_runtime_type(reflect.Type.of<unknown[]>()),
        tool_arg_coerce_runtime_type(uint8array.type()),
        tool_arg_coerce_runtime_type(reflect.Type.of<ToolArgHandler>()),
        tool_arg_coerce_runtime_type(ToolArgSkipsImage.type()),
    ]
    .join(",")
}

test "coerce throws for a type the parser cannot model" {
    assert.equal(
        tool_arg_coerce_unmodelled(),
        "ParseError,ParseError,ParseError,ParseError",
    )
}

// A tool with such a parameter is rejected when it is built, before a model
// is offered it: its schema has no JSON form, because the `@sap.Skip` field has no
// empty value to hold.

function tool_arg_skips_image(item: ToolArgSkipsImage) -> string {
    item.label
}

function tool_arg_build_skips_image() -> string {
    {
        ai.tools.tool(tool_arg_skips_image);
        "built"
    } catch_all (e) {
        own unsupported: baml.errors.Unsupported => unsupported.message,
        _ => "another error",
    }
}

test "a tool whose argument has no JSON form is rejected when it is built" {
    assert.contains(
        tool_arg_build_skips_image(),
        "ToolArgSkipsImage.picture` is `@sap.Skip`",
    )
}

// The parser's integer is wider than an `int`: a number that fits the one and
// not the other does not align, and fails as any other mismatch does.

function tool_arg_coerce_wide_int() -> string {
    own sent = baml.json.parse("9223372036854775808") catch (e) {
        _ => baml.sys.panic("the test value is JSON"),
    };
    own n = sap.coerce<int>(sent) catch (e) {
        baml.errors.ParseError => {
            return "ParseError";
        },
    };
    `${n}`
}

test "an integer too wide for an int does not align" {
    assert.equal(tool_arg_coerce_wide_int(), "ParseError");
    assert.is_true(
        tool_arg_model_call(tool_arg_limit, `{"q": "x", "limit": 9223372036854775808}`)
            .starts_with("InvalidArgument: invalid arguments for tool_arg_limit: "),
    )
}

// A union member with no JSON form is dropped, as the schema drops it: the
// model is told `string`, and its answer is read back as one. An optional
// field of such a type is only `null`.

class ToolArgMaybeBytes {
    label: string,
    raw: uint8array?,
}

class ToolArgBytes {
    raw: uint8array,
}

function tool_arg_coerce_bytes_or_text() -> string {
    own sent: baml.json.json = "hello";
    own aligned = sap.coerce<uint8array | string>(sent) catch (e) {
        baml.errors.ParseError => {
            return "ParseError";
        },
    };
    match (aligned) {
        borrow text: string => text,
        _ => "bytes",
    }
}

function tool_arg_coerce_maybe_bytes() -> string {
    own sent: baml.json.json = { "label": "photo", "raw": "AAEC" };
    own aligned = sap.coerce<ToolArgMaybeBytes>(sent) catch (e) {
        baml.errors.ParseError => {
            return "ParseError";
        },
    };
    `${aligned.label}|${aligned.raw == null}`
}

function tool_arg_coerce_bytes_or_text_list() -> string {
    own sent: baml.json.json = ["a", "b"];
    own aligned = sap.coerce<(uint8array | string)[]>(sent) catch (e) {
        baml.errors.ParseError => {
            return "ParseError";
        },
    };
    own texts: string[] = [];
    for (borrow item in aligned) {
        match (item) {
            borrow text: string => texts.push(text),
            _ => texts.push("bytes"),
        }
    }
    texts.join("+")
}

test "coerce drops a union member with no JSON form" {
    assert.equal(tool_arg_coerce_bytes_or_text(), "hello");
    assert.equal(tool_arg_coerce_bytes_or_text_list(), "a+b");
    assert.is_true(
        tool_arg_coerce_runtime_type(reflect.Type.of<(uint8array | string)[]>()) != "ParseError",
    )
}

test "coerce reads an optional field with no JSON form as null" {
    assert.equal(tool_arg_coerce_maybe_bytes(), "photo|true")
}

test "coerce still throws for a type with no JSON form at all" {
    assert.equal(
        [
            tool_arg_coerce_runtime_type(reflect.Type.of<never>()),
            tool_arg_coerce_runtime_type(ToolArgBytes.type()),
            tool_arg_coerce_runtime_type(reflect.Type.of<uint8array[]>()),
        ]
        .join(","),
        "ParseError,ParseError,ParseError",
    )
}

function tool_arg_bytes_or_text(item: uint8array | string) -> string {
    match (item) {
        borrow text: string => `text:${text}`,
        _ => "bytes",
    }
}

test "a tool whose parameter has a member with no JSON form reads the rest" {
    assert.equal(
        tool_arg_model_call(tool_arg_bytes_or_text, `{"item": "hi"}`),
        `"text:hi"`,
    )
}

// `baml.time.Instant` implements `sap.FromLlmOutput` with a string shape: the
// tool schema asks for a string, and the model's string becomes an `Instant`.
function tool_arg_when_schema() -> string {
    own schema = baml.json.from(ai.tools.tool(tool_arg_when).input_schema);
    baml.json.path<string>(schema, ".properties.at.type")
}

test "an Instant argument is asked for as a string and read from the string" {
    assert.equal(tool_arg_when_schema(), "string");
    assert.equal(
        tool_arg_model_call(tool_arg_when, `{"at": "2026-01-01T09:30:00+02:00"}`),
        `"2026-01-01T07:30:00Z"`,
    );
    assert.contains(
        tool_arg_model_call(tool_arg_when, `{"at": "next tuesday"}`),
        "InvalidArgument: invalid arguments for tool_arg_when",
    )
}

// A model's JSON for a parameter whose type holds a shaped type is read as
// `sap.parse` reads it, even when the JSON is already a value of the type:
// the timestamp string is an `Instant`, not a `string`.
test "a timestamp for an Instant or string parameter is an Instant, as sap reads it" {
    assert.equal(
        tool_arg_model_call(tool_arg_when_or_text, `{"at": "2026-01-01T00:00:00Z"}`),
        `"instant 2026-01-01T00:00:00Z"`,
    );
    assert.equal(
        tool_arg_model_call(tool_arg_when_or_text, `{"at": "next tuesday"}`),
        `"string next tuesday"`,
    )
}
