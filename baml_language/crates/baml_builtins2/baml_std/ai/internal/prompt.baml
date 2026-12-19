function validate_output_type(return_type: reflect.Type) -> void
    throws reflect.errors.CompilationError
{
    return_type._validate_renderable();
    match (return_type.as_enum()) {
        let enum_type: reflect.Enum => {
            if (enum_type.values().length() == 0) {
                let message = "empty enum `"
                    + return_type.to_string()
                    + "` cannot be rendered as an LLM output schema";
                throw reflect.errors.CompilationError {
                    message: message,
                    diagnostics: [
                        reflect.Diagnostic {
                            code: "E0159",
                            span: null,
                            message: message,
                            severity: "error",
                            phase: null,
                            headline: message,
                            primary_label: null,
                            message_highlights: [],
                            annotations: [],
                            related_info: [],
                        },
                    ],
                };
            }
        },
        null => null,
    }
}

//baml:effects none
//rust:async
rust function render_output_format(return_type: reflect.Type) -> string throws never

//baml:effects none
//rust:async
rust function reaches_media(t: reflect.Type) -> bool throws baml.errors.Unsupported

type OutputFormat = root.OutputFormat;

//baml:effects none
//rust:async
rust function build_output_format(return_type: reflect.Type) -> OutputFormat throws never

enum OutputFormatDefault {
    Auto,
}

function make_role(name: string, metadata: map<string, baml.json.json> = {}) -> root.Role
    throws never
{
    root.Role {
        name: name,
        metadata: metadata,
    }
}

function make_cache(args: baml.json.json = null) -> root.CacheDelimiter throws never {
    root.CacheDelimiter { args: args }
}

//baml:effects none
//rust:async
rust function get_return_type(function_name: string) -> reflect.Type
    throws baml.errors.InvalidArgument
