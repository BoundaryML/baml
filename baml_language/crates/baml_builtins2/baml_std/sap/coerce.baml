//! Schema-Aligned Parsing coercion engine in pure BAML.
//! Mirrors `bex_sap/src/deserializer/coercer/*` and `bex_vm/src/package_sap.rs`.

// ─── Scope & Errors ──────────────────────────────────────────────────────────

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
                let quoted = baml.json.stringify(self.name) catch (_) {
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
    causes: _ParsingError[],

    function scope_text(self) -> string throws never {
        if (self.scope.is_empty()) {
            return "<root>";
        }
        let parts: string[] = [];
        for (let step in self.scope) {
            parts.push(step.to_scope_text());
        }
        parts.join(".")
    }

    function json_path(self) -> string throws never {
        let parts: string[] = [];
        for (let step in self.scope) {
            parts.push(step.to_json_path_part());
        }
        parts.join("")
    }

    function format_error(self) -> string throws never {
        let out = `${self.scope_text()}: ${self.reason}`;
        for (let cause in self.causes) {
            let rendered = cause.format_error().replace_all("\n", "\n  ");
            out = `${out}\n  - ${rendered}`;
        }
        out
    }

    function located_message(self) -> string throws never {
        _located_message_of(self)
    }
}

function _located_message_of(err: _ParsingError) -> string throws never {
    if (err.causes.length() == 1) {
        return _located_message_of(err.causes[0]);
    }
    let reason = err.reason;
    while (reason.ends_with(".")) {
        reason = reason.slice(0, reason.length() - 1);
    }
    let path = err.json_path();
    let msg = if (path.is_empty()) {
        reason
    } else {
        `${reason} at ${path}`
    };
    for (let cause in err.causes) {
        let rendered = cause.format_error().replace_all("\n", "\n  ");
        msg = `${msg}\n  - ${rendered}`;
    }
    msg
}

// ─── Coerced Value & Scoring Metadata ────────────────────────────────────────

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
    score: int,
    is_single_to_array: bool,
    is_empty_array: bool,
    array_item_errors: int,
    is_single_string_class: bool,
    has_default_flag: bool,
    has_json_to_string_or_first_match: bool,
    has_incomplete: bool,
    has_union_match: bool,
    has_first_match: bool,
    union_match_index: int?,
    inferred_object_from_string: bool,
}

function _coerced_plain(move value: unknown, kind: _ValKind, is_composite: bool) -> _Coerced
    throws never
{
    _Coerced {
        value: value,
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

// ─── Parsing Context ─────────────────────────────────────────────────────────

class _VisitEntry {
    ty: reflect.Type,
    node_id: int,
}

class _ParsingContext {
    model: ReadOnly<_ParseModel>,
    scope: _ScopeStep[],
    visited_coerce: _VisitEntry[],
    visited_try_cast: _VisitEntry[],
    union_variant_hint: int?,

    function enter_scope(self, move step: _ScopeStep) -> _ParsingContext throws never {
        let next = self.scope.slice(0, self.scope.length());
        next.push(move step);
        _ParsingContext {
            model: self.model,
            scope: next,
            visited_coerce: self.visited_coerce.clone(),
            visited_try_cast: self.visited_try_cast.clone(),
            union_variant_hint: null,
        }
    }

    function enter_scope_with_hint(self, move step: _ScopeStep, hint: int?) -> _ParsingContext
        throws never
    {
        let next = self.scope.slice(0, self.scope.length());
        next.push(move step);
        _ParsingContext {
            model: self.model,
            scope: next,
            visited_coerce: self.visited_coerce.clone(),
            visited_try_cast: self.visited_try_cast.clone(),
            union_variant_hint: hint,
        }
    }

    function is_visiting(self, ty: reflect.Type, node_id: int, is_coerce: bool) -> bool
        throws never
    {
        if (is_coerce) {
            for (let entry in self.visited_coerce) {
                if (entry.node_id == node_id && entry.ty == ty) {
                    return true;
                }
            }
        } else {
            for (let entry in self.visited_try_cast) {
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
            let next = self.visited_coerce.slice(0, self.visited_coerce.length());
            next.push(_VisitEntry {
                ty: ty,
                node_id: node_id,
            });
            _ParsingContext {
                model: self.model,
                scope: self.scope.clone(),
                visited_coerce: next,
                visited_try_cast: self.visited_try_cast.clone(),
                union_variant_hint: null,
            }
        } else {
            let next = self.visited_try_cast.slice(0, self.visited_try_cast.length());
            next.push(_VisitEntry {
                ty: ty,
                node_id: node_id,
            });
            _ParsingContext {
                model: self.model,
                scope: self.scope.clone(),
                visited_coerce: self.visited_coerce.clone(),
                visited_try_cast: next,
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

    function error_with_causes(self, reason: string, move causes: _ParsingError[]) -> _ParsingError
        throws never
    {
        _ParsingError {
            scope: self.scope.clone(),
            reason: reason,
            causes: causes,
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

// ─── Top-Level Entry Points ──────────────────────────────────────────────────

function _parse_text_with_model(model: ReadOnly<_ParseModel>, text: string, is_done: bool) -> unknown
    throws baml.errors.LlmClient
{
    let tree = _jsonish_parse(text, is_done);
    match (tree.kind) {
        _JsonishKind.Error => {
            if (is_done) {
                throw baml.errors.LlmClient { message: tree.text };
            }
            return _NoYield {};
        },
        _ => {},
    };
    let ctx = _ParsingContext {
        model: model,
        scope: [],
        visited_coerce: [],
        visited_try_cast: [],
        union_variant_hint: null,
    };
    match (
        _coerce_ty(ctx, model.target, tree) catch (e) {
            _ParsingError => {
                if (is_done) {
                    throw baml.errors.LlmClient {
                        message: e.format_error(),
                    };
                }
                return _NoYield {};
            },
        }
    ) {
        null => _NoYield {},
        let c: _Coerced => c.value,
    }
}

function _coerce_with_model(model: ReadOnly<_ParseModel>, tree: _JsonishValue) -> unknown
    throws baml.errors.ParseError
{
    let ctx = _ParsingContext {
        model: model,
        scope: [],
        visited_coerce: [],
        visited_try_cast: [],
        union_variant_hint: null,
    };
    match (
        _coerce_ty(ctx, model.target, tree) catch (e) {
            _ParsingError => {
                throw baml.errors.ParseError {
                    message: e.located_message(),
                };
            },
        }
    ) {
        null => {
            throw baml.errors.ParseError {
                message: "a complete value did not align to a value",
            };
        },
        let c: _Coerced => c.value,
    }
}

// ─── Jsonish Value Helpers ───────────────────────────────────────────────────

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
            for (let item in val.items) {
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
            let parts: string[] = [];
            let i = 0;
            while (i < val.keys.length() && i < val.items.length()) {
                parts.push(`${val.keys[i]}: ${_jsonish_display(val.items[i])}`);
                i += 1;
            }
            `{${parts.join(", ")}}`
        },
        _JsonishKind.Array => {
            let parts: string[] = [];
            for (let item in val.items) {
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
            let parts: string[] = [val.text];
            for (let item in val.items) {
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
            let q = baml.json.stringify(val.text) catch (_) {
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

// ─── Type Unwrapping & Naming Helpers ────────────────────────────────────────

/// (internal) Unwraps top-level `TypeAlias` layers (guarding against direct cycles).
function _unwrap_alias(ty: reflect.Type) -> reflect.Type throws never {
    let cur = ty;
    let seen: reflect.TypeAlias[] = [];
    while (true) {
        match (cur.kind()) {
            let ta: reflect.TypeAlias => {
                for (let prev in seen) {
                    if (prev.same_declaration(ta)) {
                        return cur;
                    }
                }
                seen.push(ta);
                cur = ta.target();
            },
            _ => {
                return cur;
            },
        }
    }
}

/// (internal) Flattens nested unions and aliases into a list of member types.
function _flatten_union_members(ty: reflect.Type, mut out: reflect.Type[]) -> void throws never {
    let seen_aliases: reflect.TypeAlias[] = [];
    _flatten_union_members_rec(ty, mut out, mut seen_aliases);
}

function _flatten_union_members_rec(
    ty: reflect.Type,
    mut out: reflect.Type[],
    mut seen_aliases: reflect.TypeAlias[],
) -> void throws never {
    match (ty.kind()) {
        let u: reflect.Union => {
            for (let mem in u.member_types()) {
                _flatten_union_members_rec(mem, mut out, mut seen_aliases);
            }
        },
        let ta: reflect.TypeAlias => {
            for (let prev in seen_aliases) {
                if (prev.same_declaration(ta)) {
                    return;
                }
            }
            seen_aliases.push(ta);
            _flatten_union_members_rec(ta.target(), mut out, mut seen_aliases);
            let _ = seen_aliases.pop();
        },
        _ => {
            out.push(ty);
        },
    }
}

/// (internal) Whether an incomplete value of `ty` has a partial parse (BEP-075).
function _has_partial_parse(model: ReadOnly<_ParseModel>, ty: reflect.Type) -> bool throws never {
    let resolved = _unwrap_alias(ty);
    if (model.shapes.has(resolved)) {
        return false;
    }
    match (resolved.kind()) {
        let p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.String => true,
                _ => false,
            }
        },
        let _: reflect.Array => true,
        let _: reflect.Tuple => true,
        let _: reflect.Map => true,
        let _: reflect.Union => true,
        let _: reflect.Class => _builtin_media_kind(resolved) == null,
        _ => false,
    }
}

function _target_display_name(ty: reflect.Type) -> string throws never {
    let resolved = _unwrap_alias(ty);
    match (resolved.kind()) {
        let p: reflect.Primitive => {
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

// ─── Main Dispatch (`try_cast` & `coerce`) ───────────────────────────────────

function _try_cast_ty(ctx: _ParsingContext, ty: reflect.Type, value: _JsonishValue) -> _Coerced?
    throws never
{
    let resolved = _unwrap_alias(ty);
    if (!_status_is_json(_model_status(ctx.model, resolved))) {
        return null;
    }
    if (!_has_partial_parse(ctx.model, resolved) && !_jsonish_is_complete(value)) {
        return null;
    }
    if let shape_ty: reflect.Type = ctx.model.shapes.get(resolved) {
        return _try_cast_shaped(ctx, resolved, shape_ty, value);
    }
    match (resolved.kind()) {
        let p: reflect.Primitive => _try_cast_primitive(p.kind(), value),
        let lit: reflect.Literal => _try_cast_literal(lit, value),
        let arr: reflect.Array => _try_cast_array(ctx, arr, value),
        let tup: reflect.Tuple => _try_cast_tuple(ctx, tup, value),
        let m: reflect.Map => _try_cast_map(ctx, m, value),
        let cls: reflect.Class => _try_cast_class(ctx, cls, value),
        let en: reflect.Enum => _try_cast_enum(ctx, en, value),
        let ev: reflect.EnumVariant => _try_cast_enum_variant(ev, value),
        let u: reflect.Union => _try_cast_union(ctx, u, value),
        _ => null,
    }
}

function _coerce_ty(ctx: _ParsingContext, ty: reflect.Type, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    let resolved = _unwrap_alias(ty);
    if (!_status_is_json(_model_status(ctx.model, resolved))) {
        throw ctx.error_uninhabited();
    }
    if (!_has_partial_parse(ctx.model, resolved) && !_jsonish_is_complete(value)) {
        return null;
    }
    // A shaped type reads its shape, wrappers (`AnyOf`, markdown, fixed JSON) included.
    if let shape_ty: reflect.Type = ctx.model.shapes.get(resolved) {
        return _coerce_shaped(ctx, resolved, shape_ty, value);
    }

    let result = match (value.kind) {
        _JsonishKind.AnyOf => {
            match (_coerce_anyof(ctx, resolved, value)) {
                null => {
                    return null;
                },
                let c: _Coerced => c,
            }
        },
        _JsonishKind.Markdown => {
            if (value.items.is_empty()) {
                return null;
            }
            match (_coerce_ty(ctx, resolved, value.items[0])) {
                null => {
                    return null;
                },
                let c: _Coerced => {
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
            match (_coerce_ty(ctx, resolved, value.items[0])) {
                null => {
                    return null;
                },
                let c: _Coerced => c,
            }
        },
        _ => {
            if let cast_val: _Coerced = _try_cast_ty(ctx, resolved, value) {
                cast_val
            } else {
                match (
                    match (resolved.kind()) {
                        let p: reflect.Primitive => _coerce_primitive(ctx, p.kind(), value),
                        let lit: reflect.Literal => _coerce_literal(ctx, lit, value),
                        let arr: reflect.Array => _coerce_array(ctx, arr, value),
                        let tup: reflect.Tuple => _coerce_tuple(ctx, tup, value),
                        let m: reflect.Map => _coerce_map(ctx, m, value),
                        let cls: reflect.Class => _coerce_class(ctx, cls, value),
                        let en: reflect.Enum => _coerce_enum(ctx, en, value),
                        let ev: reflect.EnumVariant => _coerce_enum_variant(ctx, ev, value),
                        let u: reflect.Union => _coerce_union(ctx, u, value),
                        _ => {
                            throw ctx.error_uninhabited();
                        },
                    }
                ) {
                    null => {
                        return null;
                    },
                    let c: _Coerced => c,
                }
            }
        },
    };

    // Post-check: reject top-level InferedObject(String) coercion.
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
        let p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.String => true,
                _ => false,
            }
        },
        _ => false,
    }
}

function _coerce_anyof(
    ctx: _ParsingContext,
    resolved: reflect.Type,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    match (resolved.kind()) {
        let p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.String => {
                    // If the complete response is a JSON string literal, decode it.
                    // Plain text, partial strings, and prose containing JSON stay verbatim.
                    let decoded = _try_decode_json_string(value.text) ?? value.text;
                    return _coerced_plain(decoded, _ValKind.String, false);
                },
                _ => {},
            }
        },
        let en: reflect.Enum => {
            let as_str = _JsonishValue {
                id: value.id,
                kind: _JsonishKind.String,
                complete: true,
                text: value.text,
                bool_val: false,
                fix_count: 0,
                keys: [],
                items: [],
            };
            return _coerce_enum(ctx, en, as_str);
        },
        let ev: reflect.EnumVariant => {
            let as_str = _JsonishValue {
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
        let lit: reflect.Literal => {
            match (lit.value()) {
                let s: string => {
                    let cand = [
                        _StringCandidate {
                            name: s,
                            values: [s],
                        },
                    ];
                    let m = _match_string(ctx, `"${s}"`, value, cand, true);
                    let c = _coerced_plain(m.matched, _ValKind.String, false);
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
        (item: _JsonishValue) -> _Coerced? throws _ParsingError { _coerce_ty(ctx, resolved, item) },
    )
}

function _try_decode_json_string(raw: string) -> string? throws never {
    let trimmed = raw.trim();
    if (!trimmed.starts_with("\"") || !trimmed.ends_with("\"")) {
        return null;
    }
    let parsed = baml.json.parse(raw) catch (_) {
        baml.json.ParseError => {
            return null;
        },
    };
    match (parsed) {
        let s: string => s,
        _ => null,
    }
}

// ─── Shaped (`sap.FromLlmOutput`) ────────────────────────────────────────────

function _invoke_from_llm_output(ty: reflect.Type, shape_val: unknown) -> unknown throws never {
    let type S extends FromLlmOutput = ty else {
        baml.sys.panic(
            `internal SAP error: ${ty.to_string()} does not implement sap.FromLlmOutput`,
        );
    };
    match (shape_val) {
        let shape: S.Shape => {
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
    ctx: _ParsingContext,
    ty: reflect.Type,
    shape_ty: reflect.Type,
    value: _JsonishValue,
) -> _Coerced? throws never {
    let read: _Coerced = _try_cast_ty(ctx, shape_ty, value) else {
        return null;
    };
    let built = _invoke_from_llm_output(ty, read.value);
    match (built) {
        let _: _Rejected => null,
        _ => {
            let out = _coerced_plain(move built, _ValKind.Primitive, read.is_composite);
            out.score = read.score;
            out
        },
    }
}

function _coerce_shaped(
    ctx: _ParsingContext,
    ty: reflect.Type,
    shape_ty: reflect.Type,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    let read: _Coerced = _coerce_ty(ctx, shape_ty, value) else {
        return null;
    };
    let built = _invoke_from_llm_output(ty, read.value);
    match (built) {
        let rej: _Rejected => {
            // If the whole answer read verbatim (e.g. prose + markdown fence) was refused,
            // try each candidate from `AnyOf` in turn.
            match (value.kind) {
                _JsonishKind.AnyOf => {
                    for (let cand in value.items) {
                        let cand_read = _coerce_ty(ctx, shape_ty, cand) catch (_) {
                            _ParsingError => null,
                        };
                        if let cr: _Coerced = cand_read {
                            let cand_built = _invoke_from_llm_output(ty, cr.value);
                            match (cand_built) {
                                let _: _Rejected => {},
                                _ => {
                                    let out = _coerced_plain(
                                        move cand_built,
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
            let out = _coerced_plain(move built, _ValKind.Primitive, read.is_composite);
            out.score = read.score;
            out
        },
    }
}

// ─── Primitives ──────────────────────────────────────────────────────────────

function _fits_i64(rounded: float) -> bool throws never {
    rounded >= -9223372036854775808.0 && rounded < 9223372036854775808.0
}

function _strip_trailing_commas(s: string) -> string throws never {
    let cur = s;
    while (cur.ends_with(",")) {
        cur = cur.slice(0, cur.length() - 1);
    }
    cur
}

function _is_integer_text(s: string) -> bool throws never {
    !s.includes(".") && !s.includes("e") && !s.includes("E")
}

function _float_from_maybe_fraction(s: string) -> float? throws never {
    let slash: int = s.index_of("/") else {
        return null;
    };
    let num_str = s.slice(0, slash).trim();
    let den_str = s.slice(slash + 1, s.length()).trim();
    let num = float.parse(num_str) catch (_) {
        baml.errors.ParseError => {
            return null;
        },
    };
    let den = float.parse(den_str) catch (_) {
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
    let comma_num_re = baml.regex.new(
        "([-+]?)\\$?(?:\\d+(?:,\\d+)*(?:\\.\\d+)?|\\d+\\.\\d+|\\d+|\\.\\d+)(?:e[-+]?\\d+)?",
    ) catch (_) {
        _ => baml.sys.panic("invalid SAP number regex"),
    };
    let matches = comma_num_re.match_all(s);
    if (matches.length() != 1) {
        return null;
    }
    let without_commas = matches[0].text.replace_all(",", "");
    let currency_re = baml.regex.new("\\p{Sc}") catch (_) {
        _ => baml.sys.panic("invalid SAP currency regex"),
    };
    let without_currency = without_commas.replace_all(currency_re, "");
    float.parse(without_currency) catch (_) {
        baml.errors.ParseError => null,
    }
}

/// (internal) Converts a finite float to `bigint` via round-half-away-from-zero.
function _bigint_from_finite_f64(f: float) -> bigint? throws never {
    if (!f.is_finite()) {
        return null;
    }
    let rounded = f.round();
    if (_fits_i64(rounded)) {
        let i = rounded.itrunc() catch (_) {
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
    let neg = rounded < 0.0;
    let abs_f = if (neg) { 0.0 - rounded } else { rounded };
    let pow2_50 = 1125899906842624.0;
    let pow2_53 = 9007199254740992.0;
    let chunk_threshold = pow2_53 * pow2_50;
    let shift = 0;
    while (abs_f >= chunk_threshold) {
        abs_f = abs_f / pow2_50;
        shift += 50;
    }
    while (abs_f >= pow2_53) {
        abs_f = abs_f / 2.0;
        shift += 1;
    }
    let mantissa = abs_f.itrunc() catch (_) {
        baml.errors.InvalidArgument => {
            return null;
        },
    };
    let result = 0n + mantissa;
    let base = 2n;
    let rem = shift;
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
                    let n = int.parse(value.text) catch (_) {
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
                    let bi = bigint.parse(value.text) catch (_) {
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
                    let f = float.parse(value.text) catch (_) {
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
                    let c = _coerced_plain(value.text, _ValKind.String, false);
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
                let n = int.parse(value.text) catch (_) {
                    baml.errors.ParseError => {
                        throw ctx.error_integer_out_of_bounds(value.text);
                    },
                };
                return _coerced_plain(n, _ValKind.Primitive, false);
            }
            let f = float.parse(value.text) catch (_) {
                baml.errors.ParseError => {
                    throw ctx.error_integer_out_of_bounds(value.text);
                },
            };
            let rounded = f.round();
            if (rounded.is_nan() || !_fits_i64(rounded)) {
                throw ctx.error_integer_out_of_bounds(value.text);
            }
            let i = rounded.itrunc() catch (_) {
                baml.errors.InvalidArgument => {
                    throw ctx.error_integer_out_of_bounds(value.text);
                },
            };
            let c = _coerced_plain(i, _ValKind.Primitive, false);
            c.score = 1; // FloatToInt
            c
        },
        _JsonishKind.String => {
            if (!value.complete) {
                return null;
            }
            let s = _strip_trailing_commas(value.text.trim());
            let parsed_int: int? = int.parse(s) catch (_) {
                baml.errors.ParseError => null,
            };
            if let n: int = parsed_int {
                return _coerced_plain(n, _ValKind.Primitive, false);
            }
            // Check unsigned integer overflow (matches `s.parse::<u64>()` -> out of bounds).
            if (!s.is_empty() && s.is_ascii_numeric()) {
                let bi: bigint? = bigint.parse(s) catch (_) {
                    baml.errors.ParseError => null,
                };
                if let b: bigint = bi {
                    if (b <= 18446744073709551615n) {
                        throw ctx.error_integer_out_of_bounds(s);
                    }
                }
            }
            let f_opt: float? = float.parse(s) catch (_) {
                baml.errors.ParseError => null,
            };
            let num_opt = f_opt ?? _float_from_maybe_fraction(s) ?? _float_from_comma_separated(s);
            let f: float = num_opt else {
                throw ctx.error_unexpected_type("int", _jsonish_debug(value));
            };
            if (!f.is_finite()) {
                throw ctx.error_unexpected_type("int", _jsonish_debug(value));
            }
            let rounded = f.round();
            if (!_fits_i64(rounded)) {
                throw ctx.error_integer_out_of_bounds(rounded.to_string());
            }
            let i = rounded.itrunc() catch (_) {
                baml.errors.InvalidArgument => {
                    throw ctx.error_integer_out_of_bounds(rounded.to_string());
                },
            };
            let c = _coerced_plain(i, _ValKind.Primitive, false);
            c.score = 1; // FloatToInt
            c
        },
        _JsonishKind.Array => {
            if let c: _Coerced = _coerce_array_to_singular(
                ctx,
                int.type(),
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError { _coerce_int(ctx, item) },
            ) {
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
                let bi = bigint.parse(value.text) catch (_) {
                    baml.errors.ParseError => {
                        throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
                    },
                };
                return _coerced_plain(bi, _ValKind.Primitive, false);
            }
            let f = float.parse(value.text) catch (_) {
                baml.errors.ParseError => {
                    throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
                },
            };
            let bi: bigint = _bigint_from_finite_f64(f) else {
                throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
            };
            let c = _coerced_plain(bi, _ValKind.Primitive, false);
            c.score = 1; // FloatToBigint
            c
        },
        _JsonishKind.String => {
            if (!value.complete) {
                return null;
            }
            let trimmed = _strip_trailing_commas(value.text.trim());
            let parsed_bi: bigint? = bigint.parse(trimmed) catch (_) {
                baml.errors.ParseError => null,
            };
            if let bi: bigint = parsed_bi {
                let c = _coerced_plain(bi, _ValKind.Primitive, false);
                c.score = 1; // StringToBigint
                return c;
            }
            let f_opt: float? = float.parse(trimmed) catch (_) {
                baml.errors.ParseError => null,
            };
            let num_opt = f_opt
                ?? _float_from_maybe_fraction(trimmed)
                ?? _float_from_comma_separated(trimmed);
            let f: float = num_opt else {
                throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
            };
            let bi: bigint = _bigint_from_finite_f64(f) else {
                throw ctx.error_unexpected_type("bigint", _jsonish_debug(value));
            };
            let c = _coerced_plain(bi, _ValKind.Primitive, false);
            c.score = 2; // StringToBigint + FloatToBigint
            c
        },
        _JsonishKind.Array => {
            if let c: _Coerced = _coerce_array_to_singular(
                ctx,
                bigint.type(),
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError {
                    _coerce_bigint(ctx, item)
                },
            ) {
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
            let f = float.parse(value.text) catch (_) {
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
            let s = _strip_trailing_commas(value.text.trim());
            let parsed_f: float? = float.parse(s) catch (_) {
                baml.errors.ParseError => null,
            };
            if let f: float = parsed_f {
                return _coerced_plain(f, _ValKind.Primitive, false);
            }
            if let frac: float = _float_from_maybe_fraction(s) {
                return _coerced_plain(frac, _ValKind.Primitive, false);
            }
            if let comma: float = _float_from_comma_separated(s) {
                let c = _coerced_plain(comma, _ValKind.Primitive, false);
                c.score = 1; // StringToFloat
                return c;
            }
            throw ctx.error_unexpected_type("float", _jsonish_debug(value));
        },
        _JsonishKind.Array => {
            if let c: _Coerced = _coerce_array_to_singular(
                ctx,
                float.type(),
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError {
                    _coerce_float(ctx, item)
                },
            ) {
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
            let lower = value.text.to_lower_case();
            if (lower == "true") {
                let c = _coerced_plain(true, _ValKind.Primitive, false);
                c.score = 1; // StringToBool
                return c;
            }
            if (lower == "false") {
                let c = _coerced_plain(false, _ValKind.Primitive, false);
                c.score = 1; // StringToBool
                return c;
            }
            let cands = [
                _StringCandidate {
                    name: "true",
                    values: ["true", "True", "TRUE"],
                },
                _StringCandidate {
                    name: "false",
                    values: ["false", "False", "FALSE"],
                },
            ];
            let m = _match_string(ctx, "bool", value, cands, true) catch (_) {
                _ParsingError => {
                    throw ctx.error_unexpected_type("bool", _jsonish_debug(value));
                },
            };
            let b = m.matched == "true";
            let c = _coerced_plain(b, _ValKind.Primitive, false);
            c.score = 1; // StringToBool
            c
        },
        _JsonishKind.Array => {
            if let c: _Coerced = _coerce_array_to_singular(
                ctx,
                bool.type(),
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError { _coerce_bool(ctx, item) },
            ) {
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
    let c = _coerced_plain(null, _ValKind.Null, false);
    match (value.kind) {
        _JsonishKind.Null => {},
        _ => {
            c.score = 110; // DefaultButHadValue
        },
    };
    c
}

function _coerce_string(ctx: _ParsingContext, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    let incomplete = !_jsonish_is_complete(value);
    match (value.kind) {
        _JsonishKind.String => {
            let c = _coerced_plain(value.text, _ValKind.String, false);
            c.has_incomplete = incomplete;
            c
        },
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null("string");
        },
        _JsonishKind.AnyOf => {
            let best: string? = null;
            for (let choice in value.items) {
                match (choice.kind) {
                    _JsonishKind.String => {
                        if (value.text.starts_with(choice.text) || choice.text == value.text) {
                            if let cur: string = best {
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
            let c = _coerced_plain(best ?? value.text, _ValKind.String, false);
            c.has_incomplete = incomplete;
            c
        },
        _ => {
            if (incomplete) {
                return null;
            }
            let c = _coerced_plain(_jsonish_display(value), _ValKind.String, false);
            c.score = 2; // JsonToString
            c.has_json_to_string_or_first_match = true;
            c
        },
    }
}

// ─── Literals ────────────────────────────────────────────────────────────────

function _try_cast_literal(lit: reflect.Literal, value: _JsonishValue) -> _Coerced? throws never {
    match (lit.value()) {
        let target: int => {
            let c: _Coerced = _try_cast_primitive(reflect.primitive.Kind.Int, value) else {
                return null;
            };
            if (c.value == target) {
                c
            } else {
                null
            }
        },
        let target: bigint => {
            let c: _Coerced = _try_cast_primitive(reflect.primitive.Kind.Bigint, value) else {
                return null;
            };
            if (c.value == target) {
                c
            } else {
                null
            }
        },
        let target: float => {
            let c: _Coerced = _try_cast_primitive(reflect.primitive.Kind.Float, value) else {
                return null;
            };
            if (c.value == target) {
                c
            } else {
                null
            }
        },
        let target: bool => {
            let c: _Coerced = _try_cast_primitive(reflect.primitive.Kind.Bool, value) else {
                return null;
            };
            if (c.value == target) {
                c
            } else {
                null
            }
        },
        let target: string => {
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

function _unwrap_single_primitive_object(value: _JsonishValue) -> _JsonishValue? throws never {
    match (value.kind) {
        _JsonishKind.Object => {
            if (value.complete && value.items.length() == 1) {
                match (value.items[0].kind) {
                    _JsonishKind.Number | _JsonishKind.Bool | _JsonishKind.String =>
                        value.items[0].clone(),
                    _ => null,
                }
            } else {
                null
            }
        },
        _ => null,
    }
}

function _coerce_literal(
    ctx: _ParsingContext,
    lit: reflect.Literal,
    value: _JsonishValue,
) -> _Coerced? throws _ParsingError {
    let name = lit.as_type().to_string();
    match (value.kind) {
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null(name);
        },
        _JsonishKind.Object => {
            if (!value.complete) {
                return null;
            }
            if let inner: _JsonishValue = _unwrap_single_primitive_object(value) {
                if let c: _Coerced = _coerce_literal(ctx, lit, inner) {
                    c.score += 2; // ObjectToPrimitive
                    return c;
                }
                return null;
            }
            throw ctx.error_unexpected_type(name, _jsonish_debug(value));
        },
        _ => {},
    };
    match (lit.value()) {
        let target: int => {
            let res: _Coerced = _coerce_int(ctx, value) else {
                return null;
            };
            if (res.value == target) {
                res
            } else {
                throw ctx.error_unexpected_type(name, _jsonish_debug(value));
            }
        },
        let target: bigint => {
            let res: _Coerced = _coerce_bigint(ctx, value) else {
                return null;
            };
            if (res.value == target) {
                res
            } else {
                throw ctx.error_unexpected_type(name, _jsonish_debug(value));
            }
        },
        let target: float => {
            let res: _Coerced = _coerce_float(ctx, value) else {
                return null;
            };
            if (res.value == target) {
                res
            } else {
                throw ctx.error_unexpected_type(name, _jsonish_debug(value));
            }
        },
        let target: bool => {
            let res: _Coerced = _coerce_bool(ctx, value) else {
                return null;
            };
            if (res.value == target) {
                res
            } else {
                throw ctx.error_unexpected_type(name, _jsonish_debug(value));
            }
        },
        let target: string => {
            if (!_jsonish_is_complete(value)) {
                return null;
            }
            let cands = [
                _StringCandidate {
                    name: target,
                    values: [target],
                },
            ];
            let m = _match_string(ctx, name, value, cands, true);
            let c = _coerced_plain(m.matched, _ValKind.String, false);
            c.score = m.score;
            c
        },
    }
}

// ─── Arrays ──────────────────────────────────────────────────────────────────

function _build_typed_array(elem_ty: reflect.Type, move items: unknown[]) -> unknown throws never {
    let type E = elem_ty;
    let out: E[] = [];
    for (let item in items) {
        if (item is E) {
            out.push(move item);
        } else {
            baml.sys.panic(
                `internal SAP error: array item does not inhabit ${elem_ty.to_string()}`,
            );
        }
    }
    out
}

function _try_cast_array(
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
    let elem_ty = arr.element_type();
    let items: unknown[] = [];
    let total_score = 0;
    let last_hint: int? = null;
    let i = 0;
    while (i < value.items.length()) {
        let child_ctx = ctx.enter_scope_with_hint(
            _ScopeStep {
                kind: _ScopeKind.Index,
                name: "",
                key: "",
                index: i,
                has_field: false,
            },
            last_hint,
        );
        let elem: _Coerced = _try_cast_ty(child_ctx, elem_ty, value.items[i]) else {
            return null;
        };
        last_hint = elem.union_match_index;
        total_score += elem.score;
        items.push(move elem.value);
        i += 1;
    }
    let is_empty = items.is_empty();
    let built = _build_typed_array(elem_ty, move items);
    let c = _coerced_plain(move built, _ValKind.Array, true);
    c.score = total_score;
    c.is_empty_array = is_empty;
    c.has_incomplete = !value.complete;
    c
}

function _coerce_array(ctx: _ParsingContext, arr: reflect.Array, value: _JsonishValue) -> _Coerced?
    throws never
{
    let elem_ty = arr.element_type();
    let items: unknown[] = [];
    let score = 0;
    let item_errors = 0;
    let is_single = false;
    let incomplete = false;

    match (value.kind) {
        _JsonishKind.Array => {
            incomplete = !value.complete;
            let last_hint: int? = null;
            let i = 0;
            while (i < value.items.length()) {
                let child_ctx = ctx.enter_scope_with_hint(
                    _ScopeStep {
                        kind: _ScopeKind.Index,
                        name: "",
                        key: "",
                        index: i,
                        has_field: false,
                    },
                    last_hint,
                );
                if let elem: _Coerced = _coerce_ty(child_ctx, elem_ty, value.items[i]) catch (_) {
                    _ParsingError => {
                        item_errors += 1;
                        score += 1 + i;
                        i += 1;
                        continue;
                    },
                } {
                    last_hint = elem.union_match_index;
                    score += elem.score;
                    items.push(move elem.value);
                }
                i += 1;
            }
        },
        _ => {
            let arr_ty = arr.as_type();
            if (ctx.is_visiting(arr_ty, value.id, true)) {
                return null;
            }
            is_single = true;
            score += 1; // SingleToArray
            let child_ctx = ctx.visit(arr_ty, value.id, true).enter_scope(_ScopeStep {
                kind: _ScopeKind.Implied,
                name: "",
                key: "",
                index: 0,
                has_field: false,
            });
            match (
                _coerce_ty(child_ctx, elem_ty, value) catch (_) {
                    _ParsingError => {
                        item_errors += 1;
                        score += 1; // ArrayItemParseError(0)
                        let built_empty = _build_typed_array(elem_ty, []);
                        let c = _coerced_plain(move built_empty, _ValKind.Array, true);
                        c.score = score;
                        c.is_single_to_array = true;
                        c.is_empty_array = true;
                        c.array_item_errors = item_errors;
                        return c;
                    },
                }
            ) {
                null => {
                    return null;
                },
                let elem: _Coerced => {
                    score += elem.score;
                    items.push(move elem.value);
                },
            }
        },
    };

    let is_empty = items.is_empty();
    let built = _build_typed_array(elem_ty, move items);
    let c = _coerced_plain(move built, _ValKind.Array, true);
    c.score = score;
    c.is_single_to_array = is_single;
    c.is_empty_array = is_empty;
    c.array_item_errors = item_errors;
    c.has_incomplete = incomplete;
    c
}

// ─── Tuples ──────────────────────────────────────────────────────────────────

function _build_typed_tuple(tup_ty: reflect.Type, items: unknown[]) -> unknown throws never {
    let type T = tup_ty;
    reflect.Tuple.instantiate<T>(items) catch (e) {
        reflect.errors.InvalidArgument => {
            baml.sys.panic(
                `internal SAP error: tuple instantiation failed: ${e.message}`,
            )
        },
    }
}

function _try_cast_tuple(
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
    let elem_types = tup.element_types();
    if (value.items.length() != elem_types.length()) {
        return null;
    }
    let items: unknown[] = [];
    let total_score = 0;
    let i = 0;
    while (i < elem_types.length()) {
        let child_ctx = ctx.enter_scope(_ScopeStep {
            kind: _ScopeKind.Index,
            name: "",
            key: "",
            index: i,
            has_field: false,
        });
        let elem: _Coerced = _try_cast_ty(child_ctx, elem_types[i], value.items[i]) else {
            return null;
        };
        total_score += elem.score;
        items.push(move elem.value);
        i += 1;
    }
    let built = _build_typed_tuple(tup.as_type(), items);
    let c = _coerced_plain(move built, _ValKind.Tuple, true);
    c.score = total_score;
    c.has_incomplete = !value.complete;
    c
}

function _coerce_tuple(ctx: _ParsingContext, tup: reflect.Tuple, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    let elem_types = tup.element_types();
    match (value.kind) {
        _JsonishKind.Array => {
            let is_incomplete = !value.complete;
            let score = 0;
            let items: unknown[] = [];
            let errors: _ParsingError[] = [];
            let i = 0;
            while (i < elem_types.length()) {
                let child_ctx = ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Index,
                    name: "",
                    key: "",
                    index: i,
                    has_field: false,
                });
                let elem_ty = elem_types[i];
                if (i < value.items.length()) {
                    match (
                        _coerce_ty(child_ctx, elem_ty, value.items[i]) catch (e) {
                            _ParsingError => {
                                errors.push(move e);
                                i += 1;
                                continue;
                            },
                        }
                    ) {
                        let c: _Coerced => {
                            score += c.score;
                            items.push(move c.value);
                        },
                        null => {
                            let def: _DefaultBox = _partial_default(ctx.model, elem_ty) else {
                                return null;
                            };
                            items.push(move def.value);
                        },
                    }
                } else if (is_incomplete) {
                    let def: _DefaultBox = _partial_default(ctx.model, elem_ty) else {
                        return null;
                    };
                    items.push(move def.value);
                } else {
                    let def: _DefaultBox = _missing_default(ctx.model, elem_ty) else {
                        errors.push(child_ctx.error(`Missing required tuple element ${i}`));
                        i += 1;
                        continue;
                    };
                    if (_is_optional_type(elem_ty)) {
                        score += 1; // OptionalDefaultFromNoValue
                    } else {
                        score += 100; // DefaultFromNoValue
                    }
                    items.push(move def.value);
                }
                i += 1;
            }
            if (!errors.is_empty()) {
                let err_count = errors.length();
                throw ctx.error_with_causes(
                    `Failed to parse ${err_count} of ${elem_types.length()} tuple elements (got ${value.items.length()} items)`,
                    move errors,
                );
            }
            if (value.items.length() > elem_types.length()) {
                score += value.items.length() - elem_types.length(); // TupleExtraItem
            }
            let built = _build_typed_tuple(tup.as_type(), items);
            let c = _coerced_plain(move built, _ValKind.Tuple, true);
            c.score = score;
            c.has_incomplete = is_incomplete;
            c
        },
        _ => {
            if (elem_types.length() == 1) {
                let tup_ty = tup.as_type();
                if (ctx.is_visiting(tup_ty, value.id, true)) {
                    return null;
                }
                let child_ctx = ctx.visit(tup_ty, value.id, true).enter_scope(_ScopeStep {
                    kind: _ScopeKind.Implied,
                    name: "",
                    key: "",
                    index: 0,
                    has_field: false,
                });
                let item: _Coerced = _coerce_ty(child_ctx, elem_types[0], value) else {
                    return null;
                };
                let item_score = item.score;
                let built = _build_typed_tuple(tup_ty, [item.value]);
                let c = _coerced_plain(move built, _ValKind.Tuple, true);
                c.score = item_score + 1; // SingleToArray
                c.is_single_to_array = true;
                c.has_incomplete = !_jsonish_is_complete(value);
                return c;
            }
            throw ctx.error_unexpected_type(tup.as_type().to_string(), _jsonish_debug(value));
        },
    }
}

// ─── Maps ────────────────────────────────────────────────────────────────────

function _validate_map_key_type(ctx: _ParsingContext, key_ty: reflect.Type) -> void
    throws _ParsingError
{
    let resolved = _unwrap_alias(key_ty);
    match (resolved.kind()) {
        let p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.String => {
                    return;
                },
                _ => {},
            }
        },
        let _: reflect.Enum => {
            return;
        },
        let lit: reflect.Literal => {
            match (lit.value()) {
                let _: string => {
                    return;
                },
                _ => {},
            }
        },
        let u: reflect.Union => {
            let members: reflect.Type[] = [];
            _flatten_union_members(resolved, mut members);
            for (let mem in members) {
                let ok = match (_unwrap_alias(mem).kind()) {
                    let l: reflect.Literal => {
                        match (l.value()) {
                            let _: string => true,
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

function _build_typed_map(
    key_ty: reflect.Type,
    val_ty: reflect.Type,
    move entries: (unknown, unknown)[],
) -> unknown throws never {
    let type K = key_ty;
    let type V = val_ty;
    let out: map<K, V> = {};
    for (let (let k, let v) in entries) {
        if (k is K) {
            if (v is V) {
                let _ = out.set(move k, move v);
            } else {
                baml.sys.panic(
                    `internal SAP error: map value does not inhabit ${val_ty.to_string()}`,
                );
            }
        } else {
            baml.sys.panic(
                `internal SAP error: map key does not inhabit ${key_ty.to_string()}`,
            );
        }
    }
    out
}

function _try_cast_map(ctx: _ParsingContext, m: reflect.Map, value: _JsonishValue) -> _Coerced?
    throws never
{
    match (value.kind) {
        _JsonishKind.Object => {},
        _ => {
            return null;
        },
    };
    let key_ty = m.key_type();
    let val_ty = m.value_type();
    let entries: (unknown, unknown)[] = [];
    let score = 1; // ObjectToMap
    let i = 0;
    while (i < value.keys.length() && i < value.items.length()) {
        let key_node = _JsonishValue {
            id: -1,
            kind: _JsonishKind.String,
            complete: true,
            text: value.keys[i],
            bool_val: false,
            fix_count: 0,
            keys: [],
            items: [],
        };
        let cast_k: _Coerced = _try_cast_ty(ctx, key_ty, key_node) else {
            return null;
        };
        let cast_v: _Coerced = _try_cast_ty(ctx, val_ty, value.items[i]) else {
            return null;
        };
        score += cast_v.score;
        entries.push((cast_k.value, cast_v.value));
        i += 1;
    }
    let built = _build_typed_map(key_ty, val_ty, move entries);
    let c = _coerced_plain(move built, _ValKind.Map, true);
    c.score = score;
    c.has_incomplete = !value.complete;
    c
}

function _coerce_map(ctx: _ParsingContext, m: reflect.Map, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    match (value.kind) {
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null(m.as_type().to_string());
        },
        _ => {},
    };
    let key_ty = m.key_type();
    let val_ty = m.value_type();
    _validate_map_key_type(ctx, key_ty);

    match (value.kind) {
        _JsonishKind.Object => {
            let entries: (unknown, unknown)[] = [];
            let score = 1; // ObjectToMap
            let i = 0;
            while (i < value.keys.length() && i < value.items.length()) {
                let raw_key = value.keys[i];
                let child_ctx = ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Key,
                    name: raw_key,
                    key: raw_key,
                    index: 0,
                    has_field: false,
                });
                let coerced_v: _Coerced = _coerce_ty(child_ctx, val_ty, value.items[i]) catch (_) {
                    _ParsingError => {
                        score += 1; // MapValueParseError
                        i += 1;
                        continue;
                    },
                } else {
                    i += 1;
                    continue;
                };
                let key_node = _JsonishValue {
                    id: -1,
                    kind: _JsonishKind.String,
                    complete: true,
                    text: raw_key,
                    bool_val: false,
                    fix_count: 0,
                    keys: [],
                    items: [],
                };
                if let coerced_k: _Coerced = _coerce_ty(ctx, key_ty, key_node) catch (_) {
                    _ParsingError => {
                        score += 1; // MapKeyParseError
                        i += 1;
                        continue;
                    },
                } {
                    score += coerced_v.score;
                    entries.push((coerced_k.value, coerced_v.value));
                }
                i += 1;
            }
            let built = _build_typed_map(key_ty, val_ty, move entries);
            let c = _coerced_plain(move built, _ValKind.Map, true);
            c.score = score;
            c.has_incomplete = !value.complete;
            c
        },
        _ => {
            throw ctx.error_unexpected_type(m.as_type().to_string(), _jsonish_debug(value));
        },
    }
}

// ─── Enums & Enum Variants ───────────────────────────────────────────────────

function _variant_candidates(v: ReadOnly<_VariantInfo>) -> string[] throws never {
    let rendered: string[] = [];
    if (v.aliases.is_empty()) {
        rendered.push(v.name.trim());
    } else {
        for (let ai = 0; ai < v.aliases.length(); ai += 1) {
            rendered.push(v.aliases[ai].trim());
        }
    }
    let out: string[] = [];
    for (let r in rendered) {
        out.push(r);
    }
    if let desc: string = v.description {
        let trimmed = desc.trim();
        if (!trimmed.is_empty()) {
            out.push(trimmed);
            for (let r in rendered) {
                out.push(`${r}: ${trimmed}`);
            }
        }
    }
    out
}

function _try_cast_enum(ctx: _ParsingContext, en: reflect.Enum, value: _JsonishValue) -> _Coerced?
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
    let info: ReadOnly<_EnumInfo> = ctx.model.enums.get(en.as_type()) else {
        return null;
    };
    let s = value.text;
    for (let vi = 0; vi < info.variants.length(); vi += 1) {
        let v = info.variants[vi];
        let matched = if (v.aliases.is_empty()) {
            v.name == s
        } else {
            v.aliases.includes(s)
        };
        if (matched) {
            let type E = info.ty;
            let built: unknown = reflect.Enum.value_of<E>(v.name) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            return _coerced_plain(move built, _ValKind.Enum, false);
        }
    }
    null
}

function _coerce_enum(ctx: _ParsingContext, en: reflect.Enum, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    let info: ReadOnly<_EnumInfo> = ctx.model.enums.get(en.as_type()) else {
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
    let cands: _StringCandidate[] = [];
    for (let vi = 0; vi < info.variants.length(); vi += 1) {
        let v = info.variants[vi];
        cands.push(_StringCandidate {
            name: v.name,
            values: _variant_candidates(v),
        });
    }
    let m = _match_string(ctx, info.name, value, cands, true);
    let type E = info.ty;
    let built: unknown = reflect.Enum.value_of<E>(m.matched) catch (e) {
        reflect.errors.InvalidArgument => {
            baml.sys.panic(
                `internal SAP error: enum variant lookup failed: ${e.message}`,
            )
        },
    };
    let c = _coerced_plain(move built, _ValKind.Enum, false);
    c.score = m.score;
    c
}

function _enum_variant_info(ev: reflect.EnumVariant) -> _VariantInfo throws never {
    let v = ev.value();
    let aliases: string[] = [];
    if let a: Alias = v.tag<Alias>() {
        aliases.push(a.name);
    }
    if let r: baml.json.Rename = v.tag<baml.json.Rename>() {
        if (aliases.is_empty()) {
            aliases.push(v.name);
        }
        aliases.push(r.key);
    }
    _VariantInfo {
        name: v.name,
        aliases: aliases,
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
    let info = _enum_variant_info(ev);
    let s = value.text;
    let matched = if (info.aliases.is_empty()) {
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
    let target_name = ev.as_type().to_string();
    match (value.kind) {
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null(target_name);
        },
        _ => {},
    };
    if (!_jsonish_is_complete(value)) {
        return null;
    }
    let info = _enum_variant_info(ev).readonly();
    let cands = [
        _StringCandidate {
            name: info.name,
            values: _variant_candidates(info),
        },
    ];
    let m = _match_string(ctx, target_name, value, cands, true);
    let c = _coerced_plain(ev.variant_value(), _ValKind.Enum, false);
    c.score = m.score;
    c
}

// ─── Classes ─────────────────────────────────────────────────────────────────

function _field_exact_matches(f: ReadOnly<_FieldInfo>, key: string) -> bool throws never {
    if (f.aliases.is_empty()) {
        f.name == key
    } else {
        f.aliases.includes(key)
    }
}

function _field_fuzzy_matches(f: ReadOnly<_FieldInfo>, key: string) -> bool throws never {
    if (f.aliases.is_empty()) {
        _matches_string_to_string(key, f.name)
    } else {
        for (let ai = 0; ai < f.aliases.length(); ai += 1) {
            if (_matches_string_to_string(key, f.aliases[ai])) {
                return true;
            }
        }
        false
    }
}

function _instantiate_class_with_skipped(
    info: ReadOnly<_ClassInfo>,
    mut field_values: map<string, unknown>,
) -> unknown throws never {
    for (let sfi = 0; sfi < info.skipped_fields.length(); sfi += 1) {
        let sf = info.skipped_fields[sfi];
        if (!field_values.has(sf.name)) {
            let empty: _DefaultBox = _empty_value(sf.ty) else {
                baml.sys.panic(
                    `the \`@sap.Skip\` field \`${info.name}.${sf.name}\` has type ${sf.ty.to_string()}, which has no default value for schema-aligned parsing to fill in`,
                );
            };
            let _ = field_values.set(sf.name, move empty.value);
        }
    }
    let type C = info.ty;
    reflect.Class.instantiate<C>(field_values) catch (e) {
        reflect.errors.InvalidArgument => {
            baml.sys.panic(
                `internal SAP error: class instantiation failed for ${info.name}: ${e.message}`,
            )
        },
    }
}

function _try_cast_class(
    ctx: _ParsingContext,
    cls: reflect.Class,
    value: _JsonishValue,
) -> _Coerced? throws never {
    let ty = cls.as_type();
    let info: ReadOnly<_ClassInfo> = ctx.model.classes.get(ty) else {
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
    let nested_ctx = ctx.visit(ty, value.id, false);

    // Map keys to item indices (last key wins if duplicate, matching Rust HashMap::collect).
    let obj_map: map<string, int> = {};
    let i = 0;
    while (i < value.keys.length() && i < value.items.length()) {
        let _ = obj_map.set(value.keys[i], i);
        i += 1;
    }

    let field_values: map<string, unknown> = {};
    let total_score = 0;
    let single_field_is_string = false;

    for (let fi = 0; fi < info.fields.length(); fi += 1) {
        let f = info.fields[fi];
        let matched_key: string? = null;
        for (let k in obj_map.keys()) {
            if (_field_exact_matches(f, k)) {
                matched_key = k;
                break;
            }
        }
        let mk: string = matched_key else {
            return null;
        };
        let val_idx: int = obj_map.delete(mk) else {
            return null;
        };
        if (f.stream_done && !_jsonish_is_complete(value.items[val_idx])) {
            return null;
        }
        let cast_val: _Coerced = _try_cast_ty(nested_ctx, f.ty, value.items[val_idx]) else {
            return null;
        };
        total_score += cast_val.score;
        if (info.fields.length() == 1) {
            single_field_is_string = match (cast_val.kind) {
                _ValKind.String => true,
                _ => false,
            };
        }
        let _ = field_values.set(f.name, move cast_val.value);
    }
    if (obj_map.length() > 0) {
        return null;
    }
    let inst = _instantiate_class_with_skipped(info, mut field_values);
    let c = _coerced_plain(move inst, _ValKind.Class, true);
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

function _coerce_class(ctx: _ParsingContext, cls: reflect.Class, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    let ty = cls.as_type();
    let info: ReadOnly<_ClassInfo> = ctx.model.classes.get(ty) else {
        throw ctx.error(`Failed to resolve type ${cls.name()}`);
    };
    if let media: _MediaKind = info.media {
        let msg = match (media) {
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
    let nested_ctx = ctx.visit(ty, value.id, true);

    match (value.kind) {
        _JsonishKind.Object => {
            if (!value.complete && info.stream_done) {
                return null;
            }
            let is_incomplete = !value.complete;
            let extra_key_count = 0;
            let entries: map<string, _FieldEntry> = {};

            let i = 0;
            while (i < value.keys.length() && i < value.items.length()) {
                let raw_key = value.keys[i];
                let matched_field: ReadOnly<_FieldInfo>? = null;
                for (let fi = 0; fi < info.fields.length(); fi += 1) {
                    let f = info.fields[fi];
                    if (_field_fuzzy_matches(f, raw_key)) {
                        matched_field = f;
                        break;
                    }
                }
                let f: ReadOnly<_FieldInfo> = matched_field else {
                    extra_key_count += 1;
                    i += 1;
                    continue;
                };
                if (!entries.has(f.name)) {
                    let entry: _FieldEntry = if (
                        f.stream_done && !_jsonish_is_complete(value.items[i])
                    ) {
                        _FieldHeld {}
                    } else {
                        let scope = nested_ctx.enter_scope(_ScopeStep {
                            kind: _ScopeKind.Field,
                            name: f.name,
                            key: raw_key,
                            index: 0,
                            has_field: false,
                        });
                        match (
                            _coerce_ty(scope, f.ty, value.items[i]) catch (e) {
                                _ParsingError => {
                                    let _ = entries.set(f.name, _FieldFailed { err: e });
                                    i += 1;
                                    continue;
                                },
                            }
                        ) {
                            let c: _Coerced => _FieldParsed { val: c },
                            null => _FieldHeld {},
                        }
                    };
                    let _ = entries.set(f.name, move entry);
                }
                i += 1;
            }

            let base_score = 0;
            if (entries.length() == 0 && extra_key_count > 0 && info.fields.length() == 1) {
                let only = info.fields[0];
                let scope = nested_ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Implied,
                    name: only.name,
                    key: "",
                    index: 0,
                    has_field: true,
                });
                if let parsed_val: _Coerced = _coerce_ty(scope, only.ty, value) catch (_) {
                    _ParsingError => null,
                } {
                    parsed_val.score += 2; // ImpliedKey
                    let _ = entries.set(only.name, _FieldParsed { val: parsed_val });
                } else {
                    base_score += extra_key_count; // ExtraKey
                }
            } else {
                base_score += extra_key_count; // ExtraKey
            }

            _class_from_entries(nested_ctx, info, is_incomplete, mut entries, base_score)
        },
        _JsonishKind.Array => {
            let candidates: _TryResult[] = [];
            if (info.fields.length() == 1) {
                let only = info.fields[0];
                let scope = nested_ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Implied,
                    name: only.name,
                    key: "",
                    index: 0,
                    has_field: true,
                });
                if let parsed_val: _Coerced = _coerce_ty(scope, only.ty, value) catch (_) {
                    _ParsingError => null,
                } {
                    let parsed_score = parsed_val.score;
                    let is_single_str = match (parsed_val.kind) {
                        _ValKind.String => true,
                        _ => false,
                    };
                    let fv: map<string, unknown> = {};
                    let _ = fv.set(only.name, move parsed_val.value);
                    let inst = _instantiate_class_with_skipped(info, mut fv);
                    let cls_c = _coerced_plain(move inst, _ValKind.Class, true);
                    cls_c.score = parsed_score + 2; // ImpliedKey
                    cls_c.has_incomplete = !value.complete;
                    cls_c.is_single_string_class = is_single_str;
                    candidates.push(_TryOk { val: cls_c });
                }
            }
            if let s: _Coerced = _coerce_array_to_singular(
                nested_ctx,
                ty,
                value.items,
                (item: _JsonishValue) -> _Coerced? throws _ParsingError {
                    _coerce_class(nested_ctx, cls, item)
                },
            ) catch (e) {
                _ParsingError => {
                    candidates.push(_TryErr { err: e });
                    null
                },
            } {
                candidates.push(_TryOk { val: s });
            }
            if (candidates.is_empty()) {
                throw nested_ctx.error_unexpected_type(info.name, _jsonish_debug(value));
            }
            _pick_best(nested_ctx, ty, false, move candidates) catch (e) {
                _ParsingError => {
                    let outer = nested_ctx.error_unexpected_type(info.name, _jsonish_debug(value));
                    outer.causes.push(move e);
                    throw outer;
                },
            }
        },
        _ => {
            if (info.fields.length() == 1) {
                let only = info.fields[0];
                let scope = nested_ctx.enter_scope(_ScopeStep {
                    kind: _ScopeKind.Implied,
                    name: only.name,
                    key: "",
                    index: 0,
                    has_field: true,
                });
                let field_val: _Coerced = _coerce_ty(scope, only.ty, value) else {
                    throw nested_ctx.error_unexpected_type(info.name, _jsonish_debug(value));
                };
                let field_score = field_val.score;
                let is_single_str = match (field_val.kind) {
                    _ValKind.String => true,
                    _ => false,
                };
                let fv: map<string, unknown> = {};
                let _ = fv.set(only.name, move field_val.value);
                let inst = _instantiate_class_with_skipped(info, mut fv);
                let cls_c = _coerced_plain(move inst, _ValKind.Class, true);
                cls_c.score = field_score + 2; // ImpliedKey
                cls_c.has_incomplete = !_jsonish_is_complete(value);
                cls_c.is_single_string_class = is_single_str;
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

function _class_from_entries(
    ctx: _ParsingContext,
    info: ReadOnly<_ClassInfo>,
    is_incomplete: bool,
    mut entries: map<string, _FieldEntry>,
    base_score: int,
) -> _Coerced? throws _ParsingError {
    let field_values: map<string, unknown> = {};
    let total_score = base_score;
    let err_missing: string[] = [];
    let err_unparsed_names: string[] = [];
    let err_unparsed_errs: _ParsingError[] = [];
    let single_field_is_string = false;

    for (let fi = 0; fi < info.fields.length(); fi += 1) {
        let f = info.fields[fi];
        match (entries.delete(f.name)) {
            let p: _FieldParsed => {
                total_score += p.val.score;
                if (info.fields.length() == 1) {
                    single_field_is_string = match (p.val.kind) {
                        _ValKind.String => true,
                        _ => false,
                    };
                }
                let _ = field_values.set(f.name, move p.val.value);
            },
            let fail: _FieldFailed => {
                err_unparsed_names.push(f.name);
                err_unparsed_errs.push(move fail.err);
            },
            let _: _FieldHeld => {
                if (f.must_exist) {
                    return null;
                }
                let def: _DefaultBox = _partial_default(ctx.model, f.ty) else {
                    return null;
                };
                let _ = field_values.set(f.name, move def.value);
            },
            null => {
                if (is_incomplete) {
                    if (f.must_exist) {
                        return null;
                    }
                    let def: _DefaultBox = _partial_default(ctx.model, f.ty) else {
                        return null;
                    };
                    let _ = field_values.set(f.name, move def.value);
                } else {
                    let def: _DefaultBox = _missing_default(ctx.model, f.ty) else {
                        err_missing.push(f.name);
                        continue;
                    };
                    if (_is_optional_type(f.ty)) {
                        total_score += 1; // OptionalDefaultFromNoValue
                    } else {
                        total_score += 100; // DefaultFromNoValue
                    }
                    let _ = field_values.set(f.name, move def.value);
                }
            },
        }
    }

    if (!err_missing.is_empty() || !err_unparsed_names.is_empty()) {
        let causes: _ParsingError[] = [];
        for (let m in err_missing) {
            causes.push(ctx.error(`Missing required field: ${m}`));
        }
        let j = 0;
        for (let e in err_unparsed_errs) {
            let k = err_unparsed_names[j];
            let formatted = e.format_error();
            causes.push(
                ctx.error_with_causes(`Failed to parse field ${k}: ${formatted}`, [e]),
            );
            j += 1;
        }
        throw ctx.error_with_causes(
            `Failed while parsing required fields: missing=${err_missing.length()}, unparsed=${err_unparsed_names.length()}`,
            move causes,
        );
    }

    let inst = _instantiate_class_with_skipped(info, mut field_values);
    let c = _coerced_plain(move inst, _ValKind.Class, true);
    c.score = total_score;
    c.has_incomplete = is_incomplete;
    c.is_single_string_class = single_field_is_string;
    c
}

// ─── Unions & Specificity ────────────────────────────────────────────────────

class _TryOk {
    val: _Coerced,
}

class _TryDeferred {}

class _TryErr {
    err: _ParsingError,
}

type _TryResult = _TryOk | _TryDeferred | _TryErr;

function _member_order(hint: int?, indices: int[]) -> int[] throws never {
    if let h: int = hint {
        if (indices.includes(h)) {
            let out: int[] = [h];
            for (let idx in indices) {
                if (idx != h) {
                    out.push(idx);
                }
            }
            return out;
        }
    }
    indices.clone()
}

function _is_strictly_more_specific(
    model: ReadOnly<_ParseModel>,
    a: reflect.Type,
    b: reflect.Type,
) -> bool throws never {
    let assumed_a: reflect.Type[] = [];
    let assumed_b: reflect.Type[] = [];
    let a_le_b = _at_least_as_specific(model, a, b, mut assumed_a, mut assumed_b);
    if (!a_le_b) {
        return false;
    }
    let assumed_a2: reflect.Type[] = [];
    let assumed_b2: reflect.Type[] = [];
    !_at_least_as_specific(model, b, a, mut assumed_a2, mut assumed_b2)
}

function _at_least_as_specific(
    model: ReadOnly<_ParseModel>,
    a: reflect.Type,
    b: reflect.Type,
    mut assumed_a: reflect.Type[],
    mut assumed_b: reflect.Type[],
) -> bool throws never {
    let ra = _unwrap_alias(a);
    let rb = _unwrap_alias(b);
    let a_is_union = ra.as_union() != null;
    let b_is_union = rb.as_union() != null;
    if (!a_is_union && !b_is_union) {
        return _member_at_least_as_specific(model, ra, rb, mut assumed_a, mut assumed_b);
    }
    let a_members: reflect.Type[] = [];
    _flatten_union_members(ra, mut a_members);
    let b_members: reflect.Type[] = [];
    _flatten_union_members(rb, mut b_members);
    for (let x in a_members) {
        let found = false;
        for (let y in b_members) {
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
    for (let y in b_members) {
        let found = false;
        for (let x in a_members) {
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
    model: ReadOnly<_ParseModel>,
    a: reflect.Type,
    b: reflect.Type,
    mut assumed_a: reflect.Type[],
    mut assumed_b: reflect.Type[],
) -> bool throws never {
    let i = 0;
    while (i < assumed_a.length()) {
        if (assumed_a[i] == a && assumed_b[i] == b) {
            return true;
        }
        i += 1;
    }
    let track = a.as_class() != null
        || a.as_array() != null
        || a.as_tuple() != null
        || a.as_map() != null
        || model.shapes.has(a);
    if (track) {
        assumed_a.push(a);
        assumed_b.push(b);
    }
    let result = _member_spec_body(model, a, b, mut assumed_a, mut assumed_b);
    if (track) {
        let _ = assumed_a.pop();
        let _ = assumed_b.pop();
    }
    result
}

function _member_spec_body(
    model: ReadOnly<_ParseModel>,
    a: reflect.Type,
    b: reflect.Type,
    mut assumed_a: reflect.Type[],
    mut assumed_b: reflect.Type[],
) -> bool throws never {
    if (a.as_union() != null || b.as_union() != null) {
        return _at_least_as_specific(model, a, b, mut assumed_a, mut assumed_b);
    }
    if let sa: reflect.Type = model.shapes.get(a) {
        if let sb: reflect.Type = model.shapes.get(b) {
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
        let la: reflect.Literal => {
            match (b.kind()) {
                let pb: reflect.Primitive => {
                    match (la.value()) {
                        let _: int => match (pb.kind()) {
                            reflect.primitive.Kind.Int => true,
                            _ => false,
                        },
                        let _: bigint => match (pb.kind()) {
                            reflect.primitive.Kind.Bigint => true,
                            _ => false,
                        },
                        let _: float => match (pb.kind()) {
                            reflect.primitive.Kind.Float => true,
                            _ => false,
                        },
                        let _: string => match (pb.kind()) {
                            reflect.primitive.Kind.String => true,
                            _ => false,
                        },
                        let _: bool => match (pb.kind()) {
                            reflect.primitive.Kind.Bool => true,
                            _ => false,
                        },
                    }
                },
                _ => false,
            }
        },
        let eva: reflect.EnumVariant => {
            match (b.kind()) {
                let eb: reflect.Enum => eva.enum_type().as_type() == eb.as_type(),
                _ => false,
            }
        },
        let aa: reflect.Array => {
            match (b.kind()) {
                let ab: reflect.Array => _at_least_as_specific(
                    model,
                    aa.element_type(),
                    ab.element_type(),
                    mut assumed_a,
                    mut assumed_b,
                ),
                _ => false,
            }
        },
        let ta: reflect.Tuple => {
            match (b.kind()) {
                let tb: reflect.Tuple => {
                    let ea = ta.element_types();
                    let eb = tb.element_types();
                    if (ea.length() != eb.length()) {
                        return false;
                    }
                    let i = 0;
                    while (i < ea.length()) {
                        if (!_at_least_as_specific(model, ea[i], eb[i], mut assumed_a, mut assumed_b)) {
                            return false;
                        }
                        i += 1;
                    }
                    true
                },
                _ => false,
            }
        },
        let ma: reflect.Map => {
            match (b.kind()) {
                let mb: reflect.Map => {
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
        let _: reflect.Class => {
            match (b.kind()) {
                let _: reflect.Class => {
                    let ia: ReadOnly<_ClassInfo> = model.classes.get(a) else {
                        return false;
                    };
                    let ib: ReadOnly<_ClassInfo> = model.classes.get(b) else {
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
                    for (let xi = 0; xi < ia.fields.length(); xi += 1) {
                        let xf = ia.fields[xi];
                        let matched = false;
                        for (let yi = 0; yi < ib.fields.length(); yi += 1) {
                            let yf = ib.fields[yi];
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
    model: ReadOnly<_ParseModel>,
    members: reflect.Type[],
    order: int[],
    try_member: (int) -> _TryResult throws never,
) -> _SelectOutcome throws never {
    let results: _TryResult?[] = baml.Array.filled(members.length(), null);
    let first_perfect: int? = null;
    for (let i in order) {
        let res = try_member(i);
        let is_perfect = match (res) {
            let ok: _TryOk => ok.val.score == 0,
            _ => false,
        };
        results[i] = res;
        if (is_perfect) {
            first_perfect = i;
            break;
        }
    }

    let first: int = first_perfect else {
        let tried: _TryResult[] = [];
        for (let opt in results) {
            if (opt is _TryResult) {
                tried.push(move opt);
            }
        }
        return _SelectOutcome {
            winner: null,
            tried: tried,
        };
    };

    let may_be_beaten = match (results[first]) {
        let ok: _TryOk => _defers_to_perfect_tuple(ok.val),
        _ => false,
    };
    if (!may_be_beaten) {
        for (let j in order) {
            if (j != first && _is_strictly_more_specific(model, members[j], members[first])) {
                may_be_beaten = true;
                break;
            }
        }
    }
    if (may_be_beaten) {
        for (let i in order) {
            if (results[i] == null) {
                results[i] = try_member(i);
            }
        }
    }

    let contender_indices: int[] = [];
    let has_array_tuple = false;
    for (let i in order) {
        match (results[i]) {
            let ok: _TryOk => {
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
        let f_idx: int[] = [];
        for (let idx in contender_indices) {
            match (results[idx]) {
                let ok: _TryOk => {
                    if (_is_array_tuple(ok.val)) {
                        f_idx.push(idx);
                    }
                },
                _ => {},
            }
        }
        contender_indices = f_idx;
    }

    let winner_pos = 0;
    let c = 0;
    while (c < contender_indices.length()) {
        let beats_all = true;
        let k = 0;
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
    let winner_result_idx = contender_indices[winner_pos];
    let winner: _Coerced? = match (results.remove_at(winner_result_idx)) {
        let ok: _TryOk => ok.val,
        _ => null,
    };
    _SelectOutcome {
        winner: winner,
        tried: [],
    }
}

function _union_parsable_members(model: ReadOnly<_ParseModel>, u: reflect.Union) -> reflect.Type[]
    throws never
{
    let flat: reflect.Type[] = [];
    _flatten_union_members(u.as_type(), mut flat);
    let out: reflect.Type[] = [];
    for (let mem in flat) {
        if (_status_is_json(_model_status(model, mem))) {
            out.push(mem);
        }
    }
    out
}

function _try_cast_union(ctx: _ParsingContext, u: reflect.Union, value: _JsonishValue) -> _Coerced?
    throws never
{
    let members = _union_parsable_members(ctx.model, u);
    if (members.is_empty()) {
        return null;
    }
    let incomplete = !_jsonish_is_complete(value);
    let is_opt = false;
    for (let m in members) {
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

    let non_null: int[] = [];
    let idx = 0;
    while (idx < members.length()) {
        if (!_is_null_type(_unwrap_alias(members[idx]))) {
            non_null.push(idx);
        }
        idx += 1;
    }
    let order = _member_order(ctx.union_variant_hint, non_null);
    let outcome = _select_member(
        ctx.model,
        members,
        order,
        (i: int) -> _TryResult throws never {
            match (_try_cast_ty(ctx, members[i], value)) {
                let c: _Coerced => {
                    c.has_union_match = true;
                    c.union_match_index = i;
                    _TryOk { val: c }
                },
                null => _TryDeferred {},
            }
        },
    );
    let winner = outcome.winner;
    if (winner is _Coerced) {
        if (incomplete) {
            winner.has_incomplete = true;
        }
        return winner;
    }
    let ok_list: _TryResult[] = [];
    for (let r in outcome.tried) {
        if (r is _TryOk) {
            ok_list.push(move r);
        }
    }
    if (ok_list.is_empty()) {
        return null;
    }
    if (ok_list.length() == 1) {
        match (ok_list.pop()) {
            let ok: _TryOk => {
                if (incomplete) {
                    ok.val.has_incomplete = true;
                }
                return ok.val;
            },
            _ => {
                return null;
            },
        }
    }
    if let b: _Coerced = _pick_best(ctx, u.as_type(), true, move ok_list) catch (_) {
        _ParsingError => null,
    } {
        if (incomplete) {
            b.has_incomplete = true;
        }
        return b;
    }
    null
}

function _coerce_union(ctx: _ParsingContext, u: reflect.Union, value: _JsonishValue) -> _Coerced?
    throws _ParsingError
{
    let members = _union_parsable_members(ctx.model, u);
    if (members.is_empty()) {
        throw ctx.error_uninhabited();
    }
    let incomplete = !_jsonish_is_complete(value);
    let all_idx: int[] = [];
    let i = 0;
    while (i < members.length()) {
        all_idx.push(i);
        i += 1;
    }
    let order = _member_order(ctx.union_variant_hint, all_idx);
    let outcome = _select_member(
        ctx.model,
        members,
        order,
        (idx: int) -> _TryResult throws never {
            match (
                _coerce_ty(ctx, members[idx], value) catch (e) {
                    _ParsingError => {
                        return _TryErr { err: e };
                    },
                }
            ) {
                null => _TryDeferred {},
                let c: _Coerced => {
                    if (c.score == 0) {
                        c.has_union_match = true;
                        c.union_match_index = idx;
                    }
                    _TryOk { val: c }
                },
            }
        },
    );
    let winner = outcome.winner;
    if (winner is _Coerced) {
        if (incomplete) {
            winner.has_incomplete = true;
        }
        return winner;
    }
    if let b: _Coerced = _pick_best(ctx, u.as_type(), true, move outcome.tried) {
        if (incomplete) {
            b.has_incomplete = true;
        }
        return b;
    }
    null
}

// ─── Array-to-Singular & `pick_best` ─────────────────────────────────────────

function _coerce_array_to_singular(
    ctx: _ParsingContext,
    target_ty: reflect.Type,
    items: _JsonishValue[],
    coercion: (_JsonishValue) -> _Coerced? throws _ParsingError,
) -> _Coerced? throws _ParsingError {
    let parsed: _TryResult[] = [];
    for (let item in items) {
        match (
            coercion(item) catch (e) {
                _ParsingError => {
                    parsed.push(_TryErr { err: e });
                    continue;
                },
            }
        ) {
            null => {
                parsed.push(_TryDeferred {});
            },
            let c: _Coerced => {
                parsed.push(_TryOk { val: c });
            },
        }
    }
    let best: _Coerced = _pick_best(ctx, target_ty, false, move parsed) else {
        return null;
    };
    best.score += 1; // FirstMatch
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
        let both_array = match (a.kind) {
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

    let both_class = match (a.kind) {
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

    let a_default = a.is_empty_array && a.is_single_to_array;
    let b_default = b.is_empty_array && b.is_single_to_array;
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
    move results: _TryResult[],
) -> _Coerced? throws _ParsingError {
    let saw_deferred = false;
    let filtered_count = 0;
    let valid_indices: int[] = [];
    let valid_vals: _Coerced[] = [];
    let errors: _ParsingError[] = [];

    for (let r in results) {
        if (r is _TryDeferred) {
            saw_deferred = true;
        } else if (r is _TryOk) {
            valid_indices.push(filtered_count);
            valid_vals.push(move r.val);
            filtered_count += 1;
        } else if (r is _TryErr) {
            errors.push(move r.err);
            filtered_count += 1;
        }
    }

    if (saw_deferred && valid_vals.is_empty()) {
        return null;
    }
    if (filtered_count == 0) {
        throw ctx.error_unexpected_empty_array(_target_display_name(target_ty));
    }
    if (filtered_count == 1) {
        if let v: _Coerced = valid_vals.pop() {
            return v;
        }
        if let e: _ParsingError = errors.pop() {
            throw e;
        }
        baml.sys.panic("internal SAP error: empty single candidate");
    }

    if (valid_vals.is_empty()) {
        throw ctx.error_with_causes(
            `Failed to find any ${_target_display_name(target_ty)} in ${filtered_count} items`,
            move errors,
        );
    }

    let best_pos = 0;
    let i = 1;
    while (i < valid_vals.length()) {
        let ord = _compare_candidates(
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

    let best: _Coerced = valid_vals.remove_at(best_pos) else {
        baml.sys.panic("internal SAP error: invalid best candidate index");
    };
    let best_idx = valid_indices[best_pos];
    if (!best.has_union_match && !best.has_first_match) {
        if (is_union_target) {
            best.has_union_match = true;
            best.union_match_index = best_idx;
        } else {
            best.score += 1; // FirstMatch
            best.has_first_match = true;
            best.has_json_to_string_or_first_match = true;
        }
    }
    best
}
