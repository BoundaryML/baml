// Pure-BAML output-format schema builder, renderer, and media reachability
// analysis backing `ai.OutputFormat._render`, `ai.internal.build_output_format`,
// `ai.internal.render_output_format`, and `ai.internal.reaches_media`.

// ============================================================================
// Shared reflection & metadata helpers
// ============================================================================

enum _MediaKind {
    Image,
    Audio,
    Video,
    Pdf,
    Generic,
}

function _of_media_kind_str(kind: _MediaKind) -> string throws never {
    match (kind) {
        _MediaKind.Image => "image",
        _MediaKind.Audio => "audio",
        _MediaKind.Video => "video",
        _MediaKind.Pdf => "pdf",
        _MediaKind.Generic => "media",
    }
}

function _of_media_kind(ty: reflect.Type) -> _MediaKind? throws never {
    match (ty.kind()) {
        let _: reflect.Class => {
            if (ty == reflect.Type.of<baml.media.Image>()) {
                return _MediaKind.Image;
            }
            if (ty == reflect.Type.of<baml.media.Audio>()) {
                return _MediaKind.Audio;
            }
            if (ty == reflect.Type.of<baml.media.Video>()) {
                return _MediaKind.Video;
            }
            if (ty == reflect.Type.of<baml.media.Pdf>()) {
                return _MediaKind.Pdf;
            }
            if (ty.implements(reflect.Type.of<baml.media.Media>())) {
                return _MediaKind.Generic;
            }
            null
        },
        _ => null,
    }
}

function _of_is_json_alias(alias: reflect.TypeAlias) -> bool throws never {
    if let json_alias: reflect.TypeAlias = reflect.Type.of<baml.json.json>().as_type_alias() {
        return alias.same_declaration(json_alias);
    }
    alias.name() == "baml.json.json"
}

function _of_llm_shape(ty: reflect.Type) -> reflect.Type? throws never {
    match (ty.kind()) {
        let _: reflect.Class => {
            if (_of_media_kind(ty) != null) {
                return null;
            }
            ty.associated_type(
                reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
                "Shape",
            )
        },
        let _: reflect.Enum => {
            ty.associated_type(
                reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
                "Shape",
            )
        },
        _ => null,
    }
}

function _of_llm_shape_hint(ty: reflect.Type) -> string? throws never {
    let raw: string? = match (ty.kind()) {
        let cls: reflect.Class => match (cls.tag<sap.Description>()) {
            let d: sap.Description => d.text,
            null => null,
        },
        let enm: reflect.Enum => match (enm.tag<sap.Description>()) {
            let d: sap.Description => d.text,
            null => null,
        },
        _ => null,
    };
    if let text: string = raw {
        let trimmed = text.trim();
        if (!trimmed.is_empty()) {
            return trimmed;
        }
    }
    null
}

function _of_flatten_union_members(ty: reflect.Type) -> reflect.Type[] throws never {
    let out: reflect.Type[] = [];
    _of_collect_union_members(ty, mut out);
    out
}

function _of_collect_union_members(ty: reflect.Type, mut out: reflect.Type[]) -> void throws never {
    match (ty.kind()) {
        let u: reflect.Union => {
            for (let m in u.member_types()) {
                _of_collect_union_members(m, mut out);
            }
        },
        _ => {
            out.push(ty);
        },
    }
}

function _of_is_null_ty(ty: reflect.Type) -> bool throws never {
    match (ty.kind()) {
        let p: reflect.Primitive => p.kind() == reflect.primitive.Kind.Null,
        _ => false,
    }
}

function _of_alias_list_has(aliases: reflect.TypeAlias[], target: reflect.TypeAlias) -> bool
    throws never
{
    for (let existing in aliases) {
        if (existing.same_declaration(target)) {
            return true;
        }
    }
    false
}

function _of_class_instantiation_key(ty: reflect.Type) -> string throws never {
    match (ty.kind()) {
        let cls: reflect.Class => {
            let base = cls.declaration_name();
            let args = cls.type_args();
            if (args.is_empty()) {
                base
            } else {
                let parts: string[] = [];
                for (let arg in args) {
                    parts.push(arg.to_string());
                }
                base + "<" + parts.join(", ") + ">"
            }
        },
        let iface: reflect.Interface => {
            let base = iface.declaration_name();
            let args = iface.type_args();
            if (args.is_empty()) {
                base
            } else {
                let parts: string[] = [];
                for (let arg in args) {
                    parts.push(arg.to_string());
                }
                base + "<" + parts.join(", ") + ">"
            }
        },
        _ => ty.to_string(),
    }
}

function _of_class_alias(cls: reflect.Class) -> string? throws never {
    match (cls.tag<sap.Alias>()) {
        let a: sap.Alias => a.name,
        null => null,
    }
}

function _of_class_description(cls: reflect.Class) -> string? throws never {
    match (cls.tag<sap.Description>()) {
        let d: sap.Description => d.text,
        null => null,
    }
}

function _of_field_alias(field: reflect.class.Field) -> string? throws never {
    match (field.tag<sap.Alias>()) {
        let a: sap.Alias => a.name,
        null => null,
    }
}

function _of_field_description(field: reflect.class.Field) -> string? throws never {
    match (field.tag<sap.Description>()) {
        let d: sap.Description => d.text,
        null => null,
    }
}

function _of_enum_alias(enm: reflect.Enum) -> string? throws never {
    match (enm.tag<sap.Alias>()) {
        let a: sap.Alias => a.name,
        null => null,
    }
}

function _of_enum_description(enm: reflect.Enum) -> string? throws never {
    match (enm.tag<sap.Description>()) {
        let d: sap.Description => d.text,
        null => null,
    }
}

function _of_variant_alias(v: reflect.enum.Value) -> string? throws never {
    match (v.tag<sap.Alias>()) {
        let a: sap.Alias => a.name,
        null => null,
    }
}

function _of_variant_description(v: reflect.enum.Value) -> string? throws never {
    match (v.tag<sap.Description>()) {
        let d: sap.Description => d.text,
        null => null,
    }
}

function _of_has_docs(docs: string?) -> bool throws never {
    if let text: string = docs {
        !text.trim().is_empty()
    } else {
        false
    }
}

function _of_rendered_enum_variant_description(description: string?, docstring: string?) -> string?
    throws never
{
    let parts: string[] = [];
    if let d: string = description {
        let trimmed = d.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if let d: string = docstring {
        let trimmed = d.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if (parts.is_empty()) {
        null
    } else {
        parts.join(" ")
    }
}

// ============================================================================
// JSON inhabitance analysis (aliased naming, shared by render & reaches_media)
// ============================================================================

enum _JsonStatus {
    Json,
    NoJson,
    Empty,
}

enum _JsonReader {
    Schema,
    Render,
}

class _JsonDefClass {
    fields: reflect.Type[],
    has_unfillable: bool,
}

class _JsonDefRuntimeOwned {}

class _JsonDefAlias {
    target: reflect.Type,
}

class _JsonDefShaped {
    target: reflect.Type,
}

type _JsonDefBody = _JsonDefClass | _JsonDefRuntimeOwned | _JsonDefAlias | _JsonDefShaped;

class _JsonAliasEntry {
    alias: reflect.TypeAlias,
    index: int,
}

class _JsonVariantInfo {
    name: string,
    skip: bool,
}

class _JsonNodeLeaf {}

class _JsonNodeNoJson {}

class _JsonNodeNever {}

class _JsonNodeUnion {
    members: reflect.Type[],
}

class _JsonNodeContainer {
    inner: reflect.Type,
}

class _JsonNodeProduct {
    elements: reflect.Type[],
}

class _JsonNodeDef {
    index: int,
}

type _JsonNode = _JsonNodeLeaf
    | _JsonNodeNoJson
    | _JsonNodeNever
    | _JsonNodeUnion
    | _JsonNodeContainer
    | _JsonNodeProduct
    | _JsonNodeDef;

// Distinct shaped types one walk follows before refusing, matching the
// historic `MAX_SHAPED_TYPES` bound in `ParseReach`.
const _OF_MAX_SHAPED_TYPES = 1024;

class _JsonInhabitance {
    reader: _JsonReader,
    bodies: _JsonDefBody[],
    status_table: _JsonStatus[],
    inhabited_table: bool[],
    class_index: map<reflect.Type, int>,
    enum_index: map<reflect.Type, int>,
    alias_entries: _JsonAliasEntry[],
    variants: map<reflect.Type, _JsonVariantInfo[]>,
    opaque: map<reflect.Type, _JsonStatus>,
    shaped_count: int,

    function _find_alias_index(self, alias: reflect.TypeAlias) -> int? throws never {
        for (let entry in self.alias_entries) {
            if (entry.alias.same_declaration(alias)) {
                return entry.index;
            }
        }
        null
    }

    function _insert(mut self, move body: _JsonDefBody) -> int throws never {
        let at = self.bodies.length();
        self.bodies.push(move body);
        self.status_table.push(_JsonStatus.Json);
        self.inhabited_table.push(true);
        at
    }

    function _node(self, ty: reflect.Type) -> _JsonNode throws never {
        match (ty.kind()) {
            let p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => _JsonNodeLeaf {},
                reflect.primitive.Kind.Never => _JsonNodeNever {},
                reflect.primitive.Kind.Uint8Array
                | reflect.primitive.Kind.Type
                | reflect.primitive.Kind.Resource
                | reflect.primitive.Kind.PromptAst
                | reflect.primitive.Kind.Future => _JsonNodeNoJson {},
                reflect.primitive.Kind.Unknown => match (self.opaque.get(ty)) {
                    _JsonStatus.NoJson => _JsonNodeNoJson {},
                    _JsonStatus.Empty => _JsonNodeNever {},
                    _ => _JsonNodeLeaf {},
                },
            },
            let _: reflect.Literal => _JsonNodeLeaf {},
            let _: reflect.Enum => {
                if let at: int = self.enum_index.get(ty) {
                    return _JsonNodeDef { index: at };
                }
                if let vs: _JsonVariantInfo[] = self.variants.get(ty) {
                    if (vs.is_empty()) {
                        return _JsonNodeNever {};
                    }
                    let any_shown = false;
                    for (let v in vs) {
                        if (!v.skip) {
                            any_shown = true;
                            break;
                        }
                    }
                    if (!any_shown) {
                        return _JsonNodeNoJson {};
                    }
                }
                _JsonNodeLeaf {}
            },
            let ev: reflect.EnumVariant => {
                let enum_ty = ev.enum_type().as_type();
                if let vs: _JsonVariantInfo[] = self.variants.get(enum_ty) {
                    let vname = ev.name();
                    let shown = false;
                    for (let v in vs) {
                        if (v.name == vname && !v.skip) {
                            shown = true;
                            break;
                        }
                    }
                    if (shown) {
                        _JsonNodeLeaf {}
                    } else {
                        _JsonNodeNoJson {}
                    }
                } else {
                    _JsonNodeLeaf {}
                }
            },
            let _: reflect.Function => _JsonNodeNoJson {},
            let _: reflect.Interface
                | let _: reflect.GenericInterface | let _: reflect.GenericClass => {
                match (self.opaque.get(ty)) {
                    _JsonStatus.NoJson => _JsonNodeNoJson {},
                    _JsonStatus.Empty => _JsonNodeNever {},
                    _ => _JsonNodeLeaf {},
                }
            },
            let _: reflect.Union => _JsonNodeUnion {
                members: _of_flatten_union_members(ty),
            },
            let arr: reflect.Array => _JsonNodeContainer {
                inner: arr.element_type(),
            },
            let m: reflect.Map => _JsonNodeContainer {
                inner: m.value_type(),
            },
            let tup: reflect.Tuple => _JsonNodeProduct {
                elements: tup.element_types(),
            },
            let _: reflect.Class => {
                if let st: _JsonStatus = self.opaque.get(ty) {
                    return match (st) {
                        _JsonStatus.NoJson => _JsonNodeNoJson {},
                        _JsonStatus.Empty => _JsonNodeNever {},
                        _JsonStatus.Json => _JsonNodeLeaf {},
                    };
                }
                if let at: int = self.class_index.get(ty) {
                    return _JsonNodeDef { index: at };
                }
                _JsonNodeLeaf {}
            },
            let alias: reflect.TypeAlias => {
                if let at: int = self._find_alias_index(alias) {
                    return _JsonNodeDef { index: at };
                }
                _JsonNodeLeaf {}
            },
        }
    }

    function inhabited(self, ty: reflect.Type) -> bool throws never {
        match (self._node(ty)) {
            let _: _JsonNodeLeaf | let _: _JsonNodeNoJson | let _: _JsonNodeContainer => true,
            let _: _JsonNodeNever => false,
            let u: _JsonNodeUnion => {
                for (let m in u.members) {
                    if (self.inhabited(m)) {
                        return true;
                    }
                }
                false
            },
            let p: _JsonNodeProduct => {
                for (let elem in p.elements) {
                    if (!self.inhabited(elem)) {
                        return false;
                    }
                }
                true
            },
            let d: _JsonNodeDef => self.inhabited_table[d.index],
        }
    }

    function status(self, ty: reflect.Type) -> _JsonStatus throws never {
        if (!self.inhabited(ty)) {
            return _JsonStatus.Empty;
        }
        match (self._node(ty)) {
            let _: _JsonNodeLeaf => _JsonStatus.Json,
            let _: _JsonNodeNoJson => _JsonStatus.NoJson,
            let _: _JsonNodeNever => _JsonStatus.Empty,
            let u: _JsonNodeUnion => {
                for (let m in u.members) {
                    if (self.status(m) == _JsonStatus.Json) {
                        return _JsonStatus.Json;
                    }
                }
                _JsonStatus.NoJson
            },
            let c: _JsonNodeContainer => match (self.status(c.inner)) {
                _JsonStatus.Json | _JsonStatus.Empty => _JsonStatus.Json,
                _JsonStatus.NoJson => _JsonStatus.NoJson,
            },
            let p: _JsonNodeProduct => {
                for (let elem in p.elements) {
                    if (self.status(elem) != _JsonStatus.Json) {
                        return _JsonStatus.NoJson;
                    }
                }
                _JsonStatus.Json
            },
            let d: _JsonNodeDef => self.status_table[d.index],
        }
    }

    function _body_inhabited(self, at: int) -> bool throws never {
        match (self.bodies[at]) {
            let cls: _JsonDefClass => {
                for (let ft in cls.fields) {
                    if (!self.inhabited(ft)) {
                        return false;
                    }
                }
                true
            },
            let alias: _JsonDefAlias => self.inhabited(alias.target),
            let shaped: _JsonDefShaped => self.inhabited(shaped.target),
            let _: _JsonDefRuntimeOwned => true,
        }
    }

    function _body_status(self, at: int) -> _JsonStatus throws never {
        match (self.bodies[at]) {
            let cls: _JsonDefClass => {
                if (cls.has_unfillable) {
                    return _JsonStatus.NoJson;
                }
                for (let ft in cls.fields) {
                    if (self.status(ft) != _JsonStatus.Json) {
                        return _JsonStatus.NoJson;
                    }
                }
                _JsonStatus.Json
            },
            let alias: _JsonDefAlias => self.status(alias.target),
            let shaped: _JsonDefShaped => self.status(shaped.target),
            let _: _JsonDefRuntimeOwned => _JsonStatus.NoJson,
        }
    }

    function _finite(self, ty: reflect.Type, finite_table: bool[]) -> bool throws never {
        match (self._node(ty)) {
            let _: _JsonNodeLeaf | let _: _JsonNodeContainer => true,
            let _: _JsonNodeNoJson | let _: _JsonNodeNever => false,
            let u: _JsonNodeUnion => {
                for (let m in u.members) {
                    if (self.status(m) == _JsonStatus.Json && self._finite(m, finite_table)) {
                        return true;
                    }
                }
                false
            },
            let p: _JsonNodeProduct => {
                for (let elem in p.elements) {
                    if (!self._finite(elem, finite_table)) {
                        return false;
                    }
                }
                true
            },
            let d: _JsonNodeDef => finite_table[d.index],
        }
    }

    function _body_finite(self, at: int, finite_table: bool[]) -> bool throws never {
        match (self.bodies[at]) {
            let cls: _JsonDefClass => {
                if (cls.has_unfillable) {
                    return false;
                }
                for (let ft in cls.fields) {
                    if (!self._finite(ft, finite_table)) {
                        return false;
                    }
                }
                true
            },
            let alias: _JsonDefAlias => self._finite(alias.target, finite_table),
            let shaped: _JsonDefShaped => self._finite(shaped.target, finite_table),
            let _: _JsonDefRuntimeOwned => false,
        }
    }

    function solve(mut self) -> void throws never {
        let count = self.bodies.length();
        // Greatest fixpoint of "has a value".
        while (true) {
            let changed = false;
            for (let at = 0; at < count; at += 1) {
                if (self.inhabited_table[at] && !self._body_inhabited(at)) {
                    self.inhabited_table[at] = false;
                    changed = true;
                }
            }
            if (!changed) {
                break;
            }
        }
        for (let at = 0; at < count; at += 1) {
            self.status_table[at] = if (self.inhabited_table[at]) {
                _JsonStatus.Json
            } else {
                _JsonStatus.Empty
            };
        }

        while (true) {
            // Greatest fixpoint of `Json` among inhabited definitions.
            while (true) {
                let changed = false;
                for (let at = 0; at < count; at += 1) {
                    if (
                        self.status_table[at] == _JsonStatus.Json
                            && self._body_status(at) == _JsonStatus.NoJson
                    ) {
                        self.status_table[at] = _JsonStatus.NoJson;
                        changed = true;
                    }
                }
                if (!changed) {
                    break;
                }
            }
            // Least fixpoint of "has a finite value" among `Json` definitions.
            let finite_table = baml.Array.filled(count, false);
            while (true) {
                let changed = false;
                for (let at = 0; at < count; at += 1) {
                    if (
                        self.status_table[at] == _JsonStatus.Json
                            && !finite_table[at]
                            && self._body_finite(at, finite_table)
                    ) {
                        finite_table[at] = true;
                        changed = true;
                    }
                }
                if (!changed) {
                    break;
                }
            }
            let cyclic: int[] = [];
            for (let at = 0; at < count; at += 1) {
                if (self.status_table[at] == _JsonStatus.Json && !finite_table[at]) {
                    cyclic.push(at);
                }
            }
            if (cyclic.is_empty()) {
                break;
            }
            for (let at in cyclic) {
                self.status_table[at] = _JsonStatus.NoJson;
            }
        }
    }
}

function _of_is_media_for_reader(ty: reflect.Type, reader: _JsonReader) -> bool throws never {
    match (_of_media_kind(ty)) {
        null => false,
        let kind: _MediaKind => match (reader) {
            _JsonReader.Render => true,
            _JsonReader.Schema => kind != _MediaKind.Generic,
        },
    }
}

function _of_check_schema_map_keys(key: reflect.Type) -> void throws baml.errors.Unsupported {
    let members = _of_flatten_union_members(key);
    if (members.is_empty()) {
        throw baml.errors.Unsupported {
            message: "json_schema: map key type `"
                + key.to_string()
                + "` has no JSON object key form; a key type must be string, int, bigint, bool, enum, or literals thereof",
        };
    }
    for (let member in members) {
        let ok = match (member.kind()) {
            let p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.String
                | reflect.primitive.Kind.Unknown
                | reflect.primitive.Kind.Never
                | reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Bool => true,
                _ => false,
            },
            let lit: reflect.Literal => match (lit.value()) {
                let _: string => true,
                let _: int => true,
                let _: bigint => true,
                let _: bool => true,
                _ => false,
            },
            let _: reflect.Enum => true,
            let _: reflect.EnumVariant => true,
            _ => false,
        };
        if (!ok) {
            throw baml.errors.Unsupported {
                message: "json_schema: map key type `"
                    + key.to_string()
                    + "` has no JSON object key form; a key type must be string, int, bigint, bool, enum, or literals thereof",
            };
        }
    }
}

function _of_check_for_reader(ty: reflect.Type, reader: _JsonReader) -> void
    throws baml.errors.Unsupported
{
    if (reader == _JsonReader.Render) {
        return;
    }
    match (ty.kind()) {
        let m: reflect.Map => {
            _of_check_schema_map_keys(m.key_type());
        },
        let cls: reflect.Class => {
            if (!cls.type_args().is_empty() && _of_llm_shape(ty) == null) {
                throw baml.errors.Unsupported {
                    message: "json_schema: generic class instance `"
                        + ty.to_string()
                        + "` is not supported yet",
                };
            }
        },
        _ => {},
    }
}

function _of_opaque_status_for_reader(ty: reflect.Type, reader: _JsonReader) -> _JsonStatus
    throws baml.errors.Unsupported
{
    if (reader == _JsonReader.Render) {
        return _JsonStatus.Json;
    }
    match (ty.kind()) {
        let _: reflect.Class => _JsonStatus.Json,
        let p: reflect.Primitive => {
            if (p.kind() == reflect.primitive.Kind.Unknown) {
                throw baml.errors.Unsupported {
                    message: "json_schema: `unknown` admits every value, which no schema describes",
                };
            }
            throw baml.errors.Unsupported {
                message: "json_schema: `" + ty.to_string() + "` is not a resolved type",
            };
        },
        let _: reflect.Interface | let _: reflect.GenericInterface => {
            throw baml.errors.Unsupported {
                message: "json_schema: interface type `"
                    + ty.to_string()
                    + "` admits values of types not known here, which no schema describes",
            };
        },
        _ => {
            throw baml.errors.Unsupported {
                message: "json_schema: `" + ty.to_string() + "` is not a resolved type",
            };
        },
    }
}

class _OfEmptyClassFrame {
    ty: reflect.Type,
    cls: reflect.Class,
    type_args: reflect.Type[],
    max_arg_depth: int,
    growth_steps: int,
    generic_refs: int,
}

function _of_empty_expansion_growth(
    cls: reflect.Class,
    cur_args: reflect.Type[],
    cur_depth: int,
    cur_generic_refs: int,
    within_classes: _OfEmptyClassFrame[],
) -> int? throws never {
    if (cur_args.is_empty()) {
        return 0;
    }
    let cur_growth = 0;
    let distinct_classes: reflect.Class[] = [];
    let budget = 0;
    for (let frame in within_classes) {
        if (!frame.type_args.is_empty()) {
            let seen = false;
            for (let existing in distinct_classes) {
                if (existing.same_declaration(frame.cls)) {
                    seen = true;
                    break;
                }
            }
            if (!seen) {
                distinct_classes.push(frame.cls);
                budget += frame.type_args.length() + frame.generic_refs;
            }
        }
        if (frame.cls.same_declaration(cls)) {
            if (
                cur_depth > frame.max_arg_depth
                    && _of_args_strictly_embed_under_ctor(cur_args, frame.type_args)
            ) {
                let step = frame.growth_steps + 1;
                if (step > cur_growth) {
                    cur_growth = step;
                }
            }
        }
    }
    let seen_cur = false;
    for (let existing in distinct_classes) {
        if (existing.same_declaration(cls)) {
            seen_cur = true;
            break;
        }
    }
    if (!seen_cur) {
        budget += cur_args.length() + cur_generic_refs;
    }
    if (cur_growth > budget) {
        return null;
    }
    cur_growth
}

function _of_has_empty_value(
    ty: reflect.Type,
    reader: _JsonReader,
    mut within_classes: _OfEmptyClassFrame[],
    mut within_aliases: reflect.TypeAlias[],
) -> bool throws never {
    match (ty.kind()) {
        let p: reflect.Primitive => match (p.kind()) {
            reflect.primitive.Kind.Null
            | reflect.primitive.Kind.Unknown
            | reflect.primitive.Kind.Int
            | reflect.primitive.Kind.Bigint
            | reflect.primitive.Kind.Float
            | reflect.primitive.Kind.Bool
            | reflect.primitive.Kind.String
            | reflect.primitive.Kind.Uint8Array => true,
            _ => false,
        },
        let _: reflect.Literal | let _: reflect.Array | let _: reflect.Map => true,
        let enm: reflect.Enum => {
            for (let v in enm.values()) {
                if (!v.has_tag<sap.Skip>()) {
                    return true;
                }
            }
            false
        },
        let _: reflect.EnumVariant => true,
        let _: reflect.Union => {
            let members = _of_flatten_union_members(ty);
            for (let m in members) {
                if (_of_is_null_ty(m)) {
                    return true;
                }
            }
            for (let m in members) {
                if (_of_has_empty_value(m, reader, mut within_classes, mut within_aliases)) {
                    return true;
                }
            }
            false
        },
        let cls: reflect.Class => {
            if (_of_is_media_for_reader(ty, reader)) {
                return false;
            }
            for (let frame in within_classes) {
                if (frame.ty == ty) {
                    return false;
                }
            }
            if (cls.class_kind() == reflect.class.Kind.Rust) {
                return false;
            }
            let cur_args = cls.type_args();
            let cur_depth = _of_args_max_depth(cur_args);
            let cur_generic_refs = if (cur_args.is_empty()) {
                0
            } else {
                _of_generic_field_count(cls)
            };
            let cur_growth = if let g: int = _of_empty_expansion_growth(
                cls,
                cur_args,
                cur_depth,
                cur_generic_refs,
                within_classes,
            ) {
                g
            } else {
                // Unboundedly expanding generic recursion cannot produce a
                // finite empty value.
                return false;
            };
            within_classes.push(_OfEmptyClassFrame {
                ty: ty,
                cls: cls,
                type_args: cur_args,
                max_arg_depth: cur_depth,
                growth_steps: cur_growth,
                generic_refs: cur_generic_refs,
            });
            let all = true;
            for (let f in cls.fields()) {
                if (!_of_has_empty_value(f.type, reader, mut within_classes, mut within_aliases)) {
                    all = false;
                    break;
                }
            }
            let _ = within_classes.pop();
            all
        },
        let tup: reflect.Tuple => {
            for (let elem in tup.element_types()) {
                if (!_of_has_empty_value(elem, reader, mut within_classes, mut within_aliases)) {
                    return false;
                }
            }
            true
        },
        let alias: reflect.TypeAlias => {
            if (_of_alias_list_has(within_aliases, alias)) {
                return false;
            }
            within_aliases.push(alias);
            let has =
                _of_has_empty_value(alias.target(), reader, mut within_classes, mut within_aliases);
            let _ = within_aliases.pop();
            has
        },
        _ => false,
    }
}

function _of_json_discover(
    mut analysis: _JsonInhabitance,
    ty: reflect.Type,
    mut ancestry: _OfEmptyClassFrame[],
) -> void throws baml.errors.Unsupported {
    _of_check_for_reader(ty, analysis.reader);
    match (ty.kind()) {
        let p: reflect.Primitive => {
            if (p.kind() == reflect.primitive.Kind.Unknown && !analysis.opaque.has(ty)) {
                let st = _of_opaque_status_for_reader(ty, analysis.reader);
                let _ = analysis.opaque.set(ty, st);
            }
        },
        let _: reflect.Interface | let _: reflect.GenericInterface | let _: reflect.GenericClass =>
            {
                if (!analysis.opaque.has(ty)) {
                    let st = _of_opaque_status_for_reader(ty, analysis.reader);
                    let _ = analysis.opaque.set(ty, st);
                }
            },
        let enm: reflect.Enum => {
            if (analysis.enum_index.has(ty) || analysis.variants.has(ty)) {
                return;
            }
            if let shape: reflect.Type = _of_llm_shape(ty) {
                if (analysis.shaped_count >= _OF_MAX_SHAPED_TYPES) {
                    throw baml.errors.Unsupported {
                        message: "the `sap.FromLlmOutput` shapes reached from `"
                            + ty.to_string()
                            + "` reach more than "
                            + `${_OF_MAX_SHAPED_TYPES}`
                            + " types",
                    };
                }
                analysis.shaped_count += 1;
                let at = analysis._insert(_JsonDefShaped { target: shape });
                let _ = analysis.enum_index.set(ty, at);
                _of_json_discover(mut analysis, shape, mut ancestry);
                return;
            }
            let vs: _JsonVariantInfo[] = [];
            for (let v in enm.values()) {
                vs.push(_JsonVariantInfo {
                    name: v.name,
                    skip: v.has_tag<sap.Skip>(),
                });
            }
            let _ = analysis.variants.set(ty, move vs);
        },
        let ev: reflect.EnumVariant => {
            let enm = ev.enum_type();
            let enum_ty = enm.as_type();
            if (analysis.enum_index.has(enum_ty) || analysis.variants.has(enum_ty)) {
                return;
            }
            if let shape: reflect.Type = _of_llm_shape(enum_ty) {
                if (analysis.shaped_count >= _OF_MAX_SHAPED_TYPES) {
                    throw baml.errors.Unsupported {
                        message: "the `sap.FromLlmOutput` shapes reached from `"
                            + enum_ty.to_string()
                            + "` reach more than "
                            + `${_OF_MAX_SHAPED_TYPES}`
                            + " types",
                    };
                }
                analysis.shaped_count += 1;
                let at = analysis._insert(_JsonDefShaped { target: shape });
                let _ = analysis.enum_index.set(enum_ty, at);
                _of_json_discover(mut analysis, shape, mut ancestry);
                return;
            }
            let vs: _JsonVariantInfo[] = [];
            for (let v in enm.values()) {
                vs.push(_JsonVariantInfo {
                    name: v.name,
                    skip: v.has_tag<sap.Skip>(),
                });
            }
            let _ = analysis.variants.set(enum_ty, move vs);
        },
        let _: reflect.Union => {
            for (let member in _of_flatten_union_members(ty)) {
                _of_json_discover(mut analysis, member, mut ancestry);
            }
        },
        let arr: reflect.Array => {
            _of_json_discover(mut analysis, arr.element_type(), mut ancestry);
        },
        let m: reflect.Map => {
            _of_json_discover(mut analysis, m.value_type(), mut ancestry);
        },
        let tup: reflect.Tuple => {
            for (let elem in tup.element_types()) {
                _of_json_discover(mut analysis, elem, mut ancestry);
            }
        },
        let cls: reflect.Class => {
            if (_of_is_media_for_reader(ty, analysis.reader)) {
                if (!analysis.opaque.has(ty)) {
                    let st = _of_opaque_status_for_reader(ty, analysis.reader);
                    let _ = analysis.opaque.set(ty, st);
                }
                return;
            }
            if (analysis.class_index.has(ty)) {
                return;
            }
            let cur_args = cls.type_args();
            let cur_depth = _of_args_max_depth(cur_args);
            if let shape: reflect.Type = _of_llm_shape(ty) {
                if (analysis.shaped_count >= _OF_MAX_SHAPED_TYPES) {
                    throw baml.errors.Unsupported {
                        message: "the `sap.FromLlmOutput` shapes reached from `"
                            + ty.to_string()
                            + "` reach more than "
                            + `${_OF_MAX_SHAPED_TYPES}`
                            + " types",
                    };
                }
                let cur_generic_refs = if (cur_args.is_empty()) {
                    0
                } else {
                    _of_generic_type_count(shape)
                };
                let cur_growth = if let g: int = _of_empty_expansion_growth(
                    cls,
                    cur_args,
                    cur_depth,
                    cur_generic_refs,
                    ancestry,
                ) {
                    g
                } else {
                    throw baml.errors.Unsupported {
                        message: "Non-regular recursive generic class '"
                            + cls.declaration_name()
                            + "' expands through sap.FromLlmOutput shape",
                    };
                };
                analysis.shaped_count += 1;
                let at = analysis._insert(_JsonDefShaped { target: shape });
                let _ = analysis.class_index.set(ty, at);
                ancestry.push(_OfEmptyClassFrame {
                    ty: ty,
                    cls: cls,
                    type_args: cur_args,
                    max_arg_depth: cur_depth,
                    growth_steps: cur_growth,
                    generic_refs: cur_generic_refs,
                });
                _of_json_discover(mut analysis, shape, mut ancestry);
                let _ = ancestry.pop();
                return;
            }
            if (cls.class_kind() == reflect.class.Kind.Rust) {
                let at = analysis._insert(_JsonDefRuntimeOwned {});
                let _ = analysis.class_index.set(ty, at);
                return;
            }
            let cur_generic_refs = if (cur_args.is_empty()) {
                0
            } else {
                _of_generic_field_count(cls)
            };
            let cur_growth = if let g: int = _of_empty_expansion_growth(
                cls,
                cur_args,
                cur_depth,
                cur_generic_refs,
                ancestry,
            ) {
                g
            } else {
                throw baml.errors.Unsupported {
                    message: "Non-regular recursive generic class '"
                        + cls.declaration_name()
                        + "' expands unboundedly",
                };
            };
            let fields: reflect.Type[] = [];
            let has_unfillable = false;
            for (let f in cls.fields()) {
                if (!f.has_tag<sap.Skip>()) {
                    fields.push(f.type);
                } else if (!has_unfillable) {
                    let within_classes: _OfEmptyClassFrame[] = [];
                    let within_aliases: reflect.TypeAlias[] = [];
                    if (
                        !_of_has_empty_value(
                            f.type,
                            analysis.reader,
                            mut within_classes,
                            mut within_aliases,
                        )
                    ) {
                        has_unfillable = true;
                    }
                }
            }
            let at = analysis._insert(_JsonDefClass {
                fields: fields.clone(),
                has_unfillable: has_unfillable,
            });
            let _ = analysis.class_index.set(ty, at);
            ancestry.push(_OfEmptyClassFrame {
                ty: ty,
                cls: cls,
                type_args: cur_args,
                max_arg_depth: cur_depth,
                growth_steps: cur_growth,
                generic_refs: cur_generic_refs,
            });
            for (let ft in fields) {
                _of_json_discover(mut analysis, ft, mut ancestry);
            }
            let _ = ancestry.pop();
        },
        let alias: reflect.TypeAlias => {
            if (analysis._find_alias_index(alias) != null) {
                return;
            }
            let target = alias.target();
            let at = analysis._insert(_JsonDefAlias { target: target });
            analysis.alias_entries.push(_JsonAliasEntry {
                alias: alias,
                index: at,
            });
            _of_json_discover(mut analysis, target, mut ancestry);
        },
        _ => {},
    }
}

function _of_json_inhabit_of(root_ty: reflect.Type, reader: _JsonReader) -> _JsonInhabitance
    throws baml.errors.Unsupported
{
    let class_index: map<reflect.Type, int> = {};
    let enum_index: map<reflect.Type, int> = {};
    let variants: map<reflect.Type, _JsonVariantInfo[]> = {};
    let opaque: map<reflect.Type, _JsonStatus> = {};
    let analysis = _JsonInhabitance {
        reader: reader,
        bodies: [],
        status_table: [],
        inhabited_table: [],
        class_index: class_index,
        enum_index: enum_index,
        alias_entries: [],
        variants: variants,
        opaque: opaque,
        shaped_count: 0,
    };
    let ancestry: _OfEmptyClassFrame[] = [];
    _of_json_discover(mut analysis, root_ty, mut ancestry);
    analysis.solve();
    analysis
}

// ============================================================================
// ai.internal.reaches_media
// ============================================================================

function _reaches_media_walk(
    ty: reflect.Type,
    analysis: _JsonInhabitance,
    mut seen_classes: set<reflect.Type>,
    mut seen_shaped: set<reflect.Type>,
    mut seen_aliases: reflect.TypeAlias[],
) -> bool throws never {
    if (analysis.status(ty) != _JsonStatus.Json) {
        return false;
    }
    if let shape: reflect.Type = _of_llm_shape(ty) {
        if (seen_shaped.length() >= _OF_MAX_SHAPED_TYPES || !seen_shaped.add(ty)) {
            return false;
        }
        return _reaches_media_walk(
            shape,
            analysis,
            mut seen_classes,
            mut seen_shaped,
            mut seen_aliases,
        );
    }
    match (ty.kind()) {
        let cls: reflect.Class => {
            if (_of_media_kind(ty) != null) {
                return true;
            }
            if (!seen_classes.add(ty)) {
                return false;
            }
            if (cls.class_kind() == reflect.class.Kind.Rust) {
                return false;
            }
            for (let f in cls.fields()) {
                if (!f.has_tag<sap.Skip>()) {
                    if (
                        _reaches_media_walk(
                            f.type,
                            analysis,
                            mut seen_classes,
                            mut seen_shaped,
                            mut seen_aliases,
                        )
                    ) {
                        return true;
                    }
                }
            }
            false
        },
        let _: reflect.Union => {
            for (let member in _of_flatten_union_members(ty)) {
                if (
                    _reaches_media_walk(
                        member,
                        analysis,
                        mut seen_classes,
                        mut seen_shaped,
                        mut seen_aliases,
                    )
                ) {
                    return true;
                }
            }
            false
        },
        let arr: reflect.Array => {
            _reaches_media_walk(
                arr.element_type(),
                analysis,
                mut seen_classes,
                mut seen_shaped,
                mut seen_aliases,
            )
        },
        let m: reflect.Map => {
            _reaches_media_walk(
                m.value_type(),
                analysis,
                mut seen_classes,
                mut seen_shaped,
                mut seen_aliases,
            )
        },
        let tup: reflect.Tuple => {
            for (let elem in tup.element_types()) {
                if (
                    _reaches_media_walk(
                        elem,
                        analysis,
                        mut seen_classes,
                        mut seen_shaped,
                        mut seen_aliases,
                    )
                ) {
                    return true;
                }
            }
            false
        },
        let alias: reflect.TypeAlias => {
            if (_of_alias_list_has(seen_aliases, alias)) {
                return false;
            }
            seen_aliases.push(alias);
            _reaches_media_walk(
                alias.target(),
                analysis,
                mut seen_classes,
                mut seen_shaped,
                mut seen_aliases,
            )
        },
        _ => false,
    }
}

function _reaches_media_impl(t: reflect.Type) -> bool throws baml.errors.Unsupported {
    let analysis = _of_json_inhabit_of(t, _JsonReader.Schema);
    let seen_classes: set<reflect.Type> = set.new();
    let seen_shaped: set<reflect.Type> = set.new();
    let seen_aliases: reflect.TypeAlias[] = [];
    _reaches_media_walk(t, analysis, mut seen_classes, mut seen_shaped, mut seen_aliases)
}

// ============================================================================
// OutputFormat content model & builder
// ============================================================================

class _OfEnumValue {
    name: string,
    alias: string?,
    description: string?,
    docstring: string?,
}

class _OfEnum {
    name: string,
    alias: string?,
    description: string?,
    docstring: string?,
    values: _OfEnumValue[],
}

class _OfClassField {
    name: string,
    alias: string?,
    field_type: reflect.Type,
    description: string?,
    docstring: string?,
}

class _OfClass {
    name: string,
    alias: string?,
    description: string?,
    docstring: string?,
    fields: _OfClassField[],
}

class _OfShaped {
    shape: reflect.Type,
    hint: string?,
}

class _OutputFormatContent {
    enums: map<string, _OfEnum>,
    enum_reference_order: string[],
    classes: map<string, _OfClass>,
    target: reflect.Type,
    recursive_classes: set<string>,
    recursive_type_aliases: map<string, reflect.Type>,
    shapes: map<reflect.Type, _OfShaped>,
    media: map<reflect.Type, _MediaKind>,
    json: _JsonInhabitance?,
    build_error: string?,

    function media_kind(self, ty: reflect.Type) -> _MediaKind? throws never {
        match (ty.kind()) {
            let _: reflect.Class => self.media.get(ty),
            _ => null,
        }
    }

    function shaped(self, ty: reflect.Type) -> _OfShaped? throws never {
        if (self.shapes.length() == 0) {
            return null;
        }
        match (ty.kind()) {
            let _: reflect.Class | let _: reflect.Enum => self.shapes.get(ty),
            _ => null,
        }
    }

    function fillable(self, ty: reflect.Type) -> bool throws never {
        if let json: _JsonInhabitance = self.json {
            json.status(ty) == _JsonStatus.Json
        } else {
            true
        }
    }

    function empty(self, ty: reflect.Type) -> bool throws never {
        if let json: _JsonInhabitance = self.json {
            json.status(ty) == _JsonStatus.Empty
        } else {
            false
        }
    }
}

class _OfExpansion {
    ancestor_ty: reflect.Type,
    instantiation_ty: reflect.Type,
}

class _OfClassFrame {
    ty: reflect.Type,
    cls: reflect.Class?,
    type_args: reflect.Type[],
    output_name: string,
    shaped: bool,
    max_arg_depth: int,
    growth_steps: int,
    generic_refs: int,
    expanded_from: _OfExpansion?,
}

function _of_collect_generic_classes(
    ty: reflect.Type,
    mut seen: set<reflect.Type>,
    mut seen_aliases: reflect.TypeAlias[],
    mut found: set<reflect.Type>,
) -> void throws never {
    if (seen.has(ty)) {
        return;
    }
    let _ = seen.add(ty);
    match (ty.kind()) {
        let cls: reflect.Class => {
            if (!cls.type_args().is_empty()) {
                let _ = found.add(ty);
            }
        },
        let _: reflect.Union => {
            for (let m in _of_flatten_union_members(ty)) {
                _of_collect_generic_classes(m, mut seen, mut seen_aliases, mut found);
            }
        },
        let arr: reflect.Array => {
            _of_collect_generic_classes(arr.element_type(), mut seen, mut seen_aliases, mut found);
        },
        let m: reflect.Map => {
            _of_collect_generic_classes(m.key_type(), mut seen, mut seen_aliases, mut found);
            _of_collect_generic_classes(m.value_type(), mut seen, mut seen_aliases, mut found);
        },
        let tup: reflect.Tuple => {
            for (let elem in tup.element_types()) {
                _of_collect_generic_classes(elem, mut seen, mut seen_aliases, mut found);
            }
        },
        let iface: reflect.Interface => {
            for (let arg in iface.type_args()) {
                _of_collect_generic_classes(arg, mut seen, mut seen_aliases, mut found);
            }
        },
        let fn_ty: reflect.Function => {
            for (let param in fn_ty.params()) {
                _of_collect_generic_classes(param.type, mut seen, mut seen_aliases, mut found);
            }
            _of_collect_generic_classes(fn_ty.return_type(), mut seen, mut seen_aliases, mut found);
            _of_collect_generic_classes(fn_ty.throws_type(), mut seen, mut seen_aliases, mut found);
        },
        let alias: reflect.TypeAlias => {
            if (!_of_alias_list_has(seen_aliases, alias)) {
                seen_aliases.push(alias);
                _of_collect_generic_classes(alias.target(), mut seen, mut seen_aliases, mut found);
                let _ = seen_aliases.pop();
            }
        },
        _ => {},
    }
}

function _of_generic_field_count(cls: reflect.Class) -> int throws never {
    let seen: set<reflect.Type> = set.new();
    let found: set<reflect.Type> = set.new();
    let seen_aliases: reflect.TypeAlias[] = [];
    for (let f in cls.fields()) {
        _of_collect_generic_classes(f.type, mut seen, mut seen_aliases, mut found);
    }
    found.length()
}

function _of_generic_type_count(ty: reflect.Type) -> int throws never {
    let seen: set<reflect.Type> = set.new();
    let found: set<reflect.Type> = set.new();
    let seen_aliases: reflect.TypeAlias[] = [];
    _of_collect_generic_classes(ty, mut seen, mut seen_aliases, mut found);
    found.length()
}

class _OfExpansionCheck {
    growth_steps: int,
    expanded_from: _OfExpansion?,
    error: string?,
}

function _of_check_generic_expansion(
    ty: reflect.Type,
    cls: reflect.Class,
    cur_args: reflect.Type[],
    cur_depth: int,
    cur_generic_refs: int,
    ancestry: _OfClassFrame[],
) -> _OfExpansionCheck throws never {
    if (cur_args.is_empty()) {
        return _OfExpansionCheck {
            growth_steps: 0,
            expanded_from: null,
            error: null,
        };
    }
    let cur_growth = 0;
    let cur_expanded_from: _OfExpansion? = null;
    let distinct_classes: reflect.Class[] = [];
    let budget = 0;
    for (let anc in ancestry) {
        if let anc_cls: reflect.Class = anc.cls {
            if (!anc.type_args.is_empty()) {
                let seen = false;
                for (let existing in distinct_classes) {
                    if (existing.same_declaration(anc_cls)) {
                        seen = true;
                        break;
                    }
                }
                if (!seen) {
                    distinct_classes.push(anc_cls);
                    budget += anc.type_args.length() + anc.generic_refs;
                }
            }
            if (anc_cls.same_declaration(cls)) {
                if (
                    cur_depth > anc.max_arg_depth
                        && _of_args_strictly_embed_under_ctor(cur_args, anc.type_args)
                ) {
                    let step = anc.growth_steps + 1;
                    if (step > cur_growth) {
                        cur_growth = step;
                        cur_expanded_from = if let prior: _OfExpansion = anc.expanded_from {
                            prior.clone()
                        } else {
                            _OfExpansion {
                                ancestor_ty: anc.ty,
                                instantiation_ty: ty,
                            }
                        };
                    }
                }
            }
        }
    }
    let seen_cur = false;
    for (let existing in distinct_classes) {
        if (existing.same_declaration(cls)) {
            seen_cur = true;
            break;
        }
    }
    if (!seen_cur) {
        budget += cur_args.length() + cur_generic_refs;
    }
    if (cur_growth > budget) {
        let report = if let prior: _OfExpansion = cur_expanded_from {
            prior.clone()
        } else {
            _OfExpansion {
                ancestor_ty: ty,
                instantiation_ty: ty,
            }
        };
        let err = "Non-regular recursive generic class '"
            + cls.declaration_name()
            + "' expands from '"
            + _of_class_instantiation_key(report.ancestor_ty)
            + "' to '"
            + _of_class_instantiation_key(report.instantiation_ty)
            + "'";
        return _OfExpansionCheck {
            growth_steps: cur_growth,
            expanded_from: cur_expanded_from,
            error: err,
        };
    }
    _OfExpansionCheck {
        growth_steps: cur_growth,
        expanded_from: cur_expanded_from,
        error: null,
    }
}

function _of_ctor_depth(
    ty: reflect.Type,
    mut seen_aliases: reflect.TypeAlias[],
    mut memo: map<reflect.Type, int>,
) -> int throws never {
    if (seen_aliases.is_empty()) {
        if let cached: int = memo.get(ty) {
            return cached;
        }
    }
    let result = match (ty.kind()) {
        let _: reflect.Union => {
            let best = 0;
            for (let m in _of_flatten_union_members(ty)) {
                let d = _of_ctor_depth(m, mut seen_aliases, mut memo);
                if (d > best) {
                    best = d;
                }
            }
            best
        },
        let arr: reflect.Array => 1 + _of_ctor_depth(arr.element_type(), mut seen_aliases, mut memo),
        let m: reflect.Map => {
            let kd = _of_ctor_depth(m.key_type(), mut seen_aliases, mut memo);
            let vd = _of_ctor_depth(m.value_type(), mut seen_aliases, mut memo);
            1 + (if (kd > vd) { kd } else { vd })
        },
        let tup: reflect.Tuple => {
            let best = 0;
            for (let elem in tup.element_types()) {
                let d = _of_ctor_depth(elem, mut seen_aliases, mut memo);
                if (d > best) {
                    best = d;
                }
            }
            1 + best
        },
        let cls: reflect.Class => {
            let args = cls.type_args();
            if (args.is_empty()) {
                0
            } else {
                let best = 0;
                for (let arg in args) {
                    let d = _of_ctor_depth(arg, mut seen_aliases, mut memo);
                    if (d > best) {
                        best = d;
                    }
                }
                1 + best
            }
        },
        let iface: reflect.Interface => {
            let args = iface.type_args();
            if (args.is_empty()) {
                0
            } else {
                let best = 0;
                for (let arg in args) {
                    let d = _of_ctor_depth(arg, mut seen_aliases, mut memo);
                    if (d > best) {
                        best = d;
                    }
                }
                1 + best
            }
        },
        let fn_ty: reflect.Function => {
            let best = _of_ctor_depth(fn_ty.return_type(), mut seen_aliases, mut memo);
            let td = _of_ctor_depth(fn_ty.throws_type(), mut seen_aliases, mut memo);
            if (td > best) {
                best = td;
            }
            for (let param in fn_ty.params()) {
                let pd = _of_ctor_depth(param.type, mut seen_aliases, mut memo);
                if (pd > best) {
                    best = pd;
                }
            }
            1 + best
        },
        let alias: reflect.TypeAlias => {
            if (_of_alias_list_has(seen_aliases, alias)) {
                0
            } else {
                seen_aliases.push(alias);
                let d = _of_ctor_depth(alias.target(), mut seen_aliases, mut memo);
                let _ = seen_aliases.pop();
                d
            }
        },
        _ => 0,
    };
    if (seen_aliases.is_empty()) {
        let _ = memo.set(ty, result);
    }
    result
}

function _of_args_max_depth(args: reflect.Type[]) -> int throws never {
    let memo: map<reflect.Type, int> = {};
    let seen_aliases: reflect.TypeAlias[] = [];
    let best = 0;
    for (let arg in args) {
        let d = _of_ctor_depth(arg, mut seen_aliases, mut memo);
        if (d > best) {
            best = d;
        }
    }
    best
}

function _of_args_strictly_embed_under_ctor(
    cur_args: reflect.Type[],
    anc_args: reflect.Type[],
) -> bool throws never {
    let arg_count = cur_args.length();
    if (anc_args.length() != arg_count) {
        return false;
    }
    for (let i = 0; i < arg_count; i += 1) {
        if (_of_strictly_embeds_under_ctor(cur_args[i], anc_args[i])) {
            return true;
        }
    }
    false
}

function _of_strictly_embeds_under_ctor(haystack: reflect.Type, needle: reflect.Type) -> bool
    throws never
{
    let seen_aliases: reflect.TypeAlias[] = [];
    let seen_top: set<reflect.Type> = set.new();
    let seen_under: set<reflect.Type> = set.new();
    _of_contains_under_ctor(haystack, needle, false, mut seen_aliases, mut seen_top, mut seen_under)
}

function _of_contains_under_ctor(
    haystack: reflect.Type,
    needle: reflect.Type,
    passed_ctor: bool,
    mut seen_aliases: reflect.TypeAlias[],
    mut seen_top: set<reflect.Type>,
    mut seen_under: set<reflect.Type>,
) -> bool throws never {
    if (passed_ctor && haystack == needle) {
        return true;
    }
    if (seen_aliases.is_empty()) {
        if (passed_ctor) {
            if (seen_under.has(haystack)) {
                return false;
            }
            let _ = seen_under.add(haystack);
        } else {
            if (seen_top.has(haystack)) {
                return false;
            }
            let _ = seen_top.add(haystack);
        }
    }
    match (haystack.kind()) {
        let _: reflect.Union => {
            // Union-only wrapping closes once flattened, so it does not count
            // as constructor growth.
            for (let m in _of_flatten_union_members(haystack)) {
                if (
                    _of_contains_under_ctor(
                        m,
                        needle,
                        passed_ctor,
                        mut seen_aliases,
                        mut seen_top,
                        mut seen_under,
                    )
                ) {
                    return true;
                }
            }
            false
        },
        let arr: reflect.Array => {
            _of_contains_under_ctor(
                arr.element_type(),
                needle,
                true,
                mut seen_aliases,
                mut seen_top,
                mut seen_under,
            )
        },
        let m: reflect.Map => {
            _of_contains_under_ctor(
                m.key_type(),
                needle,
                true,
                mut seen_aliases,
                mut seen_top,
                mut seen_under,
            ) || _of_contains_under_ctor(
                m.value_type(),
                needle,
                true,
                mut seen_aliases,
                mut seen_top,
                mut seen_under,
            )
        },
        let tup: reflect.Tuple => {
            for (let elem in tup.element_types()) {
                if (
                    _of_contains_under_ctor(
                        elem,
                        needle,
                        true,
                        mut seen_aliases,
                        mut seen_top,
                        mut seen_under,
                    )
                ) {
                    return true;
                }
            }
            false
        },
        let cls: reflect.Class => {
            for (let arg in cls.type_args()) {
                if (
                    _of_contains_under_ctor(
                        arg,
                        needle,
                        true,
                        mut seen_aliases,
                        mut seen_top,
                        mut seen_under,
                    )
                ) {
                    return true;
                }
            }
            false
        },
        let iface: reflect.Interface => {
            for (let arg in iface.type_args()) {
                if (
                    _of_contains_under_ctor(
                        arg,
                        needle,
                        true,
                        mut seen_aliases,
                        mut seen_top,
                        mut seen_under,
                    )
                ) {
                    return true;
                }
            }
            false
        },
        let fn_ty: reflect.Function => {
            for (let param in fn_ty.params()) {
                if (
                    _of_contains_under_ctor(
                        param.type,
                        needle,
                        true,
                        mut seen_aliases,
                        mut seen_top,
                        mut seen_under,
                    )
                ) {
                    return true;
                }
            }
            _of_contains_under_ctor(
                fn_ty.return_type(),
                needle,
                true,
                mut seen_aliases,
                mut seen_top,
                mut seen_under,
            ) || _of_contains_under_ctor(
                fn_ty.throws_type(),
                needle,
                true,
                mut seen_aliases,
                mut seen_top,
                mut seen_under,
            )
        },
        let alias: reflect.TypeAlias => {
            if (_of_alias_list_has(seen_aliases, alias)) {
                return false;
            }
            seen_aliases.push(alias);
            let found = _of_contains_under_ctor(
                alias.target(),
                needle,
                passed_ctor,
                mut seen_aliases,
                mut seen_top,
                mut seen_under,
            );
            let _ = seen_aliases.pop();
            found
        },
        _ => false,
    }
}

function _of_walk_shaped(
    ty: reflect.Type,
    shape: reflect.Type,
    mut content: _OutputFormatContent,
    mut visited_enums: set<reflect.Type>,
    mut visited_aliases: reflect.TypeAlias[],
    mut ancestry: _OfClassFrame[],
) -> string? throws never {
    for (let start = 0; start < ancestry.length(); start += 1) {
        if (ancestry[start].ty == ty) {
            let through_class = false;
            for (let i = start; i < ancestry.length(); i += 1) {
                if (!ancestry[i].shaped) {
                    through_class = true;
                    let _ = content.recursive_classes.add(ancestry[i].output_name);
                }
            }
            if (through_class) {
                return null;
            }
            return "The sap.FromLlmOutput shape of '"
                + ty.to_string()
                + "' holds '"
                + ty.to_string()
                + "' itself";
        }
    }
    if (content.shapes.has(ty)) {
        return null;
    }
    let frame_cls: reflect.Class? = null;
    let frame_args: reflect.Type[] = [];
    let frame_depth = 0;
    let frame_growth = 0;
    let frame_generic_refs = 0;
    let frame_expanded_from: _OfExpansion? = null;
    if let cls: reflect.Class = ty.kind() {
        let cur_args = cls.type_args();
        let cur_depth = _of_args_max_depth(cur_args);
        let cur_generic_refs = if (cur_args.is_empty()) {
            0
        } else {
            _of_generic_type_count(shape)
        };
        let check =
            _of_check_generic_expansion(ty, cls, cur_args, cur_depth, cur_generic_refs, ancestry);
        if let err: string = check.error {
            return err;
        }
        frame_cls = cls;
        frame_args = cur_args;
        frame_depth = cur_depth;
        frame_growth = check.growth_steps;
        frame_generic_refs = cur_generic_refs;
        frame_expanded_from = check.expanded_from;
    }
    if (content.shapes.length() >= _OF_MAX_SHAPED_TYPES) {
        return "the `sap.FromLlmOutput` shapes reached from `"
            + ty.to_string()
            + "` reach more than "
            + `${_OF_MAX_SHAPED_TYPES}`
            + " types";
    }
    let _ = content.shapes.set(ty, _OfShaped {
        shape: shape,
        hint: _of_llm_shape_hint(ty),
    });
    ancestry.push(_OfClassFrame {
        ty: ty,
        cls: frame_cls,
        type_args: frame_args,
        output_name: ty.to_string(),
        shaped: true,
        max_arg_depth: frame_depth,
        growth_steps: frame_growth,
        generic_refs: frame_generic_refs,
        expanded_from: frame_expanded_from,
    });
    let err = _of_walk_ty(
        shape,
        mut content,
        mut visited_enums,
        mut visited_aliases,
        mut ancestry,
    );
    let _ = ancestry.pop();
    err
}

function _of_walk_ty(
    ty: reflect.Type,
    mut content: _OutputFormatContent,
    mut visited_enums: set<reflect.Type>,
    mut visited_aliases: reflect.TypeAlias[],
    mut ancestry: _OfClassFrame[],
) -> string? throws never {
    match (ty.kind()) {
        let cls: reflect.Class => {
            if let shape: reflect.Type = _of_llm_shape(ty) {
                return _of_walk_shaped(
                    ty,
                    shape,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                );
            }
            if let kind: _MediaKind = _of_media_kind(ty) {
                let _ = content.media.set(ty, kind);
                return null;
            }
            let output_name = cls.declaration_name();

            // Exact cycle check on ancestry stack.
            for (let start = 0; start < ancestry.length(); start += 1) {
                if (ancestry[start].ty == ty) {
                    for (let i = start; i < ancestry.length(); i += 1) {
                        if (!ancestry[i].shaped) {
                            let _ = content.recursive_classes.add(ancestry[i].output_name);
                        }
                    }
                    return null;
                }
            }

            // Detect non-regular recursive generic expansion while allowing
            // finite specialization chains (for example argument-shifting with
            // constants such as `Shift<A, B> { next: Shift<B, int[][]>? }`).
            // Checked before formatting `output_key` so rejected expanding
            // instantiations do not materialize exponentially-sized key strings.
            let cur_args = cls.type_args();
            let cur_depth = _of_args_max_depth(cur_args);
            let cur_generic_refs = if (cur_args.is_empty()) {
                0
            } else {
                _of_generic_field_count(cls)
            };
            let check = _of_check_generic_expansion(
                ty,
                cls,
                cur_args,
                cur_depth,
                cur_generic_refs,
                ancestry,
            );
            if let err: string = check.error {
                return err;
            }
            let cur_growth = check.growth_steps;
            let cur_expanded_from = check.expanded_from;

            if (cls.class_kind() == reflect.class.Kind.Rust) {
                return null;
            }

            let output_key = _of_class_instantiation_key(ty);

            let fields: _OfClassField[] = [];
            for (let f in cls.fields()) {
                if (!f.has_tag<sap.Skip>()) {
                    fields.push(_OfClassField {
                        name: f.name,
                        alias: _of_field_alias(f),
                        field_type: f.type,
                        description: _of_field_description(f),
                        docstring: f.docstring(),
                    });
                }
            }

            let _ = content.classes.set(output_key, _OfClass {
                name: output_name,
                alias: _of_class_alias(cls),
                description: _of_class_description(cls),
                docstring: cls.docstring(),
                fields: fields.clone(),
            });

            ancestry.push(_OfClassFrame {
                ty: ty,
                cls: cls,
                type_args: cur_args,
                output_name: output_key,
                shaped: false,
                max_arg_depth: cur_depth,
                growth_steps: cur_growth,
                generic_refs: cur_generic_refs,
                expanded_from: cur_expanded_from,
            });
            for (let field in fields) {
                if let err: string = _of_walk_ty(
                    field.field_type,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                ) {
                    let _ = ancestry.pop();
                    return err;
                }
            }
            let _ = ancestry.pop();
            null
        },
        let enm: reflect.Enum => {
            if let shape: reflect.Type = _of_llm_shape(ty) {
                return _of_walk_shaped(
                    ty,
                    shape,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                );
            }
            if (!visited_enums.add(ty)) {
                let display = enm.name();
                if (content.enums.has(display)) {
                    let next_order: string[] = [];
                    for (let existing in content.enum_reference_order) {
                        if (existing != display) {
                            next_order.push(existing);
                        }
                    }
                    next_order.push(display);
                    content.enum_reference_order = next_order;
                }
                return null;
            }
            let output_name = enm.name();
            let values: _OfEnumValue[] = [];
            for (let v in enm.values()) {
                if (!v.has_tag<sap.Skip>()) {
                    values.push(_OfEnumValue {
                        name: v.name,
                        alias: _of_variant_alias(v),
                        description: _of_variant_description(v),
                        docstring: v.docstring(),
                    });
                }
            }
            if (!content.enums.has(output_name)) {
                content.enum_reference_order.push(output_name);
            }
            let _ = content.enums.set(output_name, _OfEnum {
                name: output_name,
                alias: _of_enum_alias(enm),
                description: _of_enum_description(enm),
                docstring: enm.docstring(),
                values: values,
            });
            null
        },
        let alias: reflect.TypeAlias => {
            if (_of_is_json_alias(alias)) {
                if (!_of_alias_list_has(visited_aliases, alias)) {
                    visited_aliases.push(alias);
                }
                return null;
            }
            if (_of_alias_list_has(visited_aliases, alias)) {
                return null;
            }
            visited_aliases.push(alias);
            let output_name = alias.name();
            let target_ty = alias.target();
            if let first: reflect.Type = content.recursive_type_aliases.get(output_name) {
                if (first != target_ty) {
                    return "Type alias definitions for '"
                        + output_name
                        + "' have non-equivalent targets '"
                        + first.to_string()
                        + "' and '"
                        + target_ty.to_string()
                        + "'";
                }
            } else {
                let _ = content.recursive_type_aliases.set(output_name, target_ty);
            }
            _of_walk_ty(
                target_ty,
                mut content,
                mut visited_enums,
                mut visited_aliases,
                mut ancestry,
            )
        },
        let arr: reflect.Array => {
            _of_walk_ty(
                arr.element_type(),
                mut content,
                mut visited_enums,
                mut visited_aliases,
                mut ancestry,
            )
        },
        let tup: reflect.Tuple => {
            for (let item in tup.element_types()) {
                if let err: string = _of_walk_ty(
                    item,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                ) {
                    return err;
                }
            }
            null
        },
        let m: reflect.Map => {
            if let err: string = _of_walk_ty(
                m.key_type(),
                mut content,
                mut visited_enums,
                mut visited_aliases,
                mut ancestry,
            ) {
                return err;
            }
            _of_walk_ty(
                m.value_type(),
                mut content,
                mut visited_enums,
                mut visited_aliases,
                mut ancestry,
            )
        },
        let _: reflect.Union => {
            for (let member in _of_flatten_union_members(ty)) {
                if (!content.fillable(member)) {
                    continue;
                }
                if let err: string = _of_walk_ty(
                    member,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                ) {
                    return err;
                }
            }
            null
        },
        _ => null,
    }
}

function _of_new_content(target: reflect.Type, json: _JsonInhabitance?) -> _OutputFormatContent
    throws never
{
    let enums: map<string, _OfEnum> = {};
    let classes: map<string, _OfClass> = {};
    let recursive_classes: set<string> = set.new();
    let recursive_type_aliases: map<string, reflect.Type> = {};
    let shapes: map<reflect.Type, _OfShaped> = {};
    let media: map<reflect.Type, _MediaKind> = {};
    _OutputFormatContent {
        enums: enums,
        enum_reference_order: [],
        classes: classes,
        target: target,
        recursive_classes: recursive_classes,
        recursive_type_aliases: recursive_type_aliases,
        shapes: shapes,
        media: media,
        json: json.clone(),
        build_error: null,
    }
}

function _build_output_format_content(return_type: reflect.Type) -> _OutputFormatContent
    throws never
{
    let first = _of_new_content(return_type, null);
    let visited_enums: set<reflect.Type> = set.new();
    let visited_aliases: reflect.TypeAlias[] = [];
    let ancestry: _OfClassFrame[] = [];
    if let err: string =
        _of_walk_ty(return_type, mut first, mut visited_enums, mut visited_aliases, mut ancestry)
    {
        first.build_error = err;
        return first;
    }
    let json: _JsonInhabitance? = _of_json_inhabit_of(return_type, _JsonReader.Render) catch (_) {
        baml.errors.Unsupported => null,
    };
    if let analysis: _JsonInhabitance = json {
        let second = _of_new_content(return_type, analysis);
        let visited_enums2: set<reflect.Type> = set.new();
        let visited_aliases2: reflect.TypeAlias[] = [];
        let ancestry2: _OfClassFrame[] = [];
        let _ = _of_walk_ty(
            return_type,
            mut second,
            mut visited_enums2,
            mut visited_aliases2,
            mut ancestry2,
        );
        return second;
    }
    first
}

// ============================================================================
// OutputFormat rendering
// ============================================================================

enum _OfSettingKind {
    Auto,
    Always,
    Never,
}

class _OfStringSetting {
    kind: _OfSettingKind,
    value: string,
}

class _OfBoolSetting {
    kind: _OfSettingKind,
    value: bool,
}

enum _OfHoistClassesKind {
    Auto,
    All,
    Subset,
}

class _OfHoistClasses {
    kind: _OfHoistClassesKind,
    subset: string[],
}

enum _OfMapStyle {
    TypeParameters,
    ObjectLiteral,
}

class _OfRenderOptions {
    prefix: _OfStringSetting,
    or_splitter: _OfStringSetting,
    enum_value_prefix: _OfStringSetting,
    hoisted_class_prefix: _OfStringSetting,
    hoist_classes: _OfHoistClasses,
    always_hoist_enums: _OfBoolSetting,
    map_style: _OfMapStyle,
    quote_class_fields: _OfBoolSetting,
    render_null_as: _OfStringSetting,
}

function _of_default_render_options() -> _OfRenderOptions throws never {
    _OfRenderOptions {
        prefix: _OfStringSetting {
            kind: _OfSettingKind.Auto,
            value: "",
        },
        or_splitter: _OfStringSetting {
            kind: _OfSettingKind.Auto,
            value: "",
        },
        enum_value_prefix: _OfStringSetting {
            kind: _OfSettingKind.Auto,
            value: "",
        },
        hoisted_class_prefix: _OfStringSetting {
            kind: _OfSettingKind.Auto,
            value: "",
        },
        hoist_classes: _OfHoistClasses {
            kind: _OfHoistClassesKind.Auto,
            subset: [],
        },
        always_hoist_enums: _OfBoolSetting {
            kind: _OfSettingKind.Auto,
            value: false,
        },
        map_style: _OfMapStyle.ObjectLiteral,
        quote_class_fields: _OfBoolSetting {
            kind: _OfSettingKind.Auto,
            value: false,
        },
        render_null_as: _OfStringSetting {
            kind: _OfSettingKind.Auto,
            value: "",
        },
    }
}

class _RtLeaf {
    ty: reflect.Type,
}

class _RtArray {
    inner: _RenderTy,
}

class _RtMap {
    key: reflect.Type,
    value: _RenderTy,
}

class _RtUnion {
    members: _RenderTy[],
}

type _RenderTy = _RtLeaf | _RtArray | _RtMap | _RtUnion;

function _of_to_render_ty(ty: reflect.Type) -> _RenderTy throws never {
    match (ty.kind()) {
        let arr: reflect.Array => _RtArray {
            inner: _of_to_render_ty(arr.element_type()),
        },
        let m: reflect.Map => _RtMap {
            key: m.key_type(),
            value: _of_to_render_ty(m.value_type()),
        },
        let _: reflect.Union => {
            let members: _RenderTy[] = [];
            for (let m in _of_flatten_union_members(ty)) {
                members.push(_of_to_render_ty(m));
            }
            _RtUnion { members: members }
        },
        _ => _RtLeaf { ty: ty },
    }
}

function _of_rt_fillable(content: _OutputFormatContent, rt: _RenderTy) -> bool throws never {
    match (rt) {
        let leaf: _RtLeaf => content.fillable(leaf.ty),
        let arr: _RtArray => {
            if (_of_rt_empty(content, arr.inner)) {
                true
            } else {
                _of_rt_fillable(content, arr.inner)
            }
        },
        let m: _RtMap => {
            if (_of_rt_empty(content, m.value)) {
                true
            } else {
                _of_rt_fillable(content, m.value)
            }
        },
        let u: _RtUnion => {
            for (let m in u.members) {
                if (_of_rt_fillable(content, m)) {
                    return true;
                }
            }
            false
        },
    }
}

function _of_rt_empty(content: _OutputFormatContent, rt: _RenderTy) -> bool throws never {
    match (rt) {
        let leaf: _RtLeaf => content.empty(leaf.ty),
        let _: _RtArray | let _: _RtMap => false,
        let u: _RtUnion => {
            for (let m in u.members) {
                if (!_of_rt_empty(content, m)) {
                    return false;
                }
            }
            true
        },
    }
}

function _of_rt_answerable(content: _OutputFormatContent, rt: _RenderTy) -> _RenderTy throws never {
    match (rt) {
        let u: _RtUnion => {
            let kept: _RenderTy[] = [];
            for (let m in u.members) {
                if (_of_rt_fillable(content, m)) {
                    kept.push(_of_rt_answerable(content, m));
                }
            }
            if (kept.is_empty()) {
                rt.clone()
            } else if (kept.length() == 1) {
                kept[0].clone()
            } else {
                _RtUnion { members: kept }
            }
        },
        let arr: _RtArray => _RtArray {
            inner: _of_rt_answerable(content, arr.inner),
        },
        let m: _RtMap => _RtMap {
            key: m.key,
            value: _of_rt_answerable(content, m.value),
        },
        let leaf: _RtLeaf => leaf.clone(),
    }
}

function _of_rt_shown(content: _OutputFormatContent, rt: _RenderTy) -> _RenderTy throws never {
    match (rt) {
        let leaf: _RtLeaf => {
            if let shaped: _OfShaped = content.shaped(leaf.ty) {
                return _of_rt_shown(content, _of_to_render_ty(shaped.shape));
            }
            leaf.clone()
        },
        let u: _RtUnion => {
            let out: _RenderTy[] = [];
            for (let m in u.members) {
                out.push(_of_rt_shown(content, m));
            }
            _RtUnion { members: out }
        },
        let arr: _RtArray => _RtArray {
            inner: _of_rt_shown(content, arr.inner),
        },
        let m: _RtMap => _RtMap {
            key: m.key,
            value: _of_rt_shown(content, m.value),
        },
    }
}

function _of_rt_collect_hints(
    content: _OutputFormatContent,
    rt: _RenderTy,
    mut hints: string[],
    mut seen: set<reflect.Type>,
) -> void throws never {
    match (rt) {
        let leaf: _RtLeaf => {
            if let shaped: _OfShaped = content.shaped(leaf.ty) {
                if (!seen.add(leaf.ty)) {
                    return;
                }
                if let hint: string = shaped.hint {
                    if (!hints.includes(hint)) {
                        hints.push(hint);
                    }
                }
                _of_rt_collect_hints(content, _of_to_render_ty(shaped.shape), mut hints, mut seen);
                return;
            }
        },
        let u: _RtUnion => {
            for (let m in u.members) {
                if (_of_rt_fillable(content, m)) {
                    _of_rt_collect_hints(content, m, mut hints, mut seen);
                }
            }
        },
        let arr: _RtArray => {
            _of_rt_collect_hints(content, arr.inner, mut hints, mut seen);
        },
        let m: _RtMap => {
            _of_rt_collect_hints(content, m.value, mut hints, mut seen);
        },
    }
}

function _of_rt_is_null(rt: _RenderTy) -> bool throws never {
    match (rt) {
        let leaf: _RtLeaf => _of_is_null_ty(leaf.ty),
        _ => false,
    }
}

function _of_rt_is_inline_prim(rt: _RenderTy) -> bool throws never {
    match (rt) {
        let leaf: _RtLeaf => match (leaf.ty.kind()) {
            let p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.String
                | reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => true,
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}

function _of_rt_is_scalar_primitive(rt: _RenderTy) -> bool throws never {
    match (rt) {
        let leaf: _RtLeaf => match (leaf.ty.kind()) {
            let p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.String
                | reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.Bool => true,
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}

function _of_rt_media_kind(content: _OutputFormatContent, rt: _RenderTy) -> _MediaKind?
    throws never
{
    match (rt) {
        let leaf: _RtLeaf => content.media_kind(leaf.ty),
        _ => null,
    }
}

function _of_rendered_null_type(options: _OfRenderOptions) -> string throws never {
    match (options.render_null_as.kind) {
        _OfSettingKind.Always => options.render_null_as.value,
        _ => "null",
    }
}

function _of_nullable_media_union_kind(
    content: _OutputFormatContent,
    variants: _RenderTy[],
) -> _MediaKind? throws never {
    let kind: _MediaKind? = null;
    let has_null = false;
    for (let variant in variants) {
        if let mk: _MediaKind = _of_rt_media_kind(content, variant) {
            if let prev: _MediaKind = kind {
                if (prev != mk) {
                    return null;
                }
            }
            kind = mk;
            continue;
        }
        if (_of_rt_is_null(variant)) {
            has_null = true;
        } else {
            return null;
        }
    }
    if (has_null) {
        kind
    } else {
        null
    }
}

function _of_is_text_or_image_union(content: _OutputFormatContent, target: _RenderTy) -> bool
    throws never
{
    let variants = match (target) {
        let u: _RtUnion => u.members.clone(),
        _ => {
            return false;
        },
    };
    let has_string = false;
    let has_image = false;
    for (let variant in variants) {
        let is_str = match (variant) {
            let leaf: _RtLeaf => match (leaf.ty.kind()) {
                let p: reflect.Primitive => p.kind() == reflect.primitive.Kind.String,
                _ => false,
            },
            _ => false,
        };
        if (is_str) {
            has_string = true;
        } else if (_of_rt_is_null(variant)) {
            // ignored
        } else if (_of_rt_media_kind(content, variant) == _MediaKind.Image) {
            has_image = true;
        } else {
            return false;
        }
    }
    has_string && has_image
}

function _of_media_output_instruction(
    content: _OutputFormatContent,
    target: _RenderTy,
    options: _OfRenderOptions,
) -> string? throws never {
    let null_type = _of_rendered_null_type(options);
    if let kind: _MediaKind = _of_rt_media_kind(content, target) {
        return "Return an " + _of_media_kind_str(kind) + " output.";
    }
    match (target) {
        let u: _RtUnion => {
            if let kind: _MediaKind = _of_nullable_media_union_kind(content, u.members) {
                return "Return an " + _of_media_kind_str(kind) + " output or " + null_type + ".";
            }
            if (_of_is_text_or_image_union(content, target)) {
                return "Return either text or an image output.";
            }
            null
        },
        let arr: _RtArray => {
            if let kind: _MediaKind = _of_rt_media_kind(content, arr.inner) {
                return "Return one or more " + _of_media_kind_str(kind) + " outputs.";
            }
            if (_of_is_text_or_image_union(content, arr.inner)) {
                return "Return an ordered sequence of text and image outputs.";
            }
            null
        },
        _ => null,
    }
}

function _of_compute_hoisted_enums(
    content: _OutputFormatContent,
    options: _OfRenderOptions,
) -> set<string> throws never {
    let hoisted: set<string> = set.new();
    let reversed = content.enum_reference_order.reverse();
    let always = options.always_hoist_enums.kind == _OfSettingKind.Always
        && options.always_hoist_enums.value;
    for (let name in reversed) {
        if let enm: _OfEnum = content.enums.get(name) {
            let should_hoist = enm.values.length() > 6
                || _of_has_docs(enm.description)
                || _of_has_docs(enm.docstring)
                || always;
            if (!should_hoist) {
                for (let v in enm.values) {
                    if (_of_has_docs(v.description) || _of_has_docs(v.docstring)) {
                        should_hoist = true;
                        break;
                    }
                }
            }
            if (should_hoist) {
                let _ = hoisted.add(name);
            }
        }
    }
    hoisted
}

function _of_compute_hoisted_classes(
    content: _OutputFormatContent,
    options: _OfRenderOptions,
) -> set<string> throws never {
    let hoisted: set<string> = set.new();
    for (let name in content.recursive_classes) {
        let _ = hoisted.add(name);
    }
    match (options.hoist_classes.kind) {
        _OfHoistClassesKind.All => {
            for (let key in content.classes.keys()) {
                let _ = hoisted.add(key);
            }
        },
        _OfHoistClassesKind.Subset => {
            for (let requested_name in options.hoist_classes.subset) {
                for (let (let def_key, let cls) in content.classes.entries()) {
                    if (def_key == requested_name || cls.name == requested_name) {
                        let _ = hoisted.add(def_key);
                    }
                }
            }
        },
        _OfHoistClassesKind.Auto => {},
    }
    hoisted
}

function _of_rendered_hoisted_definition_name(definition_key: string, cls: _OfClass) -> string
    throws never
{
    let rendered_base = cls.alias ?? cls.name;
    if (definition_key == cls.name) {
        return rendered_base;
    }
    let prefix = cls.name + "<";
    if (definition_key.starts_with(prefix)) {
        return rendered_base + definition_key.slice(cls.name.length(), definition_key.length());
    }
    definition_key
}

function _of_rendered_hoisted_class_name(ty: reflect.Type, cls_def: _OfClass?) -> string
    throws never
{
    let class_key = _of_class_instantiation_key(ty);
    if let cls: _OfClass = cls_def {
        _of_rendered_hoisted_definition_name(class_key, cls)
    } else {
        class_key
    }
}

function _of_validate_hoisted_definition_names(
    content: _OutputFormatContent,
    hoisted_classes: set<string>,
    hoisted_enums: set<string>,
) -> string? throws never {
    let by_rendered_name: map<string, string> = {};
    for (let alias_name in content.recursive_type_aliases.keys()) {
        let _ = by_rendered_name.set(alias_name, alias_name.clone());
    }
    for (let def_key in hoisted_classes) {
        if let cls: _OfClass = content.classes.get(def_key) {
            let rendered_name = _of_rendered_hoisted_definition_name(def_key, cls);
            if let first: string = by_rendered_name.get(rendered_name) {
                return "Output definitions '"
                    + first
                    + "' and '"
                    + def_key
                    + "' both render as '"
                    + rendered_name
                    + "' in the output schema";
            }
            let _ = by_rendered_name.set(rendered_name, def_key);
        }
    }
    // Validate enums in declaration order for stable error reporting.
    for (let (let def_key, let enm) in content.enums.entries()) {
        if (!hoisted_enums.has(def_key)) {
            continue;
        }
        let rendered_name = enm.alias ?? enm.name;
        if let first: string = by_rendered_name.get(rendered_name) {
            return "Output definitions '"
                + first
                + "' and '"
                + def_key
                + "' both render as '"
                + rendered_name
                + "' in the output schema";
        }
        let _ = by_rendered_name.set(rendered_name, def_key);
    }
    null
}

function _of_auto_prefix(
    target: _RenderTy,
    type_word: string,
    hoisted_classes: set<string>,
) -> string? throws never {
    match (target) {
        let _: _RtArray => "Answer with a JSON Array using this schema:\n",
        let _: _RtMap => "Answer in JSON using this " + type_word + ":\n",
        let u: _RtUnion => {
            let non_null: _RenderTy[] = [];
            for (let m in u.members) {
                if (!_of_rt_is_null(m)) {
                    non_null.push(move m);
                }
            }
            if (non_null.length() == 1 && non_null.length() < u.members.length()) {
                let inner = non_null[0].clone();
                if (_of_rt_is_scalar_primitive(inner)) {
                    "Answer in JSON using this " + type_word + ":\n"
                } else {
                    _of_auto_prefix(inner, type_word, hoisted_classes)
                        ?? ("Answer in JSON using this " + type_word + ":\n")
                }
            } else if (non_null.length() > 1) {
                "Answer in JSON using any of these " + type_word + "s:\n"
            } else {
                "Answer in JSON using this " + type_word + ":\n"
            }
        },
        let leaf: _RtLeaf => match (leaf.ty.kind()) {
            let p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.String => null,
                reflect.primitive.Kind.Int => "Answer as an int",
                reflect.primitive.Kind.Bigint => "Answer as a bigint",
                reflect.primitive.Kind.Float => "Answer as a float",
                reflect.primitive.Kind.Bool => "Answer as a bool",
                _ => null,
            },
            let _: reflect.Tuple => "Answer with a JSON Array using this schema:\n",
            let _: reflect.Class | let _: reflect.Interface => {
                let end = if (hoisted_classes.has(_of_class_instantiation_key(leaf.ty))) {
                    " "
                } else {
                    "\n"
                };
                "Answer in JSON using this " + type_word + ":" + end
            },
            let _: reflect.Enum => "Answer with any of the categories:\n",
            let alias: reflect.TypeAlias => {
                if (_of_is_json_alias(alias)) {
                    null
                } else {
                    "Answer in JSON using this " + type_word + ": "
                }
            },
            let _: reflect.Literal => "Answer using this specific value:\n",
            _ => null,
        },
    }
}

function _of_get_prefix(
    target: _RenderTy,
    options: _OfRenderOptions,
    hoisted_classes: set<string>,
) -> string? throws never {
    match (options.prefix.kind) {
        _OfSettingKind.Always => options.prefix.value,
        _OfSettingKind.Never => null,
        _OfSettingKind.Auto => {
            let type_word = if (
                options.hoisted_class_prefix.kind == _OfSettingKind.Always
                    && !options.hoisted_class_prefix.value.is_empty()
            ) {
                options.hoisted_class_prefix.value
            } else {
                "schema"
            };
            _of_auto_prefix(target, type_word, hoisted_classes)
        },
    }
}

function _of_render_literal(lit: reflect.Literal) -> string throws never {
    match (lit.value()) {
        let s: string => "\"" + s + "\"",
        let n: int => n.to_string(),
        let n: bigint => n.to_string() + "n",
        let f: float => f.to_string(),
        let b: bool => b.to_string(),
    }
}

class _OfRenderResult {
    text: string?,
    error: string?,
}

function _of_ok(text: string?) -> _OfRenderResult throws never {
    _OfRenderResult {
        text: text,
        error: null,
    }
}

function _of_err(message: string) -> _OfRenderResult throws never {
    _OfRenderResult {
        text: null,
        error: message,
    }
}

function _of_render_enum(enm: _OfEnum, options: _OfRenderOptions) -> string throws never {
    let display_name = enm.alias ?? enm.name;
    let out = "";
    let doc_sources: string?[] = [enm.description, enm.docstring];
    for (let maybe_doc in doc_sources) {
        if let doc: string = maybe_doc {
            let trimmed = doc.trim();
            if (!trimmed.is_empty()) {
                for (let line in trimmed.lines()) {
                    out = out + "/// " + line + "\n";
                }
            }
        }
    }
    out = out + display_name + "\n----";
    let prefix = match (options.enum_value_prefix.kind) {
        _OfSettingKind.Auto => "- ",
        _OfSettingKind.Always => options.enum_value_prefix.value,
        _OfSettingKind.Never => "",
    };
    let indent = " ".repeat(prefix.length());
    for (let v in enm.values) {
        let value_name = v.alias ?? v.name;
        if let docs: string = _of_rendered_enum_variant_description(v.description, v.docstring) {
            let formatted = docs.replace_all("\r", "").replace_all("\n", "\n" + indent);
            out = out + "\n" + prefix + value_name + ": " + formatted;
        } else {
            out = out + "\n" + prefix + value_name;
        }
    }
    out
}

function _of_render_class_hoisted(
    content: _OutputFormatContent,
    cls: _OfClass,
    options: _OfRenderOptions,
    hoisted_classes: set<string>,
    hoisted_enums: set<string>,
    skip_class_description: bool,
) -> _OfRenderResult throws never {
    let fields_str: string[] = [];
    let quote_fields = options.quote_class_fields.kind == _OfSettingKind.Always
        && options.quote_class_fields.value;
    for (let field in cls.fields) {
        let rendered_ty = _of_render_type_hoisted(
            content,
            _of_to_render_ty(field.field_type),
            options,
            hoisted_classes,
            hoisted_enums,
        );
        if let err: string = rendered_ty.error {
            return _of_err(err);
        }
        let ty_str = rendered_ty.text ?? "unknown";
        if (ty_str.includes("\n")) {
            ty_str = ty_str.replace_all("\n", "\n  ");
        }
        let display_name = field.alias ?? field.name;
        let field_name = if (quote_fields) {
            "\"" + display_name + "\""
        } else {
            display_name
        };

        let hints: string[] = [];
        let seen_hints: set<reflect.Type> = set.new();
        _of_rt_collect_hints(
            content,
            _of_to_render_ty(field.field_type),
            mut hints,
            mut seen_hints,
        );

        let doc_entries: string[] = [];
        let field_docs: string?[] = [field.description, field.docstring];
        for (let maybe_doc in field_docs) {
            if let doc: string = maybe_doc {
                let trimmed = doc.trim();
                if (!trimmed.is_empty()) {
                    doc_entries.push(trimmed);
                }
            }
        }
        for (let h in hints) {
            doc_entries.push(h);
        }
        for (let doc in doc_entries) {
            fields_str.push("  /// " + doc.replace_all("\n", "\n  /// "));
        }
        fields_str.push("  " + field_name + ": " + ty_str + ",");
    }

    let output = "{\n";
    if (!skip_class_description) {
        let wrote_docs = false;
        let cls_docs: string?[] = [cls.description, cls.docstring];
        for (let maybe_doc in cls_docs) {
            if let doc: string = maybe_doc {
                let trimmed = doc.trim();
                if (!trimmed.is_empty()) {
                    wrote_docs = true;
                    for (let line in trimmed.lines()) {
                        output = output + "  /// " + line + "\n";
                    }
                }
            }
        }
        if (wrote_docs) {
            output = output + "\n";
        }
    }
    if (fields_str.is_empty()) {
        output = output + "}";
    } else {
        output = output + fields_str.join("\n") + "\n}";
    }
    _of_ok(output)
}

function _of_render_type_hoisted(
    content: _OutputFormatContent,
    raw_ty: _RenderTy,
    options: _OfRenderOptions,
    hoisted_classes: set<string>,
    hoisted_enums: set<string>,
) -> _OfRenderResult throws never {
    let ty = if (content.shapes.length() == 0) {
        raw_ty.clone()
    } else {
        _of_rt_shown(content, raw_ty)
    };

    let or_splitter = match (options.or_splitter.kind) {
        _OfSettingKind.Always => options.or_splitter.value,
        _ => " or ",
    };

    match (ty) {
        let arr: _RtArray => {
            if (_of_rt_empty(content, arr.inner)) {
                return _of_ok("[]");
            }
            let inner_res = _of_render_type_hoisted(
                content,
                arr.inner,
                options,
                hoisted_classes,
                hoisted_enums,
            );
            if let err: string = inner_res.error {
                return _of_err(err);
            }
            let inner_str = inner_res.text ?? "unknown";
            let is_hoisted = match (arr.inner) {
                let leaf: _RtLeaf => match (leaf.ty.kind()) {
                    let _: reflect.Class | let _: reflect.Interface => {
                        hoisted_classes.has(_of_class_instantiation_key(leaf.ty))
                    },
                    let alias: reflect.TypeAlias => {
                        content.recursive_type_aliases.has(alias.name())
                    },
                    _ => false,
                },
                _ => false,
            };
            let needs_multiline = if (is_hoisted) {
                false
            } else {
                match (arr.inner) {
                    let leaf: _RtLeaf => match (leaf.ty.kind()) {
                        let p: reflect.Primitive => match (p.kind()) {
                            reflect.primitive.Kind.String
                            | reflect.primitive.Kind.Int
                            | reflect.primitive.Kind.Float
                            | reflect.primitive.Kind.Bool
                            | reflect.primitive.Kind.Null => false,
                            _ => true,
                        },
                        let enm: reflect.Enum => {
                            hoisted_enums.has(enm.name()) || inner_str.byte_length() > 15
                        },
                        let _: reflect.Tuple => inner_str.includes("\n"),
                        _ => true,
                    },
                    let u: _RtUnion => {
                        let all_non_prim = true;
                        for (let item in u.members) {
                            if (_of_rt_is_inline_prim(item)) {
                                all_non_prim = false;
                                break;
                            }
                        }
                        all_non_prim
                    },
                    _ => true,
                }
            };
            if (needs_multiline) {
                _of_ok("[\n  " + inner_str.replace_all("\n", "\n  ") + "\n]")
            } else {
                let is_union = match (arr.inner) {
                    let _: _RtUnion => true,
                    _ => false,
                };
                if (is_union) {
                    _of_ok("(" + inner_str + ")[]")
                } else {
                    _of_ok(inner_str + "[]")
                }
            }
        },
        let m: _RtMap => {
            if (_of_rt_empty(content, m.value)) {
                return _of_ok("{}");
            }
            let key_res = _of_render_type_hoisted(
                content,
                _of_to_render_ty(m.key),
                options,
                hoisted_classes,
                hoisted_enums,
            );
            if let err: string = key_res.error {
                return _of_err(err);
            }
            let val_res =
                _of_render_type_hoisted(content, m.value, options, hoisted_classes, hoisted_enums);
            if let err: string = val_res.error {
                return _of_err(err);
            }
            let key_str = key_res.text ?? "string";
            let val_str = val_res.text ?? "unknown";
            match (options.map_style) {
                _OfMapStyle.TypeParameters => _of_ok("map<" + key_str + ", " + val_str + ">"),
                _OfMapStyle.ObjectLiteral => _of_ok("{ \"<" + key_str + ">\": " + val_str + " }"),
            }
        },
        let u: _RtUnion => {
            let value_variants: _RenderTy[] = [];
            let null_variants: _RenderTy[] = [];
            for (let v in u.members) {
                if (!_of_rt_fillable(content, v)) {
                    continue;
                }
                if (_of_rt_is_null(v)) {
                    null_variants.push(move v);
                } else {
                    value_variants.push(move v);
                }
            }
            let ordered: _RenderTy[] = [];
            for (let v in value_variants) {
                ordered.push(move v);
            }
            for (let v in null_variants) {
                ordered.push(move v);
            }
            let rendered: string[] = [];
            for (let v in ordered) {
                let res =
                    _of_render_type_hoisted(content, v, options, hoisted_classes, hoisted_enums);
                if let err: string = res.error {
                    return _of_err(err);
                }
                if let text: string = res.text {
                    rendered.push(text);
                }
            }
            _of_ok(rendered.join(or_splitter))
        },
        let leaf: _RtLeaf => match (leaf.ty.kind()) {
            let p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.String => _of_ok("string"),
                reflect.primitive.Kind.Int => _of_ok("int"),
                reflect.primitive.Kind.Bigint => _of_ok("bigint"),
                reflect.primitive.Kind.Float => _of_ok("float"),
                reflect.primitive.Kind.Bool => _of_ok("bool"),
                reflect.primitive.Kind.Null => _of_ok(_of_rendered_null_type(options)),
                reflect.primitive.Kind.Uint8Array => {
                    _of_err("Type 'uint8array' is not supported in outputs")
                },
                reflect.primitive.Kind.Type => {
                    _of_err("Type 'reflect.Type' is not supported in outputs")
                },
                reflect.primitive.Kind.Resource => {
                    _of_err("Type 'ai.Resource' is not supported in outputs")
                },
                reflect.primitive.Kind.PromptAst => {
                    _of_err("Type 'ai.Prompt' is not supported in outputs")
                },
                _ => _of_err(
                    "Type '" + leaf.ty.to_string() + "' is not supported in outputs",
                ),
            },
            let tup: reflect.Tuple => {
                let rendered: string[] = [];
                let any_multiline = false;
                for (let item in tup.element_types()) {
                    let res = _of_render_type_hoisted(
                        content,
                        _of_to_render_ty(item),
                        options,
                        hoisted_classes,
                        hoisted_enums,
                    );
                    if let err: string = res.error {
                        return _of_err(err);
                    }
                    let text = res.text ?? "unknown";
                    if (text.includes("\n")) {
                        any_multiline = true;
                    }
                    rendered.push(text);
                }
                if (any_multiline) {
                    let indented: string[] = [];
                    for (let item in rendered) {
                        indented.push(item.replace_all("\n", "\n  "));
                    }
                    _of_ok("[\n  " + indented.join(",\n  ") + "\n]")
                } else {
                    _of_ok("[" + rendered.join(", ") + "]")
                }
            },
            let enm: reflect.Enum => {
                let display_name = enm.name();
                if (hoisted_enums.has(display_name)) {
                    let shown_name = if let enm_def: _OfEnum = content.enums.get(display_name) {
                        enm_def.alias ?? display_name
                    } else {
                        display_name
                    };
                    _of_ok(shown_name)
                } else if let enm_def: _OfEnum = content.enums.get(display_name) {
                    let values: string[] = [];
                    for (let v in enm_def.values) {
                        values.push("'" + (v.alias ?? v.name) + "'");
                    }
                    _of_ok(values.join(or_splitter))
                } else {
                    _of_ok(display_name)
                }
            },
            let cls: reflect.Class => {
                let class_key = _of_class_instantiation_key(leaf.ty);
                let base_name = cls.declaration_name();
                if (hoisted_classes.has(class_key)) {
                    let def = content.classes.get(class_key) ?? content.classes.get(base_name);
                    return _of_ok(_of_rendered_hoisted_class_name(leaf.ty, def));
                }
                if let mk: _MediaKind = content.media_kind(leaf.ty) {
                    return _of_ok(_of_media_kind_str(mk));
                }
                if let cls_def: _OfClass = content.classes.get(class_key)
                    ?? content.classes.get(base_name)
                {
                    _of_render_class_hoisted(
                        content,
                        cls_def,
                        options,
                        hoisted_classes,
                        hoisted_enums,
                        false,
                    )
                } else {
                    _of_ok(class_key)
                }
            },
            let iface: reflect.Interface => {
                let class_key = _of_class_instantiation_key(leaf.ty);
                let base_name = iface.declaration_name();
                if (hoisted_classes.has(class_key)) {
                    let def = content.classes.get(class_key) ?? content.classes.get(base_name);
                    return _of_ok(_of_rendered_hoisted_class_name(leaf.ty, def));
                }
                if let cls_def: _OfClass = content.classes.get(class_key)
                    ?? content.classes.get(base_name)
                {
                    _of_render_class_hoisted(
                        content,
                        cls_def,
                        options,
                        hoisted_classes,
                        hoisted_enums,
                        false,
                    )
                } else {
                    _of_ok(class_key)
                }
            },
            let lit: reflect.Literal => _of_ok(_of_render_literal(lit)),
            let alias: reflect.TypeAlias => _of_ok(alias.name()),
            _ => _of_err(
                "Type '" + leaf.ty.to_string() + "' is not supported in outputs",
            ),
        },
    }
}

function _of_render_impl(
    content: _OutputFormatContent,
    options: _OfRenderOptions,
) -> _OfRenderResult throws never {
    if let err: string = content.build_error {
        return _of_err(err);
    }

    let answerable = _of_rt_answerable(content, _of_to_render_ty(content.target));
    let hints: string[] = [];
    let seen_hints: set<reflect.Type> = set.new();
    _of_rt_collect_hints(content, answerable, mut hints, mut seen_hints);
    let target = _of_rt_shown(content, answerable);

    if (options.prefix.kind == _OfSettingKind.Auto) {
        if let instruction: string = _of_media_output_instruction(content, target, options) {
            return _of_ok(instruction);
        }
    }

    // String target with auto prefix returns only shape hints (or empty).
    let target_is_string = match (target) {
        let leaf: _RtLeaf => match (leaf.ty.kind()) {
            let p: reflect.Primitive => p.kind() == reflect.primitive.Kind.String,
            _ => false,
        },
        _ => false,
    };
    if (target_is_string && options.prefix.kind == _OfSettingKind.Auto) {
        if (hints.is_empty()) {
            return _of_ok(null);
        }
        return _of_ok(hints.join("\n"));
    }

    // Opaque `baml.json.json` alias always asks for arbitrary valid JSON.
    let target_is_json_alias = match (target) {
        let leaf: _RtLeaf => match (leaf.ty.kind()) {
            let alias: reflect.TypeAlias => _of_is_json_alias(alias),
            _ => false,
        },
        _ => false,
    };
    if (target_is_json_alias) {
        return _of_ok("Respond with valid JSON.");
    }

    let hoisted_classes = _of_compute_hoisted_classes(content, options);
    let hoisted_enums = _of_compute_hoisted_enums(content, options);
    if let err: string = _of_validate_hoisted_definition_names(
        content,
        hoisted_classes,
        hoisted_enums,
    ) {
        return _of_err(err);
    }

    let prefix = _of_get_prefix(target, options, hoisted_classes);

    // Simple primitives (int, bigint, float, bool) with Auto prefix: the prefix
    // IS the full message (plus any shape hints).
    let target_is_simple_non_string_prim = match (target) {
        let leaf: _RtLeaf => match (leaf.ty.kind()) {
            let p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.Bool => true,
                _ => false,
            },
            _ => false,
        },
        _ => false,
    };
    if (target_is_simple_non_string_prim && options.prefix.kind == _OfSettingKind.Auto) {
        if let p: string = prefix {
            if (hints.is_empty()) {
                return _of_ok(p);
            }
            let lines: string[] = [p];
            for (let h in hints) {
                lines.push(h);
            }
            return _of_ok(lines.join("\n"));
        }
        return _of_ok(null);
    }

    let target_enum_name: string? = match (target) {
        let leaf: _RtLeaf => match (leaf.ty.kind()) {
            let enm: reflect.Enum => enm.name(),
            _ => null,
        },
        _ => null,
    };
    let target_is_hoisted_enum = if let ename: string = target_enum_name {
        hoisted_enums.has(ename)
    } else {
        false
    };

    // Render hoisted enum definitions.
    let enum_definitions: string[] = [];
    for (let name in hoisted_enums) {
        if let enm: _OfEnum = content.enums.get(name) {
            let enum_str = _of_render_enum(enm, options);
            if (target_is_hoisted_enum && target_enum_name == name) {
                if let p: string = prefix {
                    enum_definitions.push(p + enum_str);
                } else {
                    enum_definitions.push(enum_str);
                }
            } else {
                enum_definitions.push(enum_str);
            }
        }
    }

    // Render hoisted class definitions.
    let class_defs: string[] = [];
    let hoisted_prefix = if (
        options.hoisted_class_prefix.kind == _OfSettingKind.Always
            && !options.hoisted_class_prefix.value.is_empty()
    ) {
        options.hoisted_class_prefix.value + " "
    } else {
        ""
    };
    for (let name in hoisted_classes) {
        if let cls: _OfClass = content.classes.get(name) {
            let body_res = _of_render_class_hoisted(
                content,
                cls,
                options,
                hoisted_classes,
                hoisted_enums,
                true,
            );
            if let err: string = body_res.error {
                return _of_err(err);
            }
            let body = body_res.text ?? "{}";
            let display_name = _of_rendered_hoisted_definition_name(name, cls);
            let def = "";
            let cls_docs: string?[] = [cls.description, cls.docstring];
            for (let maybe_doc in cls_docs) {
                if let doc: string = maybe_doc {
                    let trimmed = doc.trim();
                    if (!trimmed.is_empty()) {
                        for (let line in trimmed.lines()) {
                            def = def + "/// " + line + "\n";
                        }
                    }
                }
            }
            def = def + hoisted_prefix + display_name + " " + body;
            class_defs.push(def);
        }
    }

    // Render hoisted recursive type alias definitions.
    let alias_defs: string[] = [];
    for (let (let alias_name, let target_ty) in content.recursive_type_aliases.entries()) {
        let target_res = _of_render_type_hoisted(
            content,
            _of_to_render_ty(target_ty),
            options,
            hoisted_classes,
            hoisted_enums,
        );
        if let err: string = target_res.error {
            return _of_err(err);
        }
        let target_str = target_res.text ?? "unknown";
        alias_defs.push(hoisted_prefix + alias_name + " = " + target_str);
    }

    // Render the target type itself.
    let message_res = match (target) {
        let leaf: _RtLeaf => match (leaf.ty.kind()) {
            let cls: reflect.Class => {
                let class_key = _of_class_instantiation_key(leaf.ty);
                if (hoisted_classes.has(class_key)) {
                    let def = content.classes.get(class_key)
                        ?? content.classes.get(cls.declaration_name());
                    _of_ok(_of_rendered_hoisted_class_name(leaf.ty, def))
                } else {
                    _of_render_type_hoisted(
                        content,
                        target,
                        options,
                        hoisted_classes,
                        hoisted_enums,
                    )
                }
            },
            let iface: reflect.Interface => {
                let class_key = _of_class_instantiation_key(leaf.ty);
                if (hoisted_classes.has(class_key)) {
                    let def = content.classes.get(class_key)
                        ?? content.classes.get(iface.declaration_name());
                    _of_ok(_of_rendered_hoisted_class_name(leaf.ty, def))
                } else {
                    _of_render_type_hoisted(
                        content,
                        target,
                        options,
                        hoisted_classes,
                        hoisted_enums,
                    )
                }
            },
            let enm: reflect.Enum => {
                if (target_is_hoisted_enum) {
                    _of_ok(null)
                } else if let enm_def: _OfEnum = content.enums.get(enm.name()) {
                    _of_ok(_of_render_enum(enm_def, options))
                } else {
                    _of_ok(enm.name())
                }
            },
            let alias: reflect.TypeAlias => _of_ok(alias.name()),
            _ => _of_render_type_hoisted(content, target, options, hoisted_classes, hoisted_enums),
        },
        _ => _of_render_type_hoisted(content, target, options, hoisted_classes, hoisted_enums),
    };
    if let err: string = message_res.error {
        return _of_err(err);
    }
    let message = message_res.text;

    // Assemble final output.
    let output = "";
    if (!enum_definitions.is_empty()) {
        output = output + enum_definitions.join("\n\n");
        if (!target_is_hoisted_enum) {
            output = output + "\n\n";
        }
    }
    if (!class_defs.is_empty()) {
        output = output + class_defs.join("\n\n") + "\n\n";
    }
    if (!alias_defs.is_empty()) {
        output = output + alias_defs.join("\n") + "\n\n";
    }
    if let p: string = prefix {
        if (!target_is_hoisted_enum) {
            output = output + p;
        }
    }
    if (message != null && !hints.is_empty()) {
        while (output.ends_with(" ")) {
            output = output.slice(0, output.length() - 1);
        }
        if (!output.is_empty() && !output.ends_with("\n")) {
            output = output + "\n";
        }
        for (let hint in hints) {
            for (let line in hint.lines()) {
                output = output + "/// " + line + "\n";
            }
        }
    }
    if let t: string = message {
        output = output + t;
    }
    while (output.ends_with("\n")) {
        output = output.slice(0, output.length() - 1);
    }
    if (output.is_empty()) {
        _of_ok(null)
    } else {
        _of_ok(output)
    }
}

function _render_output_format_default(return_type: reflect.Type) -> string throws never {
    let content = _build_output_format_content(return_type);
    let res = _of_render_impl(content, _of_default_render_options());
    if (res.error != null) {
        return "";
    }
    res.text ?? ""
}

function _render_output_format_handle(
    content: _OutputFormatContent,
    prefix: string | null | OutputFormatDefault,
    or_splitter: string | OutputFormatDefault,
    enum_value_prefix: string | null | OutputFormatDefault,
    hoisted_class_prefix: string | null | OutputFormatDefault,
    always_hoist_enums: bool | OutputFormatDefault,
    quote_class_fields: bool | OutputFormatDefault,
    hoist_classes: bool | "auto" | string[] | OutputFormatDefault,
    map_style: "angle" | "object" | OutputFormatDefault,
    render_null_as: string | null | OutputFormatDefault,
) -> string throws never {
    let options = _OfRenderOptions {
        prefix: match (prefix) {
            let s: string => _OfStringSetting {
                kind: _OfSettingKind.Always,
                value: s,
            },
            null => _OfStringSetting {
                kind: _OfSettingKind.Never,
                value: "",
            },
            OutputFormatDefault.Auto => _OfStringSetting {
                kind: _OfSettingKind.Auto,
                value: "",
            },
        },
        or_splitter: match (or_splitter) {
            let s: string => _OfStringSetting {
                kind: _OfSettingKind.Always,
                value: s,
            },
            OutputFormatDefault.Auto => _OfStringSetting {
                kind: _OfSettingKind.Auto,
                value: "",
            },
        },
        enum_value_prefix: match (enum_value_prefix) {
            let s: string => _OfStringSetting {
                kind: _OfSettingKind.Always,
                value: s,
            },
            null => _OfStringSetting {
                kind: _OfSettingKind.Never,
                value: "",
            },
            OutputFormatDefault.Auto => _OfStringSetting {
                kind: _OfSettingKind.Auto,
                value: "",
            },
        },
        hoisted_class_prefix: match (hoisted_class_prefix) {
            let s: string => _OfStringSetting {
                kind: _OfSettingKind.Always,
                value: s,
            },
            null => _OfStringSetting {
                kind: _OfSettingKind.Never,
                value: "",
            },
            OutputFormatDefault.Auto => _OfStringSetting {
                kind: _OfSettingKind.Auto,
                value: "",
            },
        },
        hoist_classes: match (hoist_classes) {
            let b: bool => {
                if (b) {
                    _OfHoistClasses {
                        kind: _OfHoistClassesKind.All,
                        subset: [],
                    }
                } else {
                    _OfHoistClasses {
                        kind: _OfHoistClassesKind.Auto,
                        subset: [],
                    }
                }
            },
            "auto" | OutputFormatDefault.Auto => _OfHoistClasses {
                kind: _OfHoistClassesKind.Auto,
                subset: [],
            },
            let classes: string[] => _OfHoistClasses {
                kind: _OfHoistClassesKind.Subset,
                subset: classes.clone(),
            },
        },
        always_hoist_enums: match (always_hoist_enums) {
            let b: bool => _OfBoolSetting {
                kind: _OfSettingKind.Always,
                value: b,
            },
            OutputFormatDefault.Auto => _OfBoolSetting {
                kind: _OfSettingKind.Auto,
                value: false,
            },
        },
        map_style: match (map_style) {
            "angle" => _OfMapStyle.TypeParameters,
            "object" | OutputFormatDefault.Auto => _OfMapStyle.ObjectLiteral,
        },
        quote_class_fields: match (quote_class_fields) {
            let b: bool => _OfBoolSetting {
                kind: _OfSettingKind.Always,
                value: b,
            },
            OutputFormatDefault.Auto => _OfBoolSetting {
                kind: _OfSettingKind.Auto,
                value: false,
            },
        },
        // `null` renders as the default spelling: there is no "never".
        render_null_as: match (render_null_as) {
            let s: string => _OfStringSetting {
                kind: _OfSettingKind.Always,
                value: s,
            },
            null | OutputFormatDefault.Auto => _OfStringSetting {
                kind: _OfSettingKind.Auto,
                value: "",
            },
        },
    };
    let res = _of_render_impl(content, options);
    if let err: string = res.error {
        baml.sys.panic(err);
    }
    res.text ?? ""
}
