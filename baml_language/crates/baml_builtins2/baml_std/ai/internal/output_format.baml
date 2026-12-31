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
        own _: reflect.Class => {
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
    if own json_alias: reflect.TypeAlias = reflect.Type.of<baml.json.json>().as_type_alias() {
        return alias.same_declaration(json_alias);
    }
    alias.name() == "baml.json.json"
}

function _of_llm_shape(ty: reflect.Type) -> reflect.Type? throws never {
    match (ty.kind()) {
        own _: reflect.Class => {
            if (_of_media_kind(ty) != null) {
                return null;
            }
            ty.associated_type(
                reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
                "Shape",
            )
        },
        own _: reflect.Enum => {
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
        own cls: reflect.Class => match (cls.tag<sap.Description>()) {
            own d: sap.Description => d.text,
            null => null,
        },
        own enm: reflect.Enum => match (enm.tag<sap.Description>()) {
            own d: sap.Description => d.text,
            null => null,
        },
        _ => null,
    };
    if own text: string = raw {
        own trimmed = text.trim();
        if (!trimmed.is_empty()) {
            return trimmed;
        }
    }
    null
}

function _of_flatten_union_members(ty: reflect.Type) -> reflect.Type[] throws never {
    own out: reflect.Type[] = [];
    _of_collect_union_members(ty, out);
    out
}

function _of_collect_union_members(ty: reflect.Type, out: reflect.Type[]) -> void throws never {
    match (ty.kind()) {
        own u: reflect.Union => {
            for (own m in u.member_types()) {
                _of_collect_union_members(m, out);
            }
        },
        _ => {
            out.push(ty);
        },
    }
}

function _of_is_null_ty(ty: reflect.Type) -> bool throws never {
    match (ty.kind()) {
        own p: reflect.Primitive => p.kind() == reflect.primitive.Kind.Null,
        _ => false,
    }
}

function _of_alias_list_has(aliases: reflect.TypeAlias[], target: reflect.TypeAlias) -> bool
    throws never
{
    for (own existing in aliases) {
        if (existing.same_declaration(target)) {
            return true;
        }
    }
    false
}

function _of_class_instantiation_key(ty: reflect.Type) -> string throws never {
    match (ty.kind()) {
        own cls: reflect.Class => {
            own base = cls.declaration_name();
            own args = cls.type_args();
            if (args.is_empty()) {
                base
            } else {
                own parts: string[] = [];
                for (own arg in args) {
                    parts.push(arg.to_string());
                }
                base + "<" + parts.join(", ") + ">"
            }
        },
        own iface: reflect.Interface => {
            own base = iface.declaration_name();
            own args = iface.type_args();
            if (args.is_empty()) {
                base
            } else {
                own parts: string[] = [];
                for (own arg in args) {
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
        own a: sap.Alias => a.name,
        null => null,
    }
}

function _of_class_description(cls: reflect.Class) -> string? throws never {
    match (cls.tag<sap.Description>()) {
        own d: sap.Description => d.text,
        null => null,
    }
}

function _of_field_alias(field: reflect.class.Field) -> string? throws never {
    match (field.tag<sap.Alias>()) {
        own a: sap.Alias => a.name,
        null => null,
    }
}

function _of_field_description(field: reflect.class.Field) -> string? throws never {
    match (field.tag<sap.Description>()) {
        own d: sap.Description => d.text,
        null => null,
    }
}

function _of_enum_alias(enm: reflect.Enum) -> string? throws never {
    match (enm.tag<sap.Alias>()) {
        own a: sap.Alias => a.name,
        null => null,
    }
}

function _of_enum_description(enm: reflect.Enum) -> string? throws never {
    match (enm.tag<sap.Description>()) {
        own d: sap.Description => d.text,
        null => null,
    }
}

function _of_variant_alias(v: reflect.enum.Value) -> string? throws never {
    match (v.tag<sap.Alias>()) {
        own a: sap.Alias => a.name,
        null => null,
    }
}

function _of_variant_description(v: reflect.enum.Value) -> string? throws never {
    match (v.tag<sap.Description>()) {
        own d: sap.Description => d.text,
        null => null,
    }
}

function _of_has_docs(docs: string?) -> bool throws never {
    if own text: string = docs {
        !text.trim().is_empty()
    } else {
        false
    }
}

function _of_rendered_enum_variant_description(description: string?, docstring: string?) -> string?
    throws never
{
    own parts: string[] = [];
    if own d: string = description {
        own trimmed = d.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if own d: string = docstring {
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
        for (own entry in self.alias_entries) {
            if (entry.alias.same_declaration(alias)) {
                return entry.index;
            }
        }
        null
    }

    function _insert(self, body: _JsonDefBody) -> int throws never {
        own at = self.bodies.length();
        self.bodies.push(body);
        self.status_table.push(_JsonStatus.Json);
        self.inhabited_table.push(true);
        at
    }

    function _node(self, ty: reflect.Type) -> _JsonNode throws never {
        match (ty.kind()) {
            own p: reflect.Primitive => match (p.kind()) {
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
            own _: reflect.Literal => _JsonNodeLeaf {},
            own _: reflect.Enum => {
                if own at: int = self.enum_index.get(ty) {
                    return _JsonNodeDef { index: at };
                }
                if own vs: _JsonVariantInfo[] = self.variants.get(ty) {
                    if (vs.is_empty()) {
                        return _JsonNodeNever {};
                    }
                    own any_shown = false;
                    for (own v in vs) {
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
            own ev: reflect.EnumVariant => {
                own enum_ty = ev.enum_type().as_type();
                if own vs: _JsonVariantInfo[] = self.variants.get(enum_ty) {
                    own vname = ev.name();
                    own shown = false;
                    for (own v in vs) {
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
            own _: reflect.Function => _JsonNodeNoJson {},
            own _: reflect.Interface
                | reflect.GenericInterface | reflect.GenericClass => {
                match (self.opaque.get(ty)) {
                    _JsonStatus.NoJson => _JsonNodeNoJson {},
                    _JsonStatus.Empty => _JsonNodeNever {},
                    _ => _JsonNodeLeaf {},
                }
            },
            own _: reflect.Union => _JsonNodeUnion {
                members: _of_flatten_union_members(ty),
            },
            own arr: reflect.Array => _JsonNodeContainer {
                inner: arr.element_type(),
            },
            own m: reflect.Map => _JsonNodeContainer {
                inner: m.value_type(),
            },
            own tup: reflect.Tuple => _JsonNodeProduct {
                elements: tup.element_types(),
            },
            own _: reflect.Class => {
                if own st: _JsonStatus = self.opaque.get(ty) {
                    return match (st) {
                        _JsonStatus.NoJson => _JsonNodeNoJson {},
                        _JsonStatus.Empty => _JsonNodeNever {},
                        _JsonStatus.Json => _JsonNodeLeaf {},
                    };
                }
                if own at: int = self.class_index.get(ty) {
                    return _JsonNodeDef { index: at };
                }
                _JsonNodeLeaf {}
            },
            own alias: reflect.TypeAlias => {
                if own at: int = self._find_alias_index(alias) {
                    return _JsonNodeDef { index: at };
                }
                _JsonNodeLeaf {}
            },
        }
    }

    function inhabited(self, ty: reflect.Type) -> bool throws never {
        match (self._node(ty)) {
            own _: _JsonNodeLeaf | _JsonNodeNoJson | _JsonNodeContainer => true,
            own _: _JsonNodeNever => false,
            own u: _JsonNodeUnion => {
                for (own m in u.members) {
                    if (self.inhabited(m)) {
                        return true;
                    }
                }
                false
            },
            own p: _JsonNodeProduct => {
                for (own elem in p.elements) {
                    if (!self.inhabited(elem)) {
                        return false;
                    }
                }
                true
            },
            own d: _JsonNodeDef => self.inhabited_table[d.index],
        }
    }

    function status(self, ty: reflect.Type) -> _JsonStatus throws never {
        if (!self.inhabited(ty)) {
            return _JsonStatus.Empty;
        }
        match (self._node(ty)) {
            own _: _JsonNodeLeaf => _JsonStatus.Json,
            own _: _JsonNodeNoJson => _JsonStatus.NoJson,
            own _: _JsonNodeNever => _JsonStatus.Empty,
            own u: _JsonNodeUnion => {
                for (own m in u.members) {
                    if (self.status(m) == _JsonStatus.Json) {
                        return _JsonStatus.Json;
                    }
                }
                _JsonStatus.NoJson
            },
            own c: _JsonNodeContainer => match (self.status(c.inner)) {
                _JsonStatus.Json | _JsonStatus.Empty => _JsonStatus.Json,
                _JsonStatus.NoJson => _JsonStatus.NoJson,
            },
            own p: _JsonNodeProduct => {
                for (own elem in p.elements) {
                    if (self.status(elem) != _JsonStatus.Json) {
                        return _JsonStatus.NoJson;
                    }
                }
                _JsonStatus.Json
            },
            own d: _JsonNodeDef => self.status_table[d.index],
        }
    }

    function _body_inhabited(self, at: int) -> bool throws never {
        match (self.bodies[at]) {
            own cls: _JsonDefClass => {
                for (own ft in cls.fields) {
                    if (!self.inhabited(ft)) {
                        return false;
                    }
                }
                true
            },
            own alias: _JsonDefAlias => self.inhabited(alias.target),
            own shaped: _JsonDefShaped => self.inhabited(shaped.target),
            own _: _JsonDefRuntimeOwned => true,
        }
    }

    function _body_status(self, at: int) -> _JsonStatus throws never {
        match (self.bodies[at]) {
            own cls: _JsonDefClass => {
                if (cls.has_unfillable) {
                    return _JsonStatus.NoJson;
                }
                for (own ft in cls.fields) {
                    if (self.status(ft) != _JsonStatus.Json) {
                        return _JsonStatus.NoJson;
                    }
                }
                _JsonStatus.Json
            },
            own alias: _JsonDefAlias => self.status(alias.target),
            own shaped: _JsonDefShaped => self.status(shaped.target),
            own _: _JsonDefRuntimeOwned => _JsonStatus.NoJson,
        }
    }

    function _finite(self, ty: reflect.Type, finite_table: bool[]) -> bool throws never {
        match (self._node(ty)) {
            own _: _JsonNodeLeaf | _JsonNodeContainer => true,
            own _: _JsonNodeNoJson | _JsonNodeNever => false,
            own u: _JsonNodeUnion => {
                for (own m in u.members) {
                    if (self.status(m) == _JsonStatus.Json && self._finite(m, finite_table)) {
                        return true;
                    }
                }
                false
            },
            own p: _JsonNodeProduct => {
                for (own elem in p.elements) {
                    if (!self._finite(elem, finite_table)) {
                        return false;
                    }
                }
                true
            },
            own d: _JsonNodeDef => finite_table[d.index],
        }
    }

    function _body_finite(self, at: int, finite_table: bool[]) -> bool throws never {
        match (self.bodies[at]) {
            own cls: _JsonDefClass => {
                if (cls.has_unfillable) {
                    return false;
                }
                for (own ft in cls.fields) {
                    if (!self._finite(ft, finite_table)) {
                        return false;
                    }
                }
                true
            },
            own alias: _JsonDefAlias => self._finite(alias.target, finite_table),
            own shaped: _JsonDefShaped => self._finite(shaped.target, finite_table),
            own _: _JsonDefRuntimeOwned => false,
        }
    }

    function solve(self) -> void throws never {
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
            for (own at in cyclic) {
                self.status_table[at] = _JsonStatus.NoJson;
            }
        }
    }
}

function _of_is_media_for_reader(ty: reflect.Type, reader: _JsonReader) -> bool throws never {
    match (_of_media_kind(ty)) {
        null => false,
        own kind: _MediaKind => match (reader) {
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
    for (own member in members) {
        own ok = match (member.kind()) {
            own p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.String
                | reflect.primitive.Kind.Unknown
                | reflect.primitive.Kind.Never
                | reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Bool => true,
                _ => false,
            },
            own lit: reflect.Literal => match (lit.value()) {
                own _: string => true,
                own _: int => true,
                own _: bigint => true,
                own _: bool => true,
                _ => false,
            },
            own _: reflect.Enum => true,
            own _: reflect.EnumVariant => true,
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
        own m: reflect.Map => {
            _of_check_schema_map_keys(m.key_type());
        },
        own cls: reflect.Class => {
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
        own _: reflect.Class => _JsonStatus.Json,
        own p: reflect.Primitive => {
            if (p.kind() == reflect.primitive.Kind.Unknown) {
                throw baml.errors.Unsupported {
                    message: "json_schema: `unknown` admits every value, which no schema describes",
                };
            }
            throw baml.errors.Unsupported {
                message: "json_schema: `" + ty.to_string() + "` is not a resolved type",
            };
        },
        own _: reflect.Interface | reflect.GenericInterface => {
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
    for (own frame in within_classes) {
        if (!frame.type_args.is_empty()) {
            own seen = false;
            for (own existing in distinct_classes) {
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
                own step = frame.growth_steps + 1;
                if (step > cur_growth) {
                    cur_growth = step;
                }
            }
        }
    }
    own seen_cur = false;
    for (own existing in distinct_classes) {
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
    within_classes: _OfEmptyClassFrame[],
    within_aliases: reflect.TypeAlias[],
) -> bool throws never {
    match (ty.kind()) {
        own p: reflect.Primitive => match (p.kind()) {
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
        own _: reflect.Literal | reflect.Array | reflect.Map => true,
        own enm: reflect.Enum => {
            for (own v in enm.values()) {
                if (!v.has_tag<sap.Skip>()) {
                    return true;
                }
            }
            false
        },
        own _: reflect.EnumVariant => true,
        own _: reflect.Union => {
            own members = _of_flatten_union_members(ty);
            for (own m in members) {
                if (_of_is_null_ty(m)) {
                    return true;
                }
            }
            for (own m in members) {
                if (_of_has_empty_value(m, reader, within_classes, within_aliases)) {
                    return true;
                }
            }
            false
        },
        own cls: reflect.Class => {
            if (_of_is_media_for_reader(ty, reader)) {
                return false;
            }
            for (own frame in within_classes) {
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
            own cur_growth = if own g: int = _of_empty_expansion_growth(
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
            own all = true;
            for (own f in cls.fields()) {
                if (!_of_has_empty_value(f.type, reader, within_classes, within_aliases)) {
                    all = false;
                    break;
                }
            }
            own _ = within_classes.pop();
            all
        },
        own tup: reflect.Tuple => {
            for (own elem in tup.element_types()) {
                if (!_of_has_empty_value(elem, reader, within_classes, within_aliases)) {
                    return false;
                }
            }
            true
        },
        own alias: reflect.TypeAlias => {
            if (_of_alias_list_has(within_aliases, alias)) {
                return false;
            }
            within_aliases.push(alias);
            own has = _of_has_empty_value(alias.target(), reader, within_classes, within_aliases);
            own _ = within_aliases.pop();
            has
        },
        _ => false,
    }
}

function _of_json_discover(
    analysis: _JsonInhabitance,
    ty: reflect.Type,
    ancestry: _OfEmptyClassFrame[],
) -> void throws baml.errors.Unsupported {
    _of_check_for_reader(ty, analysis.reader);
    match (ty.kind()) {
        own p: reflect.Primitive => {
            if (p.kind() == reflect.primitive.Kind.Unknown && !analysis.opaque.has(ty)) {
                own st = _of_opaque_status_for_reader(ty, analysis.reader);
                own _ = analysis.opaque.set(ty, st);
            }
        },
        own _: reflect.Interface | reflect.GenericInterface | reflect.GenericClass =>
            {
                if (!analysis.opaque.has(ty)) {
                    own st = _of_opaque_status_for_reader(ty, analysis.reader);
                    own _ = analysis.opaque.set(ty, st);
                }
            },
        own enm: reflect.Enum => {
            if (analysis.enum_index.has(ty) || analysis.variants.has(ty)) {
                return;
            }
            if own shape: reflect.Type = _of_llm_shape(ty) {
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
                own at = analysis._insert(_JsonDefShaped { target: shape });
                own _ = analysis.enum_index.set(ty, at);
                _of_json_discover(analysis, shape, ancestry);
                return;
            }
            own vs: _JsonVariantInfo[] = [];
            for (own v in enm.values()) {
                vs.push(_JsonVariantInfo {
                    name: v.name,
                    skip: v.has_tag<sap.Skip>(),
                });
            }
            own _ = analysis.variants.set(ty, vs);
        },
        own ev: reflect.EnumVariant => {
            own enm = ev.enum_type();
            own enum_ty = enm.as_type();
            if (analysis.enum_index.has(enum_ty) || analysis.variants.has(enum_ty)) {
                return;
            }
            if own shape: reflect.Type = _of_llm_shape(enum_ty) {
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
                own at = analysis._insert(_JsonDefShaped { target: shape });
                own _ = analysis.enum_index.set(enum_ty, at);
                _of_json_discover(analysis, shape, ancestry);
                return;
            }
            own vs: _JsonVariantInfo[] = [];
            for (own v in enm.values()) {
                vs.push(_JsonVariantInfo {
                    name: v.name,
                    skip: v.has_tag<sap.Skip>(),
                });
            }
            own _ = analysis.variants.set(enum_ty, vs);
        },
        own _: reflect.Union => {
            for (own member in _of_flatten_union_members(ty)) {
                _of_json_discover(analysis, member, ancestry);
            }
        },
        own arr: reflect.Array => {
            _of_json_discover(analysis, arr.element_type(), ancestry);
        },
        own m: reflect.Map => {
            _of_json_discover(analysis, m.value_type(), ancestry);
        },
        own tup: reflect.Tuple => {
            for (own elem in tup.element_types()) {
                _of_json_discover(analysis, elem, ancestry);
            }
        },
        own cls: reflect.Class => {
            if (_of_is_media_for_reader(ty, analysis.reader)) {
                if (!analysis.opaque.has(ty)) {
                    own st = _of_opaque_status_for_reader(ty, analysis.reader);
                    own _ = analysis.opaque.set(ty, st);
                }
                return;
            }
            if (analysis.class_index.has(ty)) {
                return;
            }
            own cur_args = cls.type_args();
            own cur_depth = _of_args_max_depth(cur_args);
            if own shape: reflect.Type = _of_llm_shape(ty) {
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
                own cur_growth = if own g: int = _of_empty_expansion_growth(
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
                own at = analysis._insert(_JsonDefShaped { target: shape });
                own _ = analysis.class_index.set(ty, at);
                ancestry.push(_OfEmptyClassFrame {
                    ty: ty,
                    cls: cls,
                    type_args: cur_args,
                    max_arg_depth: cur_depth,
                    growth_steps: cur_growth,
                    generic_refs: cur_generic_refs,
                });
                _of_json_discover(analysis, shape, ancestry);
                own _ = ancestry.pop();
                return;
            }
            if (cls.class_kind() == reflect.class.Kind.Rust) {
                own at = analysis._insert(_JsonDefRuntimeOwned {});
                own _ = analysis.class_index.set(ty, at);
                return;
            }
            own cur_generic_refs = if (cur_args.is_empty()) {
                0
            } else {
                _of_generic_field_count(cls)
            };
            own cur_growth = if own g: int = _of_empty_expansion_growth(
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
            own fields: reflect.Type[] = [];
            own has_unfillable = false;
            for (own f in cls.fields()) {
                if (!f.has_tag<sap.Skip>()) {
                    fields.push(f.type);
                } else if (!has_unfillable) {
                    if (!_of_has_empty_value(f.type, analysis.reader, [], [])) {
                        has_unfillable = true;
                    }
                }
            }
            own at = analysis._insert(_JsonDefClass {
                fields: fields,
                has_unfillable: has_unfillable,
            });
            own _ = analysis.class_index.set(ty, at);
            ancestry.push(_OfEmptyClassFrame {
                ty: ty,
                cls: cls,
                type_args: cur_args,
                max_arg_depth: cur_depth,
                growth_steps: cur_growth,
                generic_refs: cur_generic_refs,
            });
            for (own ft in fields) {
                _of_json_discover(analysis, ft, ancestry);
            }
            own _ = ancestry.pop();
        },
        own alias: reflect.TypeAlias => {
            if (analysis._find_alias_index(alias) != null) {
                return;
            }
            own target = alias.target();
            own at = analysis._insert(_JsonDefAlias { target: target });
            analysis.alias_entries.push(_JsonAliasEntry {
                alias: alias,
                index: at,
            });
            _of_json_discover(analysis, target, ancestry);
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
        class_index: class_index,
        enum_index: enum_index,
        alias_entries: [],
        variants: variants,
        opaque: opaque,
        shaped_count: 0,
    };
    _of_json_discover(analysis, root_ty, []);
    analysis.solve();
    analysis
}

function _reaches_media_walk(
    ty: reflect.Type,
    analysis: _JsonInhabitance,
    seen_classes: set<reflect.Type>,
    seen_shaped: set<reflect.Type>,
    seen_aliases: reflect.TypeAlias[],
) -> bool throws never {
    if (analysis.status(ty) != _JsonStatus.Json) {
        return false;
    }
    if own shape: reflect.Type = _of_llm_shape(ty) {
        if (seen_shaped.length() >= _OF_MAX_SHAPED_TYPES || !seen_shaped.add(ty)) {
            return false;
        }
        return _reaches_media_walk(shape, analysis, seen_classes, seen_shaped, seen_aliases);
    }
    match (ty.kind()) {
        own cls: reflect.Class => {
            if (_of_media_kind(ty) != null) {
                return true;
            }
            if (!seen_classes.add(ty)) {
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
                            seen_classes,
                            seen_shaped,
                            seen_aliases,
                        )
                    ) {
                        return true;
                    }
                }
            }
            false
        },
        own _: reflect.Union => {
            for (own member in _of_flatten_union_members(ty)) {
                if (
                    _reaches_media_walk(member, analysis, seen_classes, seen_shaped, seen_aliases)
                ) {
                    return true;
                }
            }
            false
        },
        own arr: reflect.Array => {
            _reaches_media_walk(
                arr.element_type(),
                analysis,
                seen_classes,
                seen_shaped,
                seen_aliases,
            )
        },
        own m: reflect.Map => {
            _reaches_media_walk(
                m.value_type(),
                analysis,
                seen_classes,
                seen_shaped,
                seen_aliases,
            )
        },
        own tup: reflect.Tuple => {
            for (own elem in tup.element_types()) {
                if (_reaches_media_walk(elem, analysis, seen_classes, seen_shaped, seen_aliases)) {
                    return true;
                }
            }
            false
        },
        own alias: reflect.TypeAlias => {
            if (_of_alias_list_has(seen_aliases, alias)) {
                return false;
            }
            seen_aliases.push(alias);
            _reaches_media_walk(
                alias.target(),
                analysis,
                seen_classes,
                seen_shaped,
                seen_aliases,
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
    _reaches_media_walk(t, analysis, seen_classes, seen_shaped, seen_aliases)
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
            own _: reflect.Class => self.media.get(ty),
            _ => null,
        }
    }

    function shaped(self, ty: reflect.Type) -> _OfShaped? throws never {
        if (self.shapes.length() == 0) {
            return null;
        }
        match (ty.kind()) {
            own _: reflect.Class | reflect.Enum => self.shapes.get(ty),
            _ => null,
        }
    }

    function fillable(self, ty: reflect.Type) -> bool throws never {
        if own json: _JsonInhabitance = self.json {
            json.status(ty) == _JsonStatus.Json
        } else {
            true
        }
    }

    function empty(self, ty: reflect.Type) -> bool throws never {
        if own json: _JsonInhabitance = self.json {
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
    seen: set<reflect.Type>,
    seen_aliases: reflect.TypeAlias[],
    found: set<reflect.Type>,
) -> void throws never {
    if (seen.has(ty)) {
        return;
    }
    own _ = seen.add(ty);
    match (ty.kind()) {
        own cls: reflect.Class => {
            if (!cls.type_args().is_empty()) {
                own _ = found.add(ty);
            }
        },
        own _: reflect.Union => {
            for (own m in _of_flatten_union_members(ty)) {
                _of_collect_generic_classes(m, seen, seen_aliases, found);
            }
        },
        own arr: reflect.Array => {
            _of_collect_generic_classes(arr.element_type(), seen, seen_aliases, found);
        },
        own m: reflect.Map => {
            _of_collect_generic_classes(m.key_type(), seen, seen_aliases, found);
            _of_collect_generic_classes(m.value_type(), seen, seen_aliases, found);
        },
        own tup: reflect.Tuple => {
            for (own elem in tup.element_types()) {
                _of_collect_generic_classes(elem, seen, seen_aliases, found);
            }
        },
        own iface: reflect.Interface => {
            for (own arg in iface.type_args()) {
                _of_collect_generic_classes(arg, seen, seen_aliases, found);
            }
        },
        own fn_ty: reflect.Function => {
            for (own param in fn_ty.params()) {
                _of_collect_generic_classes(param.type, seen, seen_aliases, found);
            }
            _of_collect_generic_classes(fn_ty.return_type(), seen, seen_aliases, found);
            _of_collect_generic_classes(fn_ty.throws_type(), seen, seen_aliases, found);
        },
        own alias: reflect.TypeAlias => {
            if (!_of_alias_list_has(seen_aliases, alias)) {
                seen_aliases.push(alias);
                _of_collect_generic_classes(alias.target(), seen, seen_aliases, found);
                own _ = seen_aliases.pop();
            }
        },
        _ => {},
    }
}

function _of_generic_field_count(cls: reflect.Class) -> int throws never {
    own seen: set<reflect.Type> = set.new();
    own found: set<reflect.Type> = set.new();
    for (own f in cls.fields()) {
        _of_collect_generic_classes(f.type, seen, [], found);
    }
    found.length()
}

function _of_generic_type_count(ty: reflect.Type) -> int throws never {
    own seen: set<reflect.Type> = set.new();
    own found: set<reflect.Type> = set.new();
    _of_collect_generic_classes(ty, seen, [], found);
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
    for (own anc in ancestry) {
        if own anc_cls: reflect.Class = anc.cls {
            if (!anc.type_args.is_empty()) {
                own seen = false;
                for (own existing in distinct_classes) {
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
                    own step = anc.growth_steps + 1;
                    if (step > cur_growth) {
                        cur_growth = step;
                        cur_expanded_from = if own prior: _OfExpansion = anc.expanded_from {
                            prior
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
    own seen_cur = false;
    for (own existing in distinct_classes) {
        if (existing.same_declaration(cls)) {
            seen_cur = true;
            break;
        }
    }
    if (!seen_cur) {
        budget += cur_args.length() + cur_generic_refs;
    }
    if (cur_growth > budget) {
        own report = if own prior: _OfExpansion = cur_expanded_from {
            prior
        } else {
            _OfExpansion {
                ancestor_ty: ty,
                instantiation_ty: ty,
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
    seen_aliases: reflect.TypeAlias[],
    memo: map<reflect.Type, int>,
) -> int throws never {
    if (seen_aliases.is_empty()) {
        if own cached: int = memo.get(ty) {
            return cached;
        }
    }
    own result = match (ty.kind()) {
        own _: reflect.Union => {
            own best = 0;
            for (own m in _of_flatten_union_members(ty)) {
                own d = _of_ctor_depth(m, seen_aliases, memo);
                if (d > best) {
                    best = d;
                }
            }
            best
        },
        own arr: reflect.Array => 1 + _of_ctor_depth(arr.element_type(), seen_aliases, memo),
        own m: reflect.Map => {
            own kd = _of_ctor_depth(m.key_type(), seen_aliases, memo);
            own vd = _of_ctor_depth(m.value_type(), seen_aliases, memo);
            1 + (if (kd > vd) { kd } else { vd })
        },
        own tup: reflect.Tuple => {
            own best = 0;
            for (own elem in tup.element_types()) {
                own d = _of_ctor_depth(elem, seen_aliases, memo);
                if (d > best) {
                    best = d;
                }
            }
            1 + best
        },
        own cls: reflect.Class => {
            own args = cls.type_args();
            if (args.is_empty()) {
                0
            } else {
                own best = 0;
                for (own arg in args) {
                    own d = _of_ctor_depth(arg, seen_aliases, memo);
                    if (d > best) {
                        best = d;
                    }
                }
                1 + best
            }
        },
        own iface: reflect.Interface => {
            own args = iface.type_args();
            if (args.is_empty()) {
                0
            } else {
                own best = 0;
                for (own arg in args) {
                    own d = _of_ctor_depth(arg, seen_aliases, memo);
                    if (d > best) {
                        best = d;
                    }
                }
                1 + best
            }
        },
        own fn_ty: reflect.Function => {
            own best = _of_ctor_depth(fn_ty.return_type(), seen_aliases, memo);
            own td = _of_ctor_depth(fn_ty.throws_type(), seen_aliases, memo);
            if (td > best) {
                best = td;
            }
            for (own param in fn_ty.params()) {
                own pd = _of_ctor_depth(param.type, seen_aliases, memo);
                if (pd > best) {
                    best = pd;
                }
            }
            1 + best
        },
        own alias: reflect.TypeAlias => {
            if (_of_alias_list_has(seen_aliases, alias)) {
                0
            } else {
                seen_aliases.push(alias);
                own d = _of_ctor_depth(alias.target(), seen_aliases, memo);
                own _ = seen_aliases.pop();
                d
            }
        },
        _ => 0,
    };
    if (seen_aliases.is_empty()) {
        own _ = memo.set(ty, result);
    }
    result
}

function _of_args_max_depth(args: reflect.Type[]) -> int throws never {
    own memo: map<reflect.Type, int> = {};
    own best = 0;
    for (own arg in args) {
        own d = _of_ctor_depth(arg, [], memo);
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
    _of_contains_under_ctor(haystack, needle, false, [], set.new(), set.new())
}

function _of_contains_under_ctor(
    haystack: reflect.Type,
    needle: reflect.Type,
    passed_ctor: bool,
    seen_aliases: reflect.TypeAlias[],
    seen_top: set<reflect.Type>,
    seen_under: set<reflect.Type>,
) -> bool throws never {
    if (passed_ctor && haystack == needle) {
        return true;
    }
    if (seen_aliases.is_empty()) {
        if (passed_ctor) {
            if (seen_under.has(haystack)) {
                return false;
            }
            own _ = seen_under.add(haystack);
        } else {
            if (seen_top.has(haystack)) {
                return false;
            }
            own _ = seen_top.add(haystack);
        }
    }
    match (haystack.kind()) {
        own _: reflect.Union => {
            // Union-only wrapping closes once flattened, so it does not count
            // as constructor growth.
            for (own m in _of_flatten_union_members(haystack)) {
                if (
                    _of_contains_under_ctor(
                        m,
                        needle,
                        passed_ctor,
                        seen_aliases,
                        seen_top,
                        seen_under,
                    )
                ) {
                    return true;
                }
            }
            false
        },
        own arr: reflect.Array => {
            _of_contains_under_ctor(
                arr.element_type(),
                needle,
                true,
                seen_aliases,
                seen_top,
                seen_under,
            )
        },
        own m: reflect.Map => {
            _of_contains_under_ctor(
                m.key_type(),
                needle,
                true,
                seen_aliases,
                seen_top,
                seen_under,
            ) || _of_contains_under_ctor(
                m.value_type(),
                needle,
                true,
                seen_aliases,
                seen_top,
                seen_under,
            )
        },
        own tup: reflect.Tuple => {
            for (own elem in tup.element_types()) {
                if (
                    _of_contains_under_ctor(elem, needle, true, seen_aliases, seen_top, seen_under)
                ) {
                    return true;
                }
            }
            false
        },
        own cls: reflect.Class => {
            for (own arg in cls.type_args()) {
                if (
                    _of_contains_under_ctor(arg, needle, true, seen_aliases, seen_top, seen_under)
                ) {
                    return true;
                }
            }
            false
        },
        own iface: reflect.Interface => {
            for (own arg in iface.type_args()) {
                if (
                    _of_contains_under_ctor(arg, needle, true, seen_aliases, seen_top, seen_under)
                ) {
                    return true;
                }
            }
            false
        },
        own fn_ty: reflect.Function => {
            for (own param in fn_ty.params()) {
                if (
                    _of_contains_under_ctor(
                        param.type,
                        needle,
                        true,
                        seen_aliases,
                        seen_top,
                        seen_under,
                    )
                ) {
                    return true;
                }
            }
            _of_contains_under_ctor(
                fn_ty.return_type(),
                needle,
                true,
                seen_aliases,
                seen_top,
                seen_under,
            ) || _of_contains_under_ctor(
                fn_ty.throws_type(),
                needle,
                true,
                seen_aliases,
                seen_top,
                seen_under,
            )
        },
        own alias: reflect.TypeAlias => {
            if (_of_alias_list_has(seen_aliases, alias)) {
                return false;
            }
            seen_aliases.push(alias);
            own found = _of_contains_under_ctor(
                alias.target(),
                needle,
                passed_ctor,
                seen_aliases,
                seen_top,
                seen_under,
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
    content: _OutputFormatContent,
    visited_enums: set<reflect.Type>,
    visited_aliases: reflect.TypeAlias[],
    ancestry: _OfClassFrame[],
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
    if own cls: reflect.Class = ty.kind() {
        own cur_args = cls.type_args();
        own cur_depth = _of_args_max_depth(cur_args);
        own cur_generic_refs = if (cur_args.is_empty()) {
            0
        } else {
            _of_generic_type_count(shape)
        };
        own check =
            _of_check_generic_expansion(ty, cls, cur_args, cur_depth, cur_generic_refs, ancestry);
        if own err: string = check.error {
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
    own _ = content.shapes.set(ty, _OfShaped {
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
    own err = _of_walk_ty(shape, content, visited_enums, visited_aliases, ancestry);
    own _ = ancestry.pop();
    err
}

function _of_walk_ty(
    ty: reflect.Type,
    content: _OutputFormatContent,
    visited_enums: set<reflect.Type>,
    visited_aliases: reflect.TypeAlias[],
    ancestry: _OfClassFrame[],
) -> string? throws never {
    match (ty.kind()) {
        own cls: reflect.Class => {
            if own shape: reflect.Type = _of_llm_shape(ty) {
                return _of_walk_shaped(
                    ty,
                    shape,
                    content,
                    visited_enums,
                    visited_aliases,
                    ancestry,
                );
            }
            if own kind: _MediaKind = _of_media_kind(ty) {
                own _ = content.media.set(ty, kind);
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
            if own err: string = check.error {
                return err;
            }
            own cur_growth = check.growth_steps;
            own cur_expanded_from = check.expanded_from;

            if (cls.class_kind() == reflect.class.Kind.Rust) {
                return null;
            }

            own output_key = _of_class_instantiation_key(ty);

            own fields: _OfClassField[] = [];
            for (own f in cls.fields()) {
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

            own _ = content.classes.set(output_key, _OfClass {
                name: output_name,
                alias: _of_class_alias(cls),
                description: _of_class_description(cls),
                docstring: cls.docstring(),
                fields: fields,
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
            for (own field in fields) {
                if own err: string = _of_walk_ty(
                    field.field_type,
                    content,
                    visited_enums,
                    visited_aliases,
                    ancestry,
                ) {
                    own _ = ancestry.pop();
                    return err;
                }
            }
            own _ = ancestry.pop();
            null
        },
        own enm: reflect.Enum => {
            if own shape: reflect.Type = _of_llm_shape(ty) {
                return _of_walk_shaped(
                    ty,
                    shape,
                    content,
                    visited_enums,
                    visited_aliases,
                    ancestry,
                );
            }
            if (!visited_enums.add(ty)) {
                own display = enm.name();
                if (content.enums.has(display)) {
                    own next_order: string[] = [];
                    for (own existing in content.enum_reference_order) {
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
            for (own v in enm.values()) {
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
                values: values,
            });
            null
        },
        own alias: reflect.TypeAlias => {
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
            own output_name = alias.name();
            own target_ty = alias.target();
            if own first: reflect.Type = content.recursive_type_aliases.get(output_name) {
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
                own _ = content.recursive_type_aliases.set(output_name, target_ty);
            }
            _of_walk_ty(target_ty, content, visited_enums, visited_aliases, ancestry)
        },
        own arr: reflect.Array => {
            _of_walk_ty(
                arr.element_type(),
                content,
                visited_enums,
                visited_aliases,
                ancestry,
            )
        },
        own tup: reflect.Tuple => {
            for (own item in tup.element_types()) {
                if own err: string = _of_walk_ty(
                    item,
                    content,
                    visited_enums,
                    visited_aliases,
                    ancestry,
                ) {
                    return err;
                }
            }
            null
        },
        own m: reflect.Map => {
            if own err: string = _of_walk_ty(
                m.key_type(),
                content,
                visited_enums,
                visited_aliases,
                ancestry,
            ) {
                return err;
            }
            _of_walk_ty(
                m.value_type(),
                content,
                visited_enums,
                visited_aliases,
                ancestry,
            )
        },
        own _: reflect.Union => {
            for (own member in _of_flatten_union_members(ty)) {
                if (!content.fillable(member)) {
                    continue;
                }
                if own err: string = _of_walk_ty(
                    member,
                    content,
                    visited_enums,
                    visited_aliases,
                    ancestry,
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
    own enums: map<string, _OfEnum> = {};
    own classes: map<string, _OfClass> = {};
    own recursive_classes: set<string> = set.new();
    own recursive_type_aliases: map<string, reflect.Type> = {};
    own shapes: map<reflect.Type, _OfShaped> = {};
    own media: map<reflect.Type, _MediaKind> = {};
    _OutputFormatContent {
        enums: enums,
        enum_reference_order: [],
        classes: classes,
        target: target,
        recursive_classes: recursive_classes,
        recursive_type_aliases: recursive_type_aliases,
        shapes: shapes,
        media: media,
        json: json,
        build_error: null,
    }
}

function _build_output_format_content(return_type: reflect.Type) -> _OutputFormatContent
    throws never
{
    own first = _of_new_content(return_type, null);
    own visited_enums: set<reflect.Type> = set.new();
    if own err: string = _of_walk_ty(return_type, first, visited_enums, [], []) {
        first.build_error = err;
        return first;
    }
    own json: _JsonInhabitance? = _of_json_inhabit_of(return_type, _JsonReader.Render) catch (_) {
        baml.errors.Unsupported => null,
    };
    if own analysis: _JsonInhabitance = json {
        own second = _of_new_content(return_type, analysis);
        own visited_enums2: set<reflect.Type> = set.new();
        own _ = _of_walk_ty(return_type, second, visited_enums2, [], []);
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
        own arr: reflect.Array => _RtArray {
            inner: _of_to_render_ty(arr.element_type()),
        },
        own m: reflect.Map => _RtMap {
            key: m.key_type(),
            value: _of_to_render_ty(m.value_type()),
        },
        own _: reflect.Union => {
            own members: _RenderTy[] = [];
            for (own m in _of_flatten_union_members(ty)) {
                members.push(_of_to_render_ty(m));
            }
            _RtUnion { members: members }
        },
        _ => _RtLeaf { ty: ty },
    }
}

function _of_rt_fillable(content: _OutputFormatContent, rt: _RenderTy) -> bool throws never {
    match (rt) {
        own leaf: _RtLeaf => content.fillable(leaf.ty),
        own arr: _RtArray => {
            if (_of_rt_empty(content, arr.inner)) {
                true
            } else {
                _of_rt_fillable(content, arr.inner)
            }
        },
        own m: _RtMap => {
            if (_of_rt_empty(content, m.value)) {
                true
            } else {
                _of_rt_fillable(content, m.value)
            }
        },
        own u: _RtUnion => {
            for (own m in u.members) {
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
        own leaf: _RtLeaf => content.empty(leaf.ty),
        own _: _RtArray | _RtMap => false,
        own u: _RtUnion => {
            for (own m in u.members) {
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
        own u: _RtUnion => {
            own kept: _RenderTy[] = [];
            for (own m in u.members) {
                if (_of_rt_fillable(content, m)) {
                    kept.push(_of_rt_answerable(content, m));
                }
            }
            if (kept.is_empty()) {
                rt
            } else if (kept.length() == 1) {
                kept[0]
            } else {
                _RtUnion { members: kept }
            }
        },
        own arr: _RtArray => _RtArray {
            inner: _of_rt_answerable(content, arr.inner),
        },
        own m: _RtMap => _RtMap {
            key: m.key,
            value: _of_rt_answerable(content, m.value),
        },
        own leaf: _RtLeaf => leaf,
    }
}

function _of_rt_shown(content: _OutputFormatContent, rt: _RenderTy) -> _RenderTy throws never {
    match (rt) {
        own leaf: _RtLeaf => {
            if own shaped: _OfShaped = content.shaped(leaf.ty) {
                return _of_rt_shown(content, _of_to_render_ty(shaped.shape));
            }
            leaf
        },
        own u: _RtUnion => {
            own out: _RenderTy[] = [];
            for (own m in u.members) {
                out.push(_of_rt_shown(content, m));
            }
            _RtUnion { members: out }
        },
        own arr: _RtArray => _RtArray {
            inner: _of_rt_shown(content, arr.inner),
        },
        own m: _RtMap => _RtMap {
            key: m.key,
            value: _of_rt_shown(content, m.value),
        },
    }
}

function _of_rt_collect_hints(
    content: _OutputFormatContent,
    rt: _RenderTy,
    hints: string[],
    seen: set<reflect.Type>,
) -> void throws never {
    match (rt) {
        own leaf: _RtLeaf => {
            if own shaped: _OfShaped = content.shaped(leaf.ty) {
                if (!seen.add(leaf.ty)) {
                    return;
                }
                if own hint: string = shaped.hint {
                    if (!hints.includes(hint)) {
                        hints.push(hint);
                    }
                }
                _of_rt_collect_hints(content, _of_to_render_ty(shaped.shape), hints, seen);
                return;
            }
        },
        own u: _RtUnion => {
            for (own m in u.members) {
                if (_of_rt_fillable(content, m)) {
                    _of_rt_collect_hints(content, m, hints, seen);
                }
            }
        },
        own arr: _RtArray => {
            _of_rt_collect_hints(content, arr.inner, hints, seen);
        },
        own m: _RtMap => {
            _of_rt_collect_hints(content, m.value, hints, seen);
        },
    }
}

function _of_rt_is_null(rt: _RenderTy) -> bool throws never {
    match (rt) {
        own leaf: _RtLeaf => _of_is_null_ty(leaf.ty),
        _ => false,
    }
}

function _of_rt_is_inline_prim(rt: _RenderTy) -> bool throws never {
    match (rt) {
        own leaf: _RtLeaf => match (leaf.ty.kind()) {
            own p: reflect.Primitive => match (p.kind()) {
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
        own leaf: _RtLeaf => match (leaf.ty.kind()) {
            own p: reflect.Primitive => match (p.kind()) {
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
        own leaf: _RtLeaf => content.media_kind(leaf.ty),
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
    for (own variant in variants) {
        if own mk: _MediaKind = _of_rt_media_kind(content, variant) {
            if own prev: _MediaKind = kind {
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
    own variants = match (target) {
        own u: _RtUnion => u.members,
        _ => {
            return false;
        },
    };
    own has_string = false;
    own has_image = false;
    for (own variant in variants) {
        own is_str = match (variant) {
            own leaf: _RtLeaf => match (leaf.ty.kind()) {
                own p: reflect.Primitive => p.kind() == reflect.primitive.Kind.String,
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
    if own kind: _MediaKind = _of_rt_media_kind(content, target) {
        return "Return an " + _of_media_kind_str(kind) + " output.";
    }
    match (target) {
        own u: _RtUnion => {
            if own kind: _MediaKind = _of_nullable_media_union_kind(content, u.members) {
                return "Return an " + _of_media_kind_str(kind) + " output or " + null_type + ".";
            }
            if (_of_is_text_or_image_union(content, target)) {
                return "Return either text or an image output.";
            }
            null
        },
        own arr: _RtArray => {
            if own kind: _MediaKind = _of_rt_media_kind(content, arr.inner) {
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
    for (own name in reversed) {
        if own enm: _OfEnum = content.enums.get(name) {
            own should_hoist = enm.values.length() > 6
                || _of_has_docs(enm.description)
                || _of_has_docs(enm.docstring)
                || always;
            if (!should_hoist) {
                for (own v in enm.values) {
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
    for (own name in content.recursive_classes) {
        own _ = hoisted.add(name);
    }
    match (options.hoist_classes.kind) {
        _OfHoistClassesKind.All => {
            for (own key in content.classes.keys()) {
                own _ = hoisted.add(key);
            }
        },
        _OfHoistClassesKind.Subset => {
            for (own requested_name in options.hoist_classes.subset) {
                for (own (def_key, cls) in content.classes.entries()) {
                    if (def_key == requested_name || cls.name == requested_name) {
                        own _ = hoisted.add(def_key);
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
    if own cls: _OfClass = cls_def {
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
    for (own def_key in hoisted_classes) {
        if own cls: _OfClass = content.classes.get(def_key) {
            own rendered_name = _of_rendered_hoisted_definition_name(def_key, cls);
            if own first: string = by_rendered_name.get(rendered_name) {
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
    for (own (def_key, enm) in content.enums.entries()) {
        if (!hoisted_enums.has(def_key)) {
            continue;
        }
        own rendered_name = enm.alias ?? enm.name;
        if own first: string = by_rendered_name.get(rendered_name) {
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
    null
}

function _of_auto_prefix(
    target: _RenderTy,
    type_word: string,
    hoisted_classes: set<string>,
) -> string? throws never {
    match (target) {
        own _: _RtArray => "Answer with a JSON Array using this schema:\n",
        own _: _RtMap => "Answer in JSON using this " + type_word + ":\n",
        own u: _RtUnion => {
            own non_null: _RenderTy[] = [];
            for (own m in u.members) {
                if (!_of_rt_is_null(m)) {
                    non_null.push(m);
                }
            }
            if (non_null.length() == 1 && non_null.length() < u.members.length()) {
                own inner = non_null[0];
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
        own leaf: _RtLeaf => match (leaf.ty.kind()) {
            own p: reflect.Primitive => match (p.kind()) {
                reflect.primitive.Kind.String => null,
                reflect.primitive.Kind.Int => "Answer as an int",
                reflect.primitive.Kind.Bigint => "Answer as a bigint",
                reflect.primitive.Kind.Float => "Answer as a float",
                reflect.primitive.Kind.Bool => "Answer as a bool",
                _ => null,
            },
            own _: reflect.Tuple => "Answer with a JSON Array using this schema:\n",
            own _: reflect.Class | reflect.Interface => {
                own end = if (hoisted_classes.has(_of_class_instantiation_key(leaf.ty))) {
                    " "
                } else {
                    "\n"
                };
                "Answer in JSON using this " + type_word + ":" + end
            },
            own _: reflect.Enum => "Answer with any of the categories:\n",
            own alias: reflect.TypeAlias => {
                if (_of_is_json_alias(alias)) {
                    null
                } else {
                    "Answer in JSON using this " + type_word + ": "
                }
            },
            own _: reflect.Literal => "Answer using this specific value:\n",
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
        own s: string => "\"" + s + "\"",
        own n: int => n.to_string(),
        own n: bigint => n.to_string() + "n",
        own f: float => f.to_string(),
        own b: bool => b.to_string(),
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
    for (own maybe_doc in doc_sources) {
        if own doc: string = maybe_doc {
            own trimmed = doc.trim();
            if (!trimmed.is_empty()) {
                for (own line in trimmed.lines()) {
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
    for (own v in enm.values) {
        own value_name = v.alias ?? v.name;
        if own docs: string = _of_rendered_enum_variant_description(v.description, v.docstring) {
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
    for (own field in cls.fields) {
        own rendered_ty = _of_render_type_hoisted(
            content,
            _of_to_render_ty(field.field_type),
            options,
            hoisted_classes,
            hoisted_enums,
        );
        if own err: string = rendered_ty.error {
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
            hints,
            seen_hints,
        );

        own doc_entries: string[] = [];
        own field_docs: string?[] = [field.description, field.docstring];
        for (own maybe_doc in field_docs) {
            if own doc: string = maybe_doc {
                own trimmed = doc.trim();
                if (!trimmed.is_empty()) {
                    doc_entries.push(trimmed);
                }
            }
        }
        for (own h in hints) {
            doc_entries.push(h);
        }
        for (own doc in doc_entries) {
            fields_str.push("  /// " + doc.replace_all("\n", "\n  /// "));
        }
        fields_str.push("  " + field_name + ": " + ty_str + ",");
    }

    own output = "{\n";
    if (!skip_class_description) {
        own wrote_docs = false;
        own cls_docs: string?[] = [cls.description, cls.docstring];
        for (own maybe_doc in cls_docs) {
            if own doc: string = maybe_doc {
                own trimmed = doc.trim();
                if (!trimmed.is_empty()) {
                    wrote_docs = true;
                    for (own line in trimmed.lines()) {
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
    own ty = if (content.shapes.length() == 0) {
        raw_ty
    } else {
        _of_rt_shown(content, raw_ty)
    };

    own or_splitter = match (options.or_splitter.kind) {
        _OfSettingKind.Always => options.or_splitter.value,
        _ => " or ",
    };

    match (ty) {
        own arr: _RtArray => {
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
            if own err: string = inner_res.error {
                return _of_err(err);
            }
            own inner_str = inner_res.text ?? "unknown";
            own is_hoisted = match (arr.inner) {
                own leaf: _RtLeaf => match (leaf.ty.kind()) {
                    own _: reflect.Class | reflect.Interface => {
                        hoisted_classes.has(_of_class_instantiation_key(leaf.ty))
                    },
                    own alias: reflect.TypeAlias => {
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
                    own leaf: _RtLeaf => match (leaf.ty.kind()) {
                        own p: reflect.Primitive => match (p.kind()) {
                            reflect.primitive.Kind.String
                            | reflect.primitive.Kind.Int
                            | reflect.primitive.Kind.Float
                            | reflect.primitive.Kind.Bool
                            | reflect.primitive.Kind.Null => false,
                            _ => true,
                        },
                        own enm: reflect.Enum => {
                            hoisted_enums.has(enm.name()) || inner_str.byte_length() > 15
                        },
                        own _: reflect.Tuple => inner_str.includes("\n"),
                        _ => true,
                    },
                    own u: _RtUnion => {
                        own all_non_prim = true;
                        for (own item in u.members) {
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
                    own _: _RtUnion => true,
                    _ => false,
                };
                if (is_union) {
                    _of_ok("(" + inner_str + ")[]")
                } else {
                    _of_ok(inner_str + "[]")
                }
            }
        },
        own m: _RtMap => {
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
            if own err: string = key_res.error {
                return _of_err(err);
            }
            own val_res =
                _of_render_type_hoisted(content, m.value, options, hoisted_classes, hoisted_enums);
            if own err: string = val_res.error {
                return _of_err(err);
            }
            own key_str = key_res.text ?? "string";
            own val_str = val_res.text ?? "unknown";
            match (options.map_style) {
                _OfMapStyle.TypeParameters => _of_ok("map<" + key_str + ", " + val_str + ">"),
                _OfMapStyle.ObjectLiteral => _of_ok("{ \"<" + key_str + ">\": " + val_str + " }"),
            }
        },
        own u: _RtUnion => {
            own value_variants: _RenderTy[] = [];
            own null_variants: _RenderTy[] = [];
            for (own v in u.members) {
                if (!_of_rt_fillable(content, v)) {
                    continue;
                }
                if (_of_rt_is_null(v)) {
                    null_variants.push(v);
                } else {
                    value_variants.push(v);
                }
            }
            own ordered: _RenderTy[] = [];
            for (own v in value_variants) {
                ordered.push(v);
            }
            for (own v in null_variants) {
                ordered.push(v);
            }
            own rendered: string[] = [];
            for (own v in ordered) {
                own res =
                    _of_render_type_hoisted(content, v, options, hoisted_classes, hoisted_enums);
                if own err: string = res.error {
                    return _of_err(err);
                }
                if own text: string = res.text {
                    rendered.push(text);
                }
            }
            _of_ok(rendered.join(or_splitter))
        },
        own leaf: _RtLeaf => match (leaf.ty.kind()) {
            own p: reflect.Primitive => match (p.kind()) {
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
            own tup: reflect.Tuple => {
                own rendered: string[] = [];
                own any_multiline = false;
                for (own item in tup.element_types()) {
                    own res = _of_render_type_hoisted(
                        content,
                        _of_to_render_ty(item),
                        options,
                        hoisted_classes,
                        hoisted_enums,
                    );
                    if own err: string = res.error {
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
                    for (own item in rendered) {
                        indented.push(item.replace_all("\n", "\n  "));
                    }
                    _of_ok("[\n  " + indented.join(",\n  ") + "\n]")
                } else {
                    _of_ok("[" + rendered.join(", ") + "]")
                }
            },
            own enm: reflect.Enum => {
                own display_name = enm.name();
                if (hoisted_enums.has(display_name)) {
                    own shown_name = if own enm_def: _OfEnum = content.enums.get(display_name) {
                        enm_def.alias ?? display_name
                    } else {
                        display_name
                    };
                    _of_ok(shown_name)
                } else if own enm_def: _OfEnum = content.enums.get(display_name) {
                    own values: string[] = [];
                    for (own v in enm_def.values) {
                        values.push("'" + (v.alias ?? v.name) + "'");
                    }
                    _of_ok(values.join(or_splitter))
                } else {
                    _of_ok(display_name)
                }
            },
            own cls: reflect.Class => {
                own class_key = _of_class_instantiation_key(leaf.ty);
                own base_name = cls.declaration_name();
                if (hoisted_classes.has(class_key)) {
                    own def = content.classes.get(class_key) ?? content.classes.get(base_name);
                    return _of_ok(_of_rendered_hoisted_class_name(leaf.ty, def));
                }
                if own mk: _MediaKind = content.media_kind(leaf.ty) {
                    return _of_ok(_of_media_kind_str(mk));
                }
                if own cls_def: _OfClass = content.classes.get(class_key)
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
            own iface: reflect.Interface => {
                own class_key = _of_class_instantiation_key(leaf.ty);
                own base_name = iface.declaration_name();
                if (hoisted_classes.has(class_key)) {
                    own def = content.classes.get(class_key) ?? content.classes.get(base_name);
                    return _of_ok(_of_rendered_hoisted_class_name(leaf.ty, def));
                }
                if own cls_def: _OfClass = content.classes.get(class_key)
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
            own lit: reflect.Literal => _of_ok(_of_render_literal(lit)),
            own alias: reflect.TypeAlias => _of_ok(alias.name()),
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
    if own err: string = content.build_error {
        return _of_err(err);
    }

    own answerable = _of_rt_answerable(content, _of_to_render_ty(content.target));
    own hints: string[] = [];
    own seen_hints: set<reflect.Type> = set.new();
    _of_rt_collect_hints(content, answerable, hints, seen_hints);
    own target = _of_rt_shown(content, answerable);

    if (options.prefix.kind == _OfSettingKind.Auto) {
        if own instruction: string = _of_media_output_instruction(content, target, options) {
            return _of_ok(instruction);
        }
    }

    own target_is_string = match (target) {
        own leaf: _RtLeaf => match (leaf.ty.kind()) {
            own p: reflect.Primitive => p.kind() == reflect.primitive.Kind.String,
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
        own leaf: _RtLeaf => match (leaf.ty.kind()) {
            own alias: reflect.TypeAlias => _of_is_json_alias(alias),
            _ => false,
        },
        _ => false,
    };
    if (target_is_json_alias) {
        return _of_ok("Respond with valid JSON.");
    }

    own hoisted_classes = _of_compute_hoisted_classes(content, options);
    own hoisted_enums = _of_compute_hoisted_enums(content, options);
    if own err: string = _of_validate_hoisted_definition_names(
        content,
        hoisted_classes,
        hoisted_enums,
    ) {
        return _of_err(err);
    }

    own prefix = _of_get_prefix(target, options, hoisted_classes);

    own target_is_simple_non_string_prim = match (target) {
        own leaf: _RtLeaf => match (leaf.ty.kind()) {
            own p: reflect.Primitive => match (p.kind()) {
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
        if own p: string = prefix {
            if (hints.is_empty()) {
                return _of_ok(p);
            }
            own lines: string[] = [p];
            for (own h in hints) {
                lines.push(h);
            }
            return _of_ok(lines.join("\n"));
        }
        return _of_ok(null);
    }

    own target_enum_name: string? = match (target) {
        own leaf: _RtLeaf => match (leaf.ty.kind()) {
            own enm: reflect.Enum => enm.name(),
            _ => null,
        },
        _ => null,
    };
    own target_is_hoisted_enum = if own ename: string = target_enum_name {
        hoisted_enums.has(ename)
    } else {
        false
    };

    own enum_definitions: string[] = [];
    for (own name in hoisted_enums) {
        if own enm: _OfEnum = content.enums.get(name) {
            own enum_str = _of_render_enum(enm, options);
            if (target_is_hoisted_enum && target_enum_name == name) {
                if own p: string = prefix {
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
    for (own name in hoisted_classes) {
        if own cls: _OfClass = content.classes.get(name) {
            own body_res = _of_render_class_hoisted(
                content,
                cls,
                options,
                hoisted_classes,
                hoisted_enums,
                true,
            );
            if own err: string = body_res.error {
                return _of_err(err);
            }
            own body = body_res.text ?? "{}";
            own display_name = _of_rendered_hoisted_definition_name(name, cls);
            own def = "";
            own cls_docs: string?[] = [cls.description, cls.docstring];
            for (own maybe_doc in cls_docs) {
                if own doc: string = maybe_doc {
                    own trimmed = doc.trim();
                    if (!trimmed.is_empty()) {
                        for (own line in trimmed.lines()) {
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
        if own err: string = target_res.error {
            return _of_err(err);
        }
        own target_str = target_res.text ?? "unknown";
        alias_defs.push(hoisted_prefix + alias_name + " = " + target_str);
    }

    own message_res = match (target) {
        own leaf: _RtLeaf => match (leaf.ty.kind()) {
            own cls: reflect.Class => {
                own class_key = _of_class_instantiation_key(leaf.ty);
                if (hoisted_classes.has(class_key)) {
                    own def = content.classes.get(class_key)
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
            own iface: reflect.Interface => {
                own class_key = _of_class_instantiation_key(leaf.ty);
                if (hoisted_classes.has(class_key)) {
                    own def = content.classes.get(class_key)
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
            own enm: reflect.Enum => {
                if (target_is_hoisted_enum) {
                    _of_ok(null)
                } else if own enm_def: _OfEnum = content.enums.get(enm.name()) {
                    _of_ok(_of_render_enum(enm_def, options))
                } else {
                    _of_ok(enm.name())
                }
            },
            own alias: reflect.TypeAlias => _of_ok(alias.name()),
            _ => _of_render_type_hoisted(content, target, options, hoisted_classes, hoisted_enums),
        },
        _ => _of_render_type_hoisted(content, target, options, hoisted_classes, hoisted_enums),
    };
    if own err: string = message_res.error {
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
    if own p: string = prefix {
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
        for (own hint in hints) {
            for (own line in hint.lines()) {
                output = output + "/// " + line + "\n";
            }
        }
    }
    if own t: string = message {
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
            own s: string => _OfStringSetting {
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
            own s: string => _OfStringSetting {
                kind: _OfSettingKind.Always,
                value: s,
            },
            OutputFormatDefault.Auto => _OfStringSetting {
                kind: _OfSettingKind.Auto,
                value: "",
            },
        },
        enum_value_prefix: match (enum_value_prefix) {
            own s: string => _OfStringSetting {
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
            own s: string => _OfStringSetting {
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
            own b: bool => {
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
            own classes: string[] => _OfHoistClasses {
                kind: _OfHoistClassesKind.Subset,
                subset: classes,
            },
        },
        always_hoist_enums: match (always_hoist_enums) {
            own b: bool => _OfBoolSetting {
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
            own b: bool => _OfBoolSetting {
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
            own s: string => _OfStringSetting {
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
    if own err: string = res.error {
        baml.sys.panic(err);
    }
    res.text ?? ""
}
