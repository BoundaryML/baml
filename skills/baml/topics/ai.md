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
# 3. The model's raw HTTP response, from the request under the call.
baml local recordings query "SELECT network_event_values FROM spans
  WHERE span_type = 'network_span' AND parent_span_id = '<span_id>' ORDER BY start_time"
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
