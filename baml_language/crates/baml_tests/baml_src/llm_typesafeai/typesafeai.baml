@sap.Description(text = "Which team should handle this ticket?")
enum Team {
    @sap.Description(text = "Payments and refunds")
    Billing,
    @sap.Alias(name = "tech")
    @sap.Description(text = "Bugs and outages")
    Technical,
    Account,
    @sap.Skip
    Hidden,
}

class Sentiment {
    @sap.Description(text = "Is the customer angry?")
    angry: bool,
    @sap.Description(text = "How likely is cancellation?")
    churn: float,
}

class Report {
    @sap.Alias(name = "department")
    route: Team,
    @sap.Alias(name = "the customer")
    customer: Sentiment,
    @sap.Alias(name = "the agent")
    agent: Sentiment,
    @sap.Description(text = "What is the mood?")
    mood: "calm" | "angry",
}

class Judged<T> {
    value: T,
    @sap.Description(text = "Is the judgment clear?")
    confident: bool,
}

class Override {
    @sap.Description(text = "Who owns the escalation?")
    route: Team,
}

class Node {
    next: Node?,
}

class DirectNode {
    next: DirectNode,
}

class WithNotes {
    route: Team,
    notes: string,
}

class Empty {
}

class WithSkipped {
    route: Team,
    @sap.Skip
    notes: string?,
    @sap.Skip
    internal: unknown,
    @sap.Skip
    flag: bool?,
    @sap.Skip
    media: image?,
}

class InvalidSkipped {
    route: Team,
    @sap.Skip
    notes: string,
}

function SkipFields_spec(message: string) -> ai.FunctionSpec<WithSkipped> {
    ai.FunctionSpec<WithSkipped> {
        spec_name: "SkipFields",
        target_function: SkipFields,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${message}
    `,
    }
}

function SkipFields(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> WithSkipped {
    SkipFields_spec(message = message).call(client = own client, on_event = own on_event)
}

type Tree = Tree[] | Team;

function Urgent_spec(message: string) -> ai.FunctionSpec<bool> {
    ai.FunctionSpec<bool> {
        spec_name: "Urgent",
        target_function: Urgent,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("instructions")}

        Does this ticket require immediate attention?

        ${role("user")}

        ${message}
    `,
    }
}

function Urgent(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> bool {
    Urgent_spec(message = message).call(client = own client, on_event = own on_event)
}

function Probability_spec(message: string) -> ai.FunctionSpec<float> {
    ai.FunctionSpec<float> {
        spec_name: "Probability",
        target_function: Probability,
        args: { "message": message },
        default_client: ai.clients.resolve(typesafeai.Client.new()),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("instructions")}

        How likely is urgency?

        ${role("user")}

        ${message}
    `,
    }
}

function Probability(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> float {
    Probability_spec(message = message).call(client = own client, on_event = own on_event)
}

function Route_spec(message: string) -> ai.FunctionSpec<Team> {
    ai.FunctionSpec<Team> {
        spec_name: "Route",
        target_function: Route,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${message}
    `,
    }
}

function Route(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Team {
    Route_spec(message = message).call(client = own client, on_event = own on_event)
}

function Assess_spec(message: string) -> ai.FunctionSpec<Report> {
    ai.FunctionSpec<Report> {
        spec_name: "Assess",
        target_function: Assess,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("instructions")}

        You are triaging support tickets.

        ${role("user")}

        ${message}
    `,
    }
}

function Assess(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Report {
    Assess_spec(message = message).call(client = own client, on_event = own on_event)
}

function Generic_spec(message: string) -> ai.FunctionSpec<Judged<Team>> {
    ai.FunctionSpec<Judged<Team>> {
        spec_name: "Generic",
        target_function: Generic,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${message}
    `,
    }
}

function Generic(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Judged<Team> {
    Generic_spec(message = message).call(client = own client, on_event = own on_event)
}

function Optional_spec(message: string) -> ai.FunctionSpec<Team?> {
    ai.FunctionSpec<Team?> {
        spec_name: "Optional",
        target_function: Optional,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("instructions")}

        Pick a team, if any.

        ${role("user")}

        ${message}
    `,
    }
}

function Optional(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Team? {
    Optional_spec(message = message).call(client = own client, on_event = own on_event)
}

function Collide_spec(message: string) -> ai.FunctionSpec<Team | "tech"> {
    ai.FunctionSpec<Team | "tech"> {
        spec_name: "Collide",
        target_function: Collide,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("instructions")}

        Pick an option.

        ${role("user")}

        ${message}
    `,
    }
}

function Collide(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Team | "tech" {
    Collide_spec(message = message).call(client = own client, on_event = own on_event)
}

function Collide_build_request(message: string, client: ai.Client? = null) -> baml.http.Request {
    Collide_spec(message = message).build_request(client = client)
}

function CollideReversed_spec(message: string) -> ai.FunctionSpec<"tech" | Team> {
    ai.FunctionSpec<"tech" | Team> {
        spec_name: "CollideReversed",
        target_function: CollideReversed,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("instructions")}

        Pick an option.

        ${role("user")}

        ${message}
    `,
    }
}

function CollideReversed(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> "tech" | Team {
    CollideReversed_spec(message = message).call(client = own client, on_event = own on_event)
}

function CollideReversed_build_request(message: string, client: ai.Client? = null) -> baml.http.Request {
    CollideReversed_spec(message = message).build_request(client = client)
}

function input(ty: reflect.Type, instructions: bool = true) -> ai.ModelTurnInput {
    own spec = if (instructions) {
        Urgent_spec("Production is down.")
    } else {
        // Use the same closure type with a prompt lacking instructions.
        Bare_spec("Production is down.")
    };
    own ai.FunctionSpec<bool> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        output_type: ty.clone(),
        journal: ai.Journal { log: [] },
        toolbox: ai.tools.Toolbox.new([]),
    }
}

function Bare_spec(message: string) -> ai.FunctionSpec<bool> {
    ai.FunctionSpec<bool> {
        spec_name: "Bare",
        target_function: Bare,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${message}
    `,
    }
}

function Bare(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> bool {
    Bare_spec(message = message).call(client = own client, on_event = own on_event)
}

function noul_body(n: float) -> string {
    baml.json.stringify(
        {
            "answers": { "result": { "type": "noul", "noul": n } },
            "usage": { "input_tokens": 142, "output_tokens": 9 },
        },
    )
}

function choice_body(key: string) -> string {
    // Deliberately contradict probabilities: only choice determines the value.
    baml.json.stringify(
        {
            "answers": {
                "result": {
                    "type": "choice",
                    "choice": key,
                    "probabilities": { "wrong": 1.0 },
                    "confidence": 0.8,
                },
            },
        },
    )
}

function noun_thresholds() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(noul_body(0.5))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "test-key", base_url = mock.base_url());
        own agent = ai.Agent.new(client = own cl);
        own result = agent.run(Urgent_spec("Production is down."));
        assert.is_true(result.value);
        own usage = ai.events.usage_for(
            result.usage,
            ai.events.ModelKey { provider: "typesafeai", model: "jev-latest" },
        );
        assert.equal(usage?.input_tokens, 142);
        assert.equal(usage?.output_tokens, 9);
        own sent = mock.last_request();
        assert.equal(sent.path(), "/systemone");
        assert.equal(sent.header("authorization"), "Bearer test-key");
        assert.equal(baml.json.path<string>(sent.json(), ".model"), "jev-latest");
        assert.equal(baml.json.path<string>(sent.json(), ".state"), "Production is down.");
        assert.equal(baml.json.path<string>(sent.json(), ".questions.result.type"), "noul");
        assert.equal(
            baml.json.path<string>(sent.json(), ".questions.result.instructions"),
            "Does this ticket require immediate attention?",
        );
        own p = agent.run(Probability_spec("Production is down."));
        assert.equal(p.value, 0.5);
        true
    })
}

test "noul threshold, float, request and usage" {
    assert.is_true(noun_thresholds())
}

function below_threshold(n: float) -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(noul_body(n))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        ai.Agent.new(client = typesafeai.Client.new(api_key = "k", base_url = mock.base_url()))
            .run(Urgent_spec("ticket"))
            .value
    })
}

test "noul false below 0.5" {
    assert.equal(below_threshold(0.49), false)
}

test "noul zero" {
    assert.equal(below_threshold(0.0), false)
}

test "noul one" {
    assert.is_true(below_threshold(1.0))
}

function enum_and_collisions() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(choice_body("tech"))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own agent = ai.Agent.new(client = own cl);
        assert.equal(agent.run(Route_spec("outage")).value, Team.Technical);
        own body = mock.last_request().json();
        assert.equal(
            baml.json.path<string>(body, ".questions.result.instructions"),
            "Which team should handle this ticket?",
        );
        own criteria = baml.json.path<map<string, baml.json.json>>(body, ".questions.result.criteria");
        assert.equal(criteria.get("tech"), "Bugs and outages");
        assert.is_true(criteria.has("Account"));
        assert.equal(criteria.get("Account"), null);
        assert.equal(criteria.has("Hidden"), false);
        // Reflection canonicalizes both spellings to the same order.
        // The first reflected member owns a collided key.
        assert.equal(agent.run(Collide_spec("outage")).value, "tech");
        assert.equal(agent.run(CollideReversed_spec("outage")).value, "tech");
        true
    })
}

test "enum metadata and first-owner collisions" {
    assert.is_true(enum_and_collisions())
}

function optional_null() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(choice_body("<null>"))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own value = ai.Agent.new(client = own cl).run(Optional_spec("nothing to route")).value;
        assert.equal(value, null);
        assert.equal(
            baml.json.path<string>(mock.last_request().json(), ".questions.result.instructions"),
            "Pick a team, if any.",
        );
        true
    })
}

test "optional enum null" {
    assert.is_true(optional_null())
}

function literal_decode(ty: reflect.Type, key: string) -> unknown {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(choice_body(key))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own turn = cl.invoke(input(ty));
        turn.parsed_output?.value
    })
}

test "client defaults keep a lazy credential and the TypeSafe base URL" {
    own cl = typesafeai.Client.new();
    borrow credential: baml.env.Ref = cl.api_key else {
        throw "expected an environment credential reference"
    };
    assert.equal(credential.name, "TYPESAFE_API_KEY");
    assert.equal(cl.base_url, "https://api.typesafe.ai/v1");
    own request = cl.render(input(bool.type()));
    assert.equal(request.url, "https://api.typesafe.ai/v1/systemone");
    assert.equal(request.headers.get("authorization"), null)
}

test "client constructor keeps explicit credentials and endpoint overrides" {
    own cl = typesafeai.Client.new(api_key = "test-key", base_url = "http://localhost:1234");
    assert.equal(cl.api_key, "test-key");
    assert.equal(cl.base_url, "http://localhost:1234");
    assert.equal(cl.render(input(bool.type())).url, "http://localhost:1234/systemone")
}

test "long_context and headers appear in the rendered request" {
    own request = typesafeai.Client
        .new(long_context = true, headers = { "X-Trace": "abc", "Authorization": "Bearer proxy" })
        .render(input(bool.type()));
    assert.equal(request.headers.get("typesafe-danger-zone-long-context"), "true");
    assert.equal(request.headers.get("x-trace"), "abc");
    assert.equal(request.headers.get("authorization"), "Bearer proxy");
    own plain = typesafeai.Client.new().render(input(bool.type()));
    assert.equal(plain.headers.get("typesafe-danger-zone-long-context"), null)
}

function sends_long_context() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(noul_body(0.9))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(
            api_key = "test-key",
            base_url = mock.base_url(),
            long_context = true,
            headers = { "authorization": "Bearer proxy", "content-type": "application/json; charset=utf-8" },
        );
        assert.is_true(ai.Agent.new(client = own cl).run(Urgent_spec("Production is down.")).value);
        own sent = mock.last_request();
        assert.equal(sent.header("typesafe-danger-zone-long-context"), "true");
        assert.equal(sent.header("authorization"), "Bearer proxy");
        assert.equal(sent.header("content-type"), "application/json; charset=utf-8");
        true
    })
}

test "long_context header is sent and user headers override defaults" {
    assert.is_true(sends_long_context())
}

test "int literal union" {
    assert.equal(literal_decode(reflect.Type.of<1 | 2 | 3>(), "2"), 2)
}

test "string literal union" {
    assert.equal(literal_decode(reflect.Type.of<"calm" | "angry">(), "angry"), "angry")
}

test "bool literal in mixed union" {
    assert.equal(literal_decode(reflect.Type.of<true | "unsure">(), "true"), true)
}

test "enum variant subset" {
    assert.equal(
        literal_decode(reflect.Type.of<Team.Billing | Team.Technical>(), "tech"),
        Team.Technical,
    )
}

test "bigint literal preserves precision" {
    assert.equal(
        literal_decode(reflect.Type.of<9007199254740993n | "unsure">(), "9007199254740993"),
        9007199254740993n,
    )
}

test "negative int and bigint choice keys have no suffix" {
    assert.equal(literal_decode(reflect.Type.of<-12 | "unsure">(), "-12"), -12);
    assert.equal(
        literal_decode(reflect.Type.of<-9007199254740993n | "unsure">(), "-9007199254740993"),
        -9007199254740993n,
    )
}

type EscapedChoice = "a\"b\\c" | "unsure";

test "false and raw string choice keys" {
    assert.equal(literal_decode(reflect.Type.of<false | "unsure">(), "false"), false);
    assert.equal(literal_decode(reflect.Type.of<EscapedChoice>(), "a\"b\\c"), "a\"b\\c")
}

class ExactChoice {
    // The enum's wire key is "tech"; the literal's is "Technical".
    // JSON serializes both values as "Technical", so assembling the class
    // through JSON would lose which one was chosen.
    @sap.Description(text = "Choose a team or the literal label")
    route: Team | "Technical",
}

function ExactChoiceResult_spec(message: string) -> ai.FunctionSpec<ExactChoice> {
    ai.FunctionSpec<ExactChoice> {
        spec_name: "ExactChoiceResult",
        target_function: ExactChoiceResult,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${message}
    `,
    }
}

function ExactChoiceResult(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> ExactChoice {
    ExactChoiceResult_spec(message = message).call(client = own client, on_event = own on_event)
}

function exact_class_choice(key: string) -> Team | "Technical" {
    own body = baml.json.stringify({ "answers": { "route": { "type": "choice", "choice": key } } });
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        ai.Agent.new(client = own cl).run(ExactChoiceResult_spec("outage")).value.route
    })
}

test "class assembly keeps a chosen enum apart from an equal string literal" {
    own literal: unknown = exact_class_choice("Technical");
    assert.is_true(literal is string);
    assert.equal(literal, "Technical");
    own chosen: unknown = exact_class_choice("tech");
    assert.is_true(chosen is Team);
    assert.equal(chosen, Team.Technical)
}

function MediaInput_spec(media: image | audio | video | pdf) -> ai.FunctionSpec<bool> {
    ai.FunctionSpec<bool> {
        spec_name: "MediaInput",
        target_function: MediaInput,
        args: { "media": media.clone() },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("instructions")}

        Is it urgent?

        ${role("user")}

        ${media}
    `,
    }
}

function MediaInput(media: image | audio | video | pdf, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> bool {
    MediaInput_spec(media = media).call(client = own client, on_event = own on_event)
}

function rejects_media(media: image | audio | video | pdf) -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(noul_body(0.9))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own result = ai.Agent.new(client = own cl).run(MediaInput_spec(media)).value catch_all (e) {
            own invalid: ai.errors.InvalidRequest => {
                assert.equal(mock.request_count(), 0);
                return true;
            },
            _ => {
                return false;
            },
        };
        false
    })
}

test "reject image input" {
    assert.is_true(
        rejects_media(baml.media.Image.from_url("https://example.invalid/image.png", null)),
    )
}

test "reject audio input" {
    assert.is_true(rejects_media(baml.media.Audio.from_base64("QUJD", "audio/mpeg")))
}

test "reject video input" {
    assert.is_true(rejects_media(baml.media.Video.from_base64("QUJD", "video/mp4")))
}

test "reject pdf input" {
    assert.is_true(rejects_media(baml.media.Pdf.from_base64("QUJD", "application/pdf")))
}

function wire_capture() -> bool {
    own body = noul_body(0.9);
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "private-key", base_url = mock.base_url());
        own turn = cl.invoke(input(bool.type()));
        assert.equal(turn.calls.at(0)?.http_response?.body, body);
        assert.equal(turn.calls.at(0)?.http_request?.headers.get("authorization"), "REDACTED");
        own quiet = typesafeai.Client.new(
            api_key = "private-key",
            base_url = mock.base_url(),
            capture_wire = false,
        );
        own no_body = quiet.invoke(input(bool.type()));
        assert.equal(no_body.calls.at(0)?.http_response?.body, null);
        true
    })
}

test "wire capture preserves envelope and redacts credentials" {
    assert.is_true(wire_capture())
}

function http_error(status: int) -> string {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.with_headers(status, "failure", { "retry-after": "3" })], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own result = cl.invoke(input(bool.type())).terminal_text() catch_all (e) {
            own limited: ai.errors.RateLimited => {
                return `limited:${limited.retry_after_ms ?? 0}`;
            },
            own invalid: ai.errors.InvalidRequest => {
                return "invalid";
            },
            own unavailable: ai.errors.NetworkFailure => {
                return "unavailable";
            },
            _ => {
                return "other";
            },
        };
        "no error"
    })
}

test "http validation error" {
    assert.equal(http_error(422), "invalid")
}

test "http rate limit preserves retry delay" {
    assert.equal(http_error(429), "limited:3000")
}

function runtime_shorthand() -> string {
    own provider = "typesafeai";
    ai.clients.resolve(`${provider}/jev-latest`).requested_model()
}

test "runtime shorthand" {
    assert.equal(runtime_shorthand(), "jev-latest")
}

function nested_report() -> bool {
    own canned = `{"answers":{"route":{"type":"choice","choice":"tech"},"customer.angry":{"type":"noul","noul":0.88},"customer.churn":{"type":"noul","noul":0.42},"agent.angry":{"type":"noul","noul":0.1},"agent.churn":{"type":"noul","noul":0.2},"mood":{"type":"choice","choice":"angry"}}}`;
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(canned)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own report = ai.Agent.new(client = own cl).run(Assess_spec("outage")).value;
        assert.equal(report.route, Team.Technical);
        assert.is_true(report.customer.angry);
        assert.equal(report.customer.churn, 0.42);
        assert.equal(report.agent.angry, false);
        assert.equal(report.mood, "angry");
        own questions = baml.json.path<map<string, baml.json.json>>(mock.last_request().json(), ".questions");
        assert.equal(questions.length(), 6);
        own customer = baml.json.path<string>(questions.get("customer.angry"), ".instructions");
        assert.contains(customer, "You are triaging support tickets.");
        assert.contains(customer, "the customer.angry: Is the customer angry?");
        assert.contains(
            baml.json.path<string>(questions.get("agent.angry"), ".instructions"),
            "the agent.angry:",
        );
        assert.contains(
            baml.json.path<string>(questions.get("route"), ".instructions"),
            "department: Which team should handle this ticket?",
        );
        true
    })
}

test "nested classes flatten and rebuild" {
    assert.is_true(nested_report())
}

function generic_class() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(`{"answers":{"value":{"type":"choice","choice":"tech"},"confident":{"type":"noul","noul":0.9}}}`)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own value = ai.Agent.new(client = own cl).run(Generic_spec("outage")).value;
        value.value == Team.Technical && value.confident
    })
}

test "realized generic class" {
    assert.is_true(generic_class())
}

type BigintChoice = 123456789012345678901234567890n | -123456789012345678901234567890n | "unsure";

class BigintReport {
    selected: Judged<BigintChoice>,
}

function BigintClassResult_spec(message: string) -> ai.FunctionSpec<BigintReport> {
    ai.FunctionSpec<BigintReport> {
        spec_name: "BigintClassResult",
        target_function: BigintClassResult,
        args: { "message": message },
        default_client: typesafeai.Client.new(model = "jev-latest"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("instructions")}

        Choose the matching identifier.

        ${role("user")}

        ${message}
    `,
    }
}

function BigintClassResult(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> BigintReport {
    BigintClassResult_spec(message = message).call(client = own client, on_event = own on_event)
}

function bigint_class_choice(key: string) -> BigintChoice {
    own body = baml.json.stringify(
        {
            "answers": {
                "selected.value": { "type": "choice", "choice": key },
                "selected.confident": { "type": "noul", "noul": 0.9 },
            },
        },
    );
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own result = ai.Agent.new(client = own cl).run(BigintClassResult_spec(key)).value;
        assert.is_true(result.selected.confident);
        result.selected.value
    })
}

test "bigint choices retain precision through nested generic class assembly" {
    assert.equal(
        bigint_class_choice("123456789012345678901234567890"),
        123456789012345678901234567890n,
    );
    assert.equal(
        bigint_class_choice("-123456789012345678901234567890"),
        -123456789012345678901234567890n,
    )
}

test "bigint class union still decodes its string alternative" {
    assert.equal(bigint_class_choice("unsure"), "unsure")
}

function rejects(ty: reflect.Type, instructions: bool = true) -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok("{}")], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own rejected = cl.invoke(input(ty, instructions = instructions)).terminal_text() catch_all (e) {
            own invalid: ai.errors.InvalidRequest => {
                assert.equal(mock.request_count(), 0);
                return true;
            },
            _ => {
                return false;
            },
        };
        false
    })
}

test "reject string" {
    assert.is_true(rejects(string.type()))
}

test "reject int" {
    assert.is_true(rejects(int.type()))
}

test "reject bigint" {
    assert.is_true(rejects(bigint.type()))
}

test "reject string array" {
    assert.is_true(rejects(reflect.Type.of<string[]>()))
}

test "reject enum array" {
    assert.is_true(rejects(reflect.Type.of<Team[]>()))
}

test "reject map" {
    assert.is_true(rejects(reflect.Type.of<map<string, Team>>()))
}

test "reject optional bool" {
    assert.is_true(rejects(reflect.Type.of<bool?>()))
}

test "reject optional float" {
    assert.is_true(rejects(reflect.Type.of<float?>()))
}

test "reject optional class" {
    assert.is_true(rejects(reflect.Type.of<Report?>()))
}

test "reject class union" {
    assert.is_true(rejects(reflect.Type.of<Report | Sentiment>()))
}

test "reject mixed structural union" {
    assert.is_true(rejects(reflect.Type.of<Team | Sentiment>()))
}

test "reject unsupported leaf" {
    assert.is_true(rejects(WithNotes.type()))
}

test "reject recursive class" {
    assert.is_true(rejects(Node.type()))
}

test "reject direct recursion by identity" {
    assert.is_true(rejects(DirectNode.type()))
}

test "reject recursive alias" {
    assert.is_true(rejects(reflect.Type.of<Tree>()))
}

test "reject image output" {
    assert.is_true(rejects(image.type()))
}

test "reject audio output" {
    assert.is_true(rejects(audio.type()))
}

test "reject pdf output" {
    assert.is_true(rejects(pdf.type()))
}

test "reject empty instructions" {
    assert.is_true(rejects(bool.type(), instructions = false))
}

test "union ignores member description" {
    assert.is_true(rejects(reflect.Type.of<Team?>(), instructions = false))
}

test "reject singleton" {
    assert.is_true(rejects(reflect.Type.of<"approved">()))
}

test "reject empty class" {
    assert.is_true(rejects(Empty.type()))
}

function malformed(body: string, ty: reflect.Type? = null) -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own result = cl.invoke(input(ty ?? bool.type())).terminal_text() catch_all (e) {
            own failed: ai.errors.ParseFailed => {
                return true;
            },
            own invalid: ai.errors.InvalidResponse => {
                return true;
            },
            _ => {
                return false;
            },
        };
        false
    })
}

test "reject missing answer" {
    assert.is_true(malformed(`{"answers":{}}`))
}

test "reject wrong answer kind" {
    assert.is_true(malformed(`{"answers":{"result":{"type":"choice","noul":0.9}}}`))
}

test "reject out-of-range probability" {
    assert.is_true(malformed(noul_body(1.1)))
}

test "reject malformed response" {
    assert.is_true(malformed("not json"))
}

test "reject unoffered choice" {
    assert.is_true(malformed(choice_body("not-offered"), ty = Team.type()))
}

test "reject missing choice" {
    assert.is_true(malformed(`{"answers":{"result":{"type":"choice"}}}`, ty = Team.type()))
}

function preview_metadata() -> bool {
    own cl = typesafeai.Client.new(api_key = "secret");
    own req = cl.render(input(Override.type(), instructions = false));
    assert.equal(req.headers.has("authorization"), false);
    assert.equal(req.url, "https://api.typesafe.ai/v1/systemone");
    assert.equal(
        baml.json.path<string>(baml.json.parse(req.body), ".questions.route.instructions"),
        "Who owns the escalation?",
    );
    assert.equal(Urgent_spec("x").requested_model(), "jev-latest");
    true
}

test "preview and description precedence" {
    assert.is_true(preview_metadata())
}

function boolean_union() -> string {
    own cl = typesafeai.Client.new();
    baml.json.path<string>(
        baml.json.parse(cl.render(input(reflect.Type.of<true | false>())).body),
        ".questions.result.type",
    )
}

test "true or false normalizes to noul" {
    assert.equal(boolean_union(), "noul")
}

function skipped_subset() -> bool {
    own req = typesafeai.Client.new().render(
        input(reflect.Type.of<Team.Billing | Team.Technical | Team.Hidden>()),
    );
    own choices = baml.json.path<map<string, baml.json.json>>(
        baml.json.parse(req.body),
        ".questions.result.criteria",
    );
    choices.length() == 2 && !choices.has("Hidden")
}

test "skip applies to enum variant subsets" {
    assert.is_true(skipped_subset())
}

function skipped_fields() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(`{"answers":{"route":{"type":"choice","choice":"tech"}}}`)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = typesafeai.Client.new(api_key = "k", base_url = mock.base_url());
        own value = ai.Agent.new(client = own cl).run(SkipFields_spec("outage")).value;
        assert.equal(value.route, Team.Technical);
        assert.equal(value.notes, null);
        assert.equal(value.internal, null);
        assert.equal(value.flag, null);
        assert.equal(value.media, null);
        own questions = baml.json.path<map<string, baml.json.json>>(mock.last_request().json(), ".questions");
        assert.equal(questions.length(), 1);
        assert.is_true(questions.has("route"));
        true
    })
}

test "skipped class fields are omitted and filled with null" {
    assert.is_true(skipped_fields())
}

test "reject nonnullable skipped fields before HTTP" {
    assert.is_true(rejects(InvalidSkipped.type()))
}

testset "live" with testing.Sequential() {
    test "preconditions" {
        assert.is_true(true)
    }
    if (baml.env.get("TYPESAFE_API_KEY") != null) {
        test "shorthand bool" {
            assert.is_true(
                Urgent(
                    "Production is down and all customers are unable to use the service. Fix this immediately.",
                ),
            )
        }
        test "explicit client float" {
            assert.is_true(Probability("Production is down. This is an emergency!") >= 0.5)
        }
        test "enum" {
            assert.equal(
                Route("The API is returning 500 errors and our production integration is down."),
                Team.Technical,
            )
        }
    } else {
        log.warn("live typesafeai tests not registered: TYPESAFE_API_KEY is unset")
    }
}
