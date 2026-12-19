function _schema_for_signature(handler: reflect.AnyFunction) -> map<string, unknown> {
    let sig = reflect.signature(handler);
    let props: map<string, unknown> = {};
    let required: string[] = [];
    let definitions: map<string, unknown> = {};
    for (let a in sig.args) {
        let prefix = a.name + ".";
        let accepted = if (a.type == reflect.Type.of<unknown>()) {
            reflect.Type.of<baml.json.json>()
        } else {
            a.type
        };
        let lowered = _scope_schema_refs(
            baml.json.schema(accepted, naming = baml.json.Naming.Aliased),
            prefix,
        );
        let property = baml.json.to<map<string, unknown>>(lowered);
        let reached = baml.json.path_or<map<string, unknown>>(lowered, ".$defs", {});
        for (let (let name, let entry_value) in reached.entries()) {
            let _ = definitions.set(prefix + name, entry_value);
        }
        let _ = property.delete("$defs");
        let _ = props.set(a.name, property);
        required.push(a.name);
    }
    let schema: map<string, unknown> = {
        "type": "object",
        "properties": props,
        "required": required,
        "additionalProperties": false,
    };
    if (definitions.length() > 0) {
        let _ = schema.set("$defs", definitions);
    }
    schema
}

function _scope_schema_refs(schema: json, prefix: string) -> json {
    match (schema) {
        let object: map<string, json> => {
            let scoped: map<string, json> = {};
            for (let (let key, let value) in object.entries()) {
                if let reference: string = value {
                    if (key == "$ref" && reference.starts_with("#/$defs/")) {
                        let escaped = prefix.replace_all("~", "~0").replace_all("/", "~1");
                        let _ =
                            scoped.set(key, reference.replace("#/$defs/", "#/$defs/" + escaped));
                        continue;
                    }
                }
                let _ = scoped.set(key, _scope_schema_refs(value, prefix));
            }
            scoped
        },
        let items: json[] => {
            let scoped: json[] = [];
            for (let item in items) {
                scoped.push(_scope_schema_refs(item, prefix));
            }
            scoped
        },
        _ => schema,
    }
}

class SpecCtx {
    _output_format: root.OutputFormat,

    function output_format(
        self,
        prefix: string | null | OutputFormatDefault = OutputFormatDefault.Auto,
        or_splitter: string | OutputFormatDefault = OutputFormatDefault.Auto,
        enum_value_prefix: string | null | OutputFormatDefault = OutputFormatDefault.Auto,
        hoisted_class_prefix: string | null | OutputFormatDefault = OutputFormatDefault.Auto,
        always_hoist_enums: bool | OutputFormatDefault = OutputFormatDefault.Auto,
        quote_class_fields: bool | OutputFormatDefault = OutputFormatDefault.Auto,
        hoist_classes: bool | "auto" | string[] | OutputFormatDefault = OutputFormatDefault.Auto,
        map_style: "angle" | "object" | OutputFormatDefault = OutputFormatDefault.Auto,
        render_null_as: string | null | OutputFormatDefault = OutputFormatDefault.Auto,
    ) -> string throws never {
        self._output_format._render(
            prefix,
            or_splitter,
            enum_value_prefix,
            hoisted_class_prefix,
            always_hoist_enums,
            quote_class_fields,
            hoist_classes,
            map_style,
            render_null_as,
        )
    }
}

//baml:dispatches to_string
//rust:allow_object_writes
//rust:async
rust function assemble_prompt(parts: string[], values: unknown[]) -> root.Prompt throws never

function assemble_llm_prompt(parts: string[], values: unknown[]) -> root.Prompt throws never {
    let first_role = -1;
    for (let (let i, let value) in values.enumerate()) {
        if (value is root.Role) {
            first_role = i;
            break;
        }
    }
    let needs_system = if (first_role < 0) {
        true
    } else if (first_role > 0) {
        true
    } else {
        parts[0].trim() != ""
    };

    if (needs_system) {
        let system = root.Role {
            name: "system",
            metadata: { "__baml_synthetic_role": "1" },
        };
        let llm_parts: string[] = [""];
        for (let part in parts) {
            llm_parts.push(part);
        }
        let llm_values: unknown[] = [system];
        for (let value in values) {
            llm_values.push(value);
        }
        assemble_prompt(llm_parts, llm_values)
    } else {
        assemble_prompt(parts, values)
    }
}

function total_input_tokens(uncached: int?, cached: int?, cache_write: int?) -> int? throws never {
    match (uncached) {
        let n: int => n + (cached ?? 0) + (cache_write ?? 0),
        null => null,
    }
}

function uncached_input_tokens(total: int?, cached: int?, cache_write: int? = null) -> int?
    throws never
{
    match (total) {
        let t: int => {
            let rest = t - (cached ?? 0) - (cache_write ?? 0);
            if (rest < 0) {
                0
            } else {
                rest
            }
        },
        null => null,
    }
}

function with_own_call(
    turn: root.ModelTurn,
    call: root.events.ModelCall,
    usage: root.events.Usage?,
    requested_model: string?,
    resolved_model: string?,
) -> root.ModelTurn {
    call.usage = usage;
    call.resolved_model = root.events.ModelKey {
        provider: call.resolved_model.provider,
        model: resolved_model ?? requested_model ?? call.resolved_model.model,
    };
    root.ModelTurn {
        ...turn,
        resolved_model: call.resolved_model,
        requested_model: requested_model,
        calls: [call],
        child_turns: [],
        error: null,
    }
}
