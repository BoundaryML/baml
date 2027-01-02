// Provider request builders consume the structural `ai.Prompt` produced by an
// `ai.FunctionSpec`. These tests stay offline and inspect only the serialized request:
// every assertion runs against `build_request` / `render` previews, never an
// invocation. Ported from the Rust `structured_prompt_requests.rs` suite; the
// one env-isolation test (Vertex late-bound project id) remains in Rust.

global PreviewResponses = openai.ResponsesClient.new(
    model = "gpt-test",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

global SecondResponses = openai.ResponsesClient.new(
    model = "second",
    api_key = "test-key",
    base_url = "http://localhost:5678/v1",
);

global PreviewAnthropic = anthropic.Client.new(
    model = "claude-test",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

global PreviewGemini = google.GeminiClient.new(
    model = "gemini-test",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

global PreviewBedrock = aws.BedrockClient.new(
    model = "amazon.test",
    endpoint_url = "http://localhost:1234",
);

global PreviewChat = openai.ChatClient.new(
    model = "chat-test",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

global PreviewImages = openai.ImageClient.new(
    model = "gpt-image-1",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

// Port 9 (discard) makes any accidental network attempt fail loudly.
global UnroutableChat = openai.ChatClient.new(
    model = "gpt-test",
    api_key = "test-key",
    base_url = "http://127.0.0.1:9/v1",
);

global UnroutableOllama = openai.OllamaClient.new(
    model = "local-test",
    base_url = "http://127.0.0.1:9/v1",
);

global UnroutableResponses = openai.ResponsesClient.new(
    model = "gpt-test",
    api_key = "test-key",
    base_url = "http://127.0.0.1:9/v1",
);

function make_preview_responses() -> ai.Client {
    openai.ResponsesClient.new(
        model = "gpt-test",
        api_key = "test-key",
        base_url = "http://localhost:1234/v1",
    )
}

function make_second_responses() -> ai.Client {
    openai.ResponsesClient.new(
        model = "second",
        api_key = "test-key",
        base_url = "http://localhost:5678/v1",
    )
}

function make_unroutable_responses() -> ai.Client {
    openai.ResponsesClient.new(
        model = "gpt-test",
        api_key = "test-key",
        base_url = "http://127.0.0.1:9/v1",
    )
}

function make_unroutable_chat() -> ai.Client {
    openai.ChatClient.new(
        model = "gpt-test",
        api_key = "test-key",
        base_url = "http://127.0.0.1:9/v1",
    )
}

function make_preview_anthropic() -> ai.Client {
    anthropic.Client.new(
        model = "claude-test",
        api_key = "test-key",
        base_url = "http://localhost:1234",
    )
}

function make_default_bedrock_claude() -> ai.Client {
    aws.BedrockClient.new(
        model = "us.anthropic.claude-haiku-4-5-20251001-v1:0",
        endpoint_url = "http://localhost:1234",
    )
}

function _input_for(own spec: ai.FunctionSpec<string>) -> ai.ModelTurnInput {
    own ai.FunctionSpec<string> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        journal: ai.Journal { log: [] },
        toolbox: ai.tools.Toolbox.new([]),
        output_type: string.type(),
    }
}

// ── build_request basics ───────────────────────────────────────────

function RequestShape_spec(input: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "RequestShape",
        target_function: RequestShape,
        args: { "input": input },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${input} ${ctx.output_format()}`,
    }
}

function RequestShape(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    RequestShape_spec(input = input).call(client = own client, on_event = own on_event)
}

function RequestShape_build_request(input: string, client: ai.Client? = null) -> baml.http.Request {
    RequestShape_spec(input = input).build_request(client = client)
}

test "build_request is network-free and overridable" {
    assert.equal(
        RequestShape_build_request("hello", client = PreviewResponses).url,
        "http://localhost:1234/v1/responses",
    )
}

function Greet_spec(name: string, suffix: string = "!") -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "Greet",
        target_function: Greet,
        args: { "name": name, "suffix": suffix },
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Hello ${name}${suffix}`,
    }
}

function Greet(name: string, suffix: string = "!", own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    Greet_spec(name = name, suffix = suffix).call(client = own client, on_event = own on_event)
}

function Greet_stream(name: string, suffix: string = "!", client: ai.stream.StreamingClient? = null, own on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<string> {
    ai.stream.from_spec<string>(Greet_spec(name = name, suffix = suffix), client = client, on_event = own on_event)
}

function Greet_render_prompt(name: string, suffix: string = "!") -> ai.Prompt {
    Greet_spec(name = name, suffix = suffix).prompt()
}

function Greet_build_request(name: string, suffix: string = "!", client: ai.Client? = null) -> baml.http.Request {
    Greet_spec(name = name, suffix = suffix).build_request(client = client)
}

test "specs apply defaulted arguments" {
    own prompt = Greet_render_prompt("Ada").text();
    assert.is_true(prompt.starts_with("[system]\nHello Ada!"));
    assert.is_true(Greet_build_request("Ada").body.includes("Hello Ada!"))
}

test "a build_request function is reflection-visible" {
    own f: reflect.SharedFunction<
        Returns = baml.http.Request,
        Throws = ai.errors.Failure
            | baml.errors.InvalidArgument
            | baml.errors.Io
            | baml.errors.ParseError
            | baml.errors.Timeout
            | baml.errors.UnknownError
            | baml.panics.Cancelled
            | reflect.errors.CompilationError
    > = RequestShape_build_request;
    own request = f.call_dynamic({ "input": "hello", "client": make_preview_responses() });
    assert.equal(request.url, "http://localhost:1234/v1/responses")
}

// ── generic output-format specialization ─────────────────────────────────────

enum Choice {
    Empty,
}

class Inner<T> {
    values: T[],
}

class Outer<T> {
    inner: Inner<T>,
}

test "generic nested output format uses concrete class arguments" {
    own rendered = ai.wire.render_output_format(Outer<Choice>.type());
    assert.is_true(rendered.includes("'Empty'"));
    assert.is_true(!rendered.includes("TypeVar"));
    assert.is_true(!rendered.includes("T[]"))
}

function GenericShape_spec<T>() -> ai.FunctionSpec<Outer<T>> {
    ai.FunctionSpec<Outer<T>> {
        spec_name: "GenericShape",
        target_function: GenericShape<T>,
        args: {},
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format()}`,
    }
}

function GenericShape<T>(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Outer<T> {
    GenericShape_spec<T>().call(client = own client, on_event = own on_event)
}

function GenericShape_build_request<T>(client: ai.Client? = null) -> baml.http.Request {
    GenericShape_spec<T>().build_request(client = client)
}

test "generic build_request specializes nested output format" {
    own body = GenericShape_build_request<Choice>().body;
    assert.is_true(body.includes("'Empty'"));
    assert.is_true(!body.includes("TypeVar"));
    assert.is_true(!body.includes("T[]"))
}

// ── composite-client rendering is pure ───────────────────────────────────────

function FirstShape_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "FirstShape",
        target_function: FirstShape,
        args: {},
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`hello ${ctx.output_format()}`,
    }
}

function FirstShape(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    FirstShape_spec().call(client = own client, on_event = own on_event)
}

test "client wrapper rendering is pure and deterministic" {
    own input = _input_for(FirstShape_spec());
    own retry = ai.clients.Retry.new(make_preview_responses());
    own fallback = ai.clients.Fallback { members: [make_preview_responses(), make_second_responses()] };
    own round_robin = ai.clients.RoundRobin.new([make_preview_responses(), make_second_responses()]);
    assert.equal(retry.render(input).url, "http://localhost:1234/v1/responses");
    assert.equal(fallback.render(input).url, "http://localhost:1234/v1/responses");
    // Rendering previews member 0 and never advances the rotation counter.
    assert.equal(round_robin.render(input).url, "http://localhost:1234/v1/responses");
    assert.equal(round_robin.render(input).url, "http://localhost:1234/v1/responses")
}

test "client render smoke covers non-responses providers" {
    own input = _input_for(FirstShape_spec());
    borrow a: ai.Client = PreviewAnthropic;
    borrow g: ai.Client = PreviewGemini;
    borrow b: ai.Client = PreviewBedrock;
    borrow c: ai.Client = PreviewChat;
    borrow i: ai.Client = PreviewImages;
    assert.equal(a.render(input).url, "http://localhost:1234/v1/messages");
    assert.equal(g.render(input).url, "http://localhost:1234/v1/models/gemini-test:generateContent");
    assert.equal(b.render(input).url, "http://localhost:1234/model/amazon.test/converse");
    assert.equal(c.render(input).url, "http://localhost:1234/v1/chat/completions");
    assert.equal(i.render(input).url, "http://localhost:1234/v1/images/generations")
}

// ── preview media purity ──────────────────────────────────────────────────────

function MediaShape_spec(photo: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "MediaShape",
        target_function: MediaShape,
        args: { "photo": photo.clone() },
        default_client: make_unroutable_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}Inspect:${photo}`,
    }
}

function MediaShape(photo: image, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    MediaShape_spec(photo = photo).call(client = own client, on_event = own on_event)
}

function MediaShape_build_request(photo: image, client: ai.Client? = null) -> baml.http.Request {
    MediaShape_spec(photo = photo).build_request(client = client)
}

test "preview media never fetches urls" {
    // Content read from a file is already in the value: a preview sends it.
    assert.is_true(
        (MediaShape_build_request(image.from_file_content("/photos/cat.png", "aGk=", null)).body catch_all (e) {
            _ => `wrong:${e.to_string()}`,
        }).includes("data:image/png;base64,aGk="),
    );
    assert.is_true(
        (MediaShape_build_request(image.from_url("http://127.0.0.1:9/image.png", "image/png")).body catch_all (e) {
            _ => `wrong:${e.to_string()}`,
        }).includes("http://127.0.0.1:9/image.png"),
    );
    assert.is_true(
        !(MediaShape_build_request(image.from_url("http://127.0.0.1:9/image.png", "image/png")).body catch_all (e) {
            _ => `wrong:${e.to_string()}`,
        }).includes("wrong:"),
    )
}

function ChatMediaShape_spec(photo: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ChatMediaShape",
        target_function: ChatMediaShape,
        args: { "photo": photo.clone() },
        default_client: make_unroutable_chat(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}Inspect:${photo}`,
    }
}

function ChatMediaShape(photo: image, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ChatMediaShape_spec(photo = photo).call(client = own client, on_event = own on_event)
}

function ChatMediaShape_build_request(photo: image, client: ai.Client? = null) -> baml.http.Request {
    ChatMediaShape_spec(photo = photo).build_request(client = client)
}

test "chat preview preserves urls unless invoke would inline them" {
    own photo = image.from_url("http://127.0.0.1:9/image.png", "image/png");
    own chat = ChatMediaShape_build_request(photo).body;
    assert.is_true(chat.includes("http://127.0.0.1:9/image.png"));
    // Ollama inlines image URLs at invoke time, so its preview must refuse the
    // URL rather than silently building a request invoke would not send.
    assert.equal(
        ChatMediaShape_build_request(photo, client = UnroutableOllama).body catch_all (e) {
            ai.errors.PreviewUnsupported => "unsupported",
            _ => `wrong:${e.to_string()}`,
        },
        "unsupported",
    )
}

// ── provider prompt lowering: roles ──────────────────────────────────────────

function RoledShape_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "RoledShape",
        target_function: RoledShape,
        args: {},
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system")}Follow the rules.${role("user")}Answer this.${ctx.output_format()}`,
    }
}

function RoledShape(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    RoledShape_spec().call(client = own client, on_event = own on_event)
}

function _roled_body(request: baml.http.Request) -> baml.json.json {
    baml.json.parse(request.body)
}

test "openai preserves prompt message roles" {
    own input = _input_for(RoledShape_spec());
    own body = _roled_body(
        openai.internal.render(
            openai.ResponsesClient.new(model = "gpt-test", api_key = "test-key"),
            input,
        ),
    );
    assert.equal(baml.json.path<string>(body, ".input[0].role"), "system");
    assert.equal(baml.json.path<string>(body, ".input[0].content[0].type"), "input_text");
    assert.equal(baml.json.path<string>(body, ".input[0].content[0].text"), "Follow the rules.");
    assert.equal(baml.json.path<string>(body, ".input[1].role"), "user");
    assert.is_true(
        baml.json.path<string>(body, ".input[1].content[0].text").starts_with("Answer this."),
    );
    assert.equal(baml.json.path_or<string>(body, ".instructions", "<absent>"), "<absent>")
}

test "anthropic splits system from prompt messages" {
    own input = _input_for(RoledShape_spec());
    own body = _roled_body(
        anthropic.internal._request(
            anthropic.Client.new(model = "claude-test", api_key = "test-key"),
            input,
            false,
        ),
    );
    assert.equal(baml.json.path<string>(body, ".system[0].type"), "text");
    assert.equal(baml.json.path<string>(body, ".system[0].text"), "Follow the rules.");
    assert.equal(baml.json.path<string>(body, ".messages[0].role"), "user");
    assert.is_true(
        baml.json.path<string>(body, ".messages[0].content[0].text").starts_with("Answer this."),
    )
}

test "google splits system and maps user prompt" {
    own input = _input_for(RoledShape_spec());
    own body = _roled_body(
        google.internal.render(
            google.GeminiClient.new(model = "gemini-test", api_key = "test-key"),
            input,
        ),
    );
    assert.equal(
        baml.json.path<string>(body, ".systemInstruction.parts[0].text"),
        "Follow the rules.",
    );
    assert.equal(baml.json.path<string>(body, ".contents[0].role"), "user");
    assert.is_true(
        baml.json.path<string>(body, ".contents[0].parts[0].text").starts_with("Answer this."),
    )
}

// ── the role defaults of `assemble_llm_prompt` ─────

function RolelessShape_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "RolelessShape",
        target_function: RolelessShape,
        args: {},
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Answer briefly.`,
    }
}

function RolelessShape(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    RolelessShape_spec().call(client = own client, on_event = own on_event)
}

function RolelessShape_build_request(client: ai.Client? = null) -> baml.http.Request {
    RolelessShape_spec().build_request(client = client)
}

test "openai build_request defaults roleless llm prompt to system" {
    own body = baml.json.parse(RolelessShape_build_request().body);
    assert.equal(baml.json.path<string>(body, ".input[0].role"), "system");
    assert.equal(baml.json.path<string>(body, ".input[0].content[0].text"), "Answer briefly.")
}

function RolelessImageShape_spec(photo: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "RolelessImageShape",
        target_function: RolelessImageShape,
        args: { "photo": photo.clone() },
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Inspect the image: ${photo}`,
    }
}

function RolelessImageShape(photo: image, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    RolelessImageShape_spec(photo = photo).call(client = own client, on_event = own on_event)
}

function RolelessImageShape_build_request(photo: image, client: ai.Client? = null) -> baml.http.Request {
    RolelessImageShape_spec(photo = photo).build_request(client = client)
}

test "openai build_request allows image in roleless system prompt" {
    own body = baml.json.parse(
        RolelessImageShape_build_request(image.from_base64("image-data", "image/png")).body,
    );
    assert.equal(baml.json.path<string>(body, ".input[0].role"), "system");
    assert.equal(baml.json.path<string>(body, ".input[0].content[0].type"), "input_text");
    assert.equal(baml.json.path<string>(body, ".input[0].content[1].type"), "input_image");
    assert.equal(
        baml.json.path<string>(body, ".input[0].content[1].image_url"),
        "data:image/png;base64,image-data",
    )
}

function ExplicitRolesShape_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ExplicitRolesShape",
        target_function: ExplicitRolesShape,
        args: {},
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}Answer this.${role("system")}Follow the rules.`,
    }
}

function ExplicitRolesShape(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ExplicitRolesShape_spec().call(client = own client, on_event = own on_event)
}

function ExplicitRolesShape_build_request(client: ai.Client? = null) -> baml.http.Request {
    ExplicitRolesShape_spec().build_request(client = client)
}

test "openai build_request preserves explicit llm prompt roles" {
    own body = baml.json.parse(ExplicitRolesShape_build_request().body);
    assert.equal(baml.json.path<string>(body, ".input[0].role"), "user");
    assert.equal(baml.json.path<string>(body, ".input[0].content[0].text"), "Answer this.");
    assert.equal(baml.json.path<string>(body, ".input[1].role"), "system");
    assert.equal(baml.json.path<string>(body, ".input[1].content[0].text"), "Follow the rules.")
}

function PreludeShape_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "PreludeShape",
        target_function: PreludeShape,
        args: {},
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`You are a differential assistant.\n${role("user")}Answer this.`,
    }
}

function PreludeShape(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    PreludeShape_spec().call(client = own client, on_event = own on_event)
}

function PreludeShape_build_request(client: ai.Client? = null) -> baml.http.Request {
    PreludeShape_spec().build_request(client = client)
}

test "openai build_request defaults leading llm prelude to system" {
    own body = baml.json.parse(PreludeShape_build_request().body);
    assert.equal(baml.json.path<string>(body, ".input[0].role"), "system");
    assert.equal(
        baml.json.path<string>(body, ".input[0].content[0].text"),
        "You are a differential assistant.",
    );
    assert.equal(baml.json.path<string>(body, ".input[1].role"), "user");
    assert.equal(baml.json.path<string>(body, ".input[1].content[0].text"), "Answer this.")
}

function WhitespaceShape_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "WhitespaceShape",
        target_function: WhitespaceShape,
        args: {},
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}Answer this.
    `,
    }
}

function WhitespaceShape(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    WhitespaceShape_spec().call(client = own client, on_event = own on_event)
}

function WhitespaceShape_build_request(client: ai.Client? = null) -> baml.http.Request {
    WhitespaceShape_spec().build_request(client = client)
}

test "openai build_request ignores formatting whitespace before first role" {
    own body = baml.json.parse(WhitespaceShape_build_request().body);
    assert.equal(baml.json.path<baml.json.json[]>(body, ".input").length(), 1);
    assert.equal(baml.json.path<string>(body, ".input[0].role"), "user")
}

// ── provider media lowering ──────────────────────────────────────────────────

function MediaAll_spec(photo: image, sound: audio, document: pdf, movie: video) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "MediaAll",
        target_function: MediaAll,
        args: { "photo": photo.clone(), "sound": sound.clone(), "document": document.clone(), "movie": movie.clone() },
        default_client: google.GeminiClient.new(model = "gemini-2.5-flash"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}Inspect:${photo}:${sound}:${document}:${movie}`,
    }
}

function MediaAll(photo: image, sound: audio, document: pdf, movie: video, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    MediaAll_spec(photo = photo, sound = sound, document = document, movie = movie).call(client = own client, on_event = own on_event)
}

function MediaImageAudioPdf_spec(photo: image, sound: audio, document: pdf) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "MediaImageAudioPdf",
        target_function: MediaImageAudioPdf,
        args: { "photo": photo.clone(), "sound": sound.clone(), "document": document.clone() },
        default_client: google.GeminiClient.new(model = "gemini-2.5-flash"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}Inspect:${photo}:${sound}:${document}:`,
    }
}

function MediaImageAudioPdf(photo: image, sound: audio, document: pdf, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    MediaImageAudioPdf_spec(photo = photo, sound = sound, document = document).call(client = own client, on_event = own on_event)
}

function MediaImagePdf_spec(photo: image, document: pdf) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "MediaImagePdf",
        target_function: MediaImagePdf,
        args: { "photo": photo.clone(), "document": document.clone() },
        default_client: google.GeminiClient.new(model = "gemini-2.5-flash"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}Inspect:${photo}:${document}:`,
    }
}

function MediaImagePdf(photo: image, document: pdf, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    MediaImagePdf_spec(photo = photo, document = document).call(client = own client, on_event = own on_event)
}

test "openai lowers image audio and pdf parts" {
    own spec = MediaImageAudioPdf_spec(
        image.from_base64("image-data", "image/png"),
        audio.from_base64("audio-data", "audio/mpeg"),
        pdf.from_base64("pdf-data", "application/pdf"),
    );
    own body = baml.json.parse(
        openai.internal
            .render(
                openai.ResponsesClient.new(model = "gpt-test", api_key = "test-key"),
                _input_for(own spec),
            )
            .body,
    );
    own parts = baml.json.path<baml.json.json[]>(body, ".input[0].content");
    borrow by_type = (kind: string) -> baml.json.json {
        for (borrow part in parts) {
            if (baml.json.path_or<string>(part, ".type", "") == kind) {
                return part.clone();
            }
        }
        baml.sys.panic(`missing OpenAI ${kind} part`)
    };
    assert.equal(
        baml.json.path<string>(by_type("input_image"), ".image_url"),
        "data:image/png;base64,image-data",
    );
    assert.equal(baml.json.path<string>(by_type("input_audio"), ".input_audio.data"), "audio-data");
    assert.equal(baml.json.path<string>(by_type("input_audio"), ".input_audio.format"), "mp3");
    assert.equal(
        baml.json.path<string>(by_type("input_file"), ".file_data"),
        "data:application/pdf;base64,pdf-data",
    )
}

test "anthropic lowers image and pdf parts" {
    own spec = MediaImagePdf_spec(image.from_base64("image-data", "image/png"), pdf.from_base64("pdf-data", "application/pdf"));
    own body = baml.json.parse(
        anthropic.internal
            ._request(
                anthropic.Client.new(model = "claude-test", api_key = "test-key"),
                _input_for(own spec),
                false,
            )
            .body,
    );
    own parts = baml.json.path<baml.json.json[]>(body, ".messages[0].content");
    borrow by_type = (kind: string) -> baml.json.json {
        for (borrow part in parts) {
            if (baml.json.path_or<string>(part, ".type", "") == kind) {
                return part.clone();
            }
        }
        baml.sys.panic(`missing Anthropic ${kind} part`)
    };
    assert.equal(baml.json.path<string>(by_type("image"), ".source.type"), "base64");
    assert.equal(baml.json.path<string>(by_type("image"), ".source.data"), "image-data");
    assert.equal(baml.json.path<string>(by_type("document"), ".source.data"), "pdf-data")
}

// The Messages API has no audio input content block; the lowering rejects it
// with a typed error instead of inventing a wire shape.
function AudioShape_spec(sound: audio) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "AudioShape",
        target_function: AudioShape,
        args: { "sound": sound.clone() },
        default_client: google.GeminiClient.new(model = "gemini-2.5-flash"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}Listen:${sound}`,
    }
}

function AudioShape(sound: audio, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    AudioShape_spec(sound = sound).call(client = own client, on_event = own on_event)
}

test "anthropic rejects audio parts" {
    own spec = AudioShape_spec(audio.from_base64("audio-data", "audio/mpeg"));
    own message = anthropic.internal
        ._request(
            anthropic.Client.new(model = "claude-test", api_key = "test-key"),
            _input_for(own spec),
            false,
        )
        .body catch_all (e) {
        _ => e.to_string(),
    };
    assert.is_true(message.includes("audio"))
}

test "google lowers every supported media part" {
    own spec = MediaAll_spec(
        image.from_base64("image-data", "image/png"),
        audio.from_base64("audio-data", "audio/mpeg"),
        pdf.from_base64("pdf-data", "application/pdf"),
        video.from_base64("video-data", "video/mp4"),
    );
    own body = baml.json.parse(
        google.internal
            .render(
                google.GeminiClient.new(model = "gemini-test", api_key = "test-key"),
                _input_for(own spec),
            )
            .body,
    );
    own parts = baml.json.path<baml.json.json[]>(body, ".contents[0].parts");
    own inline: baml.json.json[] = [];
    for (borrow part in parts) {
        if (baml.json.path_or<string>(part, ".inlineData.mimeType", "") != "") {
            inline.push(part.clone());
        }
    }
    assert.equal(inline.length(), 4);
    assert.equal(baml.json.path<string>(inline[0], ".inlineData.mimeType"), "image/png");
    assert.equal(baml.json.path<string>(inline[0], ".inlineData.data"), "image-data");
    assert.equal(baml.json.path<string>(inline[1], ".inlineData.mimeType"), "audio/mpeg");
    assert.equal(baml.json.path<string>(inline[1], ".inlineData.data"), "audio-data");
    assert.equal(baml.json.path<string>(inline[2], ".inlineData.mimeType"), "application/pdf");
    assert.equal(baml.json.path<string>(inline[2], ".inlineData.data"), "pdf-data");
    assert.equal(baml.json.path<string>(inline[3], ".inlineData.mimeType"), "video/mp4");
    assert.equal(baml.json.path<string>(inline[3], ".inlineData.data"), "video-data")
}

// ── cache delimiters ─────────────────────────────────────────────────────────
//
// `${cache(args = args)}` marks a position. A client with no cache marker for it sends
// exactly the request it would send for the same prompt without the delimiter:
// same text, same parts, same string-versus-array content shape.

global PreviewGeneric = openai.GenericClient.new(
    model = "generic-test",
    base_url = "http://localhost:1234/v1",
);

global PreviewOpenRouter = openai.OpenRouterClient.new(
    model = "router-test",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

function CacheMarked_spec(name: string, picture: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CacheMarked",
        target_function: CacheMarked,
        args: { "name": name, "picture": picture.clone() },
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system")}You greet people.${cache(args = { "type": "default" })}${role("user")}Long stable document. ${cache(args = { "type": "default", "ttl": "1h" })}Greet ${name}.${role("user")}Look at ${picture} closely.${cache(args = { "type": "default" })}`,
    }
}

function CacheMarked(name: string, picture: image, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    CacheMarked_spec(name = name, picture = picture).call(client = own client, on_event = own on_event)
}

function CacheMarked_build_request(name: string, picture: image, client: ai.Client? = null) -> baml.http.Request {
    CacheMarked_spec(name = name, picture = picture).build_request(client = client)
}

function CachePlain_spec(name: string, picture: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CachePlain",
        target_function: CachePlain,
        args: { "name": name, "picture": picture.clone() },
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system")}You greet people.${role("user")}Long stable document. Greet ${name}.${role("user")}Look at ${picture} closely.`,
    }
}

function CachePlain(name: string, picture: image, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    CachePlain_spec(name = name, picture = picture).call(client = own client, on_event = own on_event)
}

function CachePlain_build_request(name: string, picture: image, client: ai.Client? = null) -> baml.http.Request {
    CachePlain_spec(name = name, picture = picture).build_request(client = client)
}

function _cache_delimiter_is_dropped_by(target: ai.Client) -> bool {
    own picture = image.from_base64("image-data", "image/png");
    own marked = CacheMarked_build_request("Ada", picture, client = target).body;
    own plain = CachePlain_build_request("Ada", picture, client = target).body;
    marked == plain
}

test "clients without a cache marker send the prompt as if the delimiter were absent" {
    assert.is_true(_cache_delimiter_is_dropped_by(PreviewGemini));
    assert.is_true(_cache_delimiter_is_dropped_by(PreviewGeneric));
    assert.is_true(_cache_delimiter_is_dropped_by(PreviewOpenRouter));
    assert.is_true(_cache_delimiter_is_dropped_by(UnroutableOllama))
}

// The clients whose wire has a cache marker send one, so their two bodies
// differ. `args` is written for one wire; here it is Bedrock's.
test "clients with a cache marker send one for a cache delimiter" {
    assert.is_true(_cache_delimiter_is_dropped_by(PreviewAnthropic) == false);
    assert.is_true(_cache_delimiter_is_dropped_by(PreviewChat) == false);
    assert.is_true(_cache_delimiter_is_dropped_by(PreviewResponses) == false);
    assert.is_true(_cache_delimiter_is_dropped_by(PreviewBedrock) == false)
}

test "bedrock sends a cachePoint for a cache delimiter" {
    own picture = image.from_base64("image-data", "image/png");
    own body = baml.json.parse(CacheMarked_build_request("Ada", picture, client = PreviewBedrock).body);
    own system: json = [{ "text": "You greet people." }, { "cachePoint": { "type": "default" } }];
    assert.equal(baml.json.path<json>(body, ".system"), system);
    own checkpoint: json = { "cachePoint": { "type": "default", "ttl": "1h" } };
    assert.equal(baml.json.path<json>(body, ".messages[0].content[1]"), checkpoint)
}

// ── `${cache()}`: the client's default ───────────────────────────────────────
//
// With no args (or null), the delimiter carries no provider object. The client
// that sends the request fills in its own `default_cache_args()`, or sends
// nothing when it has none.

global DefaultBedrockClaude = aws.BedrockClient.new(
    model = "us.anthropic.claude-haiku-4-5-20251001-v1:0",
    endpoint_url = "http://localhost:1234",
);

global DefaultResponses = openai.ResponsesClient.new(
    model = "gpt-5.6-luna",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

global DefaultChat = openai.ChatClient.new(
    model = "gpt-5.6-luna",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

global OldResponses = openai.ResponsesClient.new(
    model = "gpt-5.5",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

global OldChat = openai.ChatClient.new(
    model = "gpt-5-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234/v1",
);

global DefaultAzure = openai.AzureClient.new(
    model = "gpt-5.6-luna",
    api_key = "test-key",
    base_url = "http://localhost:1234/openai/deployments/gpt-5.6-luna",
);

global OldAzure = openai.AzureClient.new(
    model = "gpt-5.5",
    api_key = "test-key",
    base_url = "http://localhost:1234/openai/deployments/gpt-5.5",
);

function CacheDefault_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CacheDefault",
        target_function: CacheDefault,
        args: { "name": name },
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system")}You greet people.${cache()}${role("user")}Long stable document. ${cache()}Greet ${name}.`,
    }
}

function CacheDefault(name: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    CacheDefault_spec(name = name).call(client = own client, on_event = own on_event)
}

function CacheDefault_build_request(name: string, client: ai.Client? = null) -> baml.http.Request {
    CacheDefault_spec(name = name).build_request(client = client)
}

function CacheNull_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CacheNull",
        target_function: CacheNull,
        args: { "name": name },
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system")}You greet people.${cache(args = null)}${role("user")}Long stable document. ${cache(args = null)}Greet ${name}.`,
    }
}

function CacheNull(name: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    CacheNull_spec(name = name).call(client = own client, on_event = own on_event)
}

function CacheNull_build_request(name: string, client: ai.Client? = null) -> baml.http.Request {
    CacheNull_spec(name = name).build_request(client = client)
}

function CacheUnmarked_spec(name: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CacheUnmarked",
        target_function: CacheUnmarked,
        args: { "name": name },
        default_client: make_preview_responses(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("system")}You greet people.${role("user")}Long stable document. Greet ${name}.`,
    }
}

function CacheUnmarked(name: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    CacheUnmarked_spec(name = name).call(client = own client, on_event = own on_event)
}

function CacheUnmarked_build_request(name: string, client: ai.Client? = null) -> baml.http.Request {
    CacheUnmarked_spec(name = name).build_request(client = client)
}

function _default_cache_body(target: ai.Client) -> string {
    CacheDefault_build_request("Ada", client = target).body
}

// One value out of the request a `${cache()}` prompt produces on `target`.
function _default_cache_at(target: ai.Client, selector: string) -> json {
    baml.json.path<json>(baml.json.parse(_default_cache_body(target)), selector)
}

function _default_cache_sends_nothing(target: ai.Client) -> bool {
    _default_cache_body(target) == CacheUnmarked_build_request("Ada", client = target).body
}

test "cache() sends each client's own default marker" {
    own anthropic_system: json = [
        { "type": "text", "text": "You greet people.", "cache_control": { "type": "ephemeral" } },
    ];
    assert.equal(_default_cache_at(PreviewAnthropic, ".system"), anthropic_system);
    own anthropic_user: json = [
        { "type": "text", "text": "Long stable document.", "cache_control": { "type": "ephemeral" } },
        { "type": "text", "text": "Greet Ada." },
    ];
    assert.equal(_default_cache_at(PreviewAnthropic, ".messages[0].content"), anthropic_user);
    own bedrock_system: json = [{ "text": "You greet people." }, { "cachePoint": { "type": "default" } }];
    assert.equal(_default_cache_at(DefaultBedrockClaude, ".system"), bedrock_system);
    own responses_system: json = [
        {
            "type": "input_text",
            "text": "You greet people.",
            "prompt_cache_breakpoint": { "mode": "explicit" },
        },
    ];
    assert.equal(_default_cache_at(DefaultResponses, ".input[0].content"), responses_system);
    own chat_system: json = [
        { "type": "text", "text": "You greet people.", "prompt_cache_breakpoint": { "mode": "explicit" } },
    ];
    assert.equal(_default_cache_at(DefaultChat, ".messages[0].content"), chat_system);
    assert.equal(_default_cache_at(DefaultAzure, ".messages[0].content"), chat_system)
}

// No default: no cache marker on the wire (Gemini, the generic chat hosts), or
// a model the marker would be rejected by (GPT-5.5 and earlier, a Bedrock model
// that is not Claude or Nova). The request is the one the prompt produces
// without `${cache()}`.
test "cache() sends nothing where the client has no default" {
    assert.is_true(_default_cache_sends_nothing(PreviewGemini));
    assert.is_true(_default_cache_sends_nothing(PreviewGeneric));
    assert.is_true(_default_cache_sends_nothing(PreviewOpenRouter));
    assert.is_true(_default_cache_sends_nothing(UnroutableOllama));
    assert.is_true(_default_cache_sends_nothing(OldResponses));
    assert.is_true(_default_cache_sends_nothing(OldChat));
    assert.is_true(_default_cache_sends_nothing(PreviewBedrock));
    assert.is_true(_default_cache_sends_nothing(OldAzure));
    // ...and where it has one, the bodies differ
    assert.is_true(_default_cache_sends_nothing(PreviewAnthropic) == false);
    assert.is_true(_default_cache_sends_nothing(DefaultBedrockClaude) == false);
    assert.is_true(_default_cache_sends_nothing(DefaultResponses) == false);
    assert.is_true(_default_cache_sends_nothing(DefaultChat) == false);
    assert.is_true(_default_cache_sends_nothing(DefaultAzure) == false)
}

function _null_is_default(target: ai.Client) -> bool {
    CacheNull_build_request("Ada", client = target).body == _default_cache_body(target)
}

test "cache(null) is cache()" {
    assert.is_true(_null_is_default(PreviewAnthropic));
    assert.is_true(_null_is_default(DefaultBedrockClaude));
    assert.is_true(_null_is_default(DefaultResponses));
    assert.is_true(_null_is_default(DefaultChat));
    assert.is_true(_null_is_default(OldResponses));
    assert.is_true(_null_is_default(PreviewGemini))
}

// Explicit args are never gated: they are sent as written to a model the
// default would have skipped.
test "cache(args) is sent where the default is withheld" {
    own picture = image.from_base64("image-data", "image/png");
    assert.is_true(_cache_delimiter_is_dropped_by(OldResponses) == false);
    assert.is_true(_cache_delimiter_is_dropped_by(OldChat) == false);
    assert.is_true(_cache_delimiter_is_dropped_by(OldAzure) == false);
    own body = baml.json.parse(CacheMarked_build_request("Ada", picture, client = OldResponses).body);
    own system: json = [
        { "type": "input_text", "text": "You greet people.", "prompt_cache_breakpoint": { "type": "default" } },
    ];
    assert.equal(baml.json.path<json>(body, ".input[0].content"), system)
}

test "default_cache_args per client" {
    own vertex_claude: ai.Client = google.VertexClient.new(
        model = "claude-sonnet-4-5",
        project_id = "p",
        location = "us-east5",
    );
    own vertex_gemini: ai.Client = google.VertexClient.new(
        model = "gemini-2.5-flash",
        project_id = "p",
        location = "us-east5",
    );
    borrow clients: ai.Client[] = [
        PreviewAnthropic,
        DefaultBedrockClaude,
        PreviewBedrock,
        DefaultResponses,
        OldResponses,
        DefaultChat,
        OldChat,
        DefaultAzure,
        OldAzure,
        vertex_claude,
        vertex_gemini,
        PreviewGemini,
        PreviewGeneric,
        PreviewOpenRouter,
        UnroutableOllama,
    ];
    own got: json[] = [];
    for (borrow c in clients) {
        got.push(c.default_cache_args());
    }
    own expected: json[] = [
        { "type": "ephemeral" }, // PreviewAnthropic
        { "type": "default" }, // DefaultBedrockClaude
        null, // PreviewBedrock: not a Claude or Nova model
        { "mode": "explicit" }, // DefaultResponses
        null, // OldResponses: GPT-5.5
        { "mode": "explicit" }, // DefaultChat
        null, // OldChat: GPT-5-mini
        { "mode": "explicit" }, // DefaultAzure
        null, // OldAzure: GPT-5.5
        { "type": "ephemeral" }, // Claude on Vertex
        null, // Gemini on Vertex
        null, // PreviewGemini
        null, // PreviewGeneric
        null, // PreviewOpenRouter
        null, // UnroutableOllama
    ];
    assert.equal(got, expected)
}

// A client that does not say otherwise has no default, so the interface
// method costs an existing implementer nothing.
class NoCacheClient {
    implements ai.Client {
        function requested_model(self) -> string {
            "no-cache"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            PreviewGeneric.render(input)
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            PreviewGeneric.invoke(input)
        }
    }
}

test "a client that does not override default_cache_args has none" {
    own own: ai.Client = NoCacheClient {};
    assert.equal(own.default_cache_args(), null);
    assert.is_true(_default_cache_sends_nothing(own))
}

// Reliability wrappers hand the same input to each member, and the member
// that sends the request resolves the default. So one `${cache()}` is a
// `cachePoint` on a Bedrock member and a `cache_control` on an Anthropic one.
// (`Fallback.render` previews only its first member, so the members are
// rendered directly.)
test "each fallback member resolves its own default" {
    own fallback = ai.clients.Fallback { members: [make_default_bedrock_claude(), make_preview_anthropic()] };
    borrow whole: ai.Client = fallback;
    assert.equal(whole.default_cache_args(), null);
    own bodies: string[] = [];
    for (borrow member in fallback.members) {
        bodies.push(_default_cache_body(member));
    }
    own bedrock_system: json = [{ "text": "You greet people." }, { "cachePoint": { "type": "default" } }];
    assert.equal(baml.json.path<json>(baml.json.parse(bodies[0]), ".system"), bedrock_system);
    assert.is_true(!bodies[0].includes("cache_control"));
    own anthropic_system: json = [
        { "type": "text", "text": "You greet people.", "cache_control": { "type": "ephemeral" } },
    ];
    assert.equal(baml.json.path<json>(baml.json.parse(bodies[1]), ".system"), anthropic_system);
    assert.is_true(!bodies[1].includes("cachePoint"))
}

// `ai.wire.prompt_parts` is where a null `args` takes the default: the caller
// sees the resolved delimiter, or none at all when there is no default.
function _resolved_parts(default_cache_args: json) -> ai.PromptPart[] {
    own message = CacheDefault_spec("Ada").prompt().messages()[1];
    ai.wire.prompt_parts(message, default_cache_args = default_cache_args)
}

test "prompt_parts gives a null-args delimiter the default" {
    own resolved: ai.PromptPart[] = [
        "Long stable document.",
        ai.CacheDelimiter { args: { "type": "x" } },
        "Greet Ada.",
    ];
    assert.equal(_resolved_parts({ "type": "x" }), resolved);
    own joined: ai.PromptPart[] = ["Long stable document. Greet Ada."];
    assert.equal(_resolved_parts(null), joined);
    // the message itself still carries the unresolved delimiter
    own raw = CacheDefault_spec("Ada").prompt().messages()[1].parts[1];
    assert.is_true(raw is ai.CacheDelimiter)
}

// ── distinct instantiations of one generic class ─────────────────────────────

// Two fields instantiate the same generic class with different arguments; each
// field's schema must use its own argument.
class SprBox<T> {
    value: T,
}

class SprBoxPair {
    int_box: SprBox<int>,
    string_box: SprBox<string>,
}

function SprBoxes_spec(input: string) -> ai.FunctionSpec<SprBoxPair> {
    ai.FunctionSpec<SprBoxPair> {
        spec_name: "SprBoxes",
        target_function: SprBoxes,
        args: { "input": input },
        default_client: openai.ResponsesClient.new(model = "gpt-4o"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${input}
        ${ctx.output_format()}
    `,
    }
}

function SprBoxes(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> SprBoxPair {
    SprBoxes_spec(input = input).call(client = own client, on_event = own on_event)
}

function spr_boxes_prompt_fn() -> string {
    SprBoxes_spec("test").prompt().text()
}

test "output format renders each generic instantiation with its own argument" {
    assert.contains(spr_boxes_prompt_fn(), "int_box: {\n    value: int,");
    assert.contains(spr_boxes_prompt_fn(), "string_box: {\n    value: string,")
}
