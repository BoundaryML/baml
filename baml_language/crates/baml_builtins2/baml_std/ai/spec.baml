type Credential = string | baml.env.Ref;

type Selector = root.clients.Selector;

type MediaPart = baml.media.Image | baml.media.Audio | baml.media.Video | baml.media.Pdf;

class CacheDelimiter {
    args: baml.json.json,
}

type PromptPart = string | MediaPart | CacheDelimiter;

class PromptMessage {
    role: string,
    content: string,
    parts: PromptPart[],
    metadata: map<string, baml.json.json>,
}

rust class Prompt {
    rust function text(self) -> string throws never

    //rust:allow_object_writes
    rust function messages(self) -> PromptMessage[] throws never

    implements baml.ToString {
        function to_string(self) -> string throws never {
            self.text()
        }
    }
}

//baml:tagged_string
function prompt(
    body: (
        role: (name: string, metadata?: map<string, baml.json.json>) -> root.Role throws never,
        ctx: root.Context,
    ) -> baml.TaggedString,
) -> (root.Context) -> Prompt throws root.errors.PromptRenderError {
    let render = (ctx: root.Context) -> {
        let tagged = body(root.internal.make_role, ctx) catch_all (e) {
            _ => {
                throw root.errors.PromptRenderError {
                    message: "prompt template rendering threw",
                    cause: e,
                };
            },
        };
        root.internal.assemble_prompt(tagged.parts, tagged.values)
    };
    render
}

class FunctionSpec<Out> {
    spec_name: string,
    target_function: reflect.AnyFunction,
    args: map<string, unknown>,
    prompt_template: (OutputFormat) -> Prompt throws root.errors.PromptRenderError,
    toolbox: root.tools.Toolbox,
    default_client: Client,

    //baml:trace_passthrough
    function call(
        self,
        client: Client? = null,
        on_event: ((root.events.Event) -> void)? = null,
    ) -> Out {
        Agent.new(client = client, on_event = on_event)
            .run(self, $trace = trace._passthrough())
            .value
    }

    function parse(self, json: string) -> Out {
        baml.sap.parse<Out>(json)
    }

    function build_request(self, client: Client? = null) -> baml.http.Request {
        let selected = client ?? self.default_client;
        selected.render(ModelTurnInput {
            prompt: self.prompt_template,
            journal: Journal.new(self),
            toolbox: self.tools(),
            output_type: self.output_type(),
        })
    }

    function target(self) -> reflect.AnyFunction {
        self.target_function
    }

    function name(self) -> string {
        self.spec_name
    }

    function arguments(self) -> map<string, unknown> {
        self.args
    }

    function output_type(self) -> reflect.Type throws reflect.errors.CompilationError {
        let output_type = reflect.Type.of<Out>();
        root.internal.validate_output_type(output_type);
        output_type
    }

    function prompt(self) -> Prompt {
        (self.prompt_template)(root.internal.build_output_format(self.output_type()))
    }

    function tools(self) -> root.tools.Toolbox {
        self.toolbox
    }

    function requested_model(self) -> string {
        self.default_client.requested_model()
    }
}
