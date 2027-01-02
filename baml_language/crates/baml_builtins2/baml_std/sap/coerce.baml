enum _ScopeKind {
    Field,
    Index,
    Key,
    Implied,
}

class _ScopeStep {
    kind: _ScopeKind,
    name: string,
    key: string,
    index: int,
    has_field: bool,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            _ScopeStep {
                kind: self.kind,
                name: self.name,
                key: self.key,
                index: self.index,
                has_field: self.has_field,
            }
        }
    }

    function to_scope_text(self) -> string throws never {
        match (self.kind) {
            _ScopeKind.Field => self.name,
            _ScopeKind.Index => self.index.to_string(),
            _ScopeKind.Key => self.name,
            _ScopeKind.Implied => {
                if (self.has_field) {
                    `<implied:${self.name}>`
                } else {
                    "<implied>"
                }
            },
        }
    }

    function to_json_path_part(self) -> string throws never {
        match (self.kind) {
            _ScopeKind.Field => `.${self.key}`,
            _ScopeKind.Index => `[${self.index}]`,
            _ScopeKind.Key => {
                own quoted = baml.json.stringify(self.name) catch (_) {
                    _ => `"${self.name}"`,
                };
                `[${quoted}]`
            },
            _ScopeKind.Implied => "",
        }
    }
}

class _ParsingError {
    scope: _ScopeStep[],
    reason: string,
    mut causes: _ParsingError[],

    function scope_text(self) -> string throws never {
        if (self.scope.is_empty()) {
            return "<root>";
        }
        own parts: string[] = [];
        for (borrow step in self.scope) {
            parts.push(step.to_scope_text());
        }
        parts.join(".")
    }

    function json_path(self) -> string throws never {
        own parts: string[] = [];
        for (borrow step in self.scope) {
            parts.push(step.to_json_path_part());
        }
        parts.join("")
    }

    function format_error(self) -> string throws never {
        own out = `${self.scope_text()}: ${self.reason}`;
        for (borrow cause in self.causes) {
            own rendered = cause.format_error().replace_all("\n", "\n  ");
            out = `${out}\n  - ${rendered}`;
        }
        out
    }

    function located_message(self) -> string throws never {
        if (self.causes.length() == 1) {
            return self.causes[0].located_message();
        }
        own reason = self.reason;
        while (reason.ends_with(".")) {
            reason = reason.slice(0, reason.length() - 1);
        }
        own path = self.json_path();
        own msg = if (path.is_empty()) {
            reason
        } else {
            `${reason} at ${path}`
        };
        for (borrow cause in self.causes) {
            own rendered = cause.format_error().replace_all("\n", "\n  ");
            msg = `${msg}\n  - ${rendered}`;
        }
        msg
    }
}

enum _ValKind {
    Primitive,
    String,
    Array,
    Tuple,
    Map,
    Class,
    Enum,
    Null,
}

class _Coerced {
    value: unknown,
    kind: _ValKind,
    is_composite: bool,
    mut score: int,
    mut is_single_to_array: bool,
    mut is_empty_array: bool,
    mut array_item_errors: int,
    mut is_single_string_class: bool,
    mut has_default_flag: bool,
    mut has_json_to_string_or_first_match: bool,
    mut has_incomplete: bool,
    mut has_union_match: bool,
    mut has_first_match: bool,
    mut union_match_index: int?,
    mut inferred_object_from_string: bool,

    function into_value(own self) -> unknown throws never {
        match (own self) {
            own _Coerced {
                value,
                kind: _,
                is_composite: _,
                score: _,
                is_single_to_array: _,
                is_empty_array: _,
                array_item_errors: _,
                is_single_string_class: _,
                has_default_flag: _,
                has_json_to_string_or_first_match: _,
                has_incomplete: _,
                has_union_match: _,
                has_first_match: _,
                union_match_index: _,
                inferred_object_from_string: _,
            } => value,
        }
    }
}

function _coerced_plain(own value: unknown, kind: _ValKind, is_composite: bool) -> _Coerced
    throws never
{
    _Coerced {
        value: own value,
        kind: kind,
        is_composite: is_composite,
        score: 0,
        is_single_to_array: false,
        is_empty_array: false,
        array_item_errors: 0,
        is_single_string_class: false,
        has_default_flag: false,
        has_json_to_string_or_first_match: false,
        has_incomplete: false,
        has_union_match: false,
        has_first_match: false,
        union_match_index: null,
        inferred_object_from_string: false,
    }
}

function _is_sequence(c: _Coerced) -> bool throws never {
    match (c.kind) {
        _ValKind.Array | _ValKind.Tuple => true,
        _ => false,
    }
}

function _defers_to_perfect_tuple(c: _Coerced) -> bool throws never {
    match (c.kind) {
        _ValKind.Array => !c.is_single_to_array,
        _ => false,
    }
}

function _is_array_tuple(c: _Coerced) -> bool throws never {
    match (c.kind) {
        _ValKind.Tuple => !c.is_single_to_array,
        _ => false,
    }
}

class _VisitEntry {
    ty: reflect.Type,
    node_id: int,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            _VisitEntry {
                ty: self.ty.as_type(),
                node_id: self.node_id,
            }
        }
    }
}

class _ParsingContext {
    scope: _ScopeStep[],
    visited_coerce: _VisitEntry[],
    visited_try_cast: _VisitEntry[],
    union_variant_hint: int?,

    function enter_scope(self, own step: _ScopeStep) -> _ParsingContext throws never {
        own next = self.scope.clone();
        next.push(own step);
        _ParsingContext {
            scope: own next,
            visited_coerce: self.visited_coerce.clone(),
            visited_try_cast: self.visited_try_cast.clone(),
            union_variant_hint: null,
        }
    }

    function enter_scope_with_hint(self, own step: _ScopeStep, hint: int?) -> _ParsingContext
        throws never
    {
        own next = self.scope.clone();
        next.push(own step);
        _ParsingContext {
            scope: own next,
            visited_coerce: self.visited_coerce.clone(),
            visited_try_cast: self.visited_try_cast.clone(),
            union_variant_hint: hint,
        }
    }

    function is_visiting(self, ty: reflect.Type, node_id: int, is_coerce: bool) -> bool
        throws never
    {
        if (is_coerce) {
            for (borrow entry in self.visited_coerce) {
                if (entry.node_id == node_id && entry.ty == ty) {
                    return true;
                }
            }
        } else {
            for (borrow entry in self.visited_try_cast) {
                if (entry.node_id == node_id && entry.ty == ty) {
                    return true;
                }
            }
        }
        false
    }

    function visit(self, ty: reflect.Type, node_id: int, is_coerce: bool) -> _ParsingContext
        throws never
    {
        if (is_coerce) {
            own next = self.visited_coerce.clone();
            next.push(_VisitEntry {
                ty: ty.as_type(),
                node_id: node_id,
            });
            _ParsingContext {
                scope: self.scope.clone(),
                visited_coerce: own next,
                visited_try_cast: self.visited_try_cast.clone(),
                union_variant_hint: null,
            }
        } else {
            own next = self.visited_try_cast.clone();
            next.push(_VisitEntry {
                ty: ty.as_type(),
                node_id: node_id,
            });
            _ParsingContext {
                scope: self.scope.clone(),
                visited_coerce: self.visited_coerce.clone(),
                visited_try_cast: own next,
                union_variant_hint: null,
            }
        }
    }

    function error(self, reason: string) -> _ParsingError throws never {
        _ParsingError {
            scope: self.scope.clone(),
            reason: reason,
            causes: [],
        }
    }

    function error_with_causes(self, reason: string, own causes: _ParsingError[]) -> _ParsingError
        throws never
    {
        _ParsingError {
            scope: self.scope.clone(),
            reason: reason,
            causes: own causes,
        }
    }

    function error_unexpected_null(self, target_name: string) -> _ParsingError throws never {
        self.error(`Expected ${target_name}, got null`)
    }

    function error_unexpected_type(self, target_name: string, got: string) -> _ParsingError
        throws never
    {
        self.error(`Expected ${target_name}, got ${got}.`)
    }

    function error_unexpected_empty_array(self, target_name: string) -> _ParsingError throws never {
        self.error(`Expected ${target_name}, got empty array`)
    }

    function error_too_many_matches(self, target_name: string, options: string[]) -> _ParsingError
        throws never
    {
        self.error(
            `Too many matches for ${target_name}. Got: ${options.join(", ")}`,
        )
    }

    function error_uninhabited(self) -> _ParsingError throws never {
        self.error(
            "Expected no value: a parse builds none of this type, which has no JSON form or no values, or is an interface",
        )
    }

    function error_integer_out_of_bounds(self, text: string) -> _ParsingError throws never {
        self.error(`Integer was out of bounds: ${text}`)
    }

    function error_circular_reference(self, cls_name: string, val: _JsonishValue) -> _ParsingError
        throws never
    {
        self.error(
            `Circular reference detected for class-value pair ${cls_name} <-> ${_jsonish_display(val)}`,
        )
    }

    function error_rejected_shape(self, type_name: string, message: string) -> _ParsingError
        throws never
    {
        self.error(`${type_name} rejected the value: ${message}`)
    }

    function error_map_must_have_supported_key(self, key_name: string) -> _ParsingError
        throws never
    {
        self.error(
            `Maps may only have strings, enums or literal strings for keys, but got ${key_name}`,
        )
    }
}

function _partial_default_fresh(model: _ParseModel, ty: reflect.Type) -> _DefaultBox? throws never {
    own within_classes: set<reflect.Type> = set.new();
    own within_aliases: reflect.TypeAlias[] = [];
    _partial_default(model, ty, mut within_classes, mut within_aliases)
}

function _missing_default_fresh(model: _ParseModel, ty: reflect.Type) -> _DefaultBox? throws never {
    own within_aliases: reflect.TypeAlias[] = [];
    _missing_default(model, ty, mut within_aliases)
}

function _is_optional_type_fresh(ty: reflect.Type) -> bool throws never {
    own active_aliases: reflect.TypeAlias[] = [];
    _is_optional_type(ty, mut active_aliases)
}

function _empty_value_fresh(ty: reflect.Type) -> _DefaultBox? throws never {
    own within_classes: reflect.Class[] = [];
    own within_aliases: reflect.TypeAlias[] = [];
    _empty_value(ty, mut within_classes, mut within_aliases)
}

function _parse_text_with_model(model: _ParseModel, text: string, is_done: bool) -> unknown
    throws baml.errors.LlmClient
{
    own tree = _jsonish_parse(text, is_done);
    match (tree.kind) {
        _JsonishKind.Error => {
            if (is_done) {
                throw baml.errors.LlmClient { message: tree.text };
            }
            return _NoYield {};
        },
        _ => {},
    };
    own ctx = _ParsingContext {
        scope: [],
        visited_coerce: [],
        visited_try_cast: [],
        union_variant_hint: null,
    };
    own res = _coerce_ty(model, ctx, model.target, tree) catch (e) {
        _ParsingError => {
            if (is_done) {
                throw baml.errors.LlmClient {
                    message: e.format_error(),
                };
            }
            return _NoYield {};
        },
    };
    match (own res) {
        null => _NoYield {},
        own c: _Coerced => c.into_value(),
    }
}

function _coerce_with_model(model: _ParseModel, tree: _JsonishValue) -> unknown
    throws baml.errors.ParseError
{
    own ctx = _ParsingContext {
        scope: [],
        visited_coerce: [],
        visited_try_cast: [],
        union_variant_hint: null,
    };
    own res = _coerce_ty(model, ctx, model.target, tree) catch (e) {
        _ParsingError => {
            throw baml.errors.ParseError {
                message: e.located_message(),
            };
        },
    };
    match (own res) {
        null => {
            throw baml.errors.ParseError {
                message: "a complete value did not align to a value",
            };
        },
        own c: _Coerced => c.into_value(),
    }
}

function _jsonish_is_complete(val: _JsonishValue) -> bool throws never {
    match (val.kind) {
        _JsonishKind.Bool | _JsonishKind.Null | _JsonishKind.Error => true,
        _JsonishKind.FixedJson => {
            if (val.items.is_empty()) {
                true
            } else {
                _jsonish_is_complete(val.items[0])
            }
        },
        _JsonishKind.AnyOf => {
            for (borrow item in val.items) {
                if (!_jsonish_is_complete(item)) {
                    return false;
                }
            }
            true
        },
        _ => val.complete,
    }
}

function _jsonish_display(val: _JsonishValue) -> string throws never {
    match (val.kind) {
        _JsonishKind.String => val.text,
        _JsonishKind.Number => val.text,
        _JsonishKind.Bool => if (val.bool_val) { "true" } else { "false" },
        _JsonishKind.Null => "null",
        _JsonishKind.Object => {
            own parts: string[] = [];
            own i = 0;
            while (i < val.keys.length() && i < val.items.length()) {
                parts.push(`${val.keys[i]}: ${_jsonish_display(val.items[i])}`);
                i += 1;
            }
            `{${parts.join(", ")}}`
        },
        _JsonishKind.Array => {
            own parts: string[] = [];
            for (borrow item in val.items) {
                parts.push(_jsonish_display(item));
            }
            `[${parts.join(", ")}]`
        },
        _JsonishKind.Markdown => {
            if (val.items.is_empty()) {
                val.text
            } else {
                `${val.text}\n${_jsonish_display(val.items[0])}`
            }
        },
        _JsonishKind.FixedJson => {
            if (val.items.is_empty()) {
                ""
            } else {
                _jsonish_display(val.items[0])
            }
        },
        _JsonishKind.AnyOf => {
            own parts: string[] = [val.text];
            for (borrow item in val.items) {
                parts.push(_jsonish_display(item));
            }
            `AnyOf[${parts.join(",")},]`
        },
        _JsonishKind.Error => val.text,
    }
}

function _jsonish_debug(val: _JsonishValue) -> string throws never {
    match (val.kind) {
        _JsonishKind.String => {
            own q = baml.json.stringify(val.text) catch (_) {
                _ => `"${val.text}"`,
            };
            `String(${q})`
        },
        _JsonishKind.Number => `Number(${val.text})`,
        _JsonishKind.Bool => if (val.bool_val) {
            "Boolean(true)"
        } else {
            "Boolean(false)"
        },
        _JsonishKind.Null => "Null",
        _JsonishKind.Object => _jsonish_display(val),
        _JsonishKind.Array => _jsonish_display(val),
        _JsonishKind.Markdown => `Markdown(${val.text})`,
        _JsonishKind.FixedJson => {
            if (val.items.is_empty()) {
                "FixedJson"
            } else {
                _jsonish_debug(val.items[0])
            }
        },
        _JsonishKind.AnyOf => _jsonish_display(val),
        _JsonishKind.Error => val.text,
    }
}

function _unwrap_alias(ty: reflect.Type) -> reflect.Type throws never {
    own cur = ty.as_type();
    own seen: reflect.TypeAlias[] = [];
    while (true) {
        match (own cur.kind()) {
            own ta: reflect.TypeAlias => {
                for (borrow prev in seen) {
                    if (prev.same_declaration(ta)) {
                        return cur;
                    }
                }
                own next = ta.target();
                seen.push(own ta);
                cur = next;
            },
            _ => {
                return cur;
            },
        }
    }
}

function _flatten_union_members(
    ty: reflect.Type,
    mut out: reflect.Type[],
    mut seen_aliases: reflect.TypeAlias[],
) -> void throws never {
    match (own ty.kind()) {
        borrow u: reflect.Union => {
            for (borrow mem in u.member_types()) {
                _flatten_union_members(mem, mut out, mut seen_aliases);
            }
        },
        own ta: reflect.TypeAlias => {
            for (borrow prev in seen_aliases) {
                if (prev.same_declaration(ta)) {
                    return;
                }
            }
            own target = ta.target();
            seen_aliases.push(own ta);
            _flatten_union_members(target, mut out, mut seen_aliases);
            own _ = seen_aliases.pop();
        },
        _ => {
            out.push(ty.as_type());
        },
    }
}

function _has_partial_parse(model: _ParseModel, ty: reflect.Type) -> bool throws never {
    own resolved = _unwrap_alias(ty);
    if (model.shapes.has(resolved)) {
        return false;
    }
    match (resolved.kind()) {
        borrow p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.String => true,
                _ => false,
            }
        },
        borrow _: reflect.Array => true,
        borrow _: reflect.Tuple => true,
        borrow _: reflect.Map => true,
        borrow _: reflect.Union => true,
        borrow _: reflect.Class => _builtin_media_kind(resolved) == null,
        _ => false,
    }
}

function _target_display_name(ty: reflect.Type) -> string throws never {
    own resolved = _unwrap_alias(ty);
    match (resolved.kind()) {
        borrow p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Int => "int",
                reflect.primitive.Kind.Bigint => "bigint",
                reflect.primitive.Kind.Float => "float",
                reflect.primitive.Kind.String => "string",
                reflect.primitive.Kind.Bool => "bool",
                reflect.primitive.Kind.Null => "null",
                _ => resolved.to_string(),
            }
        },
        _ => resolved.to_string(),
    }
}

function _try_cast_ty(
    model: _ParseModel,
    ctx: _ParsingContext,
    ty: reflect.Type,
    value: _JsonishValue,
) -> _Coerced? throws never {
    own resolved = _unwrap_alias(ty);
    if (!_status_is_json(_model_status(model, resolved))) {
        return null;
    }
    if (!_has_partial_parse(model, resolved) && !_jsonish_is_complete(value)) {
        return null;
    }
    if (borrow shape_ty: reflect.Type = model.shapes.get(resolved)) {
        return _try_cast_shaped(model, ctx, resolved, shape_ty, value);
    }
    match (resolved.kind()) {
        borrow p: reflect.Primitive => _try_cast_primitive(p.kind(), value),
        borrow lit: reflect.Literal => _try_cast_literal(lit, value),
        borrow arr: reflect.Array => _try_cast_array(model, ctx, arr, value),
        borrow tup: reflect.Tuple => _try_cast_tuple(model, ctx, tup, value),
        borrow m: reflect.Map => _try_cast_map(model, ctx, m, value),
        borrow cls: reflect.Class => _try_cast_class(model, ctx, cls, value),
        borrow en: reflect.Enum => _try_cast_enum(model, en, value),
        borrow ev: reflect.EnumVariant => _try_cast_enum_variant(ev, value),
        borrow u: reflect.Union => _try_cast_union(model, ctx, u, value),
        _ => null,
    }
}

function _coerce_ty(
    model: _ParseModel,
    ctx: _ParsingContext,
    ty: reflect.Type,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    own resolved = _unwrap_alias(ty);
    if (!_status_is_json(_model_status(model, resolved))) {
        throw ctx.error_uninhabited();
    }
    if (!_has_partial_parse(model, resolved) && !_jsonish_is_complete(value)) {
        return null;
    }
    if (borrow shape_ty: reflect.Type = model.shapes.get(resolved)) {
        return _coerce_shaped(model, ctx, resolved, shape_ty, value);
    }

    own result = match (value.kind) {
        _JsonishKind.AnyOf => {
            match (own _coerce_anyof(model, ctx, resolved, value)) {
                null => {
                    return null;
                },
                own c: _Coerced => c,
            }
        },
        _JsonishKind.Markdown => {
            if (value.items.is_empty()) {
                return null;
            }
            own inner = _coerce_ty(model, ctx, resolved, value.items[0]);
            match (own inner) {
                null => {
                    return null;
                },
                own c: _Coerced => {
                    if (_is_string_type(resolved)) {
                        c.score += 1;
                    }
                    c
                },
            }
        },
        _JsonishKind.FixedJson => {
            if (value.items.is_empty()) {
                return null;
            }
            own inner = _coerce_ty(model, ctx, resolved, value.items[0]);
            match (own inner) {
                null => {
                    return null;
                },
                own c: _Coerced => c,
            }
        },
        _ => {
            if (own cast_val: _Coerced = _try_cast_ty(model, ctx, resolved, value)) {
                cast_val
            } else {
                own coerced = match (resolved.kind()) {
                    borrow p: reflect.Primitive => _coerce_primitive(ctx, p.kind(), value),
                    borrow lit: reflect.Literal => _coerce_literal(ctx, lit, value),
                    borrow arr: reflect.Array => _coerce_array(model, ctx, arr, value),
                    borrow tup: reflect.Tuple => _coerce_tuple(model, ctx, tup, value),
                    borrow m: reflect.Map => _coerce_map(model, ctx, m, value),
                    borrow cls: reflect.Class => _coerce_class(model, ctx, cls, value),
                    borrow en: reflect.Enum => _coerce_enum(model, ctx, en, value),
                    borrow ev: reflect.EnumVariant => _coerce_enum_variant(ctx, ev, value),
                    borrow u: reflect.Union => _coerce_union(model, ctx, u, value),
                    _ => {
                        throw ctx.error_uninhabited();
                    },
                };
                match (own coerced) {
                    null => {
                        return null;
                    },
                    own c: _Coerced => c,
                }
            }
        },
    };

    if (ctx.scope.is_empty() && result.inferred_object_from_string) {
        throw ctx.error_unexpected_type(
            _target_display_name(resolved),
            "\"string (inferred object)\"",
        );
    }

    result
}

function _is_string_type(ty: reflect.Type) -> bool throws never {
    match (ty.kind()) {
        borrow p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.String => true,
                _ => false,
            }
        },
        _ => false,
    }
}

function _coerce_anyof(
    model: _ParseModel,
    ctx: _ParsingContext,
    resolved: reflect.Type,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    match (resolved.kind()) {
        borrow p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.String => {
                    // If the complete response is a JSON string literal, decode it.
                    // Plain text, partial strings, and prose containing JSON stay verbatim.
                    own decoded = _try_decode_json_string(value.text) ?? value.text;
                    return _coerced_plain(decoded, _ValKind.String, false);
                },
                _ => {},
            }
        },
        borrow en: reflect.Enum => {
            own as_str = _JsonishValue {
                id: value.id,
                kind: _JsonishKind.String,
                complete: true,
                text: value.text,
                bool_val: false,
                fix_count: 0,
                keys: [],
                items: [],
            };
            return _coerce_enum(model, ctx, en, as_str);
        },
        borrow ev: reflect.EnumVariant => {
            own as_str = _JsonishValue {
                id: value.id,
                kind: _JsonishKind.String,
                complete: true,
                text: value.text,
                bool_val: false,
                fix_count: 0,
                keys: [],
                items: [],
            };
            return _coerce_enum_variant(ctx, ev, as_str);
        },
        borrow lit: reflect.Literal => {
            match (lit.value()) {
                borrow s: string => {
                    own cand = [
                        _StringCandidate {
                            name: s,
                            values: [s],
                        },
                    ];
                    own m = _match_string(ctx, `"${s}"`, value, cand, true);
                    own c = _coerced_plain(m.matched, _ValKind.String, false);
                    c.score = m.score;
                    return c;
                },
                _ => {},
            }
        },
        _ => {},
    };
    _coerce_array_to_singular(
        ctx,
        resolved,
        value.items,
        (item: _JsonishValue) -> _Coerced? throws _ParsingError {
            _coerce_ty(model, ctx, resolved, item)
        },
    )
}

function _try_decode_json_string(raw: string) -> string? throws never {
    own trimmed = raw.trim();
    if (!trimmed.starts_with("\"") || !trimmed.ends_with("\"")) {
        return null;
    }
    own parsed = baml.json.parse(raw) catch (_) {
        baml.json.ParseError => {
            return null;
        },
    };
    match (parsed) {
        borrow s: string => s,
        _ => null,
    }
}

function _invoke_from_llm_output(ty: reflect.Type, shape_val: unknown) -> unknown throws never {
    let type S extends FromLlmOutput = ty else {
        baml.sys.panic(
            `internal SAP error: ${ty.to_string()} does not implement sap.FromLlmOutput`,
        );
    };
    match (shape_val) {
        borrow shape: S.Shape => {
            S.from_llm_output(shape) catch (e) {
                baml.json.DecodeError => _Rejected { message: e.message },
            }
        },
        _ => {
            baml.sys.panic(
                `internal SAP error: shape value does not match ${ty.to_string()}.Shape`,
            )
        },
    }
}

function _try_cast_shaped(
    model: _ParseModel,
    ctx: _ParsingContext,
    ty: reflect.Type,
    shape_ty: reflect.Type,
    value: _JsonishValue,
) -> _Coerced? throws never {
    own read: _Coerced = _try_cast_ty(model, ctx, shape_ty, value) else {
        return null;
    };
    own built = _invoke_from_llm_output(ty, read.value);
    match (built) {
        borrow _: _Rejected => null,
        _ => {
            own out = _coerced_plain(own built, _ValKind.Primitive, read.is_composite);
            out.score = read.score;
            out
        },
    }
}

function _coerce_shaped(
    model: _ParseModel,
    ctx: _ParsingContext,
    ty: reflect.Type,
    shape_ty: reflect.Type,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    own read: _Coerced = _coerce_ty(model, ctx, shape_ty, value) else {
        return null;
    };
    own built = _invoke_from_llm_output(ty, read.value);
    match (built) {
        borrow rej: _Rejected => {
            match (value.kind) {
                _JsonishKind.AnyOf => {
                    for (borrow cand in value.items) {
                        own cand_read = _coerce_ty(model, ctx, shape_ty, cand) catch (_) {
                            _ParsingError => null,
                        };
                        if (own cr: _Coerced = cand_read) {
                            own cand_built = _invoke_from_llm_output(ty, cr.value);
                            match (cand_built) {
                                borrow _: _Rejected => {},
                                _ => {
                                    own out = _coerced_plain(
                                        own cand_built,
                                        _ValKind.Primitive,
                                        cr.is_composite,
                                    );
                                    out.score = cr.score;
                                    return out;
                                },
                            }
                        }
                    }
                },
                _ => {},
            };
            throw ctx.error_rejected_shape(ty.to_string(), rej.message);
        },
        _ => {
            own out = _coerced_plain(own built, _ValKind.Primitive, read.is_composite);
            out.score = read.score;
            out
        },
    }
}

function _fits_i64(rounded: float) -> bool throws never {
    rounded >= -9223372036854775808.0 && rounded < 9223372036854775808.0
}

function _strip_trailing_commas(s: string) -> string throws never {
    own cur = s;
    while (cur.ends_with(",")) {
        cur = cur.slice(0, cur.length() - 1);
    }
    cur
}

function _is_integer_text(s: string) -> bool throws never {
    !s.includes(".") && !s.includes("e") && !s.includes("E")
}

function _float_from_maybe_fraction(s: string) -> float? throws never {
    own slash: int = s.index_of("/") else {
        return null;
    };
    own num_str = s.slice(0, slash).trim();
    own den_str = s.slice(slash + 1, s.length()).trim();
    own num = float.parse(num_str) catch (_) {
        baml.errors.ParseError => {
            return null;
        },
    };
    own den = float.parse(den_str) catch (_) {
        baml.errors.ParseError => {
            return null;
        },
    };
    if (den == 0.0) {
        return null;
    }
    num / den
}

function _float_from_comma_separated(s: string) -> float? throws never {
    own comma_num_re = baml.regex.new(
        "([-+]?)\\$?(?:\\d+(?:,\\d+)*(?:\\.\\d+)?|\\d+\\.\\d+|\\d+|\\.\\d+)(?:e[-+]?\\d+)?",
    ) catch (_) {
        _ => baml.sys.panic("invalid SAP number regex"),
    };
    own matches = comma_num_re.match_all(s);
    if (matches.length() != 1) {
        return null;
    }
    own without_commas = matches[0].text.replace_all(",", "");
    own currency_re = baml.regex.new("\\p{Sc}") catch (_) {
        _ => baml.sys.panic("invalid SAP currency regex"),
    };
    own without_currency = without_commas.replace_all(currency_re, "");
    float.parse(without_currency) catch (_) {
        baml.errors.ParseError => null,
    }
}

function _bigint_from_finite_f64(f: float) -> bigint? throws never {
    if (!f.is_finite()) {
        return null;
    }
    own rounded = f.round();
    if (_fits_i64(rounded)) {
        own i = rounded.itrunc() catch (_) {
            baml.errors.InvalidArgument => {
                return null;
            },
        };
        return 0n + i;
    }
    // Every finite IEEE-754 f64 with |rounded| >= 2^53 is already an exact
    // binary integer `mantissa * 2^shift` with 2^52 <= mantissa < 2^53.
    // Dividing by exact powers of two decrements only the binary exponent with
    // zero rounding, preserving the exact IEEE-754 integer value (for example,
    // `1e23` yields `99999999999999991611392n`).
    own neg = rounded < 0.0;
    own abs_f = if (neg) { 0.0 - rounded } else { rounded };
    own pow2_50 = 1125899906842624.0;
    own pow2_53 = 9007199254740992.0;
    own chunk_threshold = pow2_53 * pow2_50;
    own shift = 0;
    while (abs_f >= chunk_threshold) {
        abs_f = abs_f / pow2_50;
        shift += 50;
    }
    while (abs_f >= pow2_53) {
        abs_f = abs_f / 2.0;
        shift += 1;
    }
    own mantissa = abs_f.itrunc() catch (_) {
        baml.errors.InvalidArgument => {
            return null;
        },
    };
    own result = 0n + mantissa;
    own base = 2n;
    own rem = shift;
    while (rem > 0) {
        if (rem % 2 == 1) {
            result = result * base;
        }
        rem = rem / 2;
        if (rem > 0) {
            base = base * base;
        }
    }
    if (neg) {
        0n - result
    } else {
        result
    }
}

function _try_cast_primitive(kind: reflect.primitive.Kind, value: _JsonishValue) -> _Coerced?
    throws never
{
    match (kind) {
        reflect.primitive.Kind.Int => {
            match (value.kind) {
                _JsonishKind.Number => {
                    if (!value.complete || !_is_integer_text(value.text)) {
                        return null;
                    }
                    own n = int.parse(value.text) catch (_) {
                        baml.errors.ParseError => {
                            return null;
                        },
                    };
                    _coerced_plain(n, _ValKind.Primitive, false)
                },
                _ => null,
            }
        },
        reflect.primitive.Kind.Bigint => {
            match (value.kind) {
                _JsonishKind.Number => {
                    if (!value.complete || !_is_integer_text(value.text)) {
                        return null;
                    }
                    own bi = bigint.parse(value.text) catch (_) {
                        baml.errors.ParseError => {
                            return null;
                        },
                    };
                    _coerced_plain(bi, _ValKind.Primitive, false)
                },
                _ => null,
            }
        },
        reflect.primitive.Kind.Float => {
            match (value.kind) {
                _JsonishKind.Number => {
                    if (!value.complete) {
                        return null;
                    }
                    own f = float.parse(value.text) catch (_) {
                        baml.errors.ParseError => {
                            return null;
                        },
                    };
                    if (!f.is_finite()) {
                        return null;
                    }
                    _coerced_plain(f, _ValKind.Primitive, false)
                },
                _ => null,
            }
        },
        reflect.primitive.Kind.Bool => {
            match (value.kind) {
                _JsonishKind.Bool => _coerced_plain(value.bool_val, _ValKind.Primitive, false),
                _ => null,
            }
        },
        reflect.primitive.Kind.Null => {
            match (value.kind) {
                _JsonishKind.Null => _coerced_plain(null, _ValKind.Null, false),
                _ => null,
            }
        },
        reflect.primitive.Kind.String => {
            match (value.kind) {
                _JsonishKind.String => {
                    own c = _coerced_plain(value.text, _ValKind.String, false);
                    c.has_incomplete = !value.complete;
                    c
                },
                _ => null,
            }
        },
        _ => null,
    }
}

function _coerce_primitive(
    ctx: _ParsingContext,
    kind: reflect.primitive.Kind,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    match (kind) {
        reflect.primitive.Kind.Int => _coerce_int(ctx, value),
        reflect.primitive.Kind.Bigint => _coerce_bigint(ctx, value),
        reflect.primitive.Kind.Float => _coerce_float(ctx, value),
        reflect.primitive.Kind.Bool => _coerce_bool(ctx, value),
        reflect.primitive.Kind.Null => _coerce_null(value),
        reflect.primitive.Kind.String => _coerce_string(ctx, value),
        _ => {
            throw ctx.error_uninhabited();
        },
    }
}

function _coerce_int(ctx: _ParsingContext, value: _JsonishValue) -> _Coerced? throws _ParsingError {
    match (value.kind) {
        _JsonishKind.Number => {
            if (!value.complete) {
                return null;
            }
            if (_is_integer_text(value.text)) {
                own n = int.parse(value.text) catch (_) {
                    baml.errors.ParseError => {
                        throw ctx.error_integer_out_of_bounds(value.text);
                    },
                };
                return _coerced_plain(n, _ValKind.Primitive, false);
            }
            own f = float.parse(value.text) catch (_) {
                baml.errors.ParseError => {
                    throw ctx.error_integer_out_of_bounds(value.text);
                },
            };
            own rounded = f.round();
            if (rounded.is_nan() || !_fits_i64(rounded)) {
                throw ctx.error_integer_out_of_bounds(value.text);
            }
            own i = rounded.itrunc() catch (_) {
                baml.errors.InvalidArgument => {
                    throw ctx.error_integer_out_of_bounds(value.text);
                },
            };
            own c = _coerced_plain(i, _ValKind.Primitive, false);
            c.score = 1;
            c
        },
        _JsonishKind.String => {
            if (!value.complete) {
                return null;
            }
            own s = _strip_trailing_commas(value.text.trim());
            own parsed_int: int? = int.parse(s) catch (_) {
                baml.errors.ParseError => null,
            };
            if (own n: int = parsed_int) {
                return _coerced_plain(n, _ValKind.Primitive, false);
            }
            // Check unsigned integer overflow (matches `s.parse::<u64>()` -> out of bounds).
            if (!s.is_empty() && s.is_ascii_numeric()) {
                own bi: bigint? = bigint.parse(s) catch (_) {
                    baml.errors.ParseError => null,
                };
                if (own b: bigint = bi) {
                    if (b <= 18446744073709551615n) {
                        throw ctx.error_integer_out_of_bounds(s);
                    }
                }
            }
            own f_opt: float? = float.parse(s) catch (_) {
                baml.errors.ParseError => null,
            };
            own num_opt = f_opt ?? _float_from_maybe_fraction(s) ?? _float_from_comma_separated(s);
            own f: float = num_opt else {
                throw ctx.error_unexpected_type("int", _jsonish_debug(value));
            };
            if (!f.is_finite()) {
                throw ctx.error_unexpected_type("int", _jsonish_debug(value));
            }
            own rounded = f.round();
            if (!_fits_i64(rounded)) {
                throw ctx.error_integer_out_of_bounds(rounded.to_string());
            }
            own i = rounded.itrunc() catch (_) {
                baml.errors.InvalidArgument => {
                    throw ctx.error_integer_out_of_bounds(rounded.to_string());
                },
            };
            own c = _coerced_plain(i, _ValKind.Primitive, false);
            c.score = 1;
            c
        },
        _JsonishKind.Array => {
            own singular = _coerce_array_to_singular(
                ctx,
                int.type(),
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError { _coerce_int(ctx, item) },
            );
            if (own c: _Coerced = singular) {
                if (!value.complete) {
                    c.has_incomplete = true;
                }
                return c;
            }
            null
        },
        _ => {
            throw ctx.error_unexpected_type("int", _jsonish_debug(value));
        },
    }
}

function _coerce_bigint(ctx: _ParsingContext, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    match (value.kind) {
        _JsonishKind.Number => {
            if (!value.complete) {
                return null;
            }
            if (_is_integer_text(value.text)) {
                own bi = bigint.parse(value.text) catch (_) {
                    baml.errors.ParseError => {
                        throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
                    },
                };
                return _coerced_plain(bi, _ValKind.Primitive, false);
            }
            own f = float.parse(value.text) catch (_) {
                baml.errors.ParseError => {
                    throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
                },
            };
            own bi: bigint = _bigint_from_finite_f64(f) else {
                throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
            };
            own c = _coerced_plain(bi, _ValKind.Primitive, false);
            c.score = 1;
            c
        },
        _JsonishKind.String => {
            if (!value.complete) {
                return null;
            }
            own trimmed = _strip_trailing_commas(value.text.trim());
            own parsed_bi: bigint? = bigint.parse(trimmed) catch (_) {
                baml.errors.ParseError => null,
            };
            if (own bi: bigint = parsed_bi) {
                own c = _coerced_plain(bi, _ValKind.Primitive, false);
                c.score = 1;
                return c;
            }
            own f_opt: float? = float.parse(trimmed) catch (_) {
                baml.errors.ParseError => null,
            };
            own num_opt = f_opt
                ?? _float_from_maybe_fraction(trimmed)
                ?? _float_from_comma_separated(trimmed);
            own f: float = num_opt else {
                throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
            };
            own bi: bigint = _bigint_from_finite_f64(f) else {
                throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
            };
            own c = _coerced_plain(bi, _ValKind.Primitive, false);
            c.score = 2;
            c
        },
        _JsonishKind.Array => {
            own singular = _coerce_array_to_singular(
                ctx,
                bigint.type(),
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError {
                    _coerce_bigint(ctx, item)
                },
            );
            if (own c: _Coerced = singular) {
                if (!value.complete) {
                    c.has_incomplete = true;
                }
                return c;
            }
            null
        },
        _ => {
            throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
        },
    }
}

function _coerce_float(ctx: _ParsingContext, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    match (value.kind) {
        _JsonishKind.Number => {
            if (!value.complete) {
                return null;
            }
            own f = float.parse(value.text) catch (_) {
                baml.errors.ParseError => {
                    throw ctx.error_unexpected_type("float", _jsonish_debug(value));
                },
            };
            _coerced_plain(f, _ValKind.Primitive, false)
        },
        _JsonishKind.String => {
            if (!value.complete) {
                return null;
            }
            own s = _strip_trailing_commas(value.text.trim());
            own parsed_f: float? = float.parse(s) catch (_) {
                baml.errors.ParseError => null,
            };
            if (own f: float = parsed_f) {
                return _coerced_plain(f, _ValKind.Primitive, false);
            }
            if (own frac: float = _float_from_maybe_fraction(s)) {
                return _coerced_plain(frac, _ValKind.Primitive, false);
            }
            if (own comma: float = _float_from_comma_separated(s)) {
                own c = _coerced_plain(comma, _ValKind.Primitive, false);
                c.score = 1;
                return c;
            }
            throw ctx.error_unexpected_type("float", _jsonish_debug(value));
        },
        _JsonishKind.Array => {
            own singular = _coerce_array_to_singular(
                ctx,
                float.type(),
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError {
                    _coerce_float(ctx, item)
                },
            );
            if (own c: _Coerced = singular) {
                if (!value.complete) {
                    c.has_incomplete = true;
                }
                return c;
            }
            null
        },
        _ => {
            throw ctx.error_unexpected_type("float", _jsonish_debug(value));
        },
    }
}

function _coerce_bool(ctx: _ParsingContext, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    match (value.kind) {
        _JsonishKind.Bool => _coerced_plain(value.bool_val, _ValKind.Primitive, false),
        _JsonishKind.String => {
            if (!value.complete) {
                return null;
            }
            own lower = value.text.to_lower_case();
            if (lower == "true") {
                own c = _coerced_plain(true, _ValKind.Primitive, false);
                c.score = 1;
                return c;
            }
            if (lower == "false") {
                own c = _coerced_plain(false, _ValKind.Primitive, false);
                c.score = 1;
                return c;
            }
            own cands = [
                _StringCandidate {
                    name: "true",
                    values: ["true", "True", "TRUE"],
                },
                _StringCandidate {
                    name: "false",
                    values: ["false", "False", "FALSE"],
                },
            ];
            own m = _match_string(ctx, "bool", value, cands, true) catch (_) {
                _ParsingError => {
                    throw ctx.error_unexpected_type("bool", _jsonish_debug(value));
                },
            };
            own b = m.matched == "true";
            own c = _coerced_plain(b, _ValKind.Primitive, false);
            c.score = 1;
            c
        },
        _JsonishKind.Array => {
            own singular = _coerce_array_to_singular(
                ctx,
                bool.type(),
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError { _coerce_bool(ctx, item) },
            );
            if (own c: _Coerced = singular) {
                if (!value.complete) {
                    c.has_incomplete = true;
                }
                return c;
            }
            null
        },
        _ => {
            throw ctx.error_unexpected_type("bool", _jsonish_debug(value));
        },
    }
}

function _coerce_null(value: _JsonishValue) -> _Coerced? throws never {
    if (!_jsonish_is_complete(value)) {
        return null;
    }
    own c = _coerced_plain(null, _ValKind.Null, false);
    match (value.kind) {
        _JsonishKind.Null => {},
        _ => {
            c.score = 110;
        },
    };
    c
}

function _coerce_string(ctx: _ParsingContext, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    own incomplete = !_jsonish_is_complete(value);
    match (value.kind) {
        _JsonishKind.String => {
            own c = _coerced_plain(value.text, _ValKind.String, false);
            c.has_incomplete = incomplete;
            c
        },
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null("string");
        },
        _JsonishKind.AnyOf => {
            own best: string? = null;
            for (borrow choice in value.items) {
                match (choice.kind) {
                    _JsonishKind.String => {
                        if (value.text.starts_with(choice.text) || choice.text == value.text) {
                            if (own cur: string = best) {
                                if (choice.text.length() > cur.length()) {
                                    best = choice.text;
                                }
                            } else {
                                best = choice.text;
                            }
                        }
                    },
                    _ => {},
                }
            }
            own c = _coerced_plain(best ?? value.text, _ValKind.String, false);
            c.has_incomplete = incomplete;
            c
        },
        _ => {
            if (incomplete) {
                return null;
            }
            own c = _coerced_plain(_jsonish_display(value), _ValKind.String, false);
            c.score = 2;
            c.has_json_to_string_or_first_match = true;
            c
        },
    }
}

function _try_cast_literal(lit: reflect.Literal, value: _JsonishValue) -> _Coerced? throws never {
    match (lit.value()) {
        borrow target: int => {
            own c: _Coerced = _try_cast_primitive(reflect.primitive.Kind.Int, value) else {
                return null;
            };
            if (c.value == target) {
                c
            } else {
                null
            }
        },
        borrow target: bigint => {
            own c: _Coerced = _try_cast_primitive(reflect.primitive.Kind.Bigint, value) else {
                return null;
            };
            if (c.value == target) {
                c
            } else {
                null
            }
        },
        borrow target: float => {
            own c: _Coerced = _try_cast_primitive(reflect.primitive.Kind.Float, value) else {
                return null;
            };
            if (c.value == target) {
                c
            } else {
                null
            }
        },
        borrow target: bool => {
            own c: _Coerced = _try_cast_primitive(reflect.primitive.Kind.Bool, value) else {
                return null;
            };
            if (c.value == target) {
                c
            } else {
                null
            }
        },
        borrow target: string => {
            match (value.kind) {
                _JsonishKind.String => {
                    if (value.complete && value.text == target) {
                        _coerced_plain(value.text, _ValKind.String, false)
                    } else {
                        null
                    }
                },
                _ => null,
            }
        },
    }
}

function _is_single_primitive_object(value: _JsonishValue) -> bool throws never {
    match (value.kind) {
        _JsonishKind.Object => {
            if (value.complete && value.items.length() == 1) {
                match (value.items[0].kind) {
                    _JsonishKind.Number | _JsonishKind.Bool | _JsonishKind.String => true,
                    _ => false,
                }
            } else {
                false
            }
        },
        _ => false,
    }
}

function _coerce_literal(
    ctx: _ParsingContext,
    lit: reflect.Literal,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    own name = lit.as_type().to_string();
    match (value.kind) {
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null(name);
        },
        _JsonishKind.Object => {
            if (!value.complete) {
                return null;
            }
            if (_is_single_primitive_object(value)) {
                own res = _coerce_literal(ctx, lit, value.items[0]);
                if (own c: _Coerced = res) {
                    c.score += 2;
                    return c;
                }
                return null;
            }
            throw ctx.error_unexpected_type(name, _jsonish_debug(value));
        },
        _ => {},
    };
    match (lit.value()) {
        borrow target: int => {
            own res: _Coerced = _coerce_int(ctx, value) else {
                return null;
            };
            if (res.value == target) {
                res
            } else {
                throw ctx.error_unexpected_type(name, _jsonish_debug(value));
            }
        },
        borrow target: bigint => {
            own res: _Coerced = _coerce_bigint(ctx, value) else {
                return null;
            };
            if (res.value == target) {
                res
            } else {
                throw ctx.error_unexpected_type(name, _jsonish_debug(value));
            }
        },
        borrow target: float => {
            own res: _Coerced = _coerce_float(ctx, value) else {
                return null;
            };
            if (res.value == target) {
                res
            } else {
                throw ctx.error_unexpected_type(name, _jsonish_debug(value));
            }
        },
        borrow target: bool => {
            own res: _Coerced = _coerce_bool(ctx, value) else {
                return null;
            };
            if (res.value == target) {
                res
            } else {
                throw ctx.error_unexpected_type(name, _jsonish_debug(value));
            }
        },
        borrow target: string => {
            if (!_jsonish_is_complete(value)) {
                return null;
            }
            own cands = [
                _StringCandidate {
                    name: target,
                    values: [target],
                },
            ];
            own m = _match_string(ctx, name, value, cands, true);
            own c = _coerced_plain(m.matched, _ValKind.String, false);
            c.score = m.score;
            c
        },
    }
}

function _build_typed_array(elem_ty: reflect.Type, own items: unknown[]) -> unknown throws never {
    let type E = elem_ty;
    own out: E[] = [];
    for (own item in items) {
        match (own item) {
            own v: E => {
                out.push(own v);
            },
            _ => {
                baml.sys.panic(
                    `internal SAP error: array item does not inhabit ${elem_ty.to_string()}`,
                );
            },
        }
    }
    out
}

function _try_cast_array(
    model: _ParseModel,
    ctx: _ParsingContext,
    arr: reflect.Array,
    value: _JsonishValue,
) -> _Coerced? throws never {
    match (value.kind) {
        _JsonishKind.Array => {},
        _ => {
            return null;
        },
    };
    own elem_ty = arr.element_type();
    own items: unknown[] = [];
    own total_score = 0;
    own last_hint: int? = null;
    own i = 0;
    while (i < value.items.length()) {
        own child_ctx = ctx.enter_scope_with_hint(
            _ScopeStep {
                kind: _ScopeKind.Index,
                name: "",
                key: "",
                index: i,
                has_field: false,
            },
            last_hint,
        );
        own elem: _Coerced = _try_cast_ty(model, child_ctx, elem_ty, value.items[i]) else {
            return null;
        };
        last_hint = elem.union_match_index;
        total_score += elem.score;
        items.push(elem.into_value());
        i += 1;
    }
    own is_empty = items.is_empty();
    own built = _build_typed_array(elem_ty, own items);
    own c = _coerced_plain(own built, _ValKind.Array, true);
    c.score = total_score;
    c.is_empty_array = is_empty;
    c.has_incomplete = !value.complete;
    c
}

function _coerce_array(
    model: _ParseModel,
    ctx: _ParsingContext,
    arr: reflect.Array,
    value: _JsonishValue,
) -> _Coerced? throws never {
    own elem_ty = arr.element_type();
    own items: unknown[] = [];
    own score = 0;
    own item_errors = 0;
    own is_single = false;
    own incomplete = false;

    match (value.kind) {
        _JsonishKind.Array => {
            incomplete = !value.complete;
            own last_hint: int? = null;
            own i = 0;
            while (i < value.items.length()) {
                own child_ctx = ctx.enter_scope_with_hint(
                    _ScopeStep {
                        kind: _ScopeKind.Index,
                        name: "",
                        key: "",
                        index: i,
                        has_field: false,
                    },
                    last_hint,
                );
                own parsed = _coerce_ty(model, child_ctx, elem_ty, value.items[i]) catch (_) {
                    _ParsingError => {
                        item_errors += 1;
                        score += 1 + i;
                        i += 1;
                        continue;
                    },
                };
                if (own elem: _Coerced = parsed) {
                    last_hint = elem.union_match_index;
                    score += elem.score;
                    items.push(elem.into_value());
                }
                i += 1;
            }
        },
        _ => {
            own arr_ty = arr.as_type();
            if (ctx.is_visiting(arr_ty, value.id, true)) {
                return null;
            }
            is_single = true;
            score += 1;
            own child_ctx = ctx.visit(arr_ty, value.id, true).enter_scope(_ScopeStep {
                kind: _ScopeKind.Implied,
                name: "",
                key: "",
                index: 0,
                has_field: false,
            });
            own parsed = _coerce_ty(model, child_ctx, elem_ty, value) catch (_) {
                _ParsingError => {
                    item_errors += 1;
                    score += 1;
                    own built_empty = _build_typed_array(elem_ty, []);
                    own c = _coerced_plain(own built_empty, _ValKind.Array, true);
                    c.score = score;
                    c.is_single_to_array = true;
                    c.is_empty_array = true;
                    c.array_item_errors = item_errors;
                    return c;
                },
            };
            match (own parsed) {
                null => {
                    return null;
                },
                own elem: _Coerced => {
                    score += elem.score;
                    items.push(elem.into_value());
                },
            }
        },
    };

    own is_empty = items.is_empty();
    own built = _build_typed_array(elem_ty, own items);
    own c = _coerced_plain(own built, _ValKind.Array, true);
    c.score = score;
    c.is_single_to_array = is_single;
    c.is_empty_array = is_empty;
    c.array_item_errors = item_errors;
    c.has_incomplete = incomplete;
    c
}

function _build_typed_tuple(tup_ty: reflect.Type, own items: unknown[]) -> unknown throws never {
    let type T = tup_ty;
    reflect.Tuple.instantiate<T>(own items) catch (e) {
        reflect.errors.InvalidArgument => {
            baml.sys.panic(
                `internal SAP error: tuple instantiation failed: ${e.message}`,
            )
        },
    }
}

function _try_cast_tuple(
    model: _ParseModel,
    ctx: _ParsingContext,
    tup: reflect.Tuple,
    value: _JsonishValue,
) -> _Coerced? throws never {
    match (value.kind) {
        _JsonishKind.Array => {},
        _ => {
            return null;
        },
    };
    own elem_types = tup.element_types();
    if (value.items.length() != elem_types.length()) {
        return null;
    }
    own items: unknown[] = [];
    own total_score = 0;
    own i = 0;
    while (i < elem_types.length()) {
        own child_ctx = ctx.enter_scope(_ScopeStep {
            kind: _ScopeKind.Index,
            name: "",
            key: "",
            index: i,
            has_field: false,
        });
        own elem: _Coerced = _try_cast_ty(model, child_ctx, elem_types[i], value.items[i]) else {
            return null;
        };
        total_score += elem.score;
        items.push(elem.into_value());
        i += 1;
    }
    own built = _build_typed_tuple(tup.as_type(), own items);
    own c = _coerced_plain(own built, _ValKind.Tuple, true);
    c.score = total_score;
    c.has_incomplete = !value.complete;
    c
}

function _coerce_tuple(
    model: _ParseModel,
    ctx: _ParsingContext,
    tup: reflect.Tuple,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    own elem_types = tup.element_types();
    match (value.kind) {
        _JsonishKind.Array => {
            own is_incomplete = !value.complete;
            own score = 0;
            own items: unknown[] = [];
            own errors: _ParsingError[] = [];
            own i = 0;
            while (i < elem_types.length()) {
                own child_ctx = ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Index,
                    name: "",
                    key: "",
                    index: i,
                    has_field: false,
                });
                borrow elem_ty = elem_types[i];
                if (i < value.items.length()) {
                    own parsed = _coerce_ty(model, child_ctx, elem_ty, value.items[i]) catch (e) {
                        _ParsingError => {
                            errors.push(own e);
                            i += 1;
                            continue;
                        },
                    };
                    match (own parsed) {
                        own c: _Coerced => {
                            score += c.score;
                            items.push(c.into_value());
                        },
                        null => {
                            match (own _partial_default_fresh(model, elem_ty)) {
                                null => {
                                    return null;
                                },
                                own _DefaultBox { value } => {
                                    items.push(own value);
                                },
                            }
                        },
                    }
                } else if (is_incomplete) {
                    match (own _partial_default_fresh(model, elem_ty)) {
                        null => {
                            return null;
                        },
                        own _DefaultBox { value } => {
                            items.push(own value);
                        },
                    }
                } else {
                    match (own _missing_default_fresh(model, elem_ty)) {
                        null => {
                            errors.push(child_ctx.error(`Missing required tuple element ${i}`));
                            i += 1;
                            continue;
                        },
                        own _DefaultBox { value } => {
                            if (_is_optional_type_fresh(elem_ty)) {
                                score += 1;
                            } else {
                                score += 100;
                            }
                            items.push(own value);
                        },
                    }
                }
                i += 1;
            }
            if (!errors.is_empty()) {
                own err_count = errors.length();
                throw ctx.error_with_causes(
                    `Failed to parse ${err_count} of ${elem_types.length()} tuple elements (got ${value.items.length()} items)`,
                    own errors,
                );
            }
            if (value.items.length() > elem_types.length()) {
                score += value.items.length() - elem_types.length();
            }
            own built = _build_typed_tuple(tup.as_type(), own items);
            own c = _coerced_plain(own built, _ValKind.Tuple, true);
            c.score = score;
            c.has_incomplete = is_incomplete;
            c
        },
        _ => {
            if (elem_types.length() == 1) {
                own tup_ty = tup.as_type();
                if (ctx.is_visiting(tup_ty, value.id, true)) {
                    return null;
                }
                own child_ctx = ctx.visit(tup_ty, value.id, true).enter_scope(_ScopeStep {
                    kind: _ScopeKind.Implied,
                    name: "",
                    key: "",
                    index: 0,
                    has_field: false,
                });
                own item: _Coerced = _coerce_ty(model, child_ctx, elem_types[0], value) else {
                    return null;
                };
                own item_score = item.score;
                own elems: unknown[] = [item.into_value()];
                own built = _build_typed_tuple(tup_ty, own elems);
                own c = _coerced_plain(own built, _ValKind.Tuple, true);
                c.score = item_score + 1;
                c.is_single_to_array = true;
                c.has_incomplete = !_jsonish_is_complete(value);
                return c;
            }
            throw ctx.error_unexpected_type(tup.as_type().to_string(), _jsonish_debug(value));
        },
    }
}

function _validate_map_key_type(ctx: _ParsingContext, key_ty: reflect.Type) -> void
    throws _ParsingError
{
    own resolved = _unwrap_alias(key_ty);
    match (resolved.kind()) {
        borrow p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.String => {
                    return;
                },
                _ => {},
            }
        },
        borrow _: reflect.Enum => {
            return;
        },
        borrow lit: reflect.Literal => {
            match (lit.value()) {
                borrow _: string => {
                    return;
                },
                _ => {},
            }
        },
        borrow _: reflect.Union => {
            own members: reflect.Type[] = [];
            own seen_aliases: reflect.TypeAlias[] = [];
            _flatten_union_members(resolved, mut members, mut seen_aliases);
            for (borrow mem in members) {
                own ok = match (_unwrap_alias(mem).kind()) {
                    borrow l: reflect.Literal => {
                        match (l.value()) {
                            borrow _: string => true,
                            _ => false,
                        }
                    },
                    _ => false,
                };
                if (!ok) {
                    throw ctx.error_map_must_have_supported_key(mem.to_string());
                }
            }
            return;
        },
        _ => {},
    };
    throw ctx.error_map_must_have_supported_key(resolved.to_string());
}

class _MapEntry {
    key: unknown,
    val: unknown,
}

function _build_typed_map(
    key_ty: reflect.Type,
    val_ty: reflect.Type,
    own entries: _MapEntry[],
) -> unknown throws never {
    let type K = key_ty;
    let type V = val_ty;
    own out: map<K, V> = {};
    for (own entry in entries) {
        match (own entry) {
            own _MapEntry { key, val } => {
                match (own key) {
                    own k: K => {
                        match (own val) {
                            own v: V => {
                                own _ = out.set(own k, own v);
                            },
                            _ => {
                                baml.sys.panic(
                                    `internal SAP error: map value does not inhabit ${val_ty.to_string()}`,
                                );
                            },
                        }
                    },
                    _ => {
                        baml.sys.panic(
                            `internal SAP error: map key does not inhabit ${key_ty.to_string()}`,
                        );
                    },
                }
            },
        }
    }
    out
}

function _try_cast_map(
    model: _ParseModel,
    ctx: _ParsingContext,
    m: reflect.Map,
    value: _JsonishValue,
) -> _Coerced? throws never {
    match (value.kind) {
        _JsonishKind.Object => {},
        _ => {
            return null;
        },
    };
    own key_ty = m.key_type();
    own val_ty = m.value_type();
    own entries: _MapEntry[] = [];
    own score = 1;
    own i = 0;
    while (i < value.keys.length() && i < value.items.length()) {
        own key_node = _JsonishValue {
            id: -1,
            kind: _JsonishKind.String,
            complete: true,
            text: value.keys[i],
            bool_val: false,
            fix_count: 0,
            keys: [],
            items: [],
        };
        own cast_k: _Coerced = _try_cast_ty(model, ctx, key_ty, key_node) else {
            return null;
        };
        own cast_v: _Coerced = _try_cast_ty(model, ctx, val_ty, value.items[i]) else {
            return null;
        };
        score += cast_v.score;
        entries.push(_MapEntry {
            key: cast_k.into_value(),
            val: cast_v.into_value(),
        });
        i += 1;
    }
    own built = _build_typed_map(key_ty, val_ty, own entries);
    own c = _coerced_plain(own built, _ValKind.Map, true);
    c.score = score;
    c.has_incomplete = !value.complete;
    c
}

function _coerce_map(
    model: _ParseModel,
    ctx: _ParsingContext,
    m: reflect.Map,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    match (value.kind) {
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null(m.as_type().to_string());
        },
        _ => {},
    };
    own key_ty = m.key_type();
    own val_ty = m.value_type();
    _validate_map_key_type(ctx, key_ty);

    match (value.kind) {
        _JsonishKind.Object => {
            own entries: _MapEntry[] = [];
            own score = 1;
            own i = 0;
            while (i < value.keys.length() && i < value.items.length()) {
                own raw_key = value.keys[i];
                borrow raw_val = value.items[i];
                own child_ctx = ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Key,
                    name: raw_key,
                    key: raw_key,
                    index: 0,
                    has_field: false,
                });
                own parsed_v = _coerce_ty(model, child_ctx, val_ty, raw_val) catch (_) {
                    _ParsingError => {
                        score += 1;
                        i += 1;
                        continue;
                    },
                };
                own coerced_v: _Coerced = parsed_v else {
                    i += 1;
                    continue;
                };
                own key_node = _JsonishValue {
                    id: -1,
                    kind: _JsonishKind.String,
                    complete: true,
                    text: raw_key,
                    bool_val: false,
                    fix_count: 0,
                    keys: [],
                    items: [],
                };
                own parsed_k = _coerce_ty(model, ctx, key_ty, key_node) catch (_) {
                    _ParsingError => {
                        score += 1;
                        i += 1;
                        continue;
                    },
                };
                if (own coerced_k: _Coerced = parsed_k) {
                    score += coerced_v.score;
                    entries.push(_MapEntry {
                        key: coerced_k.into_value(),
                        val: coerced_v.into_value(),
                    });
                }
                i += 1;
            }
            own built = _build_typed_map(key_ty, val_ty, own entries);
            own c = _coerced_plain(own built, _ValKind.Map, true);
            c.score = score;
            c.has_incomplete = !value.complete;
            c
        },
        _ => {
            throw ctx.error_unexpected_type(m.as_type().to_string(), _jsonish_debug(value));
        },
    }
}

function _variant_candidates(v: _VariantInfo) -> string[] throws never {
    own rendered: string[] = [];
    if (v.aliases.is_empty()) {
        rendered.push(v.name.trim());
    } else {
        for (borrow a in v.aliases) {
            rendered.push(a.trim());
        }
    }
    own out: string[] = [];
    for (borrow r in rendered) {
        out.push(r);
    }
    if (borrow desc: string = v.description) {
        own trimmed = desc.trim();
        if (!trimmed.is_empty()) {
            out.push(trimmed);
            for (borrow r in rendered) {
                out.push(`${r}: ${trimmed}`);
            }
        }
    }
    out
}

function _try_cast_enum(model: _ParseModel, en: reflect.Enum, value: _JsonishValue) -> _Coerced?
    throws never
{
    match (value.kind) {
        _JsonishKind.String => {
            if (!value.complete) {
                return null;
            }
        },
        _ => {
            return null;
        },
    };
    borrow info: _EnumInfo = model.enums.get(en.as_type()) else {
        return null;
    };
    own s = value.text;
    for (borrow v in info.variants) {
        own matched = if (v.aliases.is_empty()) {
            v.name == s
        } else {
            v.aliases.includes(s)
        };
        if (matched) {
            let type E = info.ty;
            own built: unknown = reflect.Enum.value_of<E>(v.name) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            return _coerced_plain(own built, _ValKind.Enum, false);
        }
    }
    null
}

function _coerce_enum(
    model: _ParseModel,
    ctx: _ParsingContext,
    en: reflect.Enum,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    borrow info: _EnumInfo = model.enums.get(en.as_type()) else {
        throw ctx.error(`Failed to resolve type ${en.name()}`);
    };
    match (value.kind) {
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null(info.name);
        },
        _ => {},
    };
    if (!_jsonish_is_complete(value)) {
        return null;
    }
    own cands: _StringCandidate[] = [];
    for (borrow v in info.variants) {
        cands.push(_StringCandidate {
            name: v.name,
            values: _variant_candidates(v),
        });
    }
    own m = _match_string(ctx, info.name, value, cands, true);
    let type E = info.ty;
    own built: unknown = reflect.Enum.value_of<E>(m.matched) catch (e) {
        reflect.errors.InvalidArgument => {
            baml.sys.panic(
                `internal SAP error: enum variant lookup failed: ${e.message}`,
            )
        },
    };
    own c = _coerced_plain(own built, _ValKind.Enum, false);
    c.score = m.score;
    c
}

function _enum_variant_info(ev: reflect.EnumVariant) -> _VariantInfo throws never {
    own v = ev.value();
    own aliases: string[] = [];
    if (borrow a: Alias = v.tag<Alias>()) {
        aliases.push(a.name);
    }
    if (borrow r: baml.json.Rename = v.tag<baml.json.Rename>()) {
        if (aliases.is_empty()) {
            aliases.push(v.name);
        }
        aliases.push(r.key);
    }
    _VariantInfo {
        name: v.name,
        aliases: own aliases,
        description: _rendered_variant_description(v),
    }
}

function _try_cast_enum_variant(ev: reflect.EnumVariant, value: _JsonishValue) -> _Coerced?
    throws never
{
    match (value.kind) {
        _JsonishKind.String => {
            if (!value.complete) {
                return null;
            }
        },
        _ => {
            return null;
        },
    };
    own info = _enum_variant_info(ev);
    own s = value.text;
    own matched = if (info.aliases.is_empty()) {
        info.name == s
    } else {
        info.aliases.includes(s)
    };
    if (matched) {
        return _coerced_plain(ev.variant_value(), _ValKind.Enum, false);
    }
    null
}

function _coerce_enum_variant(
    ctx: _ParsingContext,
    ev: reflect.EnumVariant,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    own target_name = ev.as_type().to_string();
    match (value.kind) {
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null(target_name);
        },
        _ => {},
    };
    if (!_jsonish_is_complete(value)) {
        return null;
    }
    own info = _enum_variant_info(ev);
    own cands = [
        _StringCandidate {
            name: info.name,
            values: _variant_candidates(info),
        },
    ];
    own m = _match_string(ctx, target_name, value, cands, true);
    own c = _coerced_plain(ev.variant_value(), _ValKind.Enum, false);
    c.score = m.score;
    c
}

function _field_exact_matches(f: _FieldInfo, key: string) -> bool throws never {
    if (f.aliases.is_empty()) {
        f.name == key
    } else {
        f.aliases.includes(key)
    }
}

function _field_fuzzy_matches(f: _FieldInfo, key: string) -> bool throws never {
    if (f.aliases.is_empty()) {
        _matches_string_to_string(key, f.name)
    } else {
        for (borrow a in f.aliases) {
            if (_matches_string_to_string(key, a)) {
                return true;
            }
        }
        false
    }
}

function _instantiate_class_with_skipped(
    info: _ClassInfo,
    own field_values: map<string, unknown>,
) -> unknown throws never {
    for (borrow sf in info.skipped_fields) {
        if (!field_values.has(sf.name)) {
            match (own _empty_value_fresh(sf.ty)) {
                null => {
                    baml.sys.panic(
                        `the \`@sap.Skip\` field \`${info.name}.${sf.name}\` has type ${sf.ty.to_string()}, which has no default value for schema-aligned parsing to fill in`,
                    );
                },
                own _DefaultBox { value } => {
                    own _ = field_values.set(sf.name, own value);
                },
            }
        }
    }
    let type C = info.ty;
    reflect.Class.instantiate<C>(own field_values) catch (e) {
        reflect.errors.InvalidArgument => {
            baml.sys.panic(
                `internal SAP error: class instantiation failed for ${info.name}: ${e.message}`,
            )
        },
    }
}

function _try_cast_class(
    model: _ParseModel,
    ctx: _ParsingContext,
    cls: reflect.Class,
    value: _JsonishValue,
) -> _Coerced? throws never {
    own ty = cls.as_type();
    borrow info: _ClassInfo = model.classes.get(ty) else {
        return null;
    };
    if (info.media != null || info.runtime_owned) {
        return null;
    }
    match (value.kind) {
        _JsonishKind.Object => {},
        _ => {
            return null;
        },
    };
    if (!value.complete && info.stream_done) {
        return null;
    }
    if (ctx.is_visiting(ty, value.id, false)) {
        return null;
    }
    own nested_ctx = ctx.visit(ty, value.id, false);

    own obj_map: map<string, int> = {};
    own i = 0;
    while (i < value.keys.length() && i < value.items.length()) {
        own _ = obj_map.set(value.keys[i], i);
        i += 1;
    }

    own field_values: map<string, unknown> = {};
    own total_score = 0;
    own single_field_is_string = false;

    for (borrow f in info.fields) {
        own matched_key: string? = null;
        for (own k in obj_map.keys()) {
            if (_field_exact_matches(f, k)) {
                matched_key = k;
                break;
            }
        }
        own mk: string = matched_key else {
            return null;
        };
        own raw_idx: int = obj_map.delete(mk) else {
            return null;
        };
        borrow raw_val = value.items[raw_idx];
        if (f.stream_done && !_jsonish_is_complete(raw_val)) {
            return null;
        }
        own cast_val: _Coerced = _try_cast_ty(model, nested_ctx, f.ty, raw_val) else {
            return null;
        };
        total_score += cast_val.score;
        if (info.fields.length() == 1) {
            single_field_is_string = match (cast_val.kind) {
                _ValKind.String => true,
                _ => false,
            };
        }
        own _ = field_values.set(f.name, cast_val.into_value());
    }
    if (obj_map.length() > 0) {
        return null;
    }
    own inst = _instantiate_class_with_skipped(info, own field_values);
    own c = _coerced_plain(own inst, _ValKind.Class, true);
    c.score = total_score;
    c.has_incomplete = !value.complete;
    c.is_single_string_class = single_field_is_string;
    c
}

class _FieldParsed {
    val: _Coerced,
}

class _FieldFailed {
    err: _ParsingError,
}

class _FieldHeld {}

type _FieldEntry = _FieldParsed | _FieldFailed | _FieldHeld;

function _coerce_class(
    model: _ParseModel,
    ctx: _ParsingContext,
    cls: reflect.Class,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    own ty = cls.as_type();
    borrow info: _ClassInfo = model.classes.get(ty) else {
        throw ctx.error(`Failed to resolve type ${cls.name()}`);
    };
    if (borrow media: _MediaKind = info.media) {
        own msg = match (media) {
            _MediaKind.Image => "Image type is not supported here",
            _MediaKind.Audio => "Audio type is not supported here",
            _MediaKind.Pdf => "Pdf type is not supported here",
            _MediaKind.Video => "Video type is not supported here",
        };
        throw ctx.error(msg);
    }
    if (info.runtime_owned) {
        throw ctx.error_uninhabited();
    }
    if (ctx.is_visiting(ty, value.id, true)) {
        throw ctx.error_circular_reference(info.name, value);
    }
    own nested_ctx = ctx.visit(ty, value.id, true);

    match (value.kind) {
        _JsonishKind.Object => {
            if (!value.complete && info.stream_done) {
                return null;
            }
            own is_incomplete = !value.complete;
            own extra_key_count = 0;
            own entries: map<string, _FieldEntry> = {};

            own i = 0;
            while (i < value.keys.length() && i < value.items.length()) {
                own raw_key = value.keys[i];
                borrow raw_val = value.items[i];
                own matched_idx: int? = null;
                own fi_iter = 0;
                while (fi_iter < info.fields.length()) {
                    if (_field_fuzzy_matches(info.fields[fi_iter], raw_key)) {
                        matched_idx = fi_iter;
                        break;
                    }
                    fi_iter += 1;
                }
                own fi: int = matched_idx else {
                    extra_key_count += 1;
                    i += 1;
                    continue;
                };
                borrow f = info.fields[fi];
                if (!entries.has(f.name)) {
                    own entry: _FieldEntry = if (f.stream_done && !_jsonish_is_complete(raw_val)) {
                        _FieldHeld {}
                    } else {
                        own scope = nested_ctx.enter_scope(_ScopeStep {
                            kind: _ScopeKind.Field,
                            name: f.name,
                            key: raw_key,
                            index: 0,
                            has_field: false,
                        });
                        own parsed = _coerce_ty(model, scope, f.ty, raw_val) catch (e) {
                            _ParsingError => {
                                own _ = entries.set(f.name, _FieldFailed { err: own e });
                                i += 1;
                                continue;
                            },
                        };
                        match (own parsed) {
                            own c: _Coerced => _FieldParsed { val: own c },
                            null => _FieldHeld {},
                        }
                    };
                    own _ = entries.set(f.name, own entry);
                }
                i += 1;
            }

            own base_score = 0;
            if (entries.length() == 0 && extra_key_count > 0 && info.fields.length() == 1) {
                borrow only = info.fields[0];
                own scope = nested_ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Implied,
                    name: only.name,
                    key: "",
                    index: 0,
                    has_field: true,
                });
                own implied = _coerce_ty(model, scope, only.ty, value) catch (_) {
                    _ParsingError => null,
                };
                if (own parsed_val: _Coerced = implied) {
                    parsed_val.score += 2;
                    own _ = entries.set(only.name, _FieldParsed { val: own parsed_val });
                } else {
                    base_score += extra_key_count;
                }
            } else {
                base_score += extra_key_count;
            }

            _class_from_entries(model, nested_ctx, info, is_incomplete, own entries, base_score)
        },
        _JsonishKind.Array => {
            own candidates: _TryResult[] = [];
            if (info.fields.length() == 1) {
                borrow only = info.fields[0];
                own scope = nested_ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Implied,
                    name: only.name,
                    key: "",
                    index: 0,
                    has_field: true,
                });
                own implied = _coerce_ty(model, scope, only.ty, value) catch (_) {
                    _ParsingError => null,
                };
                if (own parsed_val: _Coerced = implied) {
                    own parsed_score = parsed_val.score;
                    own parsed_is_str = match (parsed_val.kind) {
                        _ValKind.String => true,
                        _ => false,
                    };
                    own fv: map<string, unknown> = {};
                    own _ = fv.set(only.name, parsed_val.into_value());
                    own inst = _instantiate_class_with_skipped(info, own fv);
                    own cls_c = _coerced_plain(own inst, _ValKind.Class, true);
                    cls_c.score = parsed_score + 2;
                    cls_c.has_incomplete = !value.complete;
                    cls_c.is_single_string_class = parsed_is_str;
                    candidates.push(_TryOk { val: own cls_c });
                }
            }
            own singular = _coerce_array_to_singular(
                nested_ctx,
                ty,
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError {
                    _coerce_class(model, nested_ctx, cls, item)
                },
            ) catch (e) {
                _ParsingError => {
                    candidates.push(_TryErr { err: own e });
                    null
                },
            };
            if (own s: _Coerced = singular) {
                candidates.push(_TryOk { val: own s });
            }
            if (candidates.is_empty()) {
                throw nested_ctx.error_unexpected_type(info.name, _jsonish_debug(value));
            }
            _pick_best(nested_ctx, ty, false, own candidates) catch (e) {
                _ParsingError => {
                    own outer = nested_ctx.error_unexpected_type(info.name, _jsonish_debug(value));
                    outer.causes.push(own e);
                    throw outer;
                },
            }
        },
        _ => {
            if (info.fields.length() == 1) {
                borrow only = info.fields[0];
                own scope = nested_ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Implied,
                    name: only.name,
                    key: "",
                    index: 0,
                    has_field: true,
                });
                own field_val: _Coerced = _coerce_ty(model, scope, only.ty, value) else {
                    throw nested_ctx.error_unexpected_type(info.name, _jsonish_debug(value));
                };
                own field_score = field_val.score;
                own field_is_str = match (field_val.kind) {
                    _ValKind.String => true,
                    _ => false,
                };
                own fv: map<string, unknown> = {};
                own _ = fv.set(only.name, field_val.into_value());
                own inst = _instantiate_class_with_skipped(info, own fv);
                own cls_c = _coerced_plain(own inst, _ValKind.Class, true);
                cls_c.score = field_score + 2;
                cls_c.has_incomplete = !_jsonish_is_complete(value);
                cls_c.is_single_string_class = field_is_str;
                cls_c.inferred_object_from_string = match (value.kind) {
                    _JsonishKind.String => true,
                    _ => false,
                };
                return cls_c;
            }
            throw nested_ctx.error_unexpected_type(info.name, _jsonish_debug(value));
        },
    }
}

class _UnparsedFieldErr {
    name: string,
    err: _ParsingError,
}

function _class_from_entries(
    model: _ParseModel,
    ctx: _ParsingContext,
    info: _ClassInfo,
    is_incomplete: bool,
    own entries: map<string, _FieldEntry>,
    base_score: int,
) -> _Coerced? throws _ParsingError {
    own field_values: map<string, unknown> = {};
    own total_score = base_score;
    own err_missing: string[] = [];
    own err_unparsed: _UnparsedFieldErr[] = [];
    own single_field_is_string = false;

    for (borrow f in info.fields) {
        own entry = entries.delete(f.name);
        match (own entry) {
            own _FieldParsed { val } => {
                total_score += val.score;
                if (info.fields.length() == 1) {
                    single_field_is_string = match (val.kind) {
                        _ValKind.String => true,
                        _ => false,
                    };
                }
                own _ = field_values.set(f.name, val.into_value());
            },
            own _FieldFailed { err } => {
                err_unparsed.push(_UnparsedFieldErr {
                    name: f.name,
                    err: own err,
                });
            },
            own _: _FieldHeld => {
                if (f.must_exist) {
                    return null;
                }
                match (own _partial_default_fresh(model, f.ty)) {
                    null => {
                        return null;
                    },
                    own _DefaultBox { value } => {
                        own _ = field_values.set(f.name, own value);
                    },
                }
            },
            null => {
                if (is_incomplete) {
                    if (f.must_exist) {
                        return null;
                    }
                    match (own _partial_default_fresh(model, f.ty)) {
                        null => {
                            return null;
                        },
                        own _DefaultBox { value } => {
                            own _ = field_values.set(f.name, own value);
                        },
                    }
                } else {
                    match (own _missing_default_fresh(model, f.ty)) {
                        null => {
                            err_missing.push(f.name);
                            continue;
                        },
                        own _DefaultBox { value } => {
                            if (_is_optional_type_fresh(f.ty)) {
                                total_score += 1;
                            } else {
                                total_score += 100;
                            }
                            own _ = field_values.set(f.name, own value);
                        },
                    }
                }
            },
        }
    }

    if (!err_missing.is_empty() || !err_unparsed.is_empty()) {
        own missing_count = err_missing.length();
        own unparsed_count = err_unparsed.length();
        own causes: _ParsingError[] = [];
        for (borrow m in err_missing) {
            causes.push(ctx.error(`Missing required field: ${m}`));
        }
        for (own u in err_unparsed) {
            match (own u) {
                own _UnparsedFieldErr { name, err } => {
                    own msg = `Failed to parse field ${name}: ${err.format_error()}`;
                    causes.push(ctx.error_with_causes(msg, [own err]));
                },
            }
        }
        throw ctx.error_with_causes(
            `Failed while parsing required fields: missing=${missing_count}, unparsed=${unparsed_count}`,
            own causes,
        );
    }

    own inst = _instantiate_class_with_skipped(info, own field_values);
    own c = _coerced_plain(own inst, _ValKind.Class, true);
    c.score = total_score;
    c.has_incomplete = is_incomplete;
    c.is_single_string_class = single_field_is_string;
    c
}

class _TryOk {
    val: _Coerced,
}

class _TryDeferred {}

class _TryErr {
    err: _ParsingError,
}

type _TryResult = _TryOk | _TryDeferred | _TryErr;

function _member_order(hint: int?, own indices: int[]) -> int[] throws never {
    if (own h: int = hint) {
        if (indices.includes(h)) {
            own out: int[] = [h];
            for (own idx in indices) {
                if (idx != h) {
                    out.push(idx);
                }
            }
            return out;
        }
    }
    indices
}

function _is_strictly_more_specific(model: _ParseModel, a: reflect.Type, b: reflect.Type) -> bool
    throws never
{
    own assumed_a: reflect.Type[] = [];
    own assumed_b: reflect.Type[] = [];
    own a_le_b = _at_least_as_specific(model, a, b, mut assumed_a, mut assumed_b);
    if (!a_le_b) {
        return false;
    }
    own assumed_a2: reflect.Type[] = [];
    own assumed_b2: reflect.Type[] = [];
    !_at_least_as_specific(model, b, a, mut assumed_a2, mut assumed_b2)
}

function _at_least_as_specific(
    model: _ParseModel,
    a: reflect.Type,
    b: reflect.Type,
    mut assumed_a: reflect.Type[],
    mut assumed_b: reflect.Type[],
) -> bool throws never {
    own ra = _unwrap_alias(a);
    own rb = _unwrap_alias(b);
    own a_is_union = ra.as_union() != null;
    own b_is_union = rb.as_union() != null;
    if (!a_is_union && !b_is_union) {
        return _member_at_least_as_specific(model, ra, rb, mut assumed_a, mut assumed_b);
    }
    own a_members: reflect.Type[] = [];
    own a_seen: reflect.TypeAlias[] = [];
    _flatten_union_members(ra, mut a_members, mut a_seen);
    own b_members: reflect.Type[] = [];
    own b_seen: reflect.TypeAlias[] = [];
    _flatten_union_members(rb, mut b_members, mut b_seen);
    for (borrow x in a_members) {
        own found = false;
        for (borrow y in b_members) {
            if (
                _member_at_least_as_specific(
                    model,
                    _unwrap_alias(x),
                    _unwrap_alias(y),
                    mut assumed_a,
                    mut assumed_b,
                )
            ) {
                found = true;
                break;
            }
        }
        if (!found) {
            return false;
        }
    }
    for (borrow y in b_members) {
        own found = false;
        for (borrow x in a_members) {
            if (
                _member_at_least_as_specific(
                    model,
                    _unwrap_alias(x),
                    _unwrap_alias(y),
                    mut assumed_a,
                    mut assumed_b,
                )
            ) {
                found = true;
                break;
            }
        }
        if (!found) {
            return false;
        }
    }
    true
}

function _member_at_least_as_specific(
    model: _ParseModel,
    a: reflect.Type,
    b: reflect.Type,
    mut assumed_a: reflect.Type[],
    mut assumed_b: reflect.Type[],
) -> bool throws never {
    own i = 0;
    while (i < assumed_a.length()) {
        if (assumed_a[i] == a && assumed_b[i] == b) {
            return true;
        }
        i += 1;
    }
    own track = a.as_class() != null
        || a.as_array() != null
        || a.as_tuple() != null
        || a.as_map() != null
        || model.shapes.has(a);
    if (track) {
        assumed_a.push(a.as_type());
        assumed_b.push(b.as_type());
    }
    own result = _member_spec_body(model, a, b, mut assumed_a, mut assumed_b);
    if (track) {
        own _ = assumed_a.pop();
        own _ = assumed_b.pop();
    }
    result
}

function _member_spec_body(
    model: _ParseModel,
    a: reflect.Type,
    b: reflect.Type,
    mut assumed_a: reflect.Type[],
    mut assumed_b: reflect.Type[],
) -> bool throws never {
    if (a.as_union() != null || b.as_union() != null) {
        return _at_least_as_specific(model, a, b, mut assumed_a, mut assumed_b);
    }
    if (borrow sa: reflect.Type = model.shapes.get(a)) {
        if (borrow sb: reflect.Type = model.shapes.get(b)) {
            return a == b && _at_least_as_specific(model, sa, sb, mut assumed_a, mut assumed_b);
        }
        return false;
    }
    if (model.shapes.has(b)) {
        return false;
    }
    if (a == b) {
        return true;
    }
    match (a.kind()) {
        borrow la: reflect.Literal => {
            match (b.kind()) {
                borrow pb: reflect.Primitive => {
                    match (la.value()) {
                        borrow _: int => match (pb.kind()) {
                            reflect.primitive.Kind.Int => true,
                            _ => false,
                        },
                        borrow _: bigint => match (pb.kind()) {
                            reflect.primitive.Kind.Bigint => true,
                            _ => false,
                        },
                        borrow _: float => match (pb.kind()) {
                            reflect.primitive.Kind.Float => true,
                            _ => false,
                        },
                        borrow _: string => match (pb.kind()) {
                            reflect.primitive.Kind.String => true,
                            _ => false,
                        },
                        borrow _: bool => match (pb.kind()) {
                            reflect.primitive.Kind.Bool => true,
                            _ => false,
                        },
                    }
                },
                _ => false,
            }
        },
        borrow eva: reflect.EnumVariant => {
            match (b.kind()) {
                borrow eb: reflect.Enum => eva.enum_type().as_type() == eb.as_type(),
                _ => false,
            }
        },
        borrow aa: reflect.Array => {
            match (b.kind()) {
                borrow ab: reflect.Array => _at_least_as_specific(
                    model,
                    aa.element_type(),
                    ab.element_type(),
                    mut assumed_a,
                    mut assumed_b,
                ),
                _ => false,
            }
        },
        borrow ta: reflect.Tuple => {
            match (b.kind()) {
                borrow tb: reflect.Tuple => {
                    own ea = ta.element_types();
                    own eb = tb.element_types();
                    if (ea.length() != eb.length()) {
                        return false;
                    }
                    own i = 0;
                    while (i < ea.length()) {
                        if (
                            !_at_least_as_specific(
                                model,
                                ea[i],
                                eb[i],
                                mut assumed_a,
                                mut assumed_b,
                            )
                        ) {
                            return false;
                        }
                        i += 1;
                    }
                    true
                },
                _ => false,
            }
        },
        borrow ma: reflect.Map => {
            match (b.kind()) {
                borrow mb: reflect.Map => {
                    _at_least_as_specific(
                        model,
                        ma.key_type(),
                        mb.key_type(),
                        mut assumed_a,
                        mut assumed_b,
                    )
                        && _at_least_as_specific(
                            model,
                            ma.value_type(),
                            mb.value_type(),
                            mut assumed_a,
                            mut assumed_b,
                        )
                },
                _ => false,
            }
        },
        borrow _: reflect.Class => {
            match (b.kind()) {
                borrow _: reflect.Class => {
                    borrow ia: _ClassInfo = model.classes.get(a) else {
                        return false;
                    };
                    borrow ib: _ClassInfo = model.classes.get(b) else {
                        return false;
                    };
                    if (
                        ia.media != null || ib.media != null || ia.runtime_owned || ib.runtime_owned
                    ) {
                        return false;
                    }
                    if (ia.fields.length() != ib.fields.length()) {
                        return false;
                    }
                    for (borrow xf in ia.fields) {
                        own matched = false;
                        for (borrow yf in ib.fields) {
                            if (yf.name == xf.name) {
                                if (
                                    _at_least_as_specific(
                                        model,
                                        xf.ty,
                                        yf.ty,
                                        mut assumed_a,
                                        mut assumed_b,
                                    )
                                ) {
                                    matched = true;
                                }
                                break;
                            }
                        }
                        if (!matched) {
                            return false;
                        }
                    }
                    true
                },
                _ => false,
            }
        },
        _ => false,
    }
}

class _SelectOutcome {
    winner: _Coerced?,
    tried: _TryResult[],
}

function _select_member(
    model: _ParseModel,
    members: reflect.Type[],
    order: int[],
    try_member: (int) -> _TryResult throws never,
) -> _SelectOutcome throws never {
    own results: _TryResult?[] = [];
    while (results.length() < members.length()) {
        results.push(null);
    }
    own first_perfect: int? = null;
    for (borrow i in order) {
        own res = try_member(i);
        own is_perfect = match (res) {
            borrow ok: _TryOk => ok.val.score == 0,
            _ => false,
        };
        results[i] = res;
        if (is_perfect) {
            first_perfect = i;
            break;
        }
    }

    own first: int = first_perfect else {
        own tried: _TryResult[] = [];
        for (own slot in results) {
            if (own r: _TryResult = slot) {
                tried.push(own r);
            }
        }
        return _SelectOutcome {
            winner: null,
            tried: own tried,
        };
    };

    own may_be_beaten = match (results[first]) {
        borrow ok: _TryOk => _defers_to_perfect_tuple(ok.val),
        _ => false,
    };
    if (!may_be_beaten) {
        for (borrow j in order) {
            if (j != first && _is_strictly_more_specific(model, members[j], members[first])) {
                may_be_beaten = true;
                break;
            }
        }
    }
    if (may_be_beaten) {
        for (borrow i in order) {
            if (results[i] == null) {
                results[i] = try_member(i);
            }
        }
    }

    own contender_indices: int[] = [];
    own has_array_tuple = false;
    for (borrow i in order) {
        match (results[i]) {
            borrow ok: _TryOk => {
                if (ok.val.score == 0) {
                    if (_is_array_tuple(ok.val)) {
                        has_array_tuple = true;
                    }
                    contender_indices.push(i);
                }
            },
            _ => {},
        }
    }
    if (has_array_tuple) {
        own f_idx: int[] = [];
        for (borrow idx in contender_indices) {
            match (results[idx]) {
                borrow ok: _TryOk => {
                    if (_is_array_tuple(ok.val)) {
                        f_idx.push(idx);
                    }
                },
                _ => {},
            }
        }
        contender_indices = f_idx;
    }

    own winner_pos = 0;
    own c = 0;
    while (c < contender_indices.length()) {
        own beats_all = true;
        own k = 0;
        while (k < contender_indices.length()) {
            if (
                k != c
                    && !_is_strictly_more_specific(
                        model,
                        members[contender_indices[c]],
                        members[contender_indices[k]],
                    )
            ) {
                beats_all = false;
                break;
            }
            k += 1;
        }
        if (beats_all) {
            winner_pos = c;
            break;
        }
        c += 1;
    }
    own winner_member_idx = contender_indices[winner_pos];
    own winning_slot = results.remove(winner_member_idx) catch (_) {
        _ => null,
    };
    own winner: _Coerced? = match (own winning_slot) {
        own _TryOk { val } => val,
        _ => null,
    };
    _SelectOutcome {
        winner: own winner,
        tried: [],
    }
}

function _union_parsable_members(model: _ParseModel, u: reflect.Union) -> reflect.Type[]
    throws never
{
    own flat: reflect.Type[] = [];
    own seen_aliases: reflect.TypeAlias[] = [];
    _flatten_union_members(u.as_type(), mut flat, mut seen_aliases);
    own out: reflect.Type[] = [];
    for (own mem in flat) {
        if (_status_is_json(_model_status(model, mem))) {
            out.push(own mem);
        }
    }
    out
}

function _try_cast_union(
    model: _ParseModel,
    ctx: _ParsingContext,
    u: reflect.Union,
    value: _JsonishValue,
) -> _Coerced? throws never {
    own members = _union_parsable_members(model, u);
    if (members.is_empty()) {
        return null;
    }
    own incomplete = !_jsonish_is_complete(value);
    own is_opt = false;
    for (borrow m in members) {
        if (_is_null_type(_unwrap_alias(m))) {
            is_opt = true;
            break;
        }
    }
    match (value.kind) {
        _JsonishKind.Null => {
            if (is_opt) {
                return _coerced_plain(null, _ValKind.Null, false);
            }
        },
        _ => {},
    };

    own non_null: int[] = [];
    own idx = 0;
    while (idx < members.length()) {
        if (!_is_null_type(_unwrap_alias(members[idx]))) {
            non_null.push(idx);
        }
        idx += 1;
    }
    own order = _member_order(ctx.union_variant_hint, own non_null);
    own outcome = _select_member(
        model,
        members,
        order,
        (i: int) -> _TryResult throws never {
            match (own _try_cast_ty(model, ctx, members[i], value)) {
                own c: _Coerced => {
                    c.has_union_match = true;
                    c.union_match_index = i;
                    _TryOk { val: own c }
                },
                null => _TryDeferred {},
            }
        },
    );
    match (own outcome) {
        own _SelectOutcome { winner, tried } => {
            if (own w: _Coerced = winner) {
                if (incomplete) {
                    w.has_incomplete = true;
                }
                return w;
            }
            own ok_list: _TryResult[] = [];
            for (own r in tried) {
                match (own r) {
                    own ok: _TryOk => {
                        ok_list.push(own ok);
                    },
                    _ => {},
                }
            }
            if (ok_list.is_empty()) {
                return null;
            }
            if (ok_list.length() == 1) {
                own first_ok = ok_list.remove(0) catch (_) {
                    _ => {
                        return null;
                    },
                };
                match (own first_ok) {
                    own _TryOk { val } => {
                        if (incomplete) {
                            val.has_incomplete = true;
                        }
                        return val;
                    },
                    _ => {
                        return null;
                    },
                }
            }
            own best = _pick_best(ctx, u.as_type(), true, own ok_list) catch (_) {
                _ParsingError => null,
            };
            if (own b: _Coerced = best) {
                if (incomplete) {
                    b.has_incomplete = true;
                }
                return b;
            }
            null
        },
    }
}

function _coerce_union(
    model: _ParseModel,
    ctx: _ParsingContext,
    u: reflect.Union,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    own members = _union_parsable_members(model, u);
    if (members.is_empty()) {
        throw ctx.error_uninhabited();
    }
    own incomplete = !_jsonish_is_complete(value);
    own all_idx: int[] = [];
    own i = 0;
    while (i < members.length()) {
        all_idx.push(i);
        i += 1;
    }
    own order = _member_order(ctx.union_variant_hint, own all_idx);
    own outcome = _select_member(
        model,
        members,
        order,
        (idx: int) -> _TryResult throws never {
            own res = _coerce_ty(model, ctx, members[idx], value) catch (e) {
                _ParsingError => {
                    return _TryErr { err: own e };
                },
            };
            match (own res) {
                null => _TryDeferred {},
                own c: _Coerced => {
                    if (c.score == 0) {
                        c.has_union_match = true;
                        c.union_match_index = idx;
                    }
                    _TryOk { val: own c }
                },
            }
        },
    );
    match (own outcome) {
        own _SelectOutcome { winner, tried } => {
            if (own w: _Coerced = winner) {
                if (incomplete) {
                    w.has_incomplete = true;
                }
                return w;
            }
            own best = _pick_best(ctx, u.as_type(), true, own tried);
            if (own b: _Coerced = best) {
                if (incomplete) {
                    b.has_incomplete = true;
                }
                return b;
            }
            null
        },
    }
}

function _coerce_array_to_singular(
    ctx: _ParsingContext,
    target_ty: reflect.Type,
    items: _JsonishValue[],
    coercion: (_JsonishValue) -> _Coerced? throws _ParsingError,
) -> _Coerced? throws _ParsingError {
    own parsed: _TryResult[] = [];
    for (borrow item in items) {
        own r = coercion(item) catch (e) {
            _ParsingError => {
                parsed.push(_TryErr { err: own e });
                continue;
            },
        };
        match (own r) {
            null => {
                parsed.push(_TryDeferred {});
            },
            own c: _Coerced => {
                parsed.push(_TryOk { val: own c });
            },
        }
    }
    own best: _Coerced = _pick_best(ctx, target_ty, false, own parsed) else {
        return null;
    };
    best.score += 1;
    best.has_first_match = true;
    best.has_json_to_string_or_first_match = true;
    best
}

function _compare_candidates(
    is_union_target: bool,
    a_idx: int,
    a: _Coerced,
    b_idx: int,
    b: _Coerced,
) -> baml.ops.Ordering throws never {
    if (_is_sequence(a) && _is_sequence(b)) {
        if (a.is_single_to_array && !b.is_single_to_array) {
            return baml.ops.Ordering.Greater;
        }
        if (!a.is_single_to_array && b.is_single_to_array) {
            return baml.ops.Ordering.Less;
        }
        own both_array = match (a.kind) {
            _ValKind.Array => match (b.kind) {
                _ValKind.Array => true,
                _ => false,
            },
            _ => false,
        };
        if (both_array) {
            if (a.array_item_errors == 0 && b.array_item_errors > 0 && b.is_empty_array) {
                return baml.ops.Ordering.Less;
            }
            if (a.array_item_errors > 0 && b.array_item_errors == 0 && a.is_empty_array) {
                return baml.ops.Ordering.Greater;
            }
        }
    }

    if (!_is_sequence(a) && b.is_single_to_array) {
        return baml.ops.Ordering.Less;
    }
    if (a.is_single_to_array && !_is_sequence(b)) {
        return baml.ops.Ordering.Greater;
    }

    own both_class = match (a.kind) {
        _ValKind.Class => match (b.kind) {
            _ValKind.Class => true,
            _ => false,
        },
        _ => false,
    };
    if (both_class) {
        if (is_union_target) {
            if (a.is_single_string_class && !b.is_single_string_class) {
                return baml.ops.Ordering.Greater;
            }
            if (!a.is_single_string_class && b.is_single_string_class) {
                return baml.ops.Ordering.Less;
            }
        }
        if (a.has_default_flag && !b.has_default_flag) {
            return baml.ops.Ordering.Greater;
        }
        if (!a.has_default_flag && b.has_default_flag) {
            return baml.ops.Ordering.Less;
        }
    }

    if (!a.is_composite && b.is_composite && a.has_json_to_string_or_first_match) {
        return baml.ops.Ordering.Greater;
    }
    if (a.is_composite && !b.is_composite && b.has_json_to_string_or_first_match) {
        return baml.ops.Ordering.Less;
    }

    if (a.has_incomplete && !b.has_incomplete) {
        return baml.ops.Ordering.Greater;
    }
    if (!a.has_incomplete && b.has_incomplete) {
        return baml.ops.Ordering.Less;
    }

    own a_default = a.is_empty_array && a.is_single_to_array;
    own b_default = b.is_empty_array && b.is_single_to_array;
    if (!a_default && b_default) {
        return baml.ops.Ordering.Less;
    }
    if (a_default && !b_default) {
        return baml.ops.Ordering.Greater;
    }

    if (a.score < b.score) {
        return baml.ops.Ordering.Less;
    }
    if (a.score > b.score) {
        return baml.ops.Ordering.Greater;
    }
    if (a_idx < b_idx) {
        return baml.ops.Ordering.Less;
    }
    if (a_idx > b_idx) {
        return baml.ops.Ordering.Greater;
    }
    baml.ops.Ordering.Equal
}

function _pick_best(
    ctx: _ParsingContext,
    target_ty: reflect.Type,
    is_union_target: bool,
    own results: _TryResult[],
) -> _Coerced? throws _ParsingError {
    own saw_deferred = false;
    own non_deferred_count = 0;
    own valid_indices: int[] = [];
    own valid_vals: _Coerced[] = [];
    own errors: _ParsingError[] = [];

    for (own r in results) {
        match (own r) {
            own _: _TryDeferred => {
                saw_deferred = true;
            },
            own _TryOk { val } => {
                valid_indices.push(non_deferred_count);
                non_deferred_count += 1;
                valid_vals.push(own val);
            },
            own _TryErr { err } => {
                non_deferred_count += 1;
                errors.push(own err);
            },
        }
    }

    if (saw_deferred && valid_vals.is_empty()) {
        return null;
    }
    if (non_deferred_count == 0) {
        throw ctx.error_unexpected_empty_array(_target_display_name(target_ty));
    }
    if (non_deferred_count == 1) {
        if (!valid_vals.is_empty()) {
            own single = valid_vals.remove(0) catch (_) {
                _ => baml.sys.panic("internal SAP error: empty valid_vals"),
            };
            return single;
        }
        own single_err = errors.remove(0) catch (_) {
            _ => baml.sys.panic("internal SAP error: empty errors"),
        };
        throw single_err;
    }

    if (valid_vals.is_empty()) {
        throw ctx.error_with_causes(
            `Failed to find any ${_target_display_name(target_ty)} in ${non_deferred_count} items`,
            own errors,
        );
    }

    own best_pos = 0;
    own i = 1;
    while (i < valid_vals.length()) {
        own ord = _compare_candidates(
            is_union_target,
            valid_indices[i],
            valid_vals[i],
            valid_indices[best_pos],
            valid_vals[best_pos],
        );
        match (ord) {
            baml.ops.Ordering.Less => {
                best_pos = i;
            },
            _ => {},
        }
        i += 1;
    }

    own best = valid_vals.remove(best_pos) catch (_) {
        _ => baml.sys.panic("internal SAP error: invalid best_pos"),
    };
    own best_idx = valid_indices[best_pos];
    if (!best.has_union_match && !best.has_first_match) {
        if (is_union_target) {
            best.has_union_match = true;
            best.union_match_index = best_idx;
        } else {
            best.score += 1;
            best.has_first_match = true;
            best.has_json_to_string_or_first_match = true;
        }
    }
    best
}
