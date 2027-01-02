// Executable oracles for structured runtime interface witnesses and scoped types.

interface RiwPersonAnchor {
    name: string,
    email: string,
}

interface RiwPublicIdentity {
    type Key;
    key: Self.Key,
}

global RiwTestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
)

function make_riw_test_client() -> ai.Client {
    openai.ResponsesClient.new(
        model = "gpt-4o-mini",
        api_key = "test-key",
        base_url = "http://localhost:1234",
    )
}

function riw_extract_person_spec<T>(input: string) -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "riw_extract_person",
        target_function: riw_extract_person<T>,
        args: { "input": input },
        default_client: make_riw_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Extract a person from ${input}.\n${ctx.output_format()}`,
    }
}

function riw_extract_person<T>(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    riw_extract_person_spec<T>(input = input).call(client = own client, on_event = own on_event)
}

function riw_extract_person_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function riw_extract_person_render_prompt<T>(input: string) -> ai.Prompt {
    riw_extract_person_spec<T>(input = input).prompt()
}

function riw_extract_equivalent_person_spec<T>() -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "riw_extract_equivalent_person",
        target_function: riw_extract_equivalent_person<T>,
        args: {},
        default_client: make_riw_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${ctx.output_format()}`,
    }
}

function riw_extract_equivalent_person<T>(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    riw_extract_equivalent_person_spec<T>().call(client = own client, on_event = own on_event)
}

function riw_extract_equivalent_person_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function riw_extract_equivalent_person_render_prompt<T>() -> ai.Prompt {
    riw_extract_equivalent_person_spec<T>().prompt()
}

interface RiwGreeter {
    name: string,
    function greet(self) -> string throws never {
        "hello, " + self.name
    }
}

function riw_extract_greeter_spec<T>(input: string) -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "riw_extract_greeter",
        target_function: riw_extract_greeter<T>,
        args: { "input": input },
        default_client: make_riw_test_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Extract from ${input}.\n${ctx.output_format()}`,
    }
}

function riw_extract_greeter<T>(input: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    riw_extract_greeter_spec<T>(input = input).call(client = own client, on_event = own on_event)
}

function riw_extract_greeter_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

interface RiwNamedWithRequiredMethod {
    name: string,
    function describe(self) -> string throws never;
}

test "witnessed_runtime_class_implements_static_interface" {
    own witness = reflect.Interface.implementation<RiwPersonAnchor>().field("name").field("email");
    own person_t = reflect.Class.new(
        "WitnessedPerson",
        {
            "name": string.type(),
            "email": string.type(),
            "favorite_editor": string.type(),
        },
        implementations = [witness],
    );
    assert.is_true(person_t.implements(reflect.Type.of<RiwPersonAnchor>()))
}

test "witness_realizes_associated_field_binding_before_exact_type_check" {
    own witness = reflect.Interface.implementation<RiwPublicIdentity<Key = string>>().field(
        "key",
        class_field = "public_key",
    );
    own account_t = reflect.Class.new(
        "WitnessedAccount",
        { "public_key": string.type() },
        implementations = [witness],
    );
    assert.is_true(
        account_t.implements(reflect.Type.of<RiwPublicIdentity<Key = string>>()),
    )
}

test "scenario_four_pattern_one_uses_typed_anchor_and_runtime_leaves" {
    own anchor_impl = reflect.Interface.implementation<RiwPersonAnchor>().field("name").field(
        "email",
        class_field = "contact_email",
    );
    own person_t = reflect.Class.new(
        "ScenarioPerson",
        {
            "name": string.type(),
            "contact_email": string.type(),
            "favorite_editor": string.type(),
        },
        implementations = [anchor_impl],
    );
    //# Read a rigid runtime class through its witnessed static interface.
    let type ScenarioPerson = person_t;
    own prompt = riw_extract_person_render_prompt<ScenarioPerson>("sample").text();
    own person: RiwPersonAnchor = riw_extract_person_parse<ScenarioPerson>(`{"name":"Ada","contact_email":"ada@example.com","favorite_editor":"vim"}`) else {
        throw "the runtime class does not implement RiwPersonAnchor"
    };
    own runtime_leaf = reflect.Class.get_field<string>(person, "favorite_editor");
    own result = prompt + "\n<RESULT>" + person.name + "|" + person.email + "|" + runtime_leaf;
    assert.contains(result, "favorite_editor");
    assert.is_true(result.ends_with("<RESULT>Ada|ada@example.com|vim"))
}

test "incomplete_witness_fails_before_type_and_chain_is_immutable" {
    own base = reflect.Interface.implementation<RiwPersonAnchor>().field("name");
    own complete = base.field("email", class_field = "contact_email");
    own bad = reflect.Class.new(
        "IncompletePerson",
        { "name": string.type(), "contact_email": string.type() },
        implementations = [base],
    ) catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code + "|" + e.diagnostics[0].message
    };
    own good = reflect.Class.new(
        "CompletePerson",
        { "name": string.type(), "contact_email": string.type() },
        implementations = [complete],
    );
    if (bad is string) {
        assert.is_true(bad.starts_with("E0001|"));
        assert.contains(bad, "missing required field `email`")
    } else {
        throw "missing witness did not throw"
    };
    assert.is_true(good.implements(reflect.Type.of<RiwPersonAnchor>()))
}

test "equivalent_witnessed_definitions_render_and_parse_identically" {
    own witness = reflect.Interface.implementation<RiwPersonAnchor>().field("name").field("email");
    own left = reflect.Class.new(
        "EquivalentPerson",
        { "name": string.type(), "email": string.type() },
        implementations = [witness],
    );
    own right = reflect.Class.new(
        "EquivalentPerson",
        { "name": string.type(), "email": string.type() },
        implementations = [witness],
    );
    let type LeftPerson = left;
    let type RightPerson = right;
    own left_prompt = riw_extract_equivalent_person_render_prompt<LeftPerson>().text();
    own right_prompt = riw_extract_equivalent_person_render_prompt<RightPerson>().text();
    own l: RiwPersonAnchor = riw_extract_equivalent_person_parse<LeftPerson>(`{"name":"Ada","email":"ada@example.com"}`) else {
        throw "left does not implement RiwPersonAnchor"
    };
    own r: RiwPersonAnchor = riw_extract_equivalent_person_parse<RightPerson>(`{"name":"Ada","email":"ada@example.com"}`) else {
        throw "right does not implement RiwPersonAnchor"
    };

    assert.is_true(left != right);
    assert.equal(left_prompt, right_prompt);
    assert.equal(l.name, r.name);
    assert.equal(l.email, r.email);
    assert.is_true(left.implements(reflect.Type.of<RiwPersonAnchor>()));
    assert.is_true(right.implements(reflect.Type.of<RiwPersonAnchor>()))
}

test "witness_inherits_interface_default_methods" {
    own witness = reflect.Interface.implementation<RiwGreeter>().field("name");
    own person_t = reflect.Class.new(
        "GreeterPerson",
        { "name": string.type() },
        implementations = [witness],
    );
    own is_member = person_t.implements(reflect.Type.of<RiwGreeter>());
    let type GreeterPerson = person_t;
    own person: RiwGreeter = riw_extract_greeter_parse<GreeterPerson>(`{"name":"Ada"}`) else {
        throw "the runtime class does not implement RiwGreeter"
    };
    assert.is_true(is_member);
    assert.equal(person.greet(), "hello, Ada")
}

test "witness_still_rejects_interfaces_with_required_methods" {
    own result = reflect.Interface.implementation<RiwNamedWithRequiredMethod>().field("name") catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].message
    };
    if (result is string) {
        assert.contains(result, "cannot be witnessed structurally");
        assert.contains(result, "`describe`")
    } else {
        throw "required-method interface did not throw"
    }
}
