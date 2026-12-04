// Prompt-rendering plumbing. These are the shared LLM render boundary that
// `ai.*` and the `prompt` tag desugar call into; no user writes them by hand,
// so they live in `ai.internal` — alongside the rest of the package's private
// helpers — while the render-context classes they build (`ai.Context`,
// `ai.Role`, `ai.OutputFormat`) sit on the public `ai` surface.

/// Reject output types that cannot be represented faithfully at the shared
/// LLM render boundary. Both prompt preview and execution call this guard.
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

/// Render a return type's schema with the default output-format options.
//baml:effects none
function render_output_format(return_type: reflect.Type) -> string throws never {
    $rust_io_function
}

/// Whether a value of `t` can hold media anywhere a model's JSON answer fills:
/// in a union member, a list element, a map value, a class field that is not
/// `@skip`, or behind a recursive alias. A `@skip` field is not in the JSON, so
/// its value never comes from the model, and neither is a union member with
/// no JSON form, which `baml.json.schema` drops. A model returns the media it
/// generates as content of its own, never inside its text, so a client that
/// holds the answer to a JSON Schema rejects an output type that can.
//baml:effects none
function reaches_media(t: reflect.Type) -> bool throws baml.errors.Unsupported {
    $rust_io_function
}

/// Local spelling of the public handle, so the builtin-IO extractor keeps
/// resolving the return type to `ai.OutputFormat`'s generated struct.
type OutputFormat = root.OutputFormat;

/// Build the output-format handle used by render contexts.
//baml:effects none
function build_output_format(return_type: reflect.Type) -> OutputFormat throws never {
    $rust_io_function
}

/// Marker used to distinguish an omitted output-format option from an
/// explicit `null`.
enum OutputFormatDefault {
    Auto,
}

/// Construct a typed role marker for structural prompt assembly.
/// The `${role(...)}` desugar in an LLM prompt body lowers to this call.
///
/// `metadata` is free-form per-message data, which reaches the client as
/// `ai.PromptMessage.metadata`. The built-in clients do not read it.
function make_role(name: string, metadata: map<string, baml.json.json> = {}) -> root.Role
    throws never
{
    root.Role {
        name: name,
        metadata: metadata,
    }
}

/// Construct a cache delimiter for structural prompt assembly.
/// The `${cache(...)}` desugar in an LLM prompt body lowers to this call.
function make_cache(args: baml.json.json = null) -> root.CacheDelimiter throws never {
    root.CacheDelimiter { args: args }
}

/// Look up an LLM function's declared return type. Retained for type-reflection
/// compatibility; the `ai.Agent` path uses lexical type arguments instead.
//baml:effects none
function get_return_type(function_name: string) -> reflect.Type throws baml.errors.InvalidArgument {
    $rust_io_function
}
