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
        borrow _: reflect.Class => {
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
    if (borrow json_alias: reflect.TypeAlias = reflect.Type.of<baml.json.json>().as_type_alias()) {
        return alias.same_declaration(json_alias);
    }
    alias.name() == "baml.json.json"
}

function _of_llm_shape(ty: reflect.Type) -> reflect.Type? throws never {
    match (ty.kind()) {
        borrow _: reflect.Class => {
            if (_of_media_kind(ty) != null) {
                return null;
            }
            ty.associated_type(
                reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
                "Shape",
            )
        },
        borrow _: reflect.Enum => {
            ty.associated_type(
                reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
                "Shape",
            )
        },
        _ => null,
    }
}

function _of_llm_shape_hint(ty: reflect.Type) -> string? throws never {
    own raw: string? = match (ty.kind()) {
        borrow cls: reflect.Class => match (cls.tag<sap.Description>()) {
            borrow d: sap.Description => d.text,
            null => null,
        },
        borrow enm: reflect.Enum => match (enm.tag<sap.Description>()) {
            borrow d: sap.Description => d.text,
            null => null,
        },
        _ => null,
    };
    if (borrow text: string = raw) {
        own trimmed = text.trim();
        if (!trimmed.is_empty()) {
            return trimmed;
        }
    }
    null
}

function _of_flatten_union_members(ty: reflect.Type) -> reflect.Type[] throws never {
    own out: reflect.Type[] = [];
    _of_collect_union_members(ty, mut out);
    out
}

function _of_collect_union_members(ty: reflect.Type, mut out: reflect.Type[]) -> void throws never {
    match (ty.kind()) {
        borrow u: reflect.Union => {
            for (borrow m in u.member_types()) {
                _of_collect_union_members(m, mut out);
            }
        },
        _ => {
            out.push(ty.as_type());
        },
    }
}

function _of_is_null_ty(ty: reflect.Type) -> bool throws never {
    match (ty.kind()) {
        borrow p: reflect.Primitive => p.kind() == reflect.primitive.Kind.Null,
        _ => false,
    }
}

function _of_alias_list_has(aliases: reflect.TypeAlias[], target: reflect.TypeAlias) -> bool
    throws never
{
    for (borrow existing in aliases) {
        if (existing.same_declaration(target)) {
            return true;
        }
    }
    false
}

function _of_class_instantiation_key(ty: reflect.Type) -> string throws never {
    match (ty.kind()) {
        borrow cls: reflect.Class => {
            own base = cls.declaration_name();
            own args = cls.type_args();
            if (args.is_empty()) {
                base
            } else {
                own parts: string[] = [];
                for (borrow arg in args) {
                    parts.push(arg.to_string());
                }
                base + "<" + parts.join(", ") + ">"
            }
        },
        borrow iface: reflect.Interface => {
            own base = iface.declaration_name();
            own args = iface.type_args();
            if (args.is_empty()) {
                base
            } else {
                own parts: string[] = [];
                for (borrow arg in args) {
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
        borrow a: sap.Alias => a.name,
        null => null,
    }
}

function _of_class_description(cls: reflect.Class) -> string? throws never {
    match (cls.tag<sap.Description>()) {
        borrow d: sap.Description => d.text,
        null => null,
    }
}

function _of_field_alias(field: reflect.class.Field) -> string? throws never {
    match (field.tag<sap.Alias>()) {
        borrow a: sap.Alias => a.name,
        null => null,
    }
}

function _of_field_description(field: reflect.class.Field) -> string? throws never {
    match (field.tag<sap.Description>()) {
        borrow d: sap.Description => d.text,
        null => null,
    }
}

function _of_enum_alias(enm: reflect.Enum) -> string? throws never {
    match (enm.tag<sap.Alias>()) {
        borrow a: sap.Alias => a.name,
        null => null,
    }
}

function _of_enum_description(enm: reflect.Enum) -> string? throws never {
    match (enm.tag<sap.Description>()) {
        borrow d: sap.Description => d.text,
        null => null,
    }
}

function _of_variant_alias(v: reflect.enum.Value) -> string? throws never {
    match (v.tag<sap.Alias>()) {
        borrow a: sap.Alias => a.name,
        null => null,
    }
}

function _of_variant_description(v: reflect.enum.Value) -> string? throws never {
    match (v.tag<sap.Description>()) {
        borrow d: sap.Description => d.text,
        null => null,
    }
}

function _of_has_docs(docs: string?) -> bool throws never {
    if (borrow text: string = docs) {
        !text.trim().is_empty()
    } else {
        false
    }
}

function _of_rendered_enum_variant_description(description: string?, docstring: string?) -> string?
    throws never
{
    own parts: string[] = [];
    if (borrow d: string = description) {
        own trimmed = d.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if (borrow d: string = docstring) {
        own trimmed = d.trim();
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

global _OF_MAX_SHAPED_TYPES = 1024;

class _JsonInhabitance {
    reader: _JsonReader,
    mut bodies: _JsonDefBody[],
    mut status_table: _JsonStatus[],
    mut inhabited_table: bool[],
    mut class_index: map<reflect.Type, int>,
    mut enum_index: map<reflect.Type, int>,
    mut alias_entries: _JsonAliasEntry[],
    mut variants: map<reflect.Type, _JsonVariantInfo[]>,
    mut opaque: map<reflect.Type, _JsonStatus>,
    mut shaped_count: int,

    function _find_alias_index(self, alias: reflect.TypeAlias) -> int? throws never {
        for (borrow entry in self.alias_entries) {
            if (entry.alias.same_declaration(alias)) {
                return entry.index;
            }
        }
        null
    }

    function _insert(mut self, own body: _JsonDefBody) -> int throws never {
        own at = self.bodies.length();
        self.bodies.push(own body);
        self.status_table.push(_JsonStatus.Json);
        self.inhabited_table.push(true);
        at
    }

    function _node(self, ty: reflect.Type) -> _JsonNode throws never {
        match (ty.kind()) {
            borrow p: reflect.Primitive => match (p.kind()) {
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
            borrow _: reflect.Literal => _JsonNodeLeaf {},
            borrow _: reflect.Enum => {
                if (borrow at: int = self.enum_index.get(ty)) {
                    return _JsonNodeDef { index: at };
                }
                if (borrow vs: _JsonVariantInfo[] = self.variants.get(ty)) {
                    if (vs.is_empty()) {
                        return _JsonNodeNever {};
                    }
                    own any_shown = false;
                    for (borrow v in vs) {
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
            borrow ev: reflect.EnumVariant => {
                own enum_ty = ev.enum_type().as_type();
                if (borrow vs: _JsonVariantInfo[] = self.variants.get(enum_ty)) {
                    own vname = ev.name();
                    own shown = false;
                    for (borrow v in vs) {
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
            borrow _: reflect.Function => _JsonNodeNoJson {},
            borrow _: reflect.Interface
                | borrow _: reflect.GenericInterface | borrow _: reflect.GenericClass => {
                match (self.opaque.get(ty)) {
                    _JsonStatus.NoJson => _JsonNodeNoJson {},
                    _JsonStatus.Empty => _JsonNodeNever {},
                    _ => _JsonNodeLeaf {},
                }
            },
            borrow _: reflect.Union => _JsonNodeUnion {
                members: _of_flatten_union_members(ty),
            },
            borrow arr: reflect.Array => _JsonNodeContainer {
                inner: arr.element_type(),
            },
            borrow m: reflect.Map => _JsonNodeContainer {
                inner: m.value_type(),
            },
            borrow tup: reflect.Tuple => _JsonNodeProduct {
                elements: tup.element_types(),
            },
            borrow _: reflect.Class => {
                if (borrow st: _JsonStatus = self.opaque.get(ty)) {
                    return match (st) {
                        _JsonStatus.NoJson => _JsonNodeNoJson {},
                        _JsonStatus.Empty => _JsonNodeNever {},
                        _JsonStatus.Json => _JsonNodeLeaf {},
                    };
                }
                if (borrow at: int = self.class_index.get(ty)) {
                    return _JsonNodeDef { index: at };
                }
                _JsonNodeLeaf {}
            },
            borrow alias: reflect.TypeAlias => {
                if (borrow at: int = self._find_alias_index(alias)) {
                    return _JsonNodeDef { index: at };
                }
                _JsonNodeLeaf {}
            },
        }
    }

    function inhabited(self, ty: reflect.Type) -> bool throws never {
        match (self._node(ty)) {
            borrow _: _JsonNodeLeaf | borrow _: _JsonNodeNoJson | borrow _: _JsonNodeContainer => true,
            borrow _: _JsonNodeNever => false,
            borrow u: _JsonNodeUnion => {
                for (borrow m in u.members) {
                    if (self.inhabited(m)) {
                        return true;
                    }
                }
                false
            },
            borrow p: _JsonNodeProduct => {
                for (borrow elem in p.elements) {
                    if (!self.inhabited(elem)) {
                        return false;
                    }
                }
                true
            },
            borrow d: _JsonNodeDef => self.inhabited_table[d.index],
        }
    }

    function status(self, ty: reflect.Type) -> _JsonStatus throws never {
        if (!self.inhabited(ty)) {
            return _JsonStatus.Empty;
        }
        match (self._node(ty)) {
            borrow _: _JsonNodeLeaf => _JsonStatus.Json,
            borrow _: _JsonNodeNoJson => _JsonStatus.NoJson,
            borrow _: _JsonNodeNever => _JsonStatus.Empty,
            borrow u: _JsonNodeUnion => {
                for (borrow m in u.members) {
                    if (self.status(m) == _JsonStatus.Json) {
                        return _JsonStatus.Json;
                    }
                }
                _JsonStatus.NoJson
            },
            borrow c: _JsonNodeContainer => match (self.status(c.inner)) {
                _JsonStatus.Json | _JsonStatus.Empty => _JsonStatus.Json,
                _JsonStatus.NoJson => _JsonStatus.NoJson,
            },
            borrow p: _JsonNodeProduct => {
                for (borrow elem in p.elements) {
                    if (self.status(elem) != _JsonStatus.Json) {
                        return _JsonStatus.NoJson;
                    }
                }
                _JsonStatus.Json
            },
            borrow d: _JsonNodeDef => self.status_table[d.index],
        }
    }

    function _body_inhabited(self, at: int) -> bool throws never {
        match (self.bodies[at]) {
            borrow cls: _JsonDefClass => {
                for (borrow ft in cls.fields) {
                    if (!self.inhabited(ft)) {
                        return false;
                    }
                }
                true
            },
            borrow alias: _JsonDefAlias => self.inhabited(alias.target),
            borrow shaped: _JsonDefShaped => self.inhabited(shaped.target),
            borrow _: _JsonDefRuntimeOwned => true,
        }
    }

    function _body_status(self, at: int) -> _JsonStatus throws never {
        match (self.bodies[at]) {
            borrow cls: _JsonDefClass => {
                if (cls.has_unfillable) {
                    return _JsonStatus.NoJson;
                }
                for (borrow ft in cls.fields) {
                    if (self.status(ft) != _JsonStatus.Json) {
                        return _JsonStatus.NoJson;
                    }
                }
                _JsonStatus.Json
            },
            borrow alias: _JsonDefAlias => self.status(alias.target),
            borrow shaped: _JsonDefShaped => self.status(shaped.target),
            borrow _: _JsonDefRuntimeOwned => _JsonStatus.NoJson,
        }
    }

    function _finite(self, ty: reflect.Type, finite_table: bool[]) -> bool throws never {
        match (self._node(ty)) {
            borrow _: _JsonNodeLeaf | borrow _: _JsonNodeContainer => true,
            borrow _: _JsonNodeNoJson | borrow _: _JsonNodeNever => false,
            borrow u: _JsonNodeUnion => {
                for (borrow m in u.members) {
                    if (self.status(m) == _JsonStatus.Json && self._finite(m, finite_table)) {
                        return true;
                    }
                }
                false
            },
            borrow p: _JsonNodeProduct => {
                for (borrow elem in p.elements) {
                    if (!self._finite(elem, finite_table)) {
                        return false;
                    }
                }
                true
            },
            borrow d: _JsonNodeDef => finite_table[d.index],
        }
    }

    function _body_finite(self, at: int, finite_table: bool[]) -> bool throws never {
        match (self.bodies[at]) {
            borrow cls: _JsonDefClass => {
                if (cls.has_unfillable) {
                    return false;
                }
                for (borrow ft in cls.fields) {
                    if (!self._finite(ft, finite_table)) {
                        return false;
                    }
                }
                true
            },
            borrow alias: _JsonDefAlias => self._finite(alias.target, finite_table),
            borrow shaped: _JsonDefShaped => self._finite(shaped.target, finite_table),
            borrow _: _JsonDefRuntimeOwned => false,
        }
    }

    function solve(mut self) -> void throws never {
        own count = self.bodies.length();
        // Greatest fixpoint of "has a value".
        while (true) {
            own changed = false;
            for (own at = 0; at < count; at += 1) {
                if (self.inhabited_table[at] && !self._body_inhabited(at)) {
                    self.inhabited_table[at] = false;
                    changed = true;
                }
            }
            if (!changed) {
                break;
            }
        }
        for (own at = 0; at < count; at += 1) {
            self.status_table[at] = if (self.inhabited_table[at]) {
                _JsonStatus.Json
            } else {
                _JsonStatus.Empty
            };
        }

        while (true) {
            // Greatest fixpoint of `Json` among inhabited definitions.
            while (true) {
                own changed = false;
                for (own at = 0; at < count; at += 1) {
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
            own finite_table = baml.Array.filled(count, false);
            while (true) {
                own changed = false;
                for (own at = 0; at < count; at += 1) {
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
            own cyclic: int[] = [];
            for (own at = 0; at < count; at += 1) {
                if (self.status_table[at] == _JsonStatus.Json && !finite_table[at]) {
                    cyclic.push(at);
                }
            }
            if (cyclic.is_empty()) {
                break;
            }
            for (borrow at in cyclic) {
                self.status_table[at] = _JsonStatus.NoJson;
            }
        }
    }
}

function _of_is_media_for_reader(ty: reflect.Type, reader: _JsonReader) -> bool throws never {
    match (_of_media_kind(ty)) {
        null => false,
        borrow kind: _MediaKind => match (reader) {
            _JsonReader.Render => true,
            _JsonReader.Schema => kind != _MediaKind.Generic,
        },
    }
}

function _of_check_schema_map_keys(key: reflect.Type) -> void throws baml.errors.Unsupported {
    own members = _of_flatten_union_members(key);
    if (members.is_empty()) {
        throw baml.errors.Unsupported {
            message: "json_schema: map key type `"
                + key.to_string()
                + "` has no JSON object key form; a key type must be string, int, bigint, bool, enum, or literals thereof",
        };
    }
    for (borrow member in members) {
        own ok = match (member.kind()) {
            borrow p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.String
                | reflect.primitive.Kind.Unknown
                | reflect.primitive.Kind.Never
                | reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Bool => true,
                _ => false,
            },
            borrow lit: reflect.Literal => match (lit.value()) {
                borrow _: string => true,
                borrow _: int => true,
                borrow _: bigint => true,
                borrow _: bool => true,
                _ => false,
            },
            borrow _: reflect.Enum => true,
            borrow _: reflect.EnumVariant => true,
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
        borrow m: reflect.Map => {
            _of_check_schema_map_keys(m.key_type());
        },
        borrow cls: reflect.Class => {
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
        borrow _: reflect.Class => _JsonStatus.Json,
        borrow p: reflect.Primitive => {
            if (p.kind() == reflect.primitive.Kind.Unknown) {
                throw baml.errors.Unsupported {
                    message: "json_schema: `unknown` admits every value, which no schema describes",
                };
            }
            throw baml.errors.Unsupported {
                message: "json_schema: `" + ty.to_string() + "` is not a resolved type",
            };
        },
        borrow _: reflect.Interface | borrow _: reflect.GenericInterface => {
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
    own cur_growth = 0;
    own distinct_classes: reflect.Class[] = [];
    own budget = 0;
    for (borrow frame in within_classes) {
        if (!frame.type_args.is_empty()) {
            own seen = false;
            for (borrow existing in distinct_classes) {
                if (existing.same_declaration(frame.cls)) {
                    seen = true;
                    break;
                }
            }
            if (!seen) {
                distinct_classes.push(frame.cls.clone());
                budget += frame.type_args.length() + frame.generic_refs;
            }
        }
        if (frame.cls.same_declaration(cls)) {
            if (
                cur_depth > frame.max_arg_depth
                    && _of_args_strictly_embed_under_ctor(cur_args, frame.type_args)
            ) {
                own step = frame.growth_steps + 1;
                if (step > cur_growth) {
                    cur_growth = step;
                }
            }
        }
    }
    own seen_cur = false;
    for (borrow existing in distinct_classes) {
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
        borrow p: reflect.Primitive => match (p.kind()) {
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
        borrow _: reflect.Literal | borrow _: reflect.Array | borrow _: reflect.Map => true,
        borrow enm: reflect.Enum => {
            for (borrow v in enm.values()) {
                if (!v.has_tag<sap.Skip>()) {
                    return true;
                }
            }
            false
        },
        borrow _: reflect.EnumVariant => true,
        borrow _: reflect.Union => {
            own members = _of_flatten_union_members(ty);
            for (borrow m in members) {
                if (_of_is_null_ty(m)) {
                    return true;
                }
            }
            for (borrow m in members) {
                if (_of_has_empty_value(m, reader, mut within_classes, mut within_aliases)) {
                    return true;
                }
            }
            false
        },
        borrow cls: reflect.Class => {
            if (_of_is_media_for_reader(ty, reader)) {
                return false;
            }
            for (borrow frame in within_classes) {
                if (frame.ty == ty) {
                    return false;
                }
            }
            if (cls.class_kind() == reflect.class.Kind.Rust) {
                return false;
            }
            own cur_args = cls.type_args();
            own cur_depth = _of_args_max_depth(cur_args);
            own cur_generic_refs = if (cur_args.is_empty()) {
                0
            } else {
                _of_generic_field_count(cls)
            };
            own cur_growth = if (borrow g: int = _of_empty_expansion_growth(
                cls,
                cur_args,
                cur_depth,
                cur_generic_refs,
                within_classes,
            )) {
                g
            } else {
                // Unboundedly expanding generic recursion cannot produce a
                // finite empty value.
                return false;
            };
            within_classes.push(_OfEmptyClassFrame {
                ty: ty.as_type(),
                cls: cls.clone(),
                type_args: own cur_args,
                max_arg_depth: cur_depth,
                growth_steps: cur_growth,
                generic_refs: cur_generic_refs,
            });
            own all = true;
            for (own f in cls.fields()) {
                if (!_of_has_empty_value(f.type, reader, mut within_classes, mut within_aliases)) {
                    all = false;
                    break;
                }
            }
            own _ = within_classes.pop();
            all
        },
        borrow tup: reflect.Tuple => {
            for (borrow elem in tup.element_types()) {
                if (!_of_has_empty_value(elem, reader, mut within_classes, mut within_aliases)) {
                    return false;
                }
            }
            true
        },
        borrow alias: reflect.TypeAlias => {
            if (_of_alias_list_has(within_aliases, alias)) {
                return false;
            }
            within_aliases.push(alias.clone());
            own has = _of_has_empty_value(
                alias.target(),
                reader,
                mut within_classes,
                mut within_aliases,
            );
            own _ = within_aliases.pop();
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
        borrow p: reflect.Primitive => {
            if (p.kind() == reflect.primitive.Kind.Unknown && !analysis.opaque.has(ty)) {
                own st = _of_opaque_status_for_reader(ty, analysis.reader);
                own _ = analysis.opaque.set(ty.as_type(), st);
            }
        },
        borrow _: reflect.Interface | borrow _: reflect.GenericInterface | borrow _: reflect.GenericClass =>
            {
                if (!analysis.opaque.has(ty)) {
                    own st = _of_opaque_status_for_reader(ty, analysis.reader);
                    own _ = analysis.opaque.set(ty.as_type(), st);
                }
            },
        borrow enm: reflect.Enum => {
            if (analysis.enum_index.has(ty) || analysis.variants.has(ty)) {
                return;
            }
            if (borrow shape: reflect.Type = _of_llm_shape(ty)) {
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
                own at = analysis._insert(_JsonDefShaped { target: shape.as_type() });
                own _ = analysis.enum_index.set(ty.as_type(), at);
                _of_json_discover(mut analysis, shape, mut ancestry);
                return;
            }
            own vs: _JsonVariantInfo[] = [];
            for (borrow v in enm.values()) {
                vs.push(_JsonVariantInfo {
                    name: v.name,
                    skip: v.has_tag<sap.Skip>(),
                });
            }
            own _ = analysis.variants.set(ty.as_type(), own vs);
        },
        borrow ev: reflect.EnumVariant => {
            own enm = ev.enum_type();
            own enum_ty = enm.as_type();
            if (analysis.enum_index.has(enum_ty) || analysis.variants.has(enum_ty)) {
                return;
            }
            if (borrow shape: reflect.Type = _of_llm_shape(enum_ty)) {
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
                own at = analysis._insert(_JsonDefShaped { target: shape.as_type() });
                own _ = analysis.enum_index.set(own enum_ty, at);
                _of_json_discover(mut analysis, shape, mut ancestry);
                return;
            }
            own vs: _JsonVariantInfo[] = [];
            for (borrow v in enm.values()) {
                vs.push(_JsonVariantInfo {
                    name: v.name,
                    skip: v.has_tag<sap.Skip>(),
                });
            }
            own _ = analysis.variants.set(own enum_ty, own vs);
        },
        borrow _: reflect.Union => {
            for (borrow member in _of_flatten_union_members(ty)) {
                _of_json_discover(mut analysis, member, mut ancestry);
            }
        },
        borrow arr: reflect.Array => {
            _of_json_discover(mut analysis, arr.element_type(), mut ancestry);
        },
        borrow m: reflect.Map => {
            _of_json_discover(mut analysis, m.value_type(), mut ancestry);
        },
        borrow tup: reflect.Tuple => {
            for (borrow elem in tup.element_types()) {
                _of_json_discover(mut analysis, elem, mut ancestry);
            }
        },
        borrow cls: reflect.Class => {
            if (_of_is_media_for_reader(ty, analysis.reader)) {
                if (!analysis.opaque.has(ty)) {
                    own st = _of_opaque_status_for_reader(ty, analysis.reader);
                    own _ = analysis.opaque.set(ty.as_type(), st);
                }
                return;
            }
            if (analysis.class_index.has(ty)) {
                return;
            }
            own cur_args = cls.type_args();
            own cur_depth = _of_args_max_depth(cur_args);
            if (borrow shape: reflect.Type = _of_llm_shape(ty)) {
                if (analysis.shaped_count >= _OF_MAX_SHAPED_TYPES) {
                    throw baml.errors.Unsupported {
                        message: "the `sap.FromLlmOutput` shapes reached from `"
                            + ty.to_string()
                            + "` reach more than "
                            + `${_OF_MAX_SHAPED_TYPES}`
                            + " types",
                    };
                }
                own cur_generic_refs = if (cur_args.is_empty()) {
                    0
                } else {
                    _of_generic_type_count(shape)
                };
                own cur_growth = if (borrow g: int = _of_empty_expansion_growth(
                    cls,
                    cur_args,
                    cur_depth,
                    cur_generic_refs,
                    ancestry,
                )) {
                    g
                } else {
                    throw baml.errors.Unsupported {
                        message: "Non-regular recursive generic class '"
                            + cls.declaration_name()
                            + "' expands through sap.FromLlmOutput shape",
                    };
                };
                analysis.shaped_count += 1;
                own at = analysis._insert(_JsonDefShaped { target: shape.as_type() });
                own _ = analysis.class_index.set(ty.as_type(), at);
                ancestry.push(_OfEmptyClassFrame {
                    ty: ty.as_type(),
                    cls: cls.clone(),
                    type_args: own cur_args,
                    max_arg_depth: cur_depth,
                    growth_steps: cur_growth,
                    generic_refs: cur_generic_refs,
                });
                _of_json_discover(mut analysis, shape, mut ancestry);
                own _ = ancestry.pop();
                return;
            }
            if (cls.class_kind() == reflect.class.Kind.Rust) {
                own at = analysis._insert(_JsonDefRuntimeOwned {});
                own _ = analysis.class_index.set(ty.as_type(), at);
                return;
            }
            own cur_generic_refs = if (cur_args.is_empty()) {
                0
            } else {
                _of_generic_field_count(cls)
            };
            own cur_growth = if (borrow g: int = _of_empty_expansion_growth(
                cls,
                cur_args,
                cur_depth,
                cur_generic_refs,
                ancestry,
            )) {
                g
            } else {
                throw baml.errors.Unsupported {
                    message: "Non-regular recursive generic class '"
                        + cls.declaration_name()
                        + "' expands unboundedly",
                };
            };
            own fields: reflect.Type[] = [];
            own has_unfillable = false;
            for (own f in cls.fields()) {
                if (!f.has_tag<sap.Skip>()) {
                    fields.push(f.type.as_type());
                } else if (!has_unfillable) {
                    own wc: _OfEmptyClassFrame[] = [];
                    own wa: reflect.TypeAlias[] = [];
                    if (!_of_has_empty_value(f.type, analysis.reader, mut wc, mut wa)) {
                        has_unfillable = true;
                    }
                }
            }
            own at = analysis._insert(_JsonDefClass {
                fields: fields.clone(),
                has_unfillable: has_unfillable,
            });
            own _ = analysis.class_index.set(ty.as_type(), at);
            ancestry.push(_OfEmptyClassFrame {
                ty: ty.as_type(),
                cls: cls.clone(),
                type_args: own cur_args,
                max_arg_depth: cur_depth,
                growth_steps: cur_growth,
                generic_refs: cur_generic_refs,
            });
            for (borrow ft in fields) {
                _of_json_discover(mut analysis, ft, mut ancestry);
            }
            own _ = ancestry.pop();
        },
        borrow alias: reflect.TypeAlias => {
            if (analysis._find_alias_index(alias) != null) {
                return;
            }
            own target = alias.target();
            own at = analysis._insert(_JsonDefAlias { target: target.as_type() });
            analysis.alias_entries.push(_JsonAliasEntry {
                alias: alias.clone(),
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
    own class_index: map<reflect.Type, int> = {};
    own enum_index: map<reflect.Type, int> = {};
    own variants: map<reflect.Type, _JsonVariantInfo[]> = {};
    own opaque: map<reflect.Type, _JsonStatus> = {};
    own analysis = _JsonInhabitance {
        reader: reader,
        bodies: [],
        status_table: [],
        inhabited_table: [],
        class_index: own class_index,
        enum_index: own enum_index,
        alias_entries: [],
        variants: own variants,
        opaque: own opaque,
        shaped_count: 0,
    };
    own ancestry: _OfEmptyClassFrame[] = [];
    _of_json_discover(mut analysis, root_ty, mut ancestry);
    analysis.solve();
    analysis
}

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
    if (borrow shape: reflect.Type = _of_llm_shape(ty)) {
        if (seen_shaped.length() >= _OF_MAX_SHAPED_TYPES || !seen_shaped.add(ty.as_type())) {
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
        borrow cls: reflect.Class => {
            if (_of_media_kind(ty) != null) {
                return true;
            }
            if (!seen_classes.add(ty.as_type())) {
                return false;
            }
            if (cls.class_kind() == reflect.class.Kind.Rust) {
                return false;
            }
            for (own f in cls.fields()) {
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
        borrow _: reflect.Union => {
            for (borrow member in _of_flatten_union_members(ty)) {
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
        borrow arr: reflect.Array => {
            _reaches_media_walk(
                arr.element_type(),
                analysis,
                mut seen_classes,
                mut seen_shaped,
                mut seen_aliases,
            )
        },
        borrow m: reflect.Map => {
            _reaches_media_walk(
                m.value_type(),
                analysis,
                mut seen_classes,
                mut seen_shaped,
                mut seen_aliases,
            )
        },
        borrow tup: reflect.Tuple => {
            for (borrow elem in tup.element_types()) {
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
        borrow alias: reflect.TypeAlias => {
            if (_of_alias_list_has(seen_aliases, alias)) {
                return false;
            }
            seen_aliases.push(alias.clone());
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
    own analysis = _of_json_inhabit_of(t, _JsonReader.Schema);
    own seen_classes: set<reflect.Type> = set.new();
    own seen_shaped: set<reflect.Type> = set.new();
    own seen_aliases: reflect.TypeAlias[] = [];
    _reaches_media_walk(t, analysis, mut seen_classes, mut seen_shaped, mut seen_aliases)
}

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
    mut enums: map<string, _OfEnum>,
    mut enum_reference_order: string[],
    mut classes: map<string, _OfClass>,
    target: reflect.Type,
    mut recursive_classes: set<string>,
    mut recursive_type_aliases: map<string, reflect.Type>,
    mut shapes: map<reflect.Type, _OfShaped>,
    mut media: map<reflect.Type, _MediaKind>,
    json: _JsonInhabitance?,
    mut build_error: string?,

    function media_kind(self, ty: reflect.Type) -> _MediaKind? throws never {
        match (ty.kind()) {
            borrow _: reflect.Class => self.media.get(ty),
            _ => null,
        }
    }

    function shaped(self, ty: reflect.Type) -> _OfShaped? lends { self } throws never {
        if (self.shapes.length() == 0) {
            lend null;
        }
        match (ty.kind()) {
            borrow _: reflect.Class | borrow _: reflect.Enum => {
                lend self.shapes.get(ty);
            },
            _ => {
                lend null;
            },
        }
    }

    function fillable(self, ty: reflect.Type) -> bool throws never {
        if (borrow json: _JsonInhabitance = self.json) {
            json.status(ty) == _JsonStatus.Json
        } else {
            true
        }
    }

    function empty(self, ty: reflect.Type) -> bool throws never {
        if (borrow json: _JsonInhabitance = self.json) {
            json.status(ty) == _JsonStatus.Empty
        } else {
            false
        }
    }
}

class _OfExpansion {
    ancestor_ty: reflect.Type,
    instantiation_ty: reflect.Type,
    implements baml.Clone {}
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
    own _ = seen.add(ty.as_type());
    match (ty.kind()) {
        borrow cls: reflect.Class => {
            if (!cls.type_args().is_empty()) {
                own _ = found.add(ty.as_type());
            }
        },
        borrow _: reflect.Union => {
            for (borrow m in _of_flatten_union_members(ty)) {
                _of_collect_generic_classes(m, mut seen, mut seen_aliases, mut found);
            }
        },
        borrow arr: reflect.Array => {
            _of_collect_generic_classes(arr.element_type(), mut seen, mut seen_aliases, mut found);
        },
        borrow m: reflect.Map => {
            _of_collect_generic_classes(m.key_type(), mut seen, mut seen_aliases, mut found);
            _of_collect_generic_classes(m.value_type(), mut seen, mut seen_aliases, mut found);
        },
        borrow tup: reflect.Tuple => {
            for (borrow elem in tup.element_types()) {
                _of_collect_generic_classes(elem, mut seen, mut seen_aliases, mut found);
            }
        },
        borrow iface: reflect.Interface => {
            for (borrow arg in iface.type_args()) {
                _of_collect_generic_classes(arg, mut seen, mut seen_aliases, mut found);
            }
        },
        borrow fn_ty: reflect.Function => {
            for (borrow param in fn_ty.params()) {
                _of_collect_generic_classes(param.type, mut seen, mut seen_aliases, mut found);
            }
            _of_collect_generic_classes(fn_ty.return_type(), mut seen, mut seen_aliases, mut found);
            _of_collect_generic_classes(fn_ty.throws_type(), mut seen, mut seen_aliases, mut found);
        },
        borrow alias: reflect.TypeAlias => {
            if (!_of_alias_list_has(seen_aliases, alias)) {
                seen_aliases.push(alias.clone());
                _of_collect_generic_classes(alias.target(), mut seen, mut seen_aliases, mut found);
                own _ = seen_aliases.pop();
            }
        },
        _ => {},
    }
}

function _of_generic_field_count(cls: reflect.Class) -> int throws never {
    own seen: set<reflect.Type> = set.new();
    own seen_aliases: reflect.TypeAlias[] = [];
    own found: set<reflect.Type> = set.new();
    for (own f in cls.fields()) {
        _of_collect_generic_classes(f.type, mut seen, mut seen_aliases, mut found);
    }
    found.length()
}

function _of_generic_type_count(ty: reflect.Type) -> int throws never {
    own seen: set<reflect.Type> = set.new();
    own seen_aliases: reflect.TypeAlias[] = [];
    own found: set<reflect.Type> = set.new();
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
    own cur_growth = 0;
    own cur_expanded_from: _OfExpansion? = null;
    own distinct_classes: reflect.Class[] = [];
    own budget = 0;
    for (borrow anc in ancestry) {
        if (borrow anc_cls: reflect.Class = anc.cls) {
            if (!anc.type_args.is_empty()) {
                own seen = false;
                for (borrow existing in distinct_classes) {
                    if (existing.same_declaration(anc_cls)) {
                        seen = true;
                        break;
                    }
                }
                if (!seen) {
                    distinct_classes.push(anc_cls.clone());
                    budget += anc.type_args.length() + anc.generic_refs;
                }
            }
            if (anc_cls.same_declaration(cls)) {
                if (
                    cur_depth > anc.max_arg_depth
                        && _of_args_strictly_embed_under_ctor(cur_args, anc.type_args)
                ) {
                    own step = anc.growth_steps + 1;
                    if (step > cur_growth) {
                        cur_growth = step;
                        cur_expanded_from = if (borrow prior: _OfExpansion = anc.expanded_from) {
                            prior.clone()
                        } else {
                            _OfExpansion {
                                ancestor_ty: anc.ty.as_type(),
                                instantiation_ty: ty.as_type(),
                            }
                        };
                    }
                }
            }
        }
    }
    own seen_cur = false;
    for (borrow existing in distinct_classes) {
        if (existing.same_declaration(cls)) {
            seen_cur = true;
            break;
        }
    }
    if (!seen_cur) {
        budget += cur_args.length() + cur_generic_refs;
    }
    if (cur_growth > budget) {
        own report = if (borrow prior: _OfExpansion = cur_expanded_from) {
            prior.clone()
        } else {
            _OfExpansion {
                ancestor_ty: ty.as_type(),
                instantiation_ty: ty.as_type(),
            }
        };
        own err = "Non-regular recursive generic class '"
            + cls.declaration_name()
            + "' expands from '"
            + _of_class_instantiation_key(report.ancestor_ty)
            + "' to '"
            + _of_class_instantiation_key(report.instantiation_ty)
            + "'";
        return _OfExpansionCheck {
            growth_steps: cur_growth,
            expanded_from: own cur_expanded_from,
            error: err,
        };
    }
    _OfExpansionCheck {
        growth_steps: cur_growth,
        expanded_from: own cur_expanded_from,
        error: null,
    }
}

function _of_ctor_depth(
    ty: reflect.Type,
    mut seen_aliases: reflect.TypeAlias[],
    mut memo: map<reflect.Type, int>,
) -> int throws never {
    if (seen_aliases.is_empty()) {
        if (borrow cached: int = memo.get(ty)) {
            return cached;
        }
    }
    own result = match (ty.kind()) {
        borrow _: reflect.Union => {
            own best = 0;
            for (borrow m in _of_flatten_union_members(ty)) {
                own d = _of_ctor_depth(m, mut seen_aliases, mut memo);
                if (d > best) {
                    best = d;
                }
            }
            best
        },
        borrow arr: reflect.Array => 1 + _of_ctor_depth(arr.element_type(), mut seen_aliases, mut memo),
        borrow m: reflect.Map => {
            own kd = _of_ctor_depth(m.key_type(), mut seen_aliases, mut memo);
            own vd = _of_ctor_depth(m.value_type(), mut seen_aliases, mut memo);
            1 + (if (kd > vd) { kd } else { vd })
        },
        borrow tup: reflect.Tuple => {
            own best = 0;
            for (borrow elem in tup.element_types()) {
                own d = _of_ctor_depth(elem, mut seen_aliases, mut memo);
                if (d > best) {
                    best = d;
                }
            }
            1 + best
        },
        borrow cls: reflect.Class => {
            own args = cls.type_args();
            if (args.is_empty()) {
                0
            } else {
                own best = 0;
                for (borrow arg in args) {
                    own d = _of_ctor_depth(arg, mut seen_aliases, mut memo);
                    if (d > best) {
                        best = d;
                    }
                }
                1 + best
            }
        },
        borrow iface: reflect.Interface => {
            own args = iface.type_args();
            if (args.is_empty()) {
                0
            } else {
                own best = 0;
                for (borrow arg in args) {
                    own d = _of_ctor_depth(arg, mut seen_aliases, mut memo);
                    if (d > best) {
                        best = d;
                    }
                }
                1 + best
            }
        },
        borrow fn_ty: reflect.Function => {
            own best = _of_ctor_depth(fn_ty.return_type(), mut seen_aliases, mut memo);
            own td = _of_ctor_depth(fn_ty.throws_type(), mut seen_aliases, mut memo);
            if (td > best) {
                best = td;
            }
            for (borrow param in fn_ty.params()) {
                own pd = _of_ctor_depth(param.type, mut seen_aliases, mut memo);
                if (pd > best) {
                    best = pd;
                }
            }
            1 + best
        },
        borrow alias: reflect.TypeAlias => {
            if (_of_alias_list_has(seen_aliases, alias)) {
                0
            } else {
                seen_aliases.push(alias.clone());
                own d = _of_ctor_depth(alias.target(), mut seen_aliases, mut memo);
                own _ = seen_aliases.pop();
                d
            }
        },
        _ => 0,
    };
    if (seen_aliases.is_empty()) {
        own _ = memo.set(ty.as_type(), result);
    }
    result
}

function _of_args_max_depth(args: reflect.Type[]) -> int throws never {
    own memo: map<reflect.Type, int> = {};
    own seen_aliases: reflect.TypeAlias[] = [];
    own best = 0;
    for (borrow arg in args) {
        own d = _of_ctor_depth(arg, mut seen_aliases, mut memo);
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
    own arg_count = cur_args.length();
    if (anc_args.length() != arg_count) {
        return false;
    }
    for (own i = 0; i < arg_count; i += 1) {
        if (_of_strictly_embeds_under_ctor(cur_args[i], anc_args[i])) {
            return true;
        }
    }
    false
}

function _of_strictly_embeds_under_ctor(haystack: reflect.Type, needle: reflect.Type) -> bool
    throws never
{
    own seen_aliases: reflect.TypeAlias[] = [];
    own seen_top: set<reflect.Type> = set.new();
    own seen_under: set<reflect.Type> = set.new();
    _of_contains_under_ctor(
        haystack,
        needle,
        false,
        mut seen_aliases,
        mut seen_top,
        mut seen_under,
    )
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
            own _ = seen_under.add(haystack.as_type());
        } else {
            if (seen_top.has(haystack)) {
                return false;
            }
            own _ = seen_top.add(haystack.as_type());
        }
    }
    match (haystack.kind()) {
        borrow _: reflect.Union => {
            // Union-only wrapping closes once flattened, so it does not count
            // as constructor growth.
            for (borrow m in _of_flatten_union_members(haystack)) {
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
        borrow arr: reflect.Array => {
            _of_contains_under_ctor(
                arr.element_type(),
                needle,
                true,
                mut seen_aliases,
                mut seen_top,
                mut seen_under,
            )
        },
        borrow m: reflect.Map => {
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
        borrow tup: reflect.Tuple => {
            for (borrow elem in tup.element_types()) {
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
        borrow cls: reflect.Class => {
            for (borrow arg in cls.type_args()) {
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
        borrow iface: reflect.Interface => {
            for (borrow arg in iface.type_args()) {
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
        borrow fn_ty: reflect.Function => {
            for (borrow param in fn_ty.params()) {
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
        borrow alias: reflect.TypeAlias => {
            if (_of_alias_list_has(seen_aliases, alias)) {
                return false;
            }
            seen_aliases.push(alias.clone());
            own found = _of_contains_under_ctor(
                alias.target(),
                needle,
                passed_ctor,
                mut seen_aliases,
                mut seen_top,
                mut seen_under,
            );
            own _ = seen_aliases.pop();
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
    for (own start = 0; start < ancestry.length(); start += 1) {
        if (ancestry[start].ty == ty) {
            own through_class = false;
            for (own i = start; i < ancestry.length(); i += 1) {
                if (!ancestry[i].shaped) {
                    through_class = true;
                    own _ = content.recursive_classes.add(ancestry[i].output_name);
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
    own frame_cls: reflect.Class? = null;
    own frame_args: reflect.Type[] = [];
    own frame_depth = 0;
    own frame_growth = 0;
    own frame_generic_refs = 0;
    own frame_expanded_from: _OfExpansion? = null;
    if (borrow cls: reflect.Class = ty.kind()) {
        own cur_args = cls.type_args();
        own cur_depth = _of_args_max_depth(cur_args);
        own cur_generic_refs = if (cur_args.is_empty()) {
            0
        } else {
            _of_generic_type_count(shape)
        };
        own check =
            _of_check_generic_expansion(ty, cls, cur_args, cur_depth, cur_generic_refs, ancestry);
        if (borrow err: string = check.error) {
            return err;
        }
        frame_cls = cls.clone();
        frame_args = cur_args;
        frame_depth = cur_depth;
        frame_growth = check.growth_steps;
        frame_generic_refs = cur_generic_refs;
        frame_expanded_from = check.expanded_from.clone();
    }
    if (content.shapes.length() >= _OF_MAX_SHAPED_TYPES) {
        return "the `sap.FromLlmOutput` shapes reached from `"
            + ty.to_string()
            + "` reach more than "
            + `${_OF_MAX_SHAPED_TYPES}`
            + " types";
    }
    own _ = content.shapes.set(ty.as_type(), _OfShaped {
        shape: shape.as_type(),
        hint: _of_llm_shape_hint(ty),
    });
    ancestry.push(_OfClassFrame {
        ty: ty.as_type(),
        cls: own frame_cls,
        type_args: own frame_args,
        output_name: ty.to_string(),
        shaped: true,
        max_arg_depth: frame_depth,
        growth_steps: frame_growth,
        generic_refs: frame_generic_refs,
        expanded_from: own frame_expanded_from,
    });
    own err = _of_walk_ty(
        shape,
        mut content,
        mut visited_enums,
        mut visited_aliases,
        mut ancestry,
    );
    own _ = ancestry.pop();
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
        borrow cls: reflect.Class => {
            if (borrow shape: reflect.Type = _of_llm_shape(ty)) {
                return _of_walk_shaped(
                    ty,
                    shape,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                );
            }
            if (borrow kind: _MediaKind = _of_media_kind(ty)) {
                own _ = content.media.set(ty.as_type(), kind);
                return null;
            }
            own output_name = cls.declaration_name();

            for (own start = 0; start < ancestry.length(); start += 1) {
                if (ancestry[start].ty == ty) {
                    for (own i = start; i < ancestry.length(); i += 1) {
                        if (!ancestry[i].shaped) {
                            own _ = content.recursive_classes.add(ancestry[i].output_name);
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
            own cur_args = cls.type_args();
            own cur_depth = _of_args_max_depth(cur_args);
            own cur_generic_refs = if (cur_args.is_empty()) {
                0
            } else {
                _of_generic_field_count(cls)
            };
            own check = _of_check_generic_expansion(
                ty,
                cls,
                cur_args,
                cur_depth,
                cur_generic_refs,
                ancestry,
            );
            if (borrow err: string = check.error) {
                return err;
            }
            own cur_growth = check.growth_steps;
            own cur_expanded_from = check.expanded_from.clone();

            if (cls.class_kind() == reflect.class.Kind.Rust) {
                return null;
            }

            own output_key = _of_class_instantiation_key(ty);

            own fields: _OfClassField[] = [];
            own field_types: reflect.Type[] = [];
            for (own f in cls.fields()) {
                if (!f.has_tag<sap.Skip>()) {
                    fields.push(_OfClassField {
                        name: f.name,
                        alias: _of_field_alias(f),
                        field_type: f.type.as_type(),
                        description: _of_field_description(f),
                        docstring: f.docstring(),
                    });
                    field_types.push(f.type.as_type());
                }
            }

            own _ = content.classes.set(output_key, _OfClass {
                name: output_name,
                alias: _of_class_alias(cls),
                description: _of_class_description(cls),
                docstring: cls.docstring(),
                fields: own fields,
            });

            ancestry.push(_OfClassFrame {
                ty: ty.as_type(),
                cls: cls.clone(),
                type_args: own cur_args,
                output_name: output_key,
                shaped: false,
                max_arg_depth: cur_depth,
                growth_steps: cur_growth,
                generic_refs: cur_generic_refs,
                expanded_from: own cur_expanded_from,
            });
            for (borrow ft in field_types) {
                if (borrow err: string = _of_walk_ty(
                    ft,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                )) {
                    own _ = ancestry.pop();
                    return err;
                }
            }
            own _ = ancestry.pop();
            null
        },
        borrow enm: reflect.Enum => {
            if (borrow shape: reflect.Type = _of_llm_shape(ty)) {
                return _of_walk_shaped(
                    ty,
                    shape,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                );
            }
            if (!visited_enums.add(ty.as_type())) {
                own display = enm.name();
                if (content.enums.has(display)) {
                    own next_order: string[] = [];
                    for (borrow existing in content.enum_reference_order) {
                        if (existing != display) {
                            next_order.push(existing);
                        }
                    }
                    next_order.push(display);
                    content.enum_reference_order = next_order;
                }
                return null;
            }
            own output_name = enm.name();
            own values: _OfEnumValue[] = [];
            for (borrow v in enm.values()) {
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
            own _ = content.enums.set(output_name, _OfEnum {
                name: output_name,
                alias: _of_enum_alias(enm),
                description: _of_enum_description(enm),
                docstring: enm.docstring(),
                values: own values,
            });
            null
        },
        borrow alias: reflect.TypeAlias => {
            if (_of_is_json_alias(alias)) {
                if (!_of_alias_list_has(visited_aliases, alias)) {
                    visited_aliases.push(alias.clone());
                }
                return null;
            }
            if (_of_alias_list_has(visited_aliases, alias)) {
                return null;
            }
            visited_aliases.push(alias.clone());
            own output_name = alias.name();
            own target_ty = alias.target();
            if (content.recursive_type_aliases.has(output_name)) {
                borrow first = content.recursive_type_aliases[output_name];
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
                own _ = content.recursive_type_aliases.set(output_name, target_ty.as_type());
            }
            _of_walk_ty(
                target_ty,
                mut content,
                mut visited_enums,
                mut visited_aliases,
                mut ancestry,
            )
        },
        borrow arr: reflect.Array => {
            _of_walk_ty(
                arr.element_type(),
                mut content,
                mut visited_enums,
                mut visited_aliases,
                mut ancestry,
            )
        },
        borrow tup: reflect.Tuple => {
            for (borrow item in tup.element_types()) {
                if (borrow err: string = _of_walk_ty(
                    item,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                )) {
                    return err;
                }
            }
            null
        },
        borrow m: reflect.Map => {
            if (borrow err: string = _of_walk_ty(
                m.key_type(),
                mut content,
                mut visited_enums,
                mut visited_aliases,
                mut ancestry,
            )) {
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
        borrow _: reflect.Union => {
            for (borrow member in _of_flatten_union_members(ty)) {
                if (!content.fillable(member)) {
                    continue;
                }
                if (borrow err: string = _of_walk_ty(
                    member,
                    mut content,
                    mut visited_enums,
                    mut visited_aliases,
                    mut ancestry,
                )) {
                    return err;
                }
            }
            null
        },
        _ => null,
    }
}

function _of_new_content(target: reflect.Type, own json: _JsonInhabitance?) -> _OutputFormatContent
    throws never
{
    own enums: map<string, _OfEnum> = {};
    own classes: map<string, _OfClass> = {};
    own recursive_classes: set<string> = set.new();
    own recursive_type_aliases: map<string, reflect.Type> = {};
    own shapes: map<reflect.Type, _OfShaped> = {};
    own media: map<reflect.Type, _MediaKind> = {};
    _OutputFormatContent {
        enums: own enums,
        enum_reference_order: [],
        classes: own classes,
        target: target.as_type(),
        recursive_classes: own recursive_classes,
        recursive_type_aliases: own recursive_type_aliases,
        shapes: own shapes,
        media: own media,
        json: own json,
        build_error: null,
    }
}

function _build_output_format_content(return_type: reflect.Type) -> _OutputFormatContent
    throws never
{
    own first = _of_new_content(return_type, null);
    own visited_enums: set<reflect.Type> = set.new();
    own visited_aliases: reflect.TypeAlias[] = [];
    own ancestry: _OfClassFrame[] = [];
    if (borrow err: string = _of_walk_ty(
        return_type,
        mut first,
        mut visited_enums,
        mut visited_aliases,
        mut ancestry,
    )) {
        first.build_error = err;
        return first;
    }
    own json: _JsonInhabitance? = _of_json_inhabit_of(return_type, _JsonReader.Render) catch (_) {
        baml.errors.Unsupported => null,
    };
    if (own analysis: _JsonInhabitance = json) {
        own second = _of_new_content(return_type, own analysis);
        own visited_enums2: set<reflect.Type> = set.new();
        own visited_aliases2: reflect.TypeAlias[] = [];
        own ancestry2: _OfClassFrame[] = [];
        own _ = _of_walk_ty(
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
    implements baml.Clone {}
}

class _RtArray {
    inner: _RenderTy,
    implements baml.Clone {
        function clone(self) -> Self throws never {
            _RtArray { inner: self.inner.clone() }
        }
    }
}

class _RtMap {
    key: reflect.Type,
    value: _RenderTy,
    implements baml.Clone {
        function clone(self) -> Self throws never {
            _RtMap {
                key: self.key.clone(),
                value: self.value.clone(),
            }
        }
    }
}

class _RtUnion {
    members: _RenderTy[],
    implements baml.Clone {
        function clone(self) -> Self throws never {
            _RtUnion {
                members: self.members.clone(),
            }
        }
    }
}

type _RenderTy = _RtLeaf | _RtArray | _RtMap | _RtUnion;

function _of_to_render_ty(ty: reflect.Type) -> _RenderTy throws never {
    match (ty.kind()) {
        borrow arr: reflect.Array => _RtArray {
            inner: _of_to_render_ty(arr.element_type()),
        },
        borrow m: reflect.Map => _RtMap {
            key: m.key_type(),
            value: _of_to_render_ty(m.value_type()),
        },
        borrow _: reflect.Union => {
            own members: _RenderTy[] = [];
            for (borrow m in _of_flatten_union_members(ty)) {
                members.push(_of_to_render_ty(m));
            }
            _RtUnion { members: own members }
        },
        _ => _RtLeaf { ty: ty.as_type() },
    }
}

function _of_rt_fillable(content: _OutputFormatContent, rt: _RenderTy) -> bool throws never {
    match (rt) {
        borrow leaf: _RtLeaf => content.fillable(leaf.ty),
        borrow arr: _RtArray => {
            if (_of_rt_empty(content, arr.inner)) {
                true
            } else {
                _of_rt_fillable(content, arr.inner)
            }
        },
        borrow m: _RtMap => {
            if (_of_rt_empty(content, m.value)) {
                true
            } else {
                _of_rt_fillable(content, m.value)
            }
        },
        borrow u: _RtUnion => {
            for (borrow m in u.members) {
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
        borrow leaf: _RtLeaf => content.empty(leaf.ty),
        borrow _: _RtArray | borrow _: _RtMap => false,
        borrow u: _RtUnion => {
            for (borrow m in u.members) {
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
        borrow u: _RtUnion => {
            own kept: _RenderTy[] = [];
            for (borrow m in u.members) {
                if (_of_rt_fillable(content, m)) {
                    kept.push(_of_rt_answerable(content, m));
                }
            }
            if (kept.is_empty()) {
                rt.clone()
            } else if (kept.length() == 1) {
                kept.pop() ?? rt.clone()
            } else {
                _RtUnion { members: own kept }
            }
        },
        borrow arr: _RtArray => _RtArray {
            inner: _of_rt_answerable(content, arr.inner),
        },
        borrow m: _RtMap => _RtMap {
            key: m.key.as_type(),
            value: _of_rt_answerable(content, m.value),
        },
        borrow leaf: _RtLeaf => _RtLeaf { ty: leaf.ty.as_type() },
    }
}

function _of_rt_shown(content: _OutputFormatContent, rt: _RenderTy) -> _RenderTy throws never {
    match (rt) {
        borrow leaf: _RtLeaf => {
            if (borrow shaped: _OfShaped = content.shaped(leaf.ty)) {
                return _of_rt_shown(content, _of_to_render_ty(shaped.shape));
            }
            _RtLeaf { ty: leaf.ty.as_type() }
        },
        borrow u: _RtUnion => {
            own out: _RenderTy[] = [];
            for (borrow m in u.members) {
                out.push(_of_rt_shown(content, m));
            }
            _RtUnion { members: own out }
        },
        borrow arr: _RtArray => _RtArray {
            inner: _of_rt_shown(content, arr.inner),
        },
        borrow m: _RtMap => _RtMap {
            key: m.key.as_type(),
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
        borrow leaf: _RtLeaf => {
            if (borrow shaped: _OfShaped = content.shaped(leaf.ty)) {
                if (!seen.add(leaf.ty.as_type())) {
                    return;
                }
                if (borrow hint: string = shaped.hint) {
                    if (!hints.includes(hint)) {
                        hints.push(hint);
                    }
                }
                _of_rt_collect_hints(content, _of_to_render_ty(shaped.shape), mut hints, mut seen);
                return;
            }
        },
        borrow u: _RtUnion => {
            for (borrow m in u.members) {
                if (_of_rt_fillable(content, m)) {
                    _of_rt_collect_hints(content, m, mut hints, mut seen);
                }
            }
        },
        borrow arr: _RtArray => {
            _of_rt_collect_hints(content, arr.inner, mut hints, mut seen);
        },
        borrow m: _RtMap => {
            _of_rt_collect_hints(content, m.value, mut hints, mut seen);
        },
    }
}

function _of_rt_is_null(rt: _RenderTy) -> bool throws never {
    match (rt) {
        borrow leaf: _RtLeaf => _of_is_null_ty(leaf.ty),
        _ => false,
    }
}

function _of_rt_is_inline_prim(rt: _RenderTy) -> bool throws never {
    match (rt) {
        borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
            borrow p: reflect.Primitive => match (p.kind()) {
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
        borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
            borrow p: reflect.Primitive => match (p.kind()) {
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
        borrow leaf: _RtLeaf => content.media_kind(leaf.ty),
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
    own kind: _MediaKind? = null;
    own has_null = false;
    for (borrow variant in variants) {
        if (borrow mk: _MediaKind = _of_rt_media_kind(content, variant)) {
            if (borrow prev: _MediaKind = kind) {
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
    borrow variants = match (target) {
        borrow u: _RtUnion => u.members,
        _ => {
            return false;
        },
    };
    own has_string = false;
    own has_image = false;
    for (borrow variant in variants) {
        own is_str = match (variant) {
            borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
                borrow p: reflect.Primitive => p.kind() == reflect.primitive.Kind.String,
                _ => false,
            },
            _ => false,
        };
        if (is_str) {
            has_string = true;
        } else if (_of_rt_is_null(variant)) {} else if (
            _of_rt_media_kind(content, variant) == _MediaKind.Image
        ) {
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
    own null_type = _of_rendered_null_type(options);
    if (borrow kind: _MediaKind = _of_rt_media_kind(content, target)) {
        return "Return an " + _of_media_kind_str(kind) + " output.";
    }
    match (target) {
        borrow u: _RtUnion => {
            if (borrow kind: _MediaKind = _of_nullable_media_union_kind(content, u.members)) {
                return "Return an " + _of_media_kind_str(kind) + " output or " + null_type + ".";
            }
            if (_of_is_text_or_image_union(content, target)) {
                return "Return either text or an image output.";
            }
            null
        },
        borrow arr: _RtArray => {
            if (borrow kind: _MediaKind = _of_rt_media_kind(content, arr.inner)) {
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
    own hoisted: set<string> = set.new();
    own reversed = content.enum_reference_order.reverse();
    own always = options.always_hoist_enums.kind == _OfSettingKind.Always
        && options.always_hoist_enums.value;
    for (borrow name in reversed) {
        if (borrow enm: _OfEnum = content.enums.get(name)) {
            own should_hoist = enm.values.length() > 6
                || _of_has_docs(enm.description)
                || _of_has_docs(enm.docstring)
                || always;
            if (!should_hoist) {
                for (borrow v in enm.values) {
                    if (_of_has_docs(v.description) || _of_has_docs(v.docstring)) {
                        should_hoist = true;
                        break;
                    }
                }
            }
            if (should_hoist) {
                own _ = hoisted.add(name);
            }
        }
    }
    hoisted
}

function _of_compute_hoisted_classes(
    content: _OutputFormatContent,
    options: _OfRenderOptions,
) -> set<string> throws never {
    own hoisted: set<string> = set.new();
    for (borrow name in content.recursive_classes.values()) {
        own _ = hoisted.add(name);
    }
    match (options.hoist_classes.kind) {
        _OfHoistClassesKind.All => {
            for (own key in content.classes.keys()) {
                own _ = hoisted.add(key);
            }
        },
        _OfHoistClassesKind.Subset => {
            for (borrow requested_name in options.hoist_classes.subset) {
                for (own def_key in content.classes.keys()) {
                    if (borrow cls: _OfClass = content.classes.get(def_key)) {
                        if (def_key == requested_name || cls.name == requested_name) {
                            own _ = hoisted.add(def_key);
                        }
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
    own rendered_base = cls.alias ?? cls.name;
    if (definition_key == cls.name) {
        return rendered_base;
    }
    own prefix = cls.name + "<";
    if (definition_key.starts_with(prefix)) {
        return rendered_base + definition_key.slice(cls.name.length(), definition_key.length());
    }
    definition_key
}

function _of_rendered_hoisted_class_name(ty: reflect.Type, cls_def: _OfClass?) -> string
    throws never
{
    own class_key = _of_class_instantiation_key(ty);
    if (borrow cls: _OfClass = cls_def) {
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
    own by_rendered_name: map<string, string> = {};
    for (own alias_name in content.recursive_type_aliases.keys()) {
        own _ = by_rendered_name.set(alias_name, alias_name);
    }
    for (borrow def_key in hoisted_classes.values()) {
        if (borrow cls: _OfClass = content.classes.get(def_key)) {
            own rendered_name = _of_rendered_hoisted_definition_name(def_key, cls);
            if (borrow first: string = by_rendered_name.get(rendered_name)) {
                return "Output definitions '"
                    + first
                    + "' and '"
                    + def_key
                    + "' both render as '"
                    + rendered_name
                    + "' in the output schema";
            }
            own _ = by_rendered_name.set(rendered_name, def_key);
        }
    }
    for (own def_key in content.enums.keys()) {
        if (!hoisted_enums.has(def_key)) {
            continue;
        }
        if (borrow enm: _OfEnum = content.enums.get(def_key)) {
            own rendered_name = enm.alias ?? enm.name;
            if (borrow first: string = by_rendered_name.get(rendered_name)) {
                return "Output definitions '"
                    + first
                    + "' and '"
                    + def_key
                    + "' both render as '"
                    + rendered_name
                    + "' in the output schema";
            }
            own _ = by_rendered_name.set(rendered_name, def_key);
        }
    }
    null
}

function _of_auto_prefix(
    target: _RenderTy,
    type_word: string,
    hoisted_classes: set<string>,
) -> string? throws never {
    match (target) {
        borrow _: _RtArray => "Answer with a JSON Array using this schema:\n",
        borrow _: _RtMap => "Answer in JSON using this " + type_word + ":\n",
        borrow u: _RtUnion => {
            own non_null_indices: int[] = [];
            for (own i = 0; i < u.members.length(); i += 1) {
                if (!_of_rt_is_null(u.members[i])) {
                    non_null_indices.push(i);
                }
            }
            if (non_null_indices.length() == 1 && non_null_indices.length() < u.members.length()) {
                borrow inner = u.members[non_null_indices[0]];
                if (_of_rt_is_scalar_primitive(inner)) {
                    "Answer in JSON using this " + type_word + ":\n"
                } else {
                    _of_auto_prefix(inner, type_word, hoisted_classes)
                        ?? ("Answer in JSON using this " + type_word + ":\n")
                }
            } else if (non_null_indices.length() > 1) {
                "Answer in JSON using any of these " + type_word + "s:\n"
            } else {
                "Answer in JSON using this " + type_word + ":\n"
            }
        },
        borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
            borrow p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.String => null,
                reflect.primitive.Kind.Int => "Answer as an int",
                reflect.primitive.Kind.Bigint => "Answer as a bigint",
                reflect.primitive.Kind.Float => "Answer as a float",
                reflect.primitive.Kind.Bool => "Answer as a bool",
                _ => null,
            },
            borrow _: reflect.Tuple => "Answer with a JSON Array using this schema:\n",
            borrow _: reflect.Class | borrow _: reflect.Interface => {
                own end = if (hoisted_classes.has(_of_class_instantiation_key(leaf.ty))) {
                    " "
                } else {
                    "\n"
                };
                "Answer in JSON using this " + type_word + ":" + end
            },
            borrow _: reflect.Enum => "Answer with any of the categories:\n",
            borrow alias: reflect.TypeAlias => {
                if (_of_is_json_alias(alias)) {
                    null
                } else {
                    "Answer in JSON using this " + type_word + ": "
                }
            },
            borrow _: reflect.Literal => "Answer using this specific value:\n",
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
            own type_word = if (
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
        borrow s: string => "\"" + s + "\"",
        borrow n: int => n.to_string(),
        borrow n: bigint => n.to_string() + "n",
        borrow f: float => f.to_string(),
        borrow b: bool => b.to_string(),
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
    own display_name = enm.alias ?? enm.name;
    own out = "";
    own doc_sources: string?[] = [enm.description, enm.docstring];
    for (borrow maybe_doc in doc_sources) {
        if (borrow doc: string = maybe_doc) {
            own trimmed = doc.trim();
            if (!trimmed.is_empty()) {
                for (borrow line in trimmed.lines()) {
                    out = out + "/// " + line + "\n";
                }
            }
        }
    }
    out = out + display_name + "\n----";
    own prefix = match (options.enum_value_prefix.kind) {
        _OfSettingKind.Auto => "- ",
        _OfSettingKind.Always => options.enum_value_prefix.value,
        _OfSettingKind.Never => "",
    };
    own indent = " ".repeat(prefix.length());
    for (borrow v in enm.values) {
        own value_name = v.alias ?? v.name;
        if (borrow docs: string = _of_rendered_enum_variant_description(v.description, v.docstring)) {
            own formatted = docs.replace_all("\r", "").replace_all("\n", "\n" + indent);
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
    own fields_str: string[] = [];
    own quote_fields = options.quote_class_fields.kind == _OfSettingKind.Always
        && options.quote_class_fields.value;
    for (borrow field in cls.fields) {
        own rendered_ty = _of_render_type_hoisted(
            content,
            _of_to_render_ty(field.field_type),
            options,
            hoisted_classes,
            hoisted_enums,
        );
        if (borrow err: string = rendered_ty.error) {
            return _of_err(err);
        }
        own ty_str = rendered_ty.text ?? "unknown";
        if (ty_str.includes("\n")) {
            ty_str = ty_str.replace_all("\n", "\n  ");
        }
        own display_name = field.alias ?? field.name;
        own field_name = if (quote_fields) {
            "\"" + display_name + "\""
        } else {
            display_name
        };

        own hints: string[] = [];
        own seen_hints: set<reflect.Type> = set.new();
        _of_rt_collect_hints(
            content,
            _of_to_render_ty(field.field_type),
            mut hints,
            mut seen_hints,
        );

        own doc_entries: string[] = [];
        own field_docs: string?[] = [field.description, field.docstring];
        for (borrow maybe_doc in field_docs) {
            if (borrow doc: string = maybe_doc) {
                own trimmed = doc.trim();
                if (!trimmed.is_empty()) {
                    doc_entries.push(trimmed);
                }
            }
        }
        for (borrow h in hints) {
            doc_entries.push(h);
        }
        for (borrow doc in doc_entries) {
            fields_str.push("  /// " + doc.replace_all("\n", "\n  /// "));
        }
        fields_str.push("  " + field_name + ": " + ty_str + ",");
    }

    own output = "{\n";
    if (!skip_class_description) {
        own wrote_docs = false;
        own cls_docs: string?[] = [cls.description, cls.docstring];
        for (borrow maybe_doc in cls_docs) {
            if (borrow doc: string = maybe_doc) {
                own trimmed = doc.trim();
                if (!trimmed.is_empty()) {
                    wrote_docs = true;
                    for (borrow line in trimmed.lines()) {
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
    own shown_ty: _RenderTy? = if (content.shapes.length() == 0) {
        null
    } else {
        _of_rt_shown(content, raw_ty)
    };
    borrow ty: _RenderTy = if (borrow s: _RenderTy = shown_ty) {
        s
    } else {
        raw_ty
    };

    own or_splitter = match (options.or_splitter.kind) {
        _OfSettingKind.Always => options.or_splitter.value,
        _ => " or ",
    };

    match (ty) {
        borrow arr: _RtArray => {
            if (_of_rt_empty(content, arr.inner)) {
                return _of_ok("[]");
            }
            own inner_res = _of_render_type_hoisted(
                content,
                arr.inner,
                options,
                hoisted_classes,
                hoisted_enums,
            );
            if (borrow err: string = inner_res.error) {
                return _of_err(err);
            }
            own inner_str = inner_res.text ?? "unknown";
            own is_hoisted = match (arr.inner) {
                borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
                    borrow _: reflect.Class | borrow _: reflect.Interface => {
                        hoisted_classes.has(_of_class_instantiation_key(leaf.ty))
                    },
                    borrow alias: reflect.TypeAlias => {
                        content.recursive_type_aliases.has(alias.name())
                    },
                    _ => false,
                },
                _ => false,
            };
            own needs_multiline = if (is_hoisted) {
                false
            } else {
                match (arr.inner) {
                    borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
                        borrow p: reflect.Primitive => match (p.kind()) {
                            reflect.primitive.Kind.String
                            | reflect.primitive.Kind.Int
                            | reflect.primitive.Kind.Float
                            | reflect.primitive.Kind.Bool
                            | reflect.primitive.Kind.Null => false,
                            _ => true,
                        },
                        borrow enm: reflect.Enum => {
                            hoisted_enums.has(enm.name()) || inner_str.byte_length() > 15
                        },
                        borrow _: reflect.Tuple => inner_str.includes("\n"),
                        _ => true,
                    },
                    borrow u: _RtUnion => {
                        own all_non_prim = true;
                        for (borrow item in u.members) {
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
                own is_union = match (arr.inner) {
                    borrow _: _RtUnion => true,
                    _ => false,
                };
                if (is_union) {
                    _of_ok("(" + inner_str + ")[]")
                } else {
                    _of_ok(inner_str + "[]")
                }
            }
        },
        borrow m: _RtMap => {
            if (_of_rt_empty(content, m.value)) {
                return _of_ok("{}");
            }
            own key_res = _of_render_type_hoisted(
                content,
                _of_to_render_ty(m.key),
                options,
                hoisted_classes,
                hoisted_enums,
            );
            if (borrow err: string = key_res.error) {
                return _of_err(err);
            }
            own val_res =
                _of_render_type_hoisted(content, m.value, options, hoisted_classes, hoisted_enums);
            if (borrow err: string = val_res.error) {
                return _of_err(err);
            }
            own key_str = key_res.text ?? "string";
            own val_str = val_res.text ?? "unknown";
            match (options.map_style) {
                _OfMapStyle.TypeParameters => _of_ok("map<" + key_str + ", " + val_str + ">"),
                _OfMapStyle.ObjectLiteral => _of_ok("{ \"<" + key_str + ">\": " + val_str + " }"),
            }
        },
        borrow u: _RtUnion => {
            own rendered: string[] = [];
            for (borrow v in u.members) {
                if (!_of_rt_fillable(content, v) || _of_rt_is_null(v)) {
                    continue;
                }
                own res =
                    _of_render_type_hoisted(content, v, options, hoisted_classes, hoisted_enums);
                if (borrow err: string = res.error) {
                    return _of_err(err);
                }
                if (borrow text: string = res.text) {
                    rendered.push(text);
                }
            }
            for (borrow v in u.members) {
                if (!_of_rt_fillable(content, v) || !_of_rt_is_null(v)) {
                    continue;
                }
                own res =
                    _of_render_type_hoisted(content, v, options, hoisted_classes, hoisted_enums);
                if (borrow err: string = res.error) {
                    return _of_err(err);
                }
                if (borrow text: string = res.text) {
                    rendered.push(text);
                }
            }
            _of_ok(rendered.join(or_splitter))
        },
        borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
            borrow p: reflect.Primitive => match (p.kind()) {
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
            borrow tup: reflect.Tuple => {
                own rendered: string[] = [];
                own any_multiline = false;
                for (borrow item in tup.element_types()) {
                    own res = _of_render_type_hoisted(
                        content,
                        _of_to_render_ty(item),
                        options,
                        hoisted_classes,
                        hoisted_enums,
                    );
                    if (borrow err: string = res.error) {
                        return _of_err(err);
                    }
                    own text = res.text ?? "unknown";
                    if (text.includes("\n")) {
                        any_multiline = true;
                    }
                    rendered.push(text);
                }
                if (any_multiline) {
                    own indented: string[] = [];
                    for (borrow item in rendered) {
                        indented.push(item.replace_all("\n", "\n  "));
                    }
                    _of_ok("[\n  " + indented.join(",\n  ") + "\n]")
                } else {
                    _of_ok("[" + rendered.join(", ") + "]")
                }
            },
            borrow enm: reflect.Enum => {
                own display_name = enm.name();
                if (hoisted_enums.has(display_name)) {
                    own shown_name = if (borrow enm_def: _OfEnum = content.enums.get(display_name)) {
                        enm_def.alias ?? display_name
                    } else {
                        display_name
                    };
                    _of_ok(shown_name)
                } else if (borrow enm_def: _OfEnum = content.enums.get(display_name)) {
                    own values: string[] = [];
                    for (borrow v in enm_def.values) {
                        values.push("'" + (v.alias ?? v.name) + "'");
                    }
                    _of_ok(values.join(or_splitter))
                } else {
                    _of_ok(display_name)
                }
            },
            borrow cls: reflect.Class => {
                own class_key = _of_class_instantiation_key(leaf.ty);
                own base_name = cls.declaration_name();
                if (hoisted_classes.has(class_key)) {
                    borrow def = content.classes.get(class_key) ?? content.classes.get(base_name);
                    return _of_ok(_of_rendered_hoisted_class_name(leaf.ty, def));
                }
                if (borrow mk: _MediaKind = content.media_kind(leaf.ty)) {
                    return _of_ok(_of_media_kind_str(mk));
                }
                if (borrow cls_def: _OfClass = content.classes.get(class_key)
                    ?? content.classes.get(base_name))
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
            borrow iface: reflect.Interface => {
                own class_key = _of_class_instantiation_key(leaf.ty);
                own base_name = iface.declaration_name();
                if (hoisted_classes.has(class_key)) {
                    borrow def = content.classes.get(class_key) ?? content.classes.get(base_name);
                    return _of_ok(_of_rendered_hoisted_class_name(leaf.ty, def));
                }
                if (borrow cls_def: _OfClass = content.classes.get(class_key)
                    ?? content.classes.get(base_name))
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
            borrow lit: reflect.Literal => _of_ok(_of_render_literal(lit)),
            borrow alias: reflect.TypeAlias => _of_ok(alias.name()),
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
    if (borrow err: string = content.build_error) {
        return _of_err(err);
    }

    own answerable = _of_rt_answerable(content, _of_to_render_ty(content.target));
    own hints: string[] = [];
    own seen_hints: set<reflect.Type> = set.new();
    _of_rt_collect_hints(content, answerable, mut hints, mut seen_hints);
    own target = _of_rt_shown(content, answerable);

    if (options.prefix.kind == _OfSettingKind.Auto) {
        if (borrow instruction: string = _of_media_output_instruction(content, target, options)) {
            return _of_ok(instruction);
        }
    }

    own target_is_string = match (target) {
        borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
            borrow p: reflect.Primitive => p.kind() == reflect.primitive.Kind.String,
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

    own target_is_json_alias = match (target) {
        borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
            borrow alias: reflect.TypeAlias => _of_is_json_alias(alias),
            _ => false,
        },
        _ => false,
    };
    if (target_is_json_alias) {
        return _of_ok("Respond with valid JSON.");
    }

    own hoisted_classes = _of_compute_hoisted_classes(content, options);
    own hoisted_enums = _of_compute_hoisted_enums(content, options);
    if (borrow err: string = _of_validate_hoisted_definition_names(
        content,
        hoisted_classes,
        hoisted_enums,
    )) {
        return _of_err(err);
    }

    own prefix = _of_get_prefix(target, options, hoisted_classes);

    own target_is_simple_non_string_prim = match (target) {
        borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
            borrow p: reflect.Primitive => match (p.kind()) {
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
        if (borrow p: string = prefix) {
            if (hints.is_empty()) {
                return _of_ok(p);
            }
            own lines: string[] = [p];
            for (borrow h in hints) {
                lines.push(h);
            }
            return _of_ok(lines.join("\n"));
        }
        return _of_ok(null);
    }

    own target_enum_name: string? = match (target) {
        borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
            borrow enm: reflect.Enum => enm.name(),
            _ => null,
        },
        _ => null,
    };
    own target_is_hoisted_enum = if (borrow ename: string = target_enum_name) {
        hoisted_enums.has(ename)
    } else {
        false
    };

    own enum_definitions: string[] = [];
    for (borrow name in hoisted_enums.values()) {
        if (borrow enm: _OfEnum = content.enums.get(name)) {
            own enum_str = _of_render_enum(enm, options);
            if (target_is_hoisted_enum && target_enum_name == name) {
                if (borrow p: string = prefix) {
                    enum_definitions.push(p + enum_str);
                } else {
                    enum_definitions.push(enum_str);
                }
            } else {
                enum_definitions.push(enum_str);
            }
        }
    }

    own class_defs: string[] = [];
    own hoisted_prefix = if (
        options.hoisted_class_prefix.kind == _OfSettingKind.Always
            && !options.hoisted_class_prefix.value.is_empty()
    ) {
        options.hoisted_class_prefix.value + " "
    } else {
        ""
    };
    for (borrow name in hoisted_classes.values()) {
        if (borrow cls: _OfClass = content.classes.get(name)) {
            own body_res = _of_render_class_hoisted(
                content,
                cls,
                options,
                hoisted_classes,
                hoisted_enums,
                true,
            );
            if (borrow err: string = body_res.error) {
                return _of_err(err);
            }
            own body = body_res.text ?? "{}";
            own display_name = _of_rendered_hoisted_definition_name(name, cls);
            own def = "";
            own cls_docs: string?[] = [cls.description, cls.docstring];
            for (borrow maybe_doc in cls_docs) {
                if (borrow doc: string = maybe_doc) {
                    own trimmed = doc.trim();
                    if (!trimmed.is_empty()) {
                        for (borrow line in trimmed.lines()) {
                            def = def + "/// " + line + "\n";
                        }
                    }
                }
            }
            def = def + hoisted_prefix + display_name + " " + body;
            class_defs.push(def);
        }
    }

    own alias_defs: string[] = [];
    for (own (alias_name, target_ty) in content.recursive_type_aliases.entries()) {
        own target_res = _of_render_type_hoisted(
            content,
            _of_to_render_ty(target_ty),
            options,
            hoisted_classes,
            hoisted_enums,
        );
        if (borrow err: string = target_res.error) {
            return _of_err(err);
        }
        own target_str = target_res.text ?? "unknown";
        alias_defs.push(hoisted_prefix + alias_name + " = " + target_str);
    }

    own message_res = match (target) {
        borrow leaf: _RtLeaf => match (leaf.ty.kind()) {
            borrow cls: reflect.Class => {
                own class_key = _of_class_instantiation_key(leaf.ty);
                if (hoisted_classes.has(class_key)) {
                    borrow def = content.classes.get(class_key)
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
            borrow iface: reflect.Interface => {
                own class_key = _of_class_instantiation_key(leaf.ty);
                if (hoisted_classes.has(class_key)) {
                    borrow def = content.classes.get(class_key)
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
            borrow enm: reflect.Enum => {
                if (target_is_hoisted_enum) {
                    _of_ok(null)
                } else if (borrow enm_def: _OfEnum = content.enums.get(enm.name())) {
                    _of_ok(_of_render_enum(enm_def, options))
                } else {
                    _of_ok(enm.name())
                }
            },
            borrow alias: reflect.TypeAlias => _of_ok(alias.name()),
            _ => _of_render_type_hoisted(content, target, options, hoisted_classes, hoisted_enums),
        },
        _ => _of_render_type_hoisted(content, target, options, hoisted_classes, hoisted_enums),
    };
    if (borrow err: string = message_res.error) {
        return _of_err(err);
    }
    own message = message_res.text;

    own output = "";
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
    if (borrow p: string = prefix) {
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
        for (borrow hint in hints) {
            for (borrow line in hint.lines()) {
                output = output + "/// " + line + "\n";
            }
        }
    }
    if (borrow t: string = message) {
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
    own content = _build_output_format_content(return_type);
    own res = _of_render_impl(content, _of_default_render_options());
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
    own options = _OfRenderOptions {
        prefix: match (prefix) {
            borrow s: string => _OfStringSetting {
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
            borrow s: string => _OfStringSetting {
                kind: _OfSettingKind.Always,
                value: s,
            },
            OutputFormatDefault.Auto => _OfStringSetting {
                kind: _OfSettingKind.Auto,
                value: "",
            },
        },
        enum_value_prefix: match (enum_value_prefix) {
            borrow s: string => _OfStringSetting {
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
            borrow s: string => _OfStringSetting {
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
            borrow b: bool => {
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
            borrow classes: string[] => _OfHoistClasses {
                kind: _OfHoistClassesKind.Subset,
                subset: classes.clone(),
            },
        },
        always_hoist_enums: match (always_hoist_enums) {
            borrow b: bool => _OfBoolSetting {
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
            borrow b: bool => _OfBoolSetting {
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
            borrow s: string => _OfStringSetting {
                kind: _OfSettingKind.Always,
                value: s,
            },
            null | OutputFormatDefault.Auto => _OfStringSetting {
                kind: _OfSettingKind.Auto,
                value: "",
            },
        },
    };
    own res = _of_render_impl(content, options);
    if (borrow err: string = res.error) {
        baml.sys.panic(err);
    }
    res.text ?? ""
}
