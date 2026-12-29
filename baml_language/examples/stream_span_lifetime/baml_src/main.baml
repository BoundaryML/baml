// Offline: the client is scripted.
class Answer {
    value: int,
}

/// Fills `ai.FunctionSpec.prompt_template` from a `prompt` template.
function from_prompt(
    render: (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError,
) -> (ai.OutputFormat) -> ai.Prompt throws ai.errors.PromptRenderError {
    (output_format: ai.OutputFormat) -> {
        render(ai.Context {
            client: ai.ContextClient {
                name: "",
                provider: "",
                default_role: "user",
                allowed_roles: ["system", "user", "assistant"],
            },
            tags: {},
            _output_format: output_format,
        })
    }
}

function Extract_spec(input: string) -> ai.FunctionSpec<Answer> {
    ai.FunctionSpec<Answer> {
        spec_name: "Extract",
        target_function: Extract,
        args: { "input": input },
        default_client: ai.clients.resolve("openai/gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`Extract ${input}. ${ctx.output_format()}`),
    }
}

function Extract(input: string) -> Answer {
    Extract_spec(input).call()
}

class Scripted {
    chunks: string[],

    implements ai.Client {
        function id(self) -> string {
            "scripted"
        }
        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/unused",
                headers: {},
                body: "",
            }
        }
        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            ai.ModelTurn {
                content: [],
                calls: [],
                stop_reason: ai.content.StopReason.Complete,
                usage: null,
            }
        }
    }
    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            ai.stream.TurnStream.from_chunks(self.chunks)
        }
    }
}

function consume(input: string, chunks: string[]) -> void {
    let stream = ai.stream.from_spec<Answer>(Extract_spec(input), client = Scripted { chunks: chunks });
    while (true) {
        match (stream.next()) {
            ai.stream.Done => {
                break;
            },
            _ => {},
        }
    }
    // No final() call: EOF must settle the logical operation itself.
}

function abandon() -> void {
    let stream = ai.stream.from_spec<Answer>(Extract_spec("abandoned"), client = Scripted { chunks: ["{\"value\":", "42}"] });
    let _ = stream.next();
    // Drop without EOF. This is neither success nor evidence of cancellation.
}

function main() -> string {
    consume("success", ["{\"value\":", "42}"]);
    consume("parse failure", ["not valid output"]);
    abandon();
    "done"
}
