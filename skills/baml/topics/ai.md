# AI functions

- **LLM function = typed return.** The RETURN TYPE *is* the schema the model must produce (`class`, `enum`, literal union, `string[]`, `T?`). Structured output is just a typed value; hand it to ordinary code.
- **Prompts are backtick strings with `${...}` interpolation.** Write `prompt:` ``… ${arg} …``, and **always inject `${ctx.output_format()}`** for a structured return.
- **Bind a client value with `const`.** `const Fast = openai.ResponsesClient.new(model = "…", api_key = env.OPENAI_API_KEY);`. Anything implementing `ai.Client` works (`openai.ResponsesClient`, `openai.ChatClient`, `anthropic.Client`, …; constructor parameters differ by provider). `api_key` and `base_url` accept `ai.Credential`: a literal string, `null` for the provider default, or a late-bound `env.NAME` reference resolved at request time. Compose reliability by **wrapping**: `ai.clients.Retry.new(inner = c, max_attempts = 3)` and `ai.clients.RoundRobin.new(members = […])` have `.new`, but `ai.clients.Fallback { members: […] }` does **not**; construct it as a class literal. Then use `client: Fast` in the function, or the shorthand `client: "openai/gpt-6-luna"`. `baml describe openai` / `baml describe ai.Credential` / `baml describe ai.clients`.
- **Shape the schema with field attributes.** `@description("…")` adds a `///` hint the model sees in `${ctx.output_format()}`; `@alias("name")` renames the emitted JSON key. Chain: `tags: string[] @alias("labels") @description("…")`. On output types, `///` comments, `@description`, and enum names all render into `ctx.output_format()`, so editing them edits the prompt; put notes in `//` comments.

## Running AI functions

`F(args)` is shorthand for `ai.Agent.new(client = …).run(F@spec(args)).value`. `F@spec(args)` is an unrun, immutable `ai.FunctionSpec<Out>`:
- `.call(client = c)` runs it.
- `.build_request(client = c)` returns the provider HTTP request with no I/O; use it to test prompts and clients.
- `.parse(reply)` parses a saved reply.
- `.prompt()` and `.output_type()` inspect it.

`ai.Agent.new(max_steps = 12, schema_attempts = 1, client = null, tool_errors = ai.tools.ErrorMode.Report, on_event = null)` is the default loop. It runs the model's tool calls in parallel. By default a reply that won't parse throws `ai.errors.ParseFailed` carrying that reply, after one request; pass `schema_attempts = 2` or more to re-ask with a correction first (re-asks don't count as steps). It returns `ai.RunResult { value, journal, usage }`.

`on_event` (on `Agent.new` or `.call`) receives each `ai.events.Event` as it happens:
- `RunStarted`
- `UserMessage` and `AssistantMessage`
- `ToolRequested`, `ToolCompleted`, and `ToolFailed`
- `ModelCall`, with the model's usage, its timing, and the raw HTTP request and response
- `FinalProduced`

Use it for logs, progress, and cost. A listener that throws can't fail the run (`ai.events.guard`).

To add cross-cutting behavior (metering, caching, replay, budgets), write a class that `implements ai.Runner { type Error = …; function run<Out>(self, spec: ai.FunctionSpec<Out>) -> ai.RunResult<Out> throws Self.Error }`, usually wrapping an inner `ai.Agent`. To fake or wrap a model, write one that `implements ai.Client { requested_model, provider, render, invoke }`. Pass either wherever a client or runner is taken, and keep AI functions free of that plumbing.

## Debugging a recorded call

Runs record their calls. AI functions record their inputs, output, error and type arguments by default. A failed call's error is recorded on the innermost span that does not pass `error = false` and on every AI function's span it escapes, and a failed future records the error that escaped it. Neither is recorded when `baml.toml` sets `http_bodies = false` (see `baml skill show tracing`). `baml local recordings query` answers SQL over them (`baml local recordings schema` lists the tables). To turn a failing call into a test:

```bash
# 1. Find the call.
baml local recordings query "SELECT span_id, input_args, error_value FROM spans
  WHERE span_name = 'user.Extract' AND error_value IS NOT NULL ORDER BY start_time DESC LIMIT 1"
# 2. Its types as BAML code, classes and enums built at run time included.
#    baml_code also takes an instance or enum value: input_args['row'].
baml local recordings query "SELECT baml_code(type_args['T']) FROM spans WHERE span_id = '<span_id>'"
# 3. The model's raw HTTP responses, from the requests anywhere under the call
#    (a retrying client puts them under one span per attempt).
baml local recordings query "WITH RECURSIVE under(id) AS (SELECT '<span_id>'
    UNION ALL SELECT spans.span_id FROM spans JOIN under ON spans.parent_span_id = under.id)
  SELECT network_event_values FROM spans JOIN under ON spans.span_id = under.id
  WHERE span_type = 'network_span' ORDER BY start_time"
```

`baml_code` returns a block whose value is the recorded type: bind it with `let type`. Replay the model's reply with `F@parse`, so the test never calls the model:

```baml
class Row {
    name: string,
    qty: int,
}

function Extract<T>(raw: string) -> T {
    client: "openai/gpt-6-luna"
    prompt: `Extract. ${ctx.output_format()}\n${raw}`
}

test "Extract parses the recorded reply" {
    // Step 2's output: a block whose value is the recorded type.
    let t = { reflect.Type.of<Row>() };
    let type T = t;
    // Step 3's message text. `F@parse` replays it, so the test never calls the model.
    let row = Extract@parse<T>(`{"name": "widget", "qty": 3}`);
    assert.equal(row, Row {
        name: "widget",
        qty: 3,
    })
}
```

## Example: schema, attributes, clients, prompt and post-processing

```baml
// The return type IS the schema; @description/@alias shape what the model sees.
enum Priority {
    High,
    Low,
}

class LineItem {
    name: string,
    amount: float,
    priority: Priority,
}

class Invoice {
    vendor: string @alias("seller"),
    status: "draft" | "final" @description("invoice state"),
    items: LineItem[],
    note: string?,
}

// Clients are ordinary values implementing `ai.Client`.
// `env.OPENAI_API_KEY` is a late-bound reference resolved when a request runs.
const Fast = openai.ResponsesClient.new(model = "gpt-6-luna", api_key = env.OPENAI_API_KEY);

// Compose reliability by wrapping a client. `Retry`/`RoundRobin` have `.new(...)`;
// `Fallback` has no `.new`, so construct it as a class literal.
const Reliable = ai.clients.Retry.new(inner = Fast, max_attempts = 3);

const Safe = ai.clients.Fallback {
    members: [Reliable, anthropic.Client.new(model = "claude-sonnet-5-5")],
};

function Extract(raw: string) -> Invoice {
    client: Reliable // or shorthand: "openai/gpt-6-luna"
    prompt: `Extract the invoice. ${ctx.output_format()}\n${raw}`
}

// Structured output is just a typed value - hand it to ordinary code.
// Closure params/return infer from context; only the -> is required.
// `min_amount` has a default - omit it, or pass it by name (`min_amount = 10.0`).
function high_total(inv: Invoice, min_amount: float = 0.0) -> float {
    inv.items
        .filter((i) -> {
            i.priority == Priority.High && i.amount >= min_amount
        })
        .reduce((a, i) -> { a + i.amount }, 0.0)
}

test "post-process a literal Invoice - no model call" {
    let inv = Invoice {
        vendor: "Acme",
        status: "final",
        note: null,
        items: [
            LineItem {
                name: "srv",
                amount: 900.0,
                priority: Priority.High,
            },
            LineItem {
                name: "mug",
                amount: 12.0,
                priority: Priority.Low,
            },
        ],
    };
    assert.equal(high_total(inv), 900.0); // default min_amount = 0.0
    assert.equal(high_total(inv, min_amount = 1000.0), 0.0); // keyword arg
    // `Extract@spec(...)` binds the call without running it; `.parse` reads a saved reply.
    let parsed =
        Extract@spec("raw").parse(`{"seller":"Acme","status":"draft","items":[],"note":null}`);
    assert.equal(parsed.vendor, "Acme")
}
```
