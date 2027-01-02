class StructuredOutput {
    output_type: reflect.Type,
    schema: baml.json.json,
    /// Strict mode wants an object at the root. Any other output type is sent
    /// as the one property `value` of an object, and read back out of it.
    wrapped: bool,

    function name(self) -> string {
        "output"
    }

    /// The answer `text` as a value of the output type.
    ///
    /// The answer must be JSON: a fence or prose around it is
    /// `ai.errors.ParseFailed`. The JSON is then aligned leniently, as tool
    /// arguments are (`sap.coerce`), under the names the schema uses. A
    /// value that does not fit is `ai.errors.ParseFailed` too, and its
    /// message says where the value is: `... at .meeting.at`.
    function decode(self, provider: string, text: string) -> ai.ParsedOutput {
        borrow failed = (message: string) -> ai.errors.ParseFailed {
            ai.errors.ParseFailed {
                provider: provider,
                raw_output: text,
                message: `the structured output does not fit \`${self.output_type.to_string()}\`: ${message}`,
            }
        };
        own parsed = baml.json.parse(text) catch (e) {
            borrow err: baml.json.ParseError => {
                throw failed(err.message);
            },
        };
        own body = if (self.wrapped) {
            own object: map<string, baml.json.json> = parsed else {
                throw failed("expected a JSON object holding `value`");
            };
            if (!object.has("value")) {
                throw failed("the JSON object has no `value`");
            }
            object.delete("value")
        } else {
            parsed
        };
        let type T = self.output_type;
        own value = sap.coerce<T>(body) catch (e) {
            borrow err: baml.errors.ParseError => {
                throw failed(err.message);
            },
        };
        ai.ParsedOutput { value: own value }
    }
}

/// (internal) The structured output for `output_type`. A type strict mode cannot hold
/// is rejected here, before a request is sent, as `ai.errors.InvalidRequest`:
/// one with no JSON form (`baml.json.schema` says why), one that can hold
/// media, and one with a map in it.
function structured_output(output_type: reflect.Type, provider: string) -> StructuredOutput {
    own type_name = output_type.to_string();
    own reaches_media = ai.internal.reaches_media(output_type) catch (e) {
        borrow err: baml.errors.Unsupported => {
            throw _reject(
                provider,
                `structured outputs cannot describe \`${type_name}\`: ${err.message}`,
            );
        },
    };
    if (reaches_media) {
        throw _reject(
            provider,
            `structured outputs cannot hold \`${type_name}\`: it can hold media, and a model returns the media it generates as content of its own, not inside JSON`,
        );
    }
    own lowered = baml.json.schema(output_type, naming = baml.json.Naming.Aliased) catch (e) {
        borrow err: baml.errors.Unsupported => {
            throw _reject(
                provider,
                `structured outputs cannot describe \`${type_name}\`: ${err.message}`,
            );
        },
    };
    own top: map<string, baml.json.json> = lowered else {
        throw _reject(
            provider,
            `structured outputs cannot describe \`${type_name}\`: its schema is not an object`,
        );
    };
    own wrapped = !_is_object_schema(top);
    own schema: baml.json.json = if (wrapped) {
        own defs = top.delete("$defs");
        own inner: map<string, baml.json.json> = {};
        for (own (key, entry_value) in top.entries()) {
            own _ = inner.set(key, own entry_value);
        }
        own properties: map<string, baml.json.json> = { "value": own inner };
        own wrapper: map<string, baml.json.json> = {
            "type": "object",
            "properties": own properties,
            "required": ["value"],
            "additionalProperties": false,
        };
        if (defs != null) {
            own _ = wrapper.set("$defs", own defs);
        }
        wrapper
    } else {
        top
    };
    StructuredOutput {
        output_type: output_type.as_type(),
        schema: _strict(own schema, type_name, provider),
        wrapped: wrapped,
    }
}

function _is_object_schema(schema: map<string, baml.json.json>) -> bool {
    if (schema.has("anyOf") || schema.has("$ref")) {
        return false;
    }
    match (schema.get("type")) {
        borrow kind: string => kind == "object",
        _ => false,
    }
}

/// (internal) `schema`, from `baml.json.schema`, rewritten to the subset OpenAI's strict
/// mode accepts:
///
///   * every object lists all its properties in `required` and sets
///     `additionalProperties: false`. A property that may be absent is one
///     whose schema already admits `null`, and strict mode spells "optional"
///     exactly that way;
///   * a `$ref` with a `description` beside it becomes a one-member `anyOf`,
///     because strict mode rejects keywords beside `$ref`;
///   * a map (an object with schema-valued `additionalProperties`, or
///     `propertyNames`) is rejected: strict mode has no form for one.
///
/// Only the keywords that hold schemas are walked. `enum` and `const` hold
/// values, and are copied as they are.
function _strict(own schema: baml.json.json, type_name: string, provider: string) -> baml.json.json {
    own object: map<string, baml.json.json> = schema else {
        return schema;
    };
    own out: map<string, baml.json.json> = {};
    for (own (key, value) in object.entries()) {
        own rewritten: baml.json.json = match (key) {
            "properties" | "$defs" => {
                own members: map<string, baml.json.json> = value else {
                    throw _reject(
                        provider,
                        `structured outputs cannot describe \`${type_name}\`: \`${key}\` is not an object`,
                    );
                };
                own walked: map<string, baml.json.json> = {};
                for (own (name, entry_value) in members.entries()) {
                    own _ = walked.set(name, _strict(own entry_value, type_name, provider));
                }
                walked
            },
            "anyOf" => {
                own members: baml.json.json[] = value else {
                    throw _reject(
                        provider,
                        `structured outputs cannot describe \`${type_name}\`: \`anyOf\` is not a list`,
                    );
                };
                own walked: baml.json.json[] = [];
                for (own member in members) {
                    walked.push(_strict(own member, type_name, provider));
                }
                walked
            },
            "items" => _strict(own value, type_name, provider),
            "additionalProperties" => {
                if (value != false) {
                    throw _reject(
                        provider,
                        `structured outputs cannot describe \`${type_name}\`: it holds a map, which strict mode has no form for`,
                    );
                }
                value
            },
            "propertyNames" => {
                throw _reject(
                    provider,
                    `structured outputs cannot describe \`${type_name}\`: it holds a map, which strict mode has no form for`,
                );
            },
            _ => value,
        };
        own _ = out.set(key, own rewritten);
    }

    if (_is_object_type(out.get("type"))) {
        own properties: map<string, baml.json.json> = match (own out.delete("properties")) {
            own present: map<string, baml.json.json> => present,
            _ => {
                own none: map<string, baml.json.json> = {};
                none
            },
        };
        own required: baml.json.json[] = [];
        for (own name in properties.keys()) {
            required.push(name);
        }
        own _ = out.set("properties", own properties);
        own _ = out.set("required", own required);
        own _ = out.set("additionalProperties", false);
    }

    if (out.has("$ref") && out.length() > 1) {
        own ref_val = out.delete("$ref");
        own reference: map<string, baml.json.json> = { "$ref": own ref_val };
        own wrapped: map<string, baml.json.json> = { "anyOf": [own reference] };
        for (own (key, entry_value) in out.entries()) {
            own _ = wrapped.set(key, own entry_value);
        }
        return wrapped;
    }
    out
}

function _is_object_type(kind: baml.json.json) -> bool {
    match (kind) {
        borrow one: string => one == "object",
        borrow many: baml.json.json[] => { many.some((member) -> { member == "object" }) },
        _ => false,
    }
}

/// (internal) `turn` with its answer read through `structured`. A turn that calls
/// tools, was cut short, or refused holds no answer to read, and goes to the
/// runner as it is; any other turn's last text must decode, or this throws.
/// So `parsed_output` is never left for the runner to fill with SAP.
function with_structured_output(
    own turn: ai.ModelTurn,
    structured: StructuredOutput,
    provider: string,
) -> ai.ModelTurn {
    if (
        turn.tool_uses().length() > 0
            || turn.stop_reason == ai.content.StopReason.MaxTokens
            || turn.stop_reason == ai.content.StopReason.Refused
    ) {
        return turn;
    }
    own text = turn.terminal_text() ?? "";
    ai.ModelTurn {
        ...turn,
        parsed_output: structured.decode(provider, text),
    }
}
