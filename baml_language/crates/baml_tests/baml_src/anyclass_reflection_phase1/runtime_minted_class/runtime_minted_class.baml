global TestClient = openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        );

function Extract_spec<T>(text: string) -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "Extract",
        target_function: Extract<T>,
        args: { "text": text },
        default_client: openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        ),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Extract ${text}.\n${ctx.output_format()}`,
    }
}

function Extract<T>(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    Extract_spec<T>(text = text).call(client = own client, on_event = own on_event)
}

function Extract_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function Extract_render_prompt<T>(text: string) -> ai.Prompt {
    Extract_spec<T>(text = text).prompt()
}

function mismatch_is_catchable(value: reflect.AnyClass) -> bool throws never {
    own ignored = value.get<int>("first") catch (e) {
        reflect.errors.TypeMismatch { message } => {
            return message.includes("field `VetrecLike.first`");
        }
        reflect.errors.NotFound => {
            return false;
        }
    };
    false
}

function main() -> bool {
    own optional_string = string.type().optional().as_type();
    own runtime_t = reflect.Class.new(
        "VetrecLike",
        {
            "first": optional_string,
            "second": optional_string,
            "third": optional_string,
            "fourth": optional_string,
            "fifth": optional_string,
        },
    );
    let type Runtime = runtime_t;
    own opaque = Extract_parse<Runtime>(`{"first":"one","second":"two","third":null,"fourth":"four","fifth":"five"}`);
    own record: reflect.AnyClass = opaque else {
        throw "Expected class"
    };

    borrow first_field: reflect.class.Field = record.find_field("first") else {
        throw "Expected first field"
    };
    borrow fields = record.list_fields();
    record.name() == "VetrecLike"
        && record.type() == runtime_t.as_type()
        && record.tag<sap.Alias>() == null
        && record.has_field("first")
        && record.has_field("third")
        && !record.has_field("missing")
        && record.get<string?>("first") == "one"
        && record.get<string?>("second") == "two"
        && record.get<string?>("third") == null
        && record.get<string?>("fourth") == "four"
        && record.get<string?>("fifth") == "five"
        && record.find<string?>("missing") == null
        && fields.length() == 5
        && first_field.name == "first"
        && first_field.type == optional_string
        && first_field.tag<sap.Alias>() == null
        && first_field.value<string?>() == "one"
        && mismatch_is_catchable(record)
}

test "runtime_minted_class_narrows_and_exercises_the_complete_surface" {
    assert.equal(main(), true)
}
