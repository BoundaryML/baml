function validate_output_type(return_type: reflect.Type) -> void
    throws reflect.errors.CompilationError
{
    return_type._validate_renderable();
    match (return_type.as_enum()) {
        borrow enum_type: reflect.Enum => {
            if (enum_type.values().length() == 0) {
                own message = "empty enum `"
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

function render_output_format(return_type: reflect.Type) -> string throws never {
    _render_output_format_default(return_type)
}

/// Whether a value of `t` can hold media anywhere a model's JSON answer fills:
/// in a union member, a list element, a map value, a class field that is not
/// `@skip`, or behind a recursive alias. A `@skip` field is not in the JSON, so
/// its value never comes from the model, and neither is a union member with
/// no JSON form, which `baml.json.schema` drops. A model returns the media it
/// generates as content of its own, never inside its text, so a client that
/// holds the answer to a JSON Schema rejects an output type that can.
function reaches_media(t: reflect.Type) -> bool throws baml.errors.Unsupported {
    _reaches_media_impl(t)
}

type OutputFormat = root.OutputFormat;

function build_output_format(return_type: reflect.Type) -> OutputFormat throws never {
    root.OutputFormat {
        _content: _build_output_format_content(return_type),
    }
}

enum OutputFormatDefault {
    Auto,
}

function make_role(name: string, metadata: map<string, baml.json.json> = {}) -> root.Role
    throws never
{
    own cloned: map<string, baml.json.json> = {};
    for (own (k, v) in metadata.entries()) {
        own _ = cloned.set(k, _clone_json(v));
    }
    root.Role {
        name: name,
        metadata: own cloned,
    }
}

function make_cache(args: baml.json.json = null) -> root.CacheDelimiter throws never {
    root.CacheDelimiter { args: _clone_json(args) }
}
