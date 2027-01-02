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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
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
        default_client: ai.clients.resolve(openai.DecisionsClient.new()),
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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${message}
    `,
    }
}

function Bare(message: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> bool {
    Bare_spec(message = message).call(client = own client, on_event = own on_event)
}

function rejects(ty: reflect.Type, instructions: bool = true) -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok("{}")], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url());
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

function predicate_body(n: float) -> string {
    baml.json.stringify(
        {
            "model": "gpt-6-luna",
            "answers": [{ "name": "result", "type": "predicate", "probability": n }],
            "usage": { "input_tokens": 142, "output_tokens": 0 },
        },
    )
}

function choice_body(key: string) -> string {
    baml.json.stringify(
        {
            "answers": [
                {
                    "name": "result",
                    "type": "choice",
                    "choice": key,
                    "probabilities": [{ "value": "wrong", "probability": 1.0 }],
                    "confidence": 0.8,
                },
            ],
        },
    )
}

function predicate(n: float, ty: reflect.Type) -> unknown {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(predicate_body(n))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = openai.DecisionsClient.new(api_key = "test-key", base_url = mock.base_url());
        own turn = cl.invoke(input(ty));
        assert.equal(turn.calls.length(), 1);
        assert.equal(turn.calls[0].resolved_model.to_json(), { "provider": "openai-decisions", "model": "gpt-6-luna" });
        assert.equal(
            turn.calls[0].usage.to_json(),
            {
                "input_tokens": 142,
                "output_tokens": 0,
                "cached_input_tokens": null,
                "reasoning_tokens": null,
                "cache_write_input_tokens": null,
                "uncached_input_tokens": 142,
            },
        );
        assert.equal(turn.resolved_model?.model, "gpt-6-luna");
        own sent = mock.last_request();
        assert.equal(sent.path(), "/decisions");
        assert.equal(sent.header("authorization"), "Bearer test-key");
        assert.equal(
            sent.json(),
            {
                "model": "gpt-6-luna",
                "input": "Production is down.",
                "questions": [
                    {
                        "type": "predicate",
                        "name": "result",
                        "instructions": "Does this ticket require immediate attention?",
                    },
                ],
            },
        );
        turn.parsed_output?.value
    })
}

test "predicate request, usage, thresholds and probability outputs" {
    assert.equal(predicate(0.0, bool.type()), false);
    assert.equal(predicate(0.49, bool.type()), false);
    assert.equal(predicate(0.5, bool.type()), true);
    assert.equal(predicate(1.0, bool.type()), true);
    assert.equal(predicate(0.72, float.type()), 0.72)
}

function choose(ty: reflect.Type, key: string) -> unknown {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(choice_body(key))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url())
            .invoke(input(ty))
            .parsed_output?.value
    })
}

test "enum aliases, finite unions, optional null and bigint choices" {
    assert.equal(choose(Team.type(), "tech"), Team.Technical);
    assert.equal(choose(reflect.Type.of<Team?>(), "<null>"), null);
    assert.equal(choose(reflect.Type.of<1 | 2 | 3>(), "2"), 2);
    assert.equal(choose(reflect.Type.of<"calm" | "angry">(), "angry"), "angry");
    assert.equal(choose(reflect.Type.of<true | "unsure">(), "true"), true);
    assert.equal(
        choose(reflect.Type.of<9007199254740993n | "unsure">(), "9007199254740993"),
        9007199254740993n,
    );
    assert.equal(choose(reflect.Type.of<Team.Billing | Team.Technical>(), "tech"), Team.Technical);
    assert.equal(choose(reflect.Type.of<Team | "tech">(), "tech"), Team.Technical)
}

test "defaults, lazy credentials, preview and both shorthand paths" {
    own cl = openai.DecisionsClient.new();
    assert.is_type<baml.env.Ref>(cl.api_key);
    assert.equal(
        cl.to_json(),
        {
            "model": "gpt-6-luna",
            "api_key": { "name": "OPENAI_API_KEY" },
            "base_url": "https://api.openai.com/v1",
            "timeout": null,
            "capture_wire": true,
        },
    );
    assert.equal(cl.requested_model(), "gpt-6-luna");
    assert.equal(Urgent_spec("x").requested_model(), cl.requested_model());
    own provider = "openai-decisions";
    assert.equal(ai.clients.resolve(`${provider}/gpt-6-luna`).requested_model(), cl.requested_model());
    own req = cl.render(input(Override.type(), instructions = false));
    assert.equal(
        req.to_json(),
        {
            "method": "POST",
            "url": "https://api.openai.com/v1/decisions",
            "headers": { "content-type": "application/json" },
            "body": baml.json.stringify(
                {
                    "model": "gpt-6-luna",
                    "input": "Production is down.",
                    "questions": [
                        {
                            "type": "choice",
                            "name": "route",
                            "instructions": "Who owns the escalation?",
                            "choices": [
                                { "value": "Billing", "description": "Payments and refunds" },
                                { "value": "tech", "description": "Bugs and outages" },
                                { "value": "Account" },
                            ],
                        },
                    ],
                },
            ),
            "timeout": null,
            "connect_timeout": null,
        },
    );
    own custom = openai.DecisionsClient.new(
        model = "custom-model",
        api_key = "secret",
        base_url = "http://localhost:1234",
    );
    own custom_req = custom.render(input(bool.type()));
    assert.equal(
        custom_req.to_json(),
        {
            "method": "POST",
            "url": "http://localhost:1234/decisions",
            "headers": { "content-type": "application/json" },
            "body": baml.json.stringify(
                {
                    "model": "custom-model",
                    "input": "Production is down.",
                    "questions": [
                        {
                            "type": "predicate",
                            "name": "result",
                            "instructions": "Does this ticket require immediate attention?",
                        },
                    ],
                },
            ),
            "timeout": null,
            "connect_timeout": null,
        },
    )
}

test "enum descriptions, aliases and skips become choice options" {
    own req = openai.DecisionsClient.new().render(input(Team.type(), instructions = false));
    assert.equal(
        baml.json.parse(req.body),
        {
            "model": "gpt-6-luna",
            "input": "Production is down.",
            "questions": [
                {
                    "type": "choice",
                    "name": "result",
                    "instructions": "Which team should handle this ticket?",
                    "choices": [
                        { "value": "Billing", "description": "Payments and refunds" },
                        { "value": "tech", "description": "Bugs and outages" },
                        { "value": "Account" },
                    ],
                },
            ],
        },
    )
}

function nested_result() -> bool {
    own body = baml.json.stringify(
        {
            "answers": [
                { "name": "mood", "type": "choice", "choice": "angry" },
                { "name": "agent.churn", "type": "predicate", "probability": 0.2 },
                { "name": "route", "type": "choice", "choice": "tech" },
                { "name": "customer.angry", "type": "predicate", "probability": 0.9 },
                { "name": "customer.churn", "type": "predicate", "probability": 0.8 },
                { "name": "agent.angry", "type": "predicate", "probability": 0.1 },
            ],
        },
    );
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url());
        own result = ai.Agent.new(client = own cl).run(Assess_spec("outage")).value;
        assert.equal(
            result.to_json(),
            {
                "route": "Technical",
                "customer": { "angry": true, "churn": 0.8 },
                "agent": { "angry": false, "churn": 0.2 },
                "mood": "angry",
            },
        );
        assert.equal(
            mock.last_request().json(),
            {
                "model": "gpt-6-luna",
                "input": "outage",
                "questions": [
                    {
                        "type": "choice",
                        "name": "route",
                        "instructions": "You are triaging support tickets.\n\ndepartment: Which team should handle this ticket?",
                        "choices": [
                            { "value": "Billing", "description": "Payments and refunds" },
                            { "value": "tech", "description": "Bugs and outages" },
                            { "value": "Account" },
                        ],
                    },
                    {
                        "type": "predicate",
                        "name": "customer.angry",
                        "instructions": "You are triaging support tickets.\n\nthe customer.angry: Is the customer angry?",
                    },
                    {
                        "type": "predicate",
                        "name": "customer.churn",
                        "instructions": "You are triaging support tickets.\n\nthe customer.churn: How likely is cancellation?",
                    },
                    {
                        "type": "predicate",
                        "name": "agent.angry",
                        "instructions": "You are triaging support tickets.\n\nthe agent.angry: Is the customer angry?",
                    },
                    {
                        "type": "predicate",
                        "name": "agent.churn",
                        "instructions": "You are triaging support tickets.\n\nthe agent.churn: How likely is cancellation?",
                    },
                    {
                        "type": "choice",
                        "name": "mood",
                        "instructions": "You are triaging support tickets.\n\nWhat is the mood?",
                        "choices": [{ "value": "calm" }, { "value": "angry" }],
                    },
                ],
            },
        );
        true
    })
}

test "nested typed outputs reconstruct by answer name and preserve metadata" {
    assert.is_true(nested_result())
}

function skipped_result() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(`{"answers":[{"name":"route","type":"choice","choice":"tech"}]}`)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url());
        own value = ai.Agent.new(client = own cl).run(SkipFields_spec("outage")).value;
        assert.equal(
            value.to_json(),
            { "route": "Technical", "notes": null, "internal": null, "flag": null, "media": null },
        );
        assert.equal(
            mock.last_request().json(),
            {
                "model": "gpt-6-luna",
                "input": "outage",
                "questions": [
                    {
                        "type": "choice",
                        "name": "route",
                        "instructions": "Which team should handle this ticket?",
                        "choices": [
                            { "value": "Billing", "description": "Payments and refunds" },
                            { "value": "tech", "description": "Bugs and outages" },
                            { "value": "Account" },
                        ],
                    },
                ],
            },
        );
        true
    })
}

test "skipped nullable fields are omitted and reconstructed as null" {
    assert.is_true(skipped_result())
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
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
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
    own body = baml.json.stringify({ "answers": [{ "name": "route", "type": "choice", "choice": key }] });
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url());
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

function malformed(body: string, ty: reflect.Type? = null) -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url());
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

test "malformed answers fail without inventing outputs" {
    assert.is_true(malformed(`{"answers":[]}`));
    assert.is_true(malformed(`{"answers":[{"type":"predicate","probability":0.9}]}`));
    assert.is_true(malformed(`{"answers":[{"name":"wrong","type":"predicate","probability":0.9}]}`));
    assert.is_true(malformed(`{"answers":[{"name":"result","type":"choice","probability":0.9}]}`));
    assert.is_true(malformed(`{"answers":[{"name":"result","type":"predicate"}]}`));
    assert.is_true(malformed(predicate_body(1.1)));
    assert.is_true(malformed(predicate_body(-0.1)));
    assert.is_true(malformed(choice_body("not-offered"), ty = Team.type()));
    assert.is_true(
        malformed(
            `{"answers":[{"name":"route","type":"choice","choice":"tech"},{"name":"route","type":"choice","choice":"tech"}]}`,
            ty = Judged<Team>.type(),
        ),
    );
    assert.is_true(malformed(`{"answers":{}}`))
}

function refuses() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(`{"answers":[{"name":"result","type":"refusal"}]}`)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own value = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url()).invoke(
            input(bool.type()),
        ) catch (e) {
            ai.errors.Refused => {
                assert.equal(
                    e.to_json(),
                    {
                        "provider": "openai-decisions",
                        "reason": "Decisions refused question result",
                        "raw_body": null,
                    },
                );
                return true;
            },
        };
        false
    })
}

test "model refusals are typed" {
    assert.is_true(refuses())
}

function MediaInput_spec(media: image | audio | video | pdf) -> ai.FunctionSpec<bool> {
    ai.FunctionSpec<bool> {
        spec_name: "MediaInput",
        target_function: MediaInput,
        args: { "media": media.clone() },
        default_client: openai.DecisionsClient.new(model = "gpt-6-luna"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("instructions")}
        Is there visible damage?
        ${role("user")}
        Inspect this product: ${media}
    `,
    }
}

function MediaInput(media: image | audio | video | pdf, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> bool {
    MediaInput_spec(media = media).call(client = own client, on_event = own on_event)
}

function media_input(media: image | audio | video | pdf) -> ai.ModelTurnInput {
    own spec = MediaInput_spec(media);
    own ai.FunctionSpec<bool> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        output_type: bool.type(),
        journal: ai.Journal { log: [] },
        toolbox: ai.tools.Toolbox.new([]),
    }
}

function inline_image() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(predicate_body(0.9))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url());
        own media = baml.media.Image.from_base64("YWJj", "image/png");
        own turn = cl.invoke(media_input(media));
        assert.equal(turn.parsed_output?.value, true);
        assert.equal(
            mock.last_request().json(),
            {
                "model": "gpt-6-luna",
                "input": [
                    {
                        "role": "user",
                        "content": [
                            { "type": "input_text", "text": "Inspect this product:" },
                            { "type": "input_image", "image_url": "data:image/png;base64,YWJj" },
                        ],
                    },
                ],
                "questions": [
                    {
                        "type": "predicate",
                        "name": "result",
                        "instructions": "Is there visible damage?",
                    },
                ],
            },
        );
        assert.equal(cl.render(media_input(media)).body, mock.last_request().body);
        true
    })
}

test "inline image evidence and pure preview" {
    assert.is_true(inline_image())
}

function rejects_media(media: image | audio | video | pdf) -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(predicate_body(0.9))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own result = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url()).invoke(
            media_input(media),
        ) catch (e) {
            ai.errors.InvalidRequest => {
                assert.equal(mock.request_count(), 0);
                return true;
            },
        };
        false
    })
}

test "unsupported media is rejected before HTTP" {
    assert.is_true(rejects_media(baml.media.Audio.from_base64("QUJD", "audio/mpeg")));
    assert.is_true(rejects_media(baml.media.Video.from_base64("QUJD", "video/mp4")));
    assert.is_true(rejects_media(baml.media.Pdf.from_base64("QUJD", "application/pdf")))
}

test "remote image preview never downloads bytes" {
    own cl = openai.DecisionsClient.new();
    own result = cl.render(media_input(baml.media.Image.from_url("https://example.invalid/image.png", null))) catch (e) {
        ai.errors.PreviewUnsupported => {
            return;
        },
    };
    throw "expected PreviewUnsupported"
}

function wire_capture() -> bool {
    own body = predicate_body(0.9);
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = openai.DecisionsClient.new(api_key = "private-key", base_url = mock.base_url());
        own turn = cl.invoke(input(bool.type()));
        assert.equal(turn.calls.at(0)?.http_response?.body, body);
        assert.equal(turn.calls.at(0)?.http_request?.headers.get("authorization"), "REDACTED");
        own quiet = openai.DecisionsClient.new(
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
        own cl = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url());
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

function decisions_tool() -> string {
    "unused"
}

test "journal evidence preserves prompt, user and assistant order" {
    own turn = input(bool.type());
    own history = ai.Journal {
        log: [
            ai.events.UserMessage.new("follow-up"),
            ai.events.AssistantMessage {
                content: [ai.content.Text { text: "earlier answer" }],
                resolved_model: ai.events.ModelKey { provider: "openai-decisions", model: "previous" },
                requested_model: "previous",
            },
        ],
    };
    own req = openai.DecisionsClient.new().render(
        ai.ModelTurnInput {
            prompt: turn.prompt,
            output_type: turn.output_type,
            journal: history,
            toolbox: turn.toolbox,
        },
    );
    assert.equal(
        baml.json.path<string>(baml.json.parse(req.body), ".input"),
        "Production is down.\n\nfollow-up\n\nearlier answer",
    )
}

test "tools are rejected before HTTP" {
    own turn = input(bool.type());
    own request = openai.DecisionsClient.new().render(
        ai.ModelTurnInput {
            prompt: turn.prompt,
            output_type: turn.output_type,
            journal: turn.journal,
            toolbox: ai.tools.Toolbox.new([ai.tools.tool(decisions_tool)]),
        },
    ) catch (e) {
        ai.errors.InvalidRequest => {
            return;
        },
    };
    throw "expected InvalidRequest"
}

test "tool history is rejected before HTTP" {
    own turn = input(bool.type());
    own request = openai.DecisionsClient.new().render(
        ai.ModelTurnInput {
            prompt: turn.prompt,
            output_type: turn.output_type,
            journal: ai.Journal { log: [ai.events.ToolCompleted.new("id", "result")] },
            toolbox: turn.toolbox,
        },
    ) catch (e) {
        ai.errors.InvalidRequest => {
            return;
        },
    };
    throw "expected InvalidRequest"
}

function fetched_image() -> bool {
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.with_headers(200, "abc", { "content-type": "image/png" }), root.llm_mock.MockResponse.ok(predicate_body(0.9))], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own cl = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url());
        own media = baml.media.Image.from_url(`${mock.base_url()}/photo.png`, null);
        own turn = cl.invoke(media_input(media));
        assert.equal(turn.parsed_output?.value, true);
        assert.equal(mock.request_count(), 2);
        mock.requests.with((reqs) -> {
            borrow download = reqs.at(0);
            assert.equal(
                download.to_json(),
                {
                    "method": "GET",
                    "url": "/photo.png",
                    "headers": { "accept": "*/*", "host": mock.server.addr() },
                    "body": "",
                },
            );
        });
        assert.equal(
            mock.last_request().json(),
            {
                "model": "gpt-6-luna",
                "input": [
                    {
                        "role": "user",
                        "content": [
                            { "type": "input_text", "text": "Inspect this product:" },
                            { "type": "input_image", "image_url": "data:image/png;base64,YWJj" },
                        ],
                    },
                ],
                "questions": [
                    {
                        "type": "predicate",
                        "name": "result",
                        "instructions": "Is there visible damage?",
                    },
                ],
            },
        );
        true
    })
}

test "remote images are fetched and inlined on invocation" {
    assert.is_true(fetched_image())
}

function usage_breakdown() -> bool {
    own body = baml.json.stringify(
        {
            "answers": [{ "name": "result", "type": "predicate", "probability": 0.9 }],
            "usage": {
                "input_tokens": 100,
                "output_tokens": 10,
                "input_tokens_details": { "cached_tokens": 25, "cache_write_tokens": 15 },
                "output_tokens_details": { "reasoning_tokens": 7 },
            },
        },
    );
    root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (
        mock: root.llm_mock.MockJsonServer,
    ) -> {
        own turn = openai.DecisionsClient.new(api_key = "k", base_url = mock.base_url()).invoke(
            input(bool.type()),
        );
        assert.equal(turn.calls.length(), 1);
        assert.equal(turn.calls[0].resolved_model.to_json(), { "provider": "openai-decisions", "model": "gpt-6-luna" });
        assert.equal(
            turn.calls[0].usage.to_json(),
            {
                "input_tokens": 100,
                "output_tokens": 10,
                "cached_input_tokens": 25,
                "reasoning_tokens": 7,
                "cache_write_input_tokens": 15,
                "uncached_input_tokens": 60,
            },
        );
        true
    })
}

test "reported token usage breakdown is preserved" {
    assert.is_true(usage_breakdown())
}

test "trailing slash base URL overrides use a single route separator" {
    own cl = openai.DecisionsClient.new(base_url = "https://gateway.example/v1/");
    assert.equal(
        cl.render(input(bool.type())).url,
        "https://gateway.example/v1/decisions",
    )
}
