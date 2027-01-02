// Live provider matrix; excluded by the default offline profile.
// See README.md for the Infisical command.

function HelloWorld_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "HelloWorld",
        target_function: HelloWorld,
        args: {},
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Reply with exactly: hello world
        Do not add quotes, punctuation, formatting, or any other text.
    `,
    }
}

function HelloWorld(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    HelloWorld_spec().call(client = own client, on_event = own on_event)
}

function check_hello_world(own client: ai.Client) -> void {
    match (client) {
        borrow s: ai.stream.StreamingClient => {
            assert.equal(
                ai.stream.from_spec<string>(HelloWorld_spec(), client = s).final(),
                "hello world",
            );
        },
        _ => {
            throw ai.errors.StreamingUnsupported { requested_model: client.requested_model() }
        },
    };
    assert.equal(ai.Agent.new(client = own client).run(HelloWorld_spec()).value, "hello world");
}

function check_BedrockHaiku45() -> void {
    check_hello_world(
        aws.BedrockClient.new(
            model = "global.anthropic.claude-haiku-4-5-20251001-v1:0",
            region = baml.env.get_or_panic("BEDROCK_AWS_REGION"),
            access_key_id = baml.env.get_or_panic("BEDROCK_AWS_ACCESS_KEY_ID"),
            secret_access_key = baml.env.get_or_panic("BEDROCK_AWS_SECRET_ACCESS_KEY"),
            max_tokens = 256,
            temperature = 0.0,
        ),
    )
}

// A prompt with a stable prefix, a `${cache()}` after it, and a question
// that changes. The delimiter carries no args, so the client that sends the
// request supplies its own default marker. The nonce makes the prefix new to the provider on each run, so
// the first call has to write the cache.
function CachedReference_spec(nonce: string, reference: string, question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CachedReference",
        target_function: CachedReference,
        args: { "nonce": nonce, "reference": reference, "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Reference document ${nonce}.
        ${reference}
        ${cache()}
        ${question}
    `,
    }
}

function CachedReference(nonce: string, reference: string, question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    CachedReference_spec(nonce = nonce, reference = reference, question = question).call(client = own client, on_event = own on_event)
}

// About 12,000 tokens of filler for a cached prefix: three times Claude Haiku
// 4.5's 4,096-token minimum, and well over OpenAI's 1,024.
function cache_reference() -> string {
    own lines: string[] = [];
    own i = 0;
    while (i < 600) {
        lines.push(`Entry ${i}: the quick brown fox jumps over the lazy dog, item ${i * 7}.`);
        i += 1;
    }
    lines.join("\n")
}

// Two calls sharing a fresh prefix, the first answering "one" and the second
// "two". Returns the two calls' usage, logged under `name`.
function cache_round_trip(name: string, own client: ai.Client) -> ai.events.Usage[] {
    own nonce = baml.time.Instant.now().to_string();
    own reference = cache_reference();
    own agent = ai.Agent.new(client = own client);

    own first = agent.run(CachedReference_spec(nonce, reference, "Reply with exactly: one"));
    own first_usage = only_usage(first.usage);
    log.info(`${name} first call: ${baml.json.stringify(first_usage)}`);
    assert.equal(first.value, "one");

    own second = agent.run(CachedReference_spec(nonce, reference, "Reply with exactly: two"));
    own second_usage = only_usage(second.usage);
    log.info(`${name} second call: ${baml.json.stringify(second_usage)}`);
    assert.equal(second.value, "two");
    [first_usage, second_usage]
}

/// The usage of a run that called one model.
function only_usage(usage: ai.events.ModelUsage[]) -> ai.events.Usage {
    assert.equal(usage.length(), 1);
    (usage.at(0)?.usage ?? baml.sys.panic("one usage entry")).clone()
}

// Claude caches only where it is marked, so the default marker is what makes
// the first call write the prefix and the second read the same count back.
function check_claude_cache(name: string, own client: ai.Client) -> void {
    own usage = cache_round_trip(name, own client);
    assert.is_true((usage[0].cache_write_input_tokens ?? 0) > 4096);
    assert.equal(usage[1].cached_input_tokens, usage[0].cache_write_input_tokens);
}

// OpenAI also caches a prefix it was not told about, so a read on the second
// call does not by itself show the marker worked. What this checks is that
// the endpoint accepts the request `${cache()}` produces for this model (on
// GPT-5.5 and earlier, a marker would be a 400) and that the prefix is read
// back.
function check_openai_cache(name: string, own client: ai.Client) -> void {
    own usage = cache_round_trip(name, own client);
    assert.is_true((usage[1].cached_input_tokens ?? 0) > 1024);
}

function check_BedrockHaiku45Cache() -> void {
    check_claude_cache(
        "BedrockHaiku45Cache",
        aws.BedrockClient.new(
            model = "global.anthropic.claude-haiku-4-5-20251001-v1:0",
            region = baml.env.get_or_panic("BEDROCK_AWS_REGION"),
            access_key_id = baml.env.get_or_panic("BEDROCK_AWS_ACCESS_KEY_ID"),
            secret_access_key = baml.env.get_or_panic("BEDROCK_AWS_SECRET_ACCESS_KEY"),
            max_tokens = 256,
            temperature = 0.0,
        ),
    )
}

function check_AnthropicHaiku45Cache() -> void {
    check_claude_cache(
        "AnthropicHaiku45Cache",
        anthropic.Client.new(
            model = "claude-haiku-4-5",
            api_key = env.ANTHROPIC_API_KEY,
            max_tokens = 256,
            temperature = 0.0,
        ),
    )
}

function check_OpenAIChatGpt56Cache() -> void {
    own cl = openai.ChatClient.new(model = "gpt-5.6-luna", api_key = env.OPENAI_API_KEY);
    assert.equal(cl.default_cache_args(), { "mode": "explicit" });
    check_openai_cache("OpenAIChatGpt56Cache", own cl)
}

function check_OpenAIResponsesGpt56Cache() -> void {
    own cl = openai.ResponsesClient.new(model = "gpt-5.6-luna", api_key = env.OPENAI_API_KEY, store = false);
    assert.equal(cl.default_cache_args(), { "mode": "explicit" });
    check_openai_cache("OpenAIResponsesGpt56Cache", own cl)
}

// A deployment on the resource behind AZURE_OPENAI_RESPONSES_BASE_URL, through
// the chat completions client. Each deployment is named after its model.
function azure_chat(deployment: string) -> openai.AzureClient {
    own resource = baml.env.get_or_panic("AZURE_OPENAI_RESPONSES_BASE_URL").replace("/openai/v1", "");
    openai.AzureClient.new(
        model = deployment,
        base_url = `${resource}/openai/deployments/${deployment}`,
        api_key = env.AZURE_OPENAI_API_KEY,
        // GPT-5 models reject the `max_tokens` Azure would otherwise default to.
        max_completion_tokens = 1024,
    )
}

function check_AzureChatGpt56Cache() -> void {
    own cl = azure_chat("gpt-5.6-luna");
    assert.equal(cl.default_cache_args(), { "mode": "explicit" });
    check_openai_cache("AzureChatGpt56Cache", own cl)
}

// gpt-5-mini rejects `prompt_cache_breakpoint`, so `${cache()}` sends no marker
// and both calls go through. Nothing is asserted about the cache: with no
// marker, Azure's implicit cache is all there is, and it misses often enough
// on the second call to flake.
function check_AzureChatGpt5MiniCache() -> void {
    own cl = azure_chat("gpt-5-mini");
    assert.equal(cl.default_cache_args(), null);
    own _ = cache_round_trip("AzureChatGpt5MiniCache", own cl);
}

function check_BedrockGptOss20b() -> void {
    check_hello_world(
        openai.ResponsesClient.new(
            model = "openai.gpt-oss-20b",
            // Mantle serves gpt-oss under /v1 rather than /openai/v1.
            base_url = "https://bedrock-mantle.us-east-1.api.aws/v1",
            api_key = env.BEDROCK_MANTLE_API_KEY,
            reasoning_effort = "low",
            store = false,
        ),
    )
}

function check_AzureGpt5MiniLow() -> void {
    own key = baml.env.get_or_panic("AZURE_OPENAI_API_KEY");
    check_hello_world(
        openai.ResponsesClient.new(
            model = "gpt-5-mini",
            base_url = env.AZURE_OPENAI_RESPONSES_BASE_URL,
            api_key = key,
            headers = { "api-key": key },
            reasoning_effort = "low",
            store = false,
        ),
    )
}

function check_Gemini31FlashLiteMinimal() -> void {
    check_hello_world(
        google.GeminiClient.new(
            model = "gemini-3.1-flash-lite",
            api_key = env.GOOGLE_API_KEY,
            request_body = { "generationConfig": { "thinkingConfig": { "thinkingLevel": "minimal" } } },
        ),
    )
}

function check_VertexGeminiFlashLiteLow() -> void {
    check_hello_world(
        google.VertexClient.new(
            model = "gemini-3.5-flash-lite",
            location = "global",
            temperature = 0.0,
            request_body = { "generationConfig": { "thinkingConfig": { "thinkingLevel": "low" } } },
        ),
    )
}

function check_VertexLlama4ScoutRouter() -> void {
    own token = baml.env.get("VERTEX_ACCESS_TOKEN")
        ?? google.internal.gcp_access_token(
            baml.env.get("GOOGLE_APPLICATION_CREDENTIALS_CONTENT"),
            "https://www.googleapis.com/auth/cloud-platform",
        );
    check_hello_world(
        openai.GenericClient.new(
            model = "meta/llama-4-scout-17b-16e-instruct-maas",
            base_url = env.VERTEX_LLAMA_OPENAI_BASE_URL,
            api_key = token,
            temperature = 0.0,
            // Vertex's Llama MaaS endpoint rejects requests without max_tokens.
            max_tokens = 256,
        ),
    )
}

// Structured Outputs: the strict schema OpenAI accepts, and the answer read
// strictly. The type reaches `$defs` (a dotted name), a documented `$ref`, a
// recursive class, an aliased enum, the int range, the bigint pattern, a
// literal union and an optional field; the list output is sent wrapped.
enum LiveMood {
    @sap.Alias(name = "happy")
    Happy
    @sap.Alias(name = "sad")
    Sad
}

class LiveCity {
    name: string,
    next: LiveCity?,
}

class LiveReport {
    @sap.Alias(name = "headline")
    title: string,
    mood: LiveMood,
    count: int,
    big: bigint,
    unit: "km" | "mi",
    note: string?,
    /// The first city of the route, linking to the next.
    route: LiveCity,
}

function LiveStructuredReport_spec() -> ai.FunctionSpec<LiveReport> {
    ai.FunctionSpec<LiveReport> {
        spec_name: "LiveStructuredReport",
        target_function: LiveStructuredReport,
        args: {},
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Fill in a report: headline "Trip", mood happy, count 3, big 12345678901234567890,
        unit km, no note, and a route from Oslo to Bergen (two cities, Bergen last).
        ${ctx.output_format()}
    `,
    }
}

function LiveStructuredReport(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> LiveReport {
    LiveStructuredReport_spec().call(client = own client, on_event = own on_event)
}

function LiveStructuredCities_spec() -> ai.FunctionSpec<string[]> {
    ai.FunctionSpec<string[]> {
        spec_name: "LiveStructuredCities",
        target_function: LiveStructuredCities,
        args: {},
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        List exactly these cities, in this order: Oslo, Bergen.
        ${ctx.output_format()}
    `,
    }
}

function LiveStructuredCities(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string[] {
    LiveStructuredCities_spec().call(client = own client, on_event = own on_event)
}

function check_structured(own client: ai.Client) -> void {
    own agent = ai.Agent.new(client = own client);
    own report = agent.run(LiveStructuredReport_spec()).value;
    assert.equal(report.title, "Trip");
    assert.equal(report.mood, LiveMood.Happy);
    assert.equal(report.count, 3);
    assert.equal(report.big, 12345678901234567890n);
    assert.equal(report.unit, "km");
    assert.equal(report.note, null);
    assert.equal(report.route.name, "Oslo");
    assert.equal(report.route.next?.name, "Bergen");
    assert.equal(agent.run(LiveStructuredCities_spec()).value, ["Oslo", "Bergen"]);
}

function check_OpenAIChatStructured() -> void {
    check_structured(
        openai.ChatClient.new(model = "gpt-5.6-luna", api_key = env.OPENAI_API_KEY, structured_output = true),
    )
}

function check_OpenAIResponsesStructured() -> void {
    check_structured(
        openai.ResponsesClient.new(
            model = "gpt-5.6-luna",
            api_key = env.OPENAI_API_KEY,
            store = false,
            structured_output = true,
        ),
    )
}

testset "live" with testing.Sequential() {
    test "OpenAIChatStructured" {
        check_OpenAIChatStructured()
    }
    test "OpenAIResponsesStructured" {
        check_OpenAIResponsesStructured()
    }
    test "BedrockHaiku45" {
        check_BedrockHaiku45()
    }
    test "BedrockHaiku45Cache" {
        check_BedrockHaiku45Cache()
    }
    test "AnthropicHaiku45Cache" {
        check_AnthropicHaiku45Cache()
    }
    test "OpenAIChatGpt56Cache" {
        check_OpenAIChatGpt56Cache()
    }
    test "OpenAIResponsesGpt56Cache" {
        check_OpenAIResponsesGpt56Cache()
    }
    test "AzureChatGpt56Cache" {
        check_AzureChatGpt56Cache()
    }
    test "AzureChatGpt5MiniCache" {
        check_AzureChatGpt5MiniCache()
    }
    test "BedrockGptOss20b" {
        check_BedrockGptOss20b()
    }
    test "AzureGpt5MiniLow" {
        check_AzureGpt5MiniLow()
    }
    test "Gemini31FlashLiteMinimal" {
        check_Gemini31FlashLiteMinimal()
    }
    test "VertexGeminiFlashLiteLow" {
        check_VertexGeminiFlashLiteLow()
    }
    test "VertexLlama4ScoutRouter" {
        check_VertexLlama4ScoutRouter()
    }
}
