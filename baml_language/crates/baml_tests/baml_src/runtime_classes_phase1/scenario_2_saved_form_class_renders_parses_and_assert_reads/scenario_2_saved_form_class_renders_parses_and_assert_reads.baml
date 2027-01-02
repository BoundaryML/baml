global TestClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function ExtractNote_spec<T>(transcript: string) -> ai.FunctionSpec<T> {
    ai.FunctionSpec<T> {
        spec_name: "ExtractNote",
        target_function: ExtractNote<T>,
        args: { "transcript": transcript },
        default_client: openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        ),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Extract a visit note from ${transcript}.\n${ctx.output_format()}`,
    }
}

function ExtractNote<T>(transcript: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> T {
    ExtractNote_spec<T>(transcript = transcript).call(client = own client, on_event = own on_event)
}

function ExtractNote_stream<T>(transcript: string, client: ai.stream.StreamingClient? = null, own on_event: ((ai.events.Event) -> void)? = null) -> ai.stream.Stream<T> {
    ai.stream.from_spec<T>(ExtractNote_spec<T>(transcript = transcript), client = client, on_event = own on_event)
}

function ExtractNote_parse<T>(json: string) -> T {
    sap.parse<T>(json)
}

function ExtractNote_render_prompt<T>(transcript: string) -> ai.Prompt {
    ExtractNote_spec<T>(transcript = transcript).prompt()
}

class SavedField {
    name: string,
    kind: string,
    options: string[],
    description: string,
}

class UnknownFieldKind {
    kind: string,
}

function NoteType(saved: SavedField[]) -> reflect.Class {
    own fields: map<string, reflect.TypeView> = {};
    for (borrow field in saved) {
        own ty = match (field.kind) {
            "dropdown" => {
                own members: reflect.TypeView[] = [];
                for (borrow option in field.options) {
                    members.push(reflect.Literal.new(option))
                }
                reflect.Union.new(members).as_type()
            },
            "bulleted_list" => string.type().array().as_type(),
            "number" => int.type(),
            "text" => string.type(),
            _ => throw UnknownFieldKind { kind: field.kind },
        };
        fields.set(field.name, own ty)
    }
    reflect.Class.new("VisitNote", fields)
}

class ScenarioResult {
    text: string,
    note: baml.json.json,
}

function main() -> ScenarioResult {
    own note_t = NoteType(
        [
            SavedField {
                name: "height_cm",
                kind: "number",
                options: [],
                description: "height in centimeters; convert feet and inches",
            },
            SavedField {
                name: "chief_complaint",
                kind: "text",
                options: [],
                description: "the patient's main complaint",
            },
            SavedField {
                name: "bullets",
                kind: "bulleted_list",
                options: [],
                description: "symptoms",
            },
        ],
    );
    let type Note = note_t;
    own prompt = ExtractNote_render_prompt<Note>("sample").text();
    own note = ExtractNote_parse<Note>(`{"height_cm": 183, "chief_complaint": "cough", "bullets": ["dry", "night"]}`);
    borrow height = reflect.Class.get_field<int>(note, "height_cm");
    borrow complaint = reflect.Class.get_field<string>(note, "chief_complaint");
    borrow bullets = reflect.Class.get_field<string[]>(note, "bullets");
    return ScenarioResult {
        text: prompt + "\n<RESULT>" + height.to_string() + "|" + complaint + "|" + bullets[1],
        note: baml.json.from(note),
    };
}

test "scenario_2_saved_form_class_renders_parses_and_assert_reads" {
    own scenario = main();
    own result = scenario.text;
    own height = result.index_of("height_cm") ?? throw "height field should render";
    own complaint = result.index_of("chief_complaint") ?? throw "complaint field should render";
    own bullets = result.index_of("bullets") ?? throw "bullets field should render";
    assert.is_true(height < complaint && complaint < bullets);
    assert.is_true(result.ends_with("<RESULT>183|cough|night"));
    assert.equal(
        scenario.note,
        { "height_cm": 183, "chief_complaint": "cough", "bullets": ["dry", "night"] },
    )
}
