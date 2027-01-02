// The Codex client: the strict output contract, the command line, the JSONL
// event stream, and the process boundary. The process tests run a fake
// `codex` shell script that records its argv, stdin, schema file and images,
// then replays a scripted event stream; they register only on unix.

function CodexGreet_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CodexGreet",
        target_function: CodexGreet,
        args: { "name": name },
        default_client: codex.CodexClient.new(model = "gpt-test"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
            ${role("system")}
            Be brief.
            ${role("user")}
            Greet ${name}
        `,
    }
}

function CodexGreet(
    name: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> string {
    CodexGreet_spec(name = name).call(client = own client, on_event = own on_event)
}

function CodexLook_spec(own picture: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CodexLook",
        target_function: CodexLook,
        args: { "picture": picture.clone() },
        default_client: codex.CodexClient.new(model = "gpt-test"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
            ${role("user")}
            Look at ${picture} then answer
        `,
    }
}

function CodexLook(
    own picture: image,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> string {
    CodexLook_spec(picture = own picture).call(client = own client, on_event = own on_event)
}

function CodexRead_spec(own doc: pdf) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CodexRead",
        target_function: CodexRead,
        args: { "doc": doc.clone() },
        default_client: codex.CodexClient.new(model = "gpt-test"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
            ${role("user")}
            Read ${doc}
        `,
    }
}

function CodexRead(
    own doc: pdf,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> string {
    CodexRead_spec(doc = own doc).call(client = own client, on_event = own on_event)
}

class CodexAnswer {
    answer: int,
    note: string?,

    implements baml.Clone {}
}

function CodexSum_spec(a: int, b: int) -> ai.FunctionSpec<CodexAnswer> {
    ai.FunctionSpec<CodexAnswer> {
        spec_name: "CodexSum",
        target_function: CodexSum,
        args: { "a": a, "b": b },
        default_client: codex.CodexClient.new(model = "gpt-test"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
            ${role("user")}
            Add ${a} and ${b}
        `,
    }
}

function CodexSum(
    a: int,
    b: int,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> CodexAnswer {
    CodexSum_spec(a = a, b = b).call(client = own client, on_event = own on_event)
}

function codex_render<T>(spec: ai.FunctionSpec<T>) -> ai.Prompt {
    (spec.prompt_template)(ai.internal.build_output_format(spec.output_type()))
}

// ============================================================================
// the shorthand
// ============================================================================

function codex_shorthand() -> string {
    own cl = ai.clients.resolve("codex/gpt-test");
    `${cl.provider()}|${cl.requested_model()}`
}

test "codex_shorthand_builds_the_client" {
    assert.equal(codex_shorthand(), "codex|gpt-test")
}

function codex_default_model() -> string {
    own cl = codex.CodexClient.new();
    `[${cl.requested_model()}]`
}

test "codex_default_model_is_left_to_codex" {
    assert.equal(codex_default_model(), "[]")
}

// ============================================================================
// the command line
// ============================================================================

function codex_default_args() -> string {
    codex.internal
        .command_args(codex.CodexClient.new(), "/tmp/schema.json", [])
        .join(" ")
}

test "codex_default_args" {
    assert.equal(
        codex_default_args(),
        "exec --json --ephemeral --skip-git-repo-check --color never --sandbox read-only --ignore-user-config --output-schema /tmp/schema.json -",
    )
}

// The user's config.toml (its model, provider and MCP servers) loads only on
// request.
function codex_user_config_args() -> string {
    codex.internal
        .command_args(
            codex.CodexClient.new(user_config = true),
            "/tmp/schema.json",
            [],
        )
        .join(" ")
}

test "codex_user_config_is_opt_in" {
    assert.equal(
        codex_user_config_args(),
        "exec --json --ephemeral --skip-git-repo-check --color never --sandbox read-only --output-schema /tmp/schema.json -",
    )
}

function codex_full_args() -> string[] {
    own servers: map<string, json> = {
        "files": {
            "command": "npx",
            "args": ["-y", "server \"fs\""],
            "env": { "DEBUG": "1" },
        },
        "web": {
            "url": "https://example.com/mcp",
            "startup_timeout_sec": 2.5,
            "enabled": true,
            "default_tools_approval_mode": "prompt",
        },
    };
    own cl = codex.CodexClient.new(
        model = "gpt-test",
        sandbox = "workspace-write",
        mcp_servers = own servers,
    );
    codex.internal.command_args(cl, "/tmp/schema.json", ["/tmp/a.png", "/tmp/b.jpg"])
}

test "codex_full_args" {
    assert.equal(codex_full_args(), [
        "exec",
        "--json",
        "--ephemeral",
        "--skip-git-repo-check",
        "--color",
        "never",
        "--sandbox",
        "workspace-write",
        "--model",
        "gpt-test",
        "--ignore-user-config",
        "--config",
        `mcp_servers.files={"default_tools_approval_mode" = "approve", "command" = "npx", "args" = ["-y", "server \\"fs\\""], "env" = {"DEBUG" = "1"}}`,
        "--config",
        `mcp_servers.web={"url" = "https://example.com/mcp", "startup_timeout_sec" = 2.5, "enabled" = true, "default_tools_approval_mode" = "prompt"}`,
        "--output-schema",
        "/tmp/schema.json",
        "--image=/tmp/a.png",
        "--image=/tmp/b.jpg",
        "-",
    ])
}

function codex_args_error(own servers: map<string, json>) -> string {
    own cl = codex.CodexClient.new(mcp_servers = own servers);
    own _ = codex.internal.command_args(cl, "/tmp/schema.json", []) catch_all (e) {
        own r: ai.errors.InvalidRequest => {
            return `InvalidRequest: ${r.detail}`;
        },
        _ => {
            return `unexpected: ${e.to_string()}`;
        },
    };
    "accepted"
}

test "codex_rejects_a_dotted_server_name" {
    own servers: map<string, json> = { "my.server": { "command": "x" } };
    assert.contains(
        codex_args_error(own servers),
        "InvalidRequest: codex MCP server name \"my.server\"",
    )
}

test "codex_rejects_null_in_server_config" {
    own servers: map<string, json> = { "files": { "command": null } };
    assert.contains(
        codex_args_error(own servers),
        "InvalidRequest: codex MCP server config cannot hold null",
    )
}

// ============================================================================
// the strict output contract
// ============================================================================

function codex_envelope<T>(spec: ai.FunctionSpec<T>) -> json {
    codex.internal.envelope_schema(
        openai.internal.structured_output(spec.output_type(), "codex").schema,
    )
}

// Strict mode: every object lists all its properties as required and closes
// itself; the envelope's final arm holds T's strict schema.
function codex_envelope_shape() -> string {
    own schema = codex_envelope(CodexSum_spec(1, 2));
    own final_schema =
        baml.json.path<json>(schema, ".properties.outcome.anyOf[0].properties.final");
    own call = baml.json.path<json>(
        schema,
        ".properties.outcome.anyOf[1].properties.calls.items",
    );
    [
        baml.json.stringify(baml.json.path<json>(schema, ".required")),
        baml.json.stringify(baml.json.path<json>(schema, ".additionalProperties")),
        baml.json.stringify(baml.json.path<json>(final_schema, ".required")),
        baml.json.stringify(baml.json.path<json>(final_schema, ".additionalProperties")),
        baml.json.stringify(baml.json.path<json>(call, ".required")),
        baml.json.path<string>(call, ".properties.arguments.type"),
    ]
    .join("|")
}

test "codex_envelope_is_strict" {
    assert.equal(
        codex_envelope_shape(),
        `["outcome"]|false|["answer","note"]|false|["id","name","arguments"]|string`,
    )
}

// A non-object output type rides strict mode's object root as `value`.
function codex_envelope_wraps_scalars() -> string {
    own schema = codex_envelope(CodexGreet_spec("Ada"));
    baml.json.path<string>(
        schema,
        ".properties.outcome.anyOf[0].properties.final.properties.value.type",
    )
}

test "codex_envelope_wraps_scalars" {
    assert.equal(codex_envelope_wraps_scalars(), "string")
}

function codex_tool_protocol() -> string {
    own schema: map<string, unknown> = { "type": "object" };
    own tb = ai.tools.Toolbox.new([
        ai.tools.raw_tool("lookup", "Look up a fact", own schema, codex_echo),
    ]);
    codex.internal.tool_protocol(tb)
}

test "codex_tool_protocol_asks_for_encoded_arguments" {
    own text = codex_tool_protocol();
    assert.contains(text, `{"final": <the final result>}`);
    assert.contains(
        text,
        `"arguments": "<the arguments object, JSON-encoded as a string>"`,
    );
    assert.contains(text, `"name":"lookup"`)
}

// ============================================================================
// the event stream and the answer
// ============================================================================

// The agent_message event whose text is `answer` as JSON.
function codex_message(answer: json) -> string {
    baml.json.stringify({
        "type": "item.completed",
        "item": {
            "id": "item_1",
            "type": "agent_message",
            "text": baml.json.stringify(answer),
        },
    })
}

// An envelope answer requesting one call, its arguments JSON-encoded.
function codex_calls(id: string, name: string, args: json) -> string {
    baml.json.stringify({
        "outcome": {
            "calls": [
                {
                    "id": id,
                    "name": name,
                    "arguments": baml.json.stringify(args),
                },
            ],
        },
    })
}

function codex_fold(lines: string[]) -> codex.internal.RunState {
    own state = codex.internal.new_run_state();
    for (borrow line in lines) {
        codex.internal.fold_event(mut state, baml.json.parse(line));
    }
    state
}

function codex_fold_success() -> string {
    own state = codex_fold([
        `{"type":"thread.started","thread_id":"t"}`,
        `{"type":"turn.started"}`,
        `{"type":"error","message":"Reconnecting... 1/5"}`,
        `{"type":"item.completed","item":{"id":"item_0","type":"reasoning","text":"thinking"}}`,
        codex_message({ "answer": 5, "note": null }),
        `{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":7,"reasoning_output_tokens":3}}`,
    ]);
    `${state.message ?? "-"}|${state.completed}|${state.failure ?? "-"}|${baml.json.path<int>(state.usage, ".cached_input_tokens")}`
}

test "codex_fold_success" {
    assert.equal(codex_fold_success(), `{"answer":5,"note":null}|true|-|40`)
}

function codex_fold_failure() -> string {
    own state = codex_fold([
        `{"type":"turn.started"}`,
        `{"type":"error","message":"model not supported"}`,
        `{"type":"turn.failed","error":{"message":"model not supported"}}`,
    ]);
    `${state.message ?? "-"}|${state.completed}|${state.failure ?? "-"}`
}

test "codex_fold_failure" {
    assert.equal(codex_fold_failure(), "-|false|model not supported")
}

function codex_calls_content() -> string {
    own blocks = codex.internal
        .envelope_content(codex_calls("c1", "lookup", { "q": "a \"quoted\" arg" }), 0);
    borrow first = blocks[0];
    match (first) {
        borrow call: ai.content.ToolUse => `${blocks.length()}|${call.id}|${call.name}|${baml.json.stringify(baml.json.from(call.args))}`,
        _ => "not a tool call",
    }
}

test "codex_envelope_calls_become_tool_uses" {
    assert.equal(
        codex_calls_content(),
        "1|c1|lookup|{\"q\":\"a \\\"quoted\\\" arg\"}",
    )
}

function codex_final_content() -> string {
    own blocks =
        codex.internal.envelope_content(`{"outcome":{"final":{"answer":5,"note":null}}}`, 0);
    match (blocks[0]) {
        borrow t: ai.content.Text => t.text,
        _ => "not text",
    }
}

test "codex_envelope_final_becomes_text" {
    assert.equal(codex_final_content(), `{"answer":5,"note":null}`)
}

// ============================================================================
// the prompt
// ============================================================================

function codex_prompt<T>(spec: ai.FunctionSpec<T>, suffix: string) -> string {
    own dir = baml.fs.make_temp_dir("baml-codex-test-");
    defer { baml.fs.remove_dir_all(dir) }
    own input =
        codex.internal.prompt_input(ai.internal.harness_parts(codex_render(spec), [suffix]), dir);
    own files = input.images.map((path: string) -> string {
        `${baml.path.parent(path) == dir}:${baml.fs.read_dir(dir).length()}`
    });
    `${input.text}|${files.join(",")}`
}

// A text-only prompt reads exactly as `text()` renders it, suffix included.
function codex_text_prompt() -> bool {
    own spec = CodexGreet_spec("Ada");
    codex_prompt(spec, "\n\nsuffix") == `${codex_render(spec).text()}\n\nsuffix|`
}

test "codex_text_prompt_matches_text" {
    assert.is_true(codex_text_prompt())
}

function codex_image_prompt() -> string {
    codex_prompt(
        CodexLook_spec(baml.media.Image.from_base64("SGVsbG8=", "IMAGE/PNG")),
        "",
    )
}

test "codex_image_becomes_a_numbered_attachment" {
    assert.equal(
        codex_image_prompt(),
        "[user]\nLook at[image 1]then answer|true:1",
    )
}

// Media in the journal (a tool's screenshot, an image the runner appended)
// attaches like prompt media, numbered after it.
function codex_journal_image_prompt() -> string {
    own dir = baml.fs.make_temp_dir("baml-codex-test-");
    defer { baml.fs.remove_dir_all(dir) }
    own picture = baml.media.Image.from_base64("SGVsbG8=", "image/png");
    own journal = root.llm_mock.media_journal("codex/gpt-test", picture);
    own parts = ai.internal.harness_parts(
        codex_render(CodexLook_spec(own picture)),
        ai.internal.transcript(journal),
    );
    own input = codex.internal.prompt_input(parts, dir);
    [
        input.images.length().to_string(),
        input.text.includes("Look at[image 1]").to_string(),
        input.text
            .includes("is_error=false: captured:[image 2]")
            .to_string(),
        input.text
            .includes("user: Screenshot after the tool ran:[image 3]")
            .to_string(),
    ]
    .join("|")
}

test "codex_journal_images_attach" {
    assert.equal(codex_journal_image_prompt(), "3|true|true|true")
}

function codex_prompt_error<T>(spec: ai.FunctionSpec<T>) -> string {
    own _ = codex_prompt(spec, "") catch_all (e) {
        own r: ai.errors.InvalidRequest => {
            return `InvalidRequest: ${r.detail}`;
        },
        _ => {
            return `unexpected: ${e.to_string()}`;
        },
    };
    "accepted"
}

test "codex_rejects_pdf" {
    assert.equal(
        codex_prompt_error(
            CodexRead_spec(baml.media.Pdf.from_base64("JVBERg==", "application/pdf")),
        ),
        "InvalidRequest: codex does not support pdf prompt input",
    )
}

test "codex_rejects_unsupported_image_mime" {
    own got = codex_prompt_error(
        CodexLook_spec(baml.media.Image.from_base64("PHN2Zy8+", "image/svg+xml")),
    );
    assert.contains(
        got,
        "InvalidRequest: codex does not accept image/svg+xml images",
    )
}

// ============================================================================
// the event log
// ============================================================================

// A completed item's text reaches the log only with capture_wire; its type,
// and an MCP call's server and tool, always do.
function codex_item_summaries(content: bool) -> string {
    own message = baml.json.parse(
        `{"type":"item.completed","item":{"type":"agent_message","text":"secret"}}`,
    );
    own mcp = baml.json.parse(
        `{"type":"item.completed","item":{"type":"mcp_tool_call","server":"docs","tool":"search"}}`,
    );
    `${codex.internal._item_summary(message, content)}|${codex.internal._item_summary(mcp, content)}`
}

test "codex_log_content_follows_capture_wire" {
    assert.equal(
        codex_item_summaries(true),
        "agent_message secret|mcp_tool_call docs/search",
    );
    assert.equal(
        codex_item_summaries(false),
        "agent_message|mcp_tool_call docs/search",
    )
}

// ============================================================================
// the process boundary: a fake `codex`
// ============================================================================

function codex_echo(args: map<string, unknown>) -> string {
    "unused"
}

// Records argv (one per line), the schema file, each image, and stdin, after
// first filling stdout past any pipe buffer so a client that wrote all of
// stdin before draining stdout would deadlock. Then replays `events` and
// exits with `exit_code`.
global CODEX_FAKE = `
    #!/bin/sh
    dir=$(dirname "$0")
    : > "$dir/argv"
    prev=""
    for arg in "$@"; do
      printf '%s\n' "$arg" >> "$dir/argv"
      if [ "$prev" = "--output-schema" ]; then cp "$arg" "$dir/schema.json"; fi
      case "$arg" in --image=*) cp "\${arg#--image=}" "$dir/seen-$(basename "\${arg#--image=}")";; esac
      prev="$arg"
    done
    pad=$(head -c 70000 /dev/zero | tr '\\0' x)
    for _ in 1 2 3 4; do printf '{"type":"pad","pad":"%s"}\n' "$pad"; done
    cat > "$dir/stdin"
    if [ -f "$dir/hang" ]; then sleep 30; fi
    cat "$dir/events"
    exit $(cat "$dir/exit_code")
`;

function codex_answer(turn: ai.ModelTurn) -> CodexAnswer {
    borrow parsed = turn.parsed_output ?? baml.sys.panic("no parsed output");
    match (parsed.value) {
        borrow answer: CodexAnswer => answer.clone(),
        _ => baml.sys.panic("the parsed output is not a CodexAnswer"),
    }
}

class CodexRun {
    dir: string,
    client: codex.CodexClient,
}

function codex_fake(events: string[], exit_code: int) -> CodexRun {
    own dir = baml.fs.make_temp_dir("baml-codex-fake-");
    own script = baml.path.join([dir, "codex"]);
    baml.fs.write(script, CODEX_FAKE);
    baml.fs.chmod(script, 0o700);
    baml.fs.write(baml.path.join([dir, "events"]), events.join("\n") + "\n");
    baml.fs.write(baml.path.join([dir, "exit_code"]), exit_code.to_string());
    CodexRun {
        dir: dir,
        client: codex.CodexClient.new(model = "gpt-test", executable = script, timeout_ms = 30000),
    }
}

function codex_input<T>(
    own spec: ai.FunctionSpec<T>,
    own toolbox: ai.tools.Toolbox,
) -> ai.ModelTurnInput {
    own journal = ai.Journal.new(spec);
    own output_type = spec.output_type();
    own ai.FunctionSpec<T> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        journal: own journal,
        toolbox: own toolbox,
        output_type: own output_type,
    }
}

function codex_recorded(run: CodexRun, name: string) -> string {
    baml.fs.read(baml.path.join([run.dir, name]))
}

global CODEX_DONE = `{"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":4,"output_tokens":2,"reasoning_output_tokens":1}}`;

// The answer decodes through the strict contract; the prompt went to stdin
// whole (past every pipe buffer) and the schema file existed during the run.
function codex_process_answer() -> string {
    own run = codex_fake(
        [codex_message({ "answer": 5, "note": null }), CODEX_DONE],
        0,
    );
    defer { baml.fs.remove_dir_all(run.dir) }
    own turn = run.client.invoke(codex_input(CodexSum_spec(2, 3), ai.tools.Toolbox.new([])));
    own answer = codex_answer(turn);
    own schema = baml.json.parse(codex_recorded(run, "schema.json"));
    own argv = codex_recorded(run, "argv").trim().split("\n");
    own usage = turn.calls[0].usage ?? baml.sys.panic("no usage");
    [
        answer.answer.to_string(),
        (answer.note == null).to_string(),
        baml.json.stringify(baml.json.path<json>(schema, ".required")),
        argv[argv.length() - 1],
        (codex_recorded(run, "stdin") == codex_render(CodexSum_spec(2, 3)).text()).to_string(),
        (usage.cached_input_tokens ?? -1).to_string(),
    ]
    .join("|")
}

function codex_process_big_prompt() -> bool {
    own run = codex_fake([codex_message({ "value": "hi" }), CODEX_DONE], 0);
    defer { baml.fs.remove_dir_all(run.dir) }
    own name = "Ada".repeat(400000);
    own turn = run.client.invoke(codex_input(CodexGreet_spec(name), ai.tools.Toolbox.new([])));
    borrow parsed = turn.parsed_output ?? baml.sys.panic("no parsed output");
    own greeting = match (parsed.value) {
        borrow s: string => s,
        _ => "not a string",
    };
    greeting == "hi" && codex_recorded(run, "stdin").length() > 1200000
}

// BAML tools ride the envelope: requested calls come back as tool uses.
function codex_process_tool_call() -> string {
    own run = codex_fake(
        [
            codex_message(baml.json.parse(codex_calls("c1", "lookup", { "q": "x" }))),
            CODEX_DONE,
        ],
        0,
    );
    defer { baml.fs.remove_dir_all(run.dir) }
    own schema: map<string, unknown> = { "type": "object" };
    own tb = ai.tools.Toolbox.new([
        ai.tools.raw_tool("lookup", "Look up a fact", own schema, codex_echo),
    ]);
    own turn = run.client.invoke(codex_input(CodexSum_spec(2, 3), own tb));
    own recorded_schema = baml.json.parse(codex_recorded(run, "schema.json"));
    own calls = turn.tool_uses();
    [
        (turn.stop_reason == ai.content.StopReason.ToolUse).to_string(),
        calls.length().to_string(),
        calls[0].name,
        baml.json.stringify(baml.json.from(calls[0].args)),
        (turn.parsed_output == null).to_string(),
        baml.json.stringify(baml.json.path<json>(recorded_schema, ".required")),
        codex_recorded(run, "stdin")
            .includes("Application tool catalog")
            .to_string(),
    ]
    .join("|")
}

function codex_process_final_with_tools() -> string {
    own run = codex_fake(
        [
            codex_message({ "outcome": { "final": { "answer": 7, "note": "done" } } }),
            CODEX_DONE,
        ],
        0,
    );
    defer { baml.fs.remove_dir_all(run.dir) }
    own schema: map<string, unknown> = { "type": "object" };
    own tb = ai.tools.Toolbox.new([
        ai.tools.raw_tool("lookup", "Look up a fact", own schema, codex_echo),
    ]);
    own turn = run.client.invoke(codex_input(CodexSum_spec(2, 3), own tb));
    own answer = codex_answer(turn);
    `${answer.answer}|${answer.note ?? "-"}`
}

// The image reaches the CLI as a file, and the input files are gone after.
function codex_process_image() -> string {
    own run = codex_fake([codex_message({ "value": "red" }), CODEX_DONE], 0);
    defer { baml.fs.remove_dir_all(run.dir) }
    own picture = baml.media.Image.from_base64("SGVsbG8=", "image/png");
    own _ = run.client.invoke(
        codex_input(CodexLook_spec(own picture), ai.tools.Toolbox.new([])),
    );
    own argv = codex_recorded(run, "argv").trim().split("\n");
    own image_arg = argv.find((a: string) -> bool { a.starts_with("--image=") }) ?? "";
    own image_path = image_arg.slice(8, image_arg.length());
    [
        codex_recorded(run, "seen-image-1.png"),
        image_path.ends_with("image-1.png").to_string(),
        baml.fs.exists(image_path).to_string(),
        baml.fs
            .exists(baml.path.parent(image_path) ?? "")
            .to_string(),
    ]
    .join("|")
}

function codex_process_error(events: string[], exit_code: int) -> string {
    own run = codex_fake(events, exit_code);
    defer { baml.fs.remove_dir_all(run.dir) }
    own _ = run.client.invoke(
        codex_input(CodexSum_spec(2, 3), ai.tools.Toolbox.new([])),
    ) catch_all (e) {
        own p: ai.errors.ProviderError => {
            return `ProviderError: ${p.message}`;
        },
        own r: ai.errors.InvalidRequest => {
            return `InvalidRequest: ${r.detail}`;
        },
        own r: ai.errors.InvalidResponse => {
            return `InvalidResponse: ${r.message}`;
        },
        own t: baml.errors.Timeout => {
            return "Timeout";
        },
        _ => {
            return `unexpected: ${e.to_string()}`;
        },
    };
    "accepted"
}

// A CLI that outlives the deadline surfaces the original Timeout, which
// retry policies treat as retryable, and is stopped before invoke returns.
function codex_process_timeout() -> string {
    own run = codex_fake([CODEX_DONE], 0);
    defer { baml.fs.remove_dir_all(run.dir) }
    baml.fs.write(baml.path.join([run.dir, "hang"]), "");
    own client = codex.CodexClient.new(
        model = "gpt-test",
        executable = baml.path.join([run.dir, "codex"]),
        timeout_ms = 500,
    );
    own started = baml.time.Instant.now();
    own _ = client.invoke(
        codex_input(CodexSum_spec(2, 3), ai.tools.Toolbox.new([])),
    ) catch_all (e) {
        own t: baml.errors.Timeout => {
            return `Timeout|${started.elapsed().to_milliseconds() < 10000n}`;
        },
        _ => {
            return `unexpected: ${e.to_string()}`;
        },
    };
    "accepted"
}

testset "codex_process" {
    if (baml.sys.platform() != "windows") {
        test "answer_decodes_through_the_strict_contract" {
            assert.equal(codex_process_answer(), `5|true|["answer","note"]|-|true|4`)
        }

        test "big_prompt_goes_to_stdin" {
            assert.is_true(codex_process_big_prompt())
        }

        test "tool_calls_ride_the_envelope" {
            assert.equal(
                codex_process_tool_call(),
                `true|1|lookup|{"q":"x"}|true|["outcome"]|true`,
            )
        }

        test "final_answer_rides_the_envelope" {
            assert.equal(codex_process_final_with_tools(), "7|done")
        }

        test "image_goes_as_a_file" {
            assert.equal(codex_process_image(), "Hello|true|false|false")
        }

        test "failed_turn_is_a_provider_error" {
            assert.equal(
                codex_process_error(
                    [
                        `{"type":"error","message":"model not supported"}`,
                        `{"type":"turn.failed","error":{"message":"model not supported"}}`,
                    ],
                    1,
                ),
                "ProviderError: model not supported",
            )
        }

        test "nonzero_exit_is_an_invalid_request" {
            assert.equal(
                codex_process_error([`{"type":"thread.started","thread_id":"t"}`], 2),
                "InvalidRequest: the Codex CLI exited with code 2",
            )
        }

        test "message_without_turn_completed_is_an_invalid_response" {
            assert.equal(
                codex_process_error(
                    [
                        codex_message({ "answer": 5, "note": null }),
                        `{"type":"error","message":"stream disconnected"}`,
                    ],
                    0,
                ),
                "InvalidResponse: the Codex CLI stream ended before its turn completed: stream disconnected",
            )
        }

        test "deadline_is_a_timeout" {
            assert.equal(codex_process_timeout(), "Timeout|true")
        }

        test "unfinished_turn_is_an_invalid_response" {
            assert.equal(
                codex_process_error([`{"type":"error","message":"stream disconnected"}`], 0),
                "InvalidResponse: the Codex CLI stream ended before its turn completed: stream disconnected",
            )
        }
    }
}
