class ChoiceOption {
    key: string,
    description: string?,
    value: unknown,
}

class Leaf {
    id: string,
    ty: reflect.Type,
    instructions: string,
    options: ChoiceOption[],
}

class Plan {
    state: string,
    leaves: Leaf[],
}

function reject(detail: string) -> ai.errors.InvalidRequest {
    ai.errors.InvalidRequest {
        provider: "typesafeai",
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}

// Only finite Choice members are accepted. Reflected (canonical) union order
// is preserved; a key collision belongs to the first member that offered it.
function options(ty: reflect.Type) -> ChoiceOption[] {
    if own en: reflect.Enum = ty.as_enum() {
        let type T = ty;
        own out: ChoiceOption[] = [];
        for (borrow variant in en.values()) {
            if (!variant.has_tag<sap.Skip>()) {
                own alias_tag = variant.tag<sap.Alias>();
                own desc_tag = variant.tag<sap.Description>();
                out.push(ChoiceOption {
                    key: if (alias_tag != null) {
                        alias_tag.name
                    } else {
                        variant.name
                    },
                    description: if (desc_tag != null) {
                        desc_tag.text
                    } else {
                        null
                    },
                    value: reflect.Enum.value_of<T>(variant.name),
                });
            }
        }
        return out;
    }
    if own union: reflect.Union = ty.as_union() {
        own out: ChoiceOption[] = [];
        for (borrow member in union.member_types()) {
            for (own option in options(member)) {
                out.push(own option);
            }
        }
        return out;
    }
    if (ty == reflect.Type.of<null>()) {
        return [
            ChoiceOption {
                key: "<null>",
                description: null,
                value: null,
            },
        ];
    }
    if own ev: reflect.EnumVariant = ty.as_enum_variant() {
        own variant = ev.value();
        if (variant.has_tag<sap.Skip>()) {
            return [];
        }
        own alias_tag = variant.tag<sap.Alias>();
        own desc_tag = variant.tag<sap.Description>();
        return [
            ChoiceOption {
                key: if (alias_tag != null) {
                    alias_tag.name
                } else {
                    variant.name
                },
                description: if (desc_tag != null) {
                    desc_tag.text
                } else {
                    null
                },
                value: ev.variant_value(),
            },
        ];
    }
    if own literal: reflect.Literal = ty.as_literal() {
        own value = literal.value();
        own key = match (value) {
            borrow text: string => text,
            borrow number: int => number.to_string(),
            borrow number: bigint => number.to_string(),
            borrow boolean: bool => {
                if (boolean) {
                    "true"
                } else {
                    "false"
                }
            },
            borrow _: float => {
                throw reject(`JEV cannot convert Choice member ${ty.to_string()}`);
            },
        };
        return [
            ChoiceOption {
                key: key,
                description: null,
                value: own value,
            },
        ];
    }
    throw reject(`JEV cannot convert Choice member ${ty.to_string()}`);
}

function accepts_null(ty: reflect.Type) -> bool {
    if (ty == reflect.Type.of<null>() || ty == reflect.Type.of<unknown>()) {
        return true;
    }
    if own union: reflect.Union = ty.as_union() {
        for (borrow member in union.member_types()) {
            if (accepts_null(member)) {
                return true;
            }
        }
    }
    false
}

function collect(
    ty: reflect.Type,
    ids: string[],
    labels: string[],
    description: string?,
    aliased: bool,
    prefix: ai.content.Block[],
    ancestors: reflect.Type[],
) -> Leaf[] {
    for (borrow ancestor in ancestors) {
        if (ancestor == ty) {
            throw reject(`JEV cannot convert recursive type ${ty.to_string()}`);
        }
    }
    if own cls: reflect.Class = ty.as_class() {
        own out: Leaf[] = [];
        for (own field in cls.fields()) {
            borrow field_type = field.type;
            if (field.has_tag<sap.Skip>()) {
                if (!accepts_null(field_type)) {
                    throw reject(`Skipped JEV field ${field.name} must accept null`);
                }
            } else {
                own alias_tag = field.tag<sap.Alias>();
                own desc_tag = field.tag<sap.Description>();
                for (
                    own leaf in collect(
                        field_type,
                        ids.concat([field.name]),
                        labels.concat([
                            if (alias_tag != null) {
                                alias_tag.name
                            } else {
                                field.name
                            },
                        ]),
                        if (desc_tag != null) {
                            desc_tag.text
                        } else {
                            null
                        },
                        alias_tag != null,
                        prefix,
                        ancestors.concat([ty.as_type()]),
                    )
                ) {
                    out.push(own leaf);
                }
            }
        }
        if (out.length() == 0) {
            throw reject("JEV cannot convert an empty class");
        }
        return out;
    }

    own choices: ChoiceOption[] = [];
    if (ty != bool.type() && ty != float.type()) {
        own seen: map<string, bool> = {};
        for (own option in options(ty)) {
            if (!seen.has(option.key)) {
                own _ = seen.set(option.key, true);
                choices.push(own option);
            }
        }
        if (choices.length() < 2 || choices.length() > 255) {
            throw reject("JEV Choice requires between 2 and 255 distinct options");
        }
    }

    own type_description = match (own ty.as_enum()) {
        own en: reflect.Enum => {
            own desc_tag = en.tag<sap.Description>();
            if (desc_tag != null) {
                desc_tag.text
            } else {
                null
            }
        },
        null => null,
    };
    own local = description ?? type_description ?? "";
    own contextual = if (ids.length() > 1 || aliased) {
        `${labels.join(".")}: ${local}`
    } else {
        local
    };
    own parts = prefix.concat([ai.content.Text { text: contextual }]);
    own instructions = ai.content.text(parts).trim();
    if (instructions.length() == 0) {
        throw reject(
            `JEV question ${ids.join(".")} needs instructions: use role("instructions") or @description`,
        );
    }
    return [
        Leaf {
            id: if (ids.length() == 0) {
                "result"
            } else {
                ids.join(".")
            },
            ty: ty.as_type(),
            instructions: instructions,
            options: own choices,
        },
    ];
}

function text_blocks(blocks: ai.content.Block[]) -> string {
    for (borrow block in blocks) {
        if borrow media: ai.content.Media = block {
            throw reject(`JEV does not support ${media.kind()} input`);
        }
    }
    ai.content.text(blocks)
}

function plan(input: ai.ModelTurnInput) -> Plan {
    if (!input.toolbox.is_empty()) {
        throw reject("JEV does not support tools");
    }
    own rendered = (input.prompt)(ai.internal.build_output_format(input.output_type));
    own prefix: ai.content.Block[] = [];
    own state: string[] = [];
    for (borrow message in rendered.messages()) {
        own text = text_blocks(ai.wire.prompt_blocks(message));
        if (message.role == "instructions") {
            prefix.push(ai.content.Text { text: text });
            prefix.push(ai.content.Text { text: "\n\n" });
        } else {
            if (text.trim().length() > 0) {
                state.push(text);
            }
        }
    }
    // JEV accepts text state. Preserve prompt and journal order, including
    // prior assistant responses; reject media instead of hiding placeholders.
    for (borrow entry in input.journal.entries()) {
        match (entry) {
            borrow user: ai.events.UserMessage => {
                state.push(text_blocks(user.content));
                null
            },
            borrow assistant: ai.events.AssistantMessage => {
                for (borrow block in assistant.content) {
                    match (block) {
                        borrow text: ai.content.Text => {
                            state.push(text.text);
                            null
                        },
                        borrow media: ai.content.Media => {
                            throw reject("JEV does not support media in history");
                        },
                        borrow tool: ai.content.ToolUse => {
                            throw reject("JEV does not support tool history");
                        },
                        _ => null,
                    };
                }
            },
            borrow tool: ai.events.ToolCompleted => throw reject("JEV does not support tool history"),
            _ => null,
        };
    }
    Plan {
        state: state.join("\n\n"),
        leaves: collect(input.output_type, [], [], null, false, prefix, []),
    }
}

function request(
    c: root.Client,
    input: ai.ModelTurnInput,
    p: Plan,
    preview: bool,
) -> baml.http.Request {
    own questions: map<string, baml.json.json> = {};
    for (borrow leaf in p.leaves) {
        own question: map<string, baml.json.json> = {
            "type": if (leaf.options.length() == 0) {
                "noul"
            } else {
                "choice"
            },
            "instructions": leaf.instructions,
        };
        if (leaf.options.length() > 0) {
            own criteria: map<string, baml.json.json> = {};
            for (borrow option in leaf.options) {
                own _ = criteria.set(option.key, option.description);
            }
            own _ = question.set("criteria", own criteria);
        }
        own _ = questions.set(leaf.id, own question);
    }
    own headers: map<string, string> = { "content-type": "application/json" };
    if (c.long_context) {
        own _ = headers.set("typesafe-danger-zone-long-context", "true");
    }
    // The caller's headers override everything, authorization included.
    own extra: map<string, string> = {};
    if borrow items: map<string, string> = c.headers {
        for (own (name, entry_value) in items.entries()) {
            own _ = extra.set(name.to_lower_case(), entry_value);
        }
    }
    if (!preview && !extra.has("authorization")) {
        own key: string = ai.wire.resolve_credential(c.api_key, "TYPESAFE_API_KEY") else {
            throw reject("typesafeai needs api_key or TYPESAFE_API_KEY");
        };
        own _ = headers.set("authorization", `Bearer ${key}`);
    }
    for (own (name, entry_value) in extra.entries()) {
        own _ = headers.set(name, entry_value);
    }
    own base = ai.wire.resolve_credential(c.base_url, null) ?? "https://api.typesafe.ai/v1";
    baml.http.Request {
        method: "POST",
        url: `${base}/systemone`,
        headers: own headers,
        body: baml.json.stringify({
            "model": c.model,
            "state": p.state,
            "questions": own questions,
        }),
    }
}

class Answer {
    type: string,
    noul: float?,
    choice: string?,
}

class Usage {
    input_tokens: int,
    output_tokens: int,
}

class Response {
    answers: map<string, Answer>,
    usage: Usage?,
}

function failed(detail: string) -> ai.errors.ParseFailed {
    ai.errors.ParseFailed {
        provider: "typesafeai",
        raw_output: detail,
    }
}

function decode(own leaf: Leaf, answer: Answer) -> unknown {
    own Leaf { id, ty, instructions: _, options } = leaf;
    if (options.length() == 0) {
        own probability: float = answer.noul else {
            throw failed(`Missing noul for ${id}`);
        };
        if (answer.type != "noul" || probability < 0.0 || probability > 1.0) {
            throw failed(`Invalid noul answer for ${id}`);
        }
        if (ty == bool.type()) {
            return probability >= 0.5;
        }
        return probability;
    }
    if (answer.type != "choice") {
        throw failed(`Expected choice for ${id}`);
    }
    for (own option in options) {
        if (answer.choice == option.key) {
            own ChoiceOption { key: _, description: _, value } = option;
            return value;
        }
    }
    throw failed(
        `Unknown choice for ${id}: ${answer.choice ?? "<missing>"}`,
    );
}

function assemble(ty: reflect.Type, path: string[], mut values: map<string, unknown>) -> unknown {
    if own cls: reflect.Class = ty.as_class() {
        own fields: map<string, unknown> = {};
        for (own field in cls.fields()) {
            if (field.has_tag<sap.Skip>()) {
                own _ = fields.set(field.name, null);
            } else {
                borrow field_type = field.type;
                own _ = fields.set(
                    field.name,
                    assemble(field_type, path.concat([field.name]), mut values),
                );
            }
        }
        let type T = ty;
        return reflect.Class.instantiate<T>(own fields);
    }
    values.delete(if (path.length() == 0) {
        "result"
    } else {
        path.join(".")
    })
}

function invoke(c: root.Client, input: ai.ModelTurnInput) -> ai.ModelTurn {
    own p = plan(input);
    own sent = ai.wire.send_as_with_wire<Response>(
        ai.LlmTimeoutOptions._resolve(c.timeout)._apply(request(c, input, p, false)),
        ai.events.ModelKey {
            provider: c.provider(),
            model: c.model,
        },
        capture_wire = c.capture_wire,
    );
    own Plan { state: _, leaves } = p;
    own values: map<string, unknown> = {};
    for (own leaf in leaves) {
        own leaf_id = leaf.id;
        borrow answer: Answer = sent.value.answers.get(leaf_id) else {
            throw failed(`Missing JEV answer ${leaf_id}`);
        };
        own _ = values.set(leaf_id, decode(own leaf, answer));
    }
    own value = assemble(input.output_type, [], mut values);
    own usage: ai.events.Usage? = match (sent.value.usage) {
        borrow reported: Usage => {
            ai.events.Usage {
                input_tokens: reported.input_tokens,
                output_tokens: reported.output_tokens,
                cached_input_tokens: null,
                reasoning_tokens: null,
                uncached_input_tokens: reported.input_tokens,
            }
        },
        null => null,
    };
    ai.internal.with_own_call(
        ai.ModelTurn {
            content: [
                ai.content.Text {
                    text: baml.json.stringify(value),
                },
            ],
            parsed_output: ai.ParsedOutput { value: own value },
            stop_reason: ai.content.StopReason.Complete,
            calls: [],
            child_turns: [],
        },
        sent.call.clone(),
        own usage,
        c.model,
        null,
    )
}
