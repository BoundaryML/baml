// Provider-neutral JSON Schema lowering for `baml.json.schema`, written in
// pure BAML over `reflect`.

/// (internal) The decimal pattern a `bigint` takes in JSON Schema: canonical
/// base-10 integer string with no leading zeros or `+`.
function _bigint_pattern() -> string throws never {
    "^-?(0|[1-9][0-9]*)$"
}

/// (internal) Whether a member marked with `skip` (`@sap.Skip`) appears under
/// `naming`.
function _naming_shows(naming: Naming, skip: bool) -> bool throws never {
    match (naming) {
        Naming.Declared => true,
        Naming.Aliased => !skip,
    }
}

/// (internal) The JSON key of a field or variant under `naming`.
/// `@baml.json.Rename` holds under every naming; `@sap.Alias` applies only
/// under `Naming.Aliased`.
function _naming_key(naming: Naming, name: string, alias: string?, rename: string?) -> string
    throws never
{
    if let renamed: string = rename {
        return renamed;
    }
    match (naming) {
        Naming.Declared => name,
        Naming.Aliased => alias ?? name,
    }
}

/// (internal) Escapes a definition key for a JSON Pointer (`#/$defs/...`)
/// segment per RFC 6901.
function _json_pointer_escape(value: string) -> string throws never {
    value.replace_all("~", "~0").replace_all("/", "~1")
}

/// (internal) Joins non-blank trimmed documentation pieces with `separator`,
/// or returns `null` when both are absent or blank.
function _join_docs(first: string?, second: string?, separator: string) -> string? throws never {
    let parts: string[] = [];
    if let a: string = first {
        let trimmed = a.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if let b: string = second {
        let trimmed = b.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if (parts.is_empty()) {
        return null;
    }
    parts.join(separator)
}

/// (internal) Class/field/enum documentation: `@sap.Description` followed by
/// `///` docstring, joined by `"\n"`.
function _documentation(description: string?, docstring: string?) -> string? throws never {
    _join_docs(description, docstring, "\n")
}

/// (internal) Enum variant documentation: `@sap.Description` followed by
/// `///` docstring, joined by `" "`.
function _variant_documentation(description: string?, docstring: string?) -> string? throws never {
    _join_docs(description, docstring, " ")
}

/// (internal) What a model writes in place of `ty` (a class or enum): the
/// `Shape` associated type of its `sap.FromLlmOutput` implementation, if any.
function _llm_shape(ty: reflect.Type) -> reflect.Type? throws never {
    match (ty.kind()) {
        let _: reflect.Class => ty.associated_type(
            reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
            "Shape",
        ),
        let _: reflect.Enum => ty.associated_type(
            reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
            "Shape",
        ),
        _ => null,
    }
}

/// (internal) The hint shown for a `sap.FromLlmOutput` type: its
/// `@@sap.Description` only (never its `///` docstring).
function _llm_shape_hint(ty: reflect.Type) -> string? throws never {
    let desc_tag: sap.Description? = match (ty.kind()) {
        let cls: reflect.Class => cls.tag<sap.Description>(),
        let enm: reflect.Enum => enm.tag<sap.Description>(),
        _ => null,
    };
    if let tag: sap.Description = desc_tag {
        let trimmed = tag.text.trim();
        if (!trimmed.is_empty()) {
            return trimmed;
        }
    }
    null
}

/// (internal) The media kind tag (`"image"`, `"audio"`, `"video"`, `"pdf"`)
/// for the four built-in concrete media classes, or `null` for all other
/// classes (including user implementers of `baml.media.Media`).
///
/// Caller must pass a concrete `reflect.Class` type (not an unexpanded
/// `reflect.TypeAlias`).
function _media_kind(class_ty: reflect.Type) -> string? throws never {
    if (class_ty == root.media.Image.type()) {
        return "image";
    }
    if (class_ty == root.media.Audio.type()) {
        return "audio";
    }
    if (class_ty == root.media.Video.type()) {
        return "video";
    }
    if (class_ty == root.media.Pdf.type()) {
        return "pdf";
    }
    null
}

/// (internal) Whether `cls` is runtime-owned (a `rust class` or a runtime
/// capability such as `reflect.Package`) and therefore has no JSON form.
function _is_runtime_owned_class(cls: reflect.Class) -> bool throws never {
    match (cls.class_kind()) {
        reflect.class.Kind.Rust => true,
        reflect.class.Kind.Baml => cls.as_type() == reflect.Package.type(),
    }
}

/// (internal) Whether `ty` is the `null` primitive type (without expanding
/// type aliases).
function _is_null_type(ty: reflect.Type) -> bool throws never {
    match (ty.kind()) {
        let prim: reflect.Primitive => match (prim.kind()) {
            reflect.primitive.Kind.Null => true,
            _ => false,
        },
        _ => false,
    }
}

/// (internal) Flattens nested `reflect.Union` members into `out` without
/// expanding `reflect.TypeAlias`.
function _flatten_union(ty: reflect.Type, mut out: reflect.Type[]) -> void throws never {
    match (ty.kind()) {
        let u: reflect.Union => {
            for (let member in u.member_types()) {
                _flatten_union(member, mut out);
            }
        },
        _ => {
            out.push(ty);
        },
    }
}

/// (internal) Returns whether `alias` already appears in `within`, using
/// `same_declaration` because `reflect.Type` equality expands type aliases.
function _alias_stack_contains(within: reflect.TypeAlias[], alias: reflect.TypeAlias) -> bool
    throws never
{
    for (let seen in within) {
        if (alias.same_declaration(seen)) {
            return true;
        }
    }
    false
}

/// (internal) Parsed JSON Schema `propertyNames` constraints for a map's key type.
class _MapKeyConstraint {
    any_string: bool,
    int_pattern: bool,
    literals: string[],
}

function _push_unique_str(mut list: string[], value: string) -> void throws never {
    for (let existing in list) {
        if (existing == value) {
            return;
        }
    }
    list.push(value);
}

function _unsupported_map_key(root_key: reflect.Type) -> root.errors.Unsupported throws never {
    root.errors.Unsupported {
        message: `json_schema: map key type \`${root_key.to_string()}\` has no JSON object key form; a key type must be string, int, bigint, bool, enum, or literals thereof`,
    }
}

/// (internal) Validates a map's key type for JSON Schema and collects
/// `propertyNames` constraints under `naming`.
function _map_keys(key: reflect.Type, naming: Naming) -> _MapKeyConstraint
    throws root.errors.Unsupported
{
    let out = _MapKeyConstraint {
        any_string: false,
        int_pattern: false,
        literals: [],
    };
    let within: reflect.TypeAlias[] = [];
    _map_keys_walk(key, key, naming, mut within, mut out);
    out
}

function _map_keys_walk(
    root_key: reflect.Type,
    ty: reflect.Type,
    naming: Naming,
    mut within: reflect.TypeAlias[],
    mut out: _MapKeyConstraint,
) -> void throws root.errors.Unsupported {
    match (ty.kind()) {
        let u: reflect.Union => {
            let members = u.member_types();
            if (members.is_empty()) {
                throw _unsupported_map_key(root_key);
            }
            for (let member in members) {
                _map_keys_walk(root_key, member, naming, mut within, mut out);
            }
        },
        let alias: reflect.TypeAlias => {
            if (_alias_stack_contains(within, alias)) {
                throw _unsupported_map_key(root_key);
            }
            within.push(alias);
            _map_keys_walk(root_key, alias.target(), naming, mut within, mut out);
            let _ = within.pop();
        },
        let prim: reflect.Primitive => match (prim.kind()) {
            reflect.primitive.Kind.String | reflect.primitive.Kind.Unknown => {
                out.any_string = true;
            },
            reflect.primitive.Kind.Int | reflect.primitive.Kind.Bigint => {
                out.int_pattern = true;
            },
            reflect.primitive.Kind.Bool => {
                _push_unique_str(mut out.literals, "false");
                _push_unique_str(mut out.literals, "true");
            },
            reflect.primitive.Kind.Never => {},
            _ => {
                throw _unsupported_map_key(root_key);
            },
        },
        let lit: reflect.Literal => match (lit.value()) {
            let s: string => {
                _push_unique_str(mut out.literals, s);
            },
            let i: int => {
                _push_unique_str(mut out.literals, i.to_string());
            },
            let bi: bigint => {
                _push_unique_str(mut out.literals, bi.to_string());
            },
            let b: bool => {
                _push_unique_str(mut out.literals, if (b) { "true" } else { "false" });
            },
            _ => {
                throw _unsupported_map_key(root_key);
            },
        },
        let enm: reflect.Enum => {
            for (let v in enm.values()) {
                if (!_naming_shows(naming, v.has_tag<sap.Skip>())) {
                    continue;
                }
                let alias_tag = v.tag<sap.Alias>();
                let alias_name: string? = if let tag: sap.Alias = alias_tag {
                    tag.name
                } else {
                    null
                };
                let rename_tag = v.tag<Rename>();
                let rename_key: string? = if let tag: Rename = rename_tag {
                    tag.key
                } else {
                    null
                };
                _push_unique_str(
                    mut out.literals,
                    _naming_key(naming, v.name, alias_name, rename_key),
                );
            }
        },
        let ev: reflect.EnumVariant => {
            let v = ev.value();
            if (_naming_shows(naming, v.has_tag<sap.Skip>())) {
                let alias_tag = v.tag<sap.Alias>();
                let alias_name: string? = if let tag: sap.Alias = alias_tag {
                    tag.name
                } else {
                    null
                };
                let rename_tag = v.tag<Rename>();
                let rename_key: string? = if let tag: Rename = rename_tag {
                    tag.key
                } else {
                    null
                };
                _push_unique_str(
                    mut out.literals,
                    _naming_key(naming, v.name, alias_name, rename_key),
                );
            }
        },
        _ => {
            throw _unsupported_map_key(root_key);
        },
    }
}

/// (internal) Whether `null` is a value of `ty` (matching
/// `baml_type::accepts_null`), so a class field of type `ty` may be absent
/// from JSON and omitted from `required`.
function _accepts_null(ty: reflect.Type) -> bool throws never {
    let within: reflect.TypeAlias[] = [];
    _accepts_null_within(ty, mut within)
}

function _accepts_null_within(ty: reflect.Type, mut within: reflect.TypeAlias[]) -> bool throws never {
    match (ty.kind()) {
        let prim: reflect.Primitive => match (prim.kind()) {
            reflect.primitive.Kind.Null | reflect.primitive.Kind.Unknown => true,
            _ => false,
        },
        let u: reflect.Union => {
            for (let member in u.member_types()) {
                if (_accepts_null_within(member, mut within)) {
                    return true;
                }
            }
            false
        },
        let alias: reflect.TypeAlias => {
            if (_alias_stack_contains(within, alias)) {
                return false;
            }
            within.push(alias);
            let result = _accepts_null_within(alias.target(), mut within);
            let _ = within.pop();
            result
        },
        _ => false,
    }
}

/// (internal) Whether `ty` has an empty value for a `@sap.Skip` field under
/// `Naming.Aliased`.
function _has_empty_value(ty: reflect.Type) -> bool throws never {
    let seen_classes: set<reflect.Type> = set.new();
    let seen_aliases: reflect.TypeAlias[] = [];
    _has_empty_value_within(ty, mut seen_classes, mut seen_aliases)
}

function _has_empty_value_within(
    ty: reflect.Type,
    mut seen_classes: set<reflect.Type>,
    mut seen_aliases: reflect.TypeAlias[],
) -> bool throws never {
    match (ty.kind()) {
        let prim: reflect.Primitive => match (prim.kind()) {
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
        let _: reflect.Literal => true,
        let _: reflect.Array => true,
        let _: reflect.Map => true,
        let enm: reflect.Enum => {
            for (let v in enm.values()) {
                if (!v.has_tag<sap.Skip>()) {
                    return true;
                }
            }
            false
        },
        let _: reflect.EnumVariant => true,
        let u: reflect.Union => {
            let members = u.member_types();
            for (let m in members) {
                if (_is_null_type(m)) {
                    return true;
                }
            }
            for (let m in members) {
                if (_has_empty_value_within(m, mut seen_classes, mut seen_aliases)) {
                    return true;
                }
            }
            false
        },
        let cls: reflect.Class => {
            let cls_ty = cls.as_type();
            if (_media_kind(cls_ty) != null || _is_runtime_owned_class(cls)) {
                return false;
            }
            if (!seen_classes.add(cls_ty)) {
                return false;
            }
            let all_have_empty = true;
            for (let field in cls.fields()) {
                if (!_has_empty_value_within(field.type, mut seen_classes, mut seen_aliases)) {
                    all_have_empty = false;
                    break;
                }
            }
            let _ = seen_classes.remove(cls_ty);
            all_have_empty
        },
        let tup: reflect.Tuple => {
            for (let elem in tup.element_types()) {
                if (!_has_empty_value_within(elem, mut seen_classes, mut seen_aliases)) {
                    return false;
                }
            }
            true
        },
        let alias: reflect.TypeAlias => {
            if (_alias_stack_contains(seen_aliases, alias)) {
                return false;
            }
            seen_aliases.push(alias);
            let result = _has_empty_value_within(alias.target(), mut seen_classes, mut seen_aliases);
            let _ = seen_aliases.pop();
            result
        },
        let _: reflect.Function => false,
        let _: reflect.Interface => false,
        let _: reflect.GenericInterface => false,
        let _: reflect.GenericClass => false,
    }
}

// ─── JSON inhabitance analysis ───────────────────────────────────────────────

/// (internal) What a type's values look like as JSON once values with no JSON
/// form are set aside.
enum _SchemaStatus {
    Json,
    NoJson,
    Empty,
}

/// (internal) One shown field recorded during inhabitance analysis.
class _SchemaFieldInfo {
    name: string,
    ty: reflect.Type,
}

/// (internal) Kind of analyzed definition in `_SchemaAnalysis`.
enum _SchemaDefKind {
    Class,
    RuntimeOwned,
    Alias,
    Shaped,
}

/// (internal) Analyzed definition entry for a class, recursive type alias, or
/// shaped class/enum.
class _SchemaDef {
    kind: _SchemaDefKind,
    display_name: string,
    fields: _SchemaFieldInfo[],
    unfillable_field: string?,
    target: reflect.Type?,
    inhabited: bool,
    status: _SchemaStatus,
}

/// (internal) Maps a `reflect.TypeAlias` to its definition index using
/// `same_declaration`.
class _AliasIndexEntry {
    alias: reflect.TypeAlias,
    def_index: int,
}

/// (internal) Computes `JsonInhabitance` over the reachable definition graph
/// using two fixpoints (inhabited greatest fixpoint, then Json/finite
/// alternating fixpoint) and produces human-readable witnesses for failures.
class _SchemaAnalysis {
    naming: Naming,
    defs: _SchemaDef[],
    class_index: map<reflect.Type, int>,
    enum_index: map<reflect.Type, int>,
    alias_index: _AliasIndexEntry[],

    function new(naming: Naming) -> _SchemaAnalysis throws never {
        let class_index: map<reflect.Type, int> = {};
        let enum_index: map<reflect.Type, int> = {};
        _SchemaAnalysis {
            naming: naming,
            defs: [],
            class_index: class_index,
            enum_index: enum_index,
            alias_index: [],
        }
    }

    function _find_alias_index(self, alias: reflect.TypeAlias) -> int? throws never {
        for (let entry in self.alias_index) {
            if (alias.same_declaration(entry.alias)) {
                return entry.def_index;
            }
        }
        null
    }

    function _insert_def(mut self, move def: _SchemaDef) -> int throws never {
        let idx = self.defs.length();
        self.defs.push(move def);
        idx
    }

    function discover(mut self, ty: reflect.Type) -> void throws root.errors.Unsupported {
        match (ty.kind()) {
            let prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Unknown => {
                    throw root.errors.Unsupported {
                        message: "json_schema: `unknown` admits every value, which no schema describes",
                    };
                },
                _ => {},
            },
            let _: reflect.Interface => {
                throw root.errors.Unsupported {
                    message: `json_schema: interface type \`${ty.to_string()}\` admits values of types not known here, which no schema describes`,
                };
            },
            let _: reflect.GenericInterface => {
                throw root.errors.Unsupported {
                    message: `json_schema: interface type \`${ty.to_string()}\` admits values of types not known here, which no schema describes`,
                };
            },
            let _: reflect.GenericClass => {
                throw root.errors.Unsupported {
                    message: `json_schema: \`${ty.to_string()}\` is not a resolved type`,
                };
            },
            let _: reflect.Literal => {},
            let _: reflect.Function => {},
            let _: reflect.EnumVariant => {},
            let arr: reflect.Array => {
                self.discover(arr.element_type());
            },
            let m: reflect.Map => {
                let _ = _map_keys(m.key_type(), self.naming);
                self.discover(m.value_type());
            },
            let tup: reflect.Tuple => {
                for (let elem in tup.element_types()) {
                    self.discover(elem);
                }
            },
            let u: reflect.Union => {
                let members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (let member in members) {
                    self.discover(member);
                }
            },
            let enm: reflect.Enum => {
                let enm_ty = enm.as_type();
                if (self.enum_index.has(enm_ty)) {
                    return;
                }
                if let shape: reflect.Type = _llm_shape(enm_ty) {
                    let idx = self._insert_def(_SchemaDef {
                        kind: _SchemaDefKind.Shaped,
                        display_name: enm.name(),
                        fields: [],
                        unfillable_field: null,
                        target: shape,
                        inhabited: true,
                        status: _SchemaStatus.Json,
                    });
                    let _ = self.enum_index.set(enm_ty, idx);
                    self.discover(shape);
                }
            },
            let cls: reflect.Class => {
                let cls_ty = cls.as_type();
                let shape = _llm_shape(cls_ty);
                if (!cls.type_args().is_empty() && shape == null) {
                    throw root.errors.Unsupported {
                        message: `json_schema: generic class instance \`${ty.to_string()}\` is not supported yet`,
                    };
                }
                if (_media_kind(cls_ty) != null) {
                    return;
                }
                if (self.class_index.has(cls_ty)) {
                    return;
                }
                if let s: reflect.Type = shape {
                    let idx = self._insert_def(_SchemaDef {
                        kind: _SchemaDefKind.Shaped,
                        display_name: cls.name(),
                        fields: [],
                        unfillable_field: null,
                        target: s,
                        inhabited: true,
                        status: _SchemaStatus.Json,
                    });
                    let _ = self.class_index.set(cls_ty, idx);
                    self.discover(s);
                    return;
                }
                if (_is_runtime_owned_class(cls)) {
                    let idx = self._insert_def(_SchemaDef {
                        kind: _SchemaDefKind.RuntimeOwned,
                        display_name: cls.name(),
                        fields: [],
                        unfillable_field: null,
                        target: null,
                        inhabited: true,
                        status: _SchemaStatus.Json,
                    });
                    let _ = self.class_index.set(cls_ty, idx);
                    return;
                }
                let shown_fields: _SchemaFieldInfo[] = [];
                let unfillable: string? = null;
                for (let field in cls.fields()) {
                    if (_naming_shows(self.naming, field.has_tag<sap.Skip>())) {
                        shown_fields.push(_SchemaFieldInfo {
                            name: field.name,
                            ty: field.type,
                        });
                    } else if (unfillable == null) {
                        if (!_has_empty_value(field.type)) {
                            unfillable = field.name;
                        }
                    }
                }
                let field_tys: reflect.Type[] = [];
                for (let f in shown_fields) {
                    field_tys.push(f.ty);
                }
                let idx = self._insert_def(_SchemaDef {
                    kind: _SchemaDefKind.Class,
                    display_name: cls.name(),
                    fields: shown_fields,
                    unfillable_field: unfillable,
                    target: null,
                    inhabited: true,
                    status: _SchemaStatus.Json,
                });
                let _ = self.class_index.set(cls_ty, idx);
                for (let ft in field_tys) {
                    self.discover(ft);
                }
            },
            let alias: reflect.TypeAlias => {
                if (self._find_alias_index(alias) != null) {
                    return;
                }
                let target = alias.target();
                let idx = self._insert_def(_SchemaDef {
                    kind: _SchemaDefKind.Alias,
                    display_name: alias.name(),
                    fields: [],
                    unfillable_field: null,
                    target: target,
                    inhabited: true,
                    status: _SchemaStatus.Json,
                });
                self.alias_index.push(_AliasIndexEntry {
                    alias: alias,
                    def_index: idx,
                });
                self.discover(target);
            },
        }
    }

    function solve(mut self) -> void throws never {
        let count = self.defs.length();

        // Phase 1: greatest fixpoint of `inhabited`.
        while (true) {
            let changed = false;
            for (let i = 0; i < count; i += 1) {
                if (self.defs[i].inhabited && !self._body_inhabited(i)) {
                    self.defs[i].inhabited = false;
                    changed = true;
                }
            }
            if (!changed) {
                break;
            }
        }
        for (let i = 0; i < count; i += 1) {
            self.defs[i].status = if (self.defs[i].inhabited) {
                _SchemaStatus.Json
            } else {
                _SchemaStatus.Empty
            };
        }

        // Phase 2: alternate greatest fixpoint of `Json` and least fixpoint of
        // `finite` until no cyclic-only definitions remain.
        while (true) {
            while (true) {
                let changed = false;
                for (let i = 0; i < count; i += 1) {
                    if (
                        self.defs[i].status == _SchemaStatus.Json
                            && self._body_status(i) == _SchemaStatus.NoJson
                    ) {
                        self.defs[i].status = _SchemaStatus.NoJson;
                        changed = true;
                    }
                }
                if (!changed) {
                    break;
                }
            }

            let finite = root.Array.filled(count, false);
            while (true) {
                let changed = false;
                for (let i = 0; i < count; i += 1) {
                    if (
                        self.defs[i].status == _SchemaStatus.Json
                            && !finite[i]
                            && self._body_finite(i, finite)
                    ) {
                        finite[i] = true;
                        changed = true;
                    }
                }
                if (!changed) {
                    break;
                }
            }

            let found_cyclic = false;
            for (let i = 0; i < count; i += 1) {
                if (self.defs[i].status == _SchemaStatus.Json && !finite[i]) {
                    self.defs[i].status = _SchemaStatus.NoJson;
                    found_cyclic = true;
                }
            }
            if (!found_cyclic) {
                break;
            }
        }
    }

    function _enum_leaf_status(self, enm: reflect.Enum) -> _SchemaStatus throws never {
        let variants = enm.values();
        if (variants.is_empty()) {
            return _SchemaStatus.Empty;
        }
        for (let v in variants) {
            if (_naming_shows(self.naming, v.has_tag<sap.Skip>())) {
                return _SchemaStatus.Json;
            }
        }
        _SchemaStatus.NoJson
    }

    function inhabited(self, ty: reflect.Type) -> bool throws never {
        match (ty.kind()) {
            let prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Never => false,
                _ => true,
            },
            let _: reflect.Literal => true,
            let _: reflect.Array => true,
            let _: reflect.Map => true,
            let _: reflect.Function => true,
            let _: reflect.Interface => true,
            let _: reflect.GenericInterface => true,
            let _: reflect.GenericClass => true,
            let _: reflect.EnumVariant => true,
            let enm: reflect.Enum => {
                if let idx: int = self.enum_index.get(enm.as_type()) {
                    return self.defs[idx].inhabited;
                }
                !enm.values().is_empty()
            },
            let u: reflect.Union => {
                let members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (let m in members) {
                    if (self.inhabited(m)) {
                        return true;
                    }
                }
                false
            },
            let tup: reflect.Tuple => {
                for (let elem in tup.element_types()) {
                    if (!self.inhabited(elem)) {
                        return false;
                    }
                }
                true
            },
            let cls: reflect.Class => {
                let cls_ty = cls.as_type();
                if (_media_kind(cls_ty) != null) {
                    return true;
                }
                if let idx: int = self.class_index.get(cls_ty) {
                    return self.defs[idx].inhabited;
                }
                true
            },
            let alias: reflect.TypeAlias => {
                if let idx: int = self._find_alias_index(alias) {
                    return self.defs[idx].inhabited;
                }
                true
            },
        }
    }

    function status(self, ty: reflect.Type) -> _SchemaStatus throws never {
        if (!self.inhabited(ty)) {
            return _SchemaStatus.Empty;
        }
        match (ty.kind()) {
            let prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => _SchemaStatus.Json,
                reflect.primitive.Kind.Never => _SchemaStatus.Empty,
                _ => _SchemaStatus.NoJson,
            },
            let lit: reflect.Literal => match (lit.value()) {
                let _: float => _SchemaStatus.NoJson,
                _ => _SchemaStatus.Json,
            },
            let _: reflect.Function => _SchemaStatus.NoJson,
            let _: reflect.Interface => _SchemaStatus.NoJson,
            let _: reflect.GenericInterface => _SchemaStatus.NoJson,
            let _: reflect.GenericClass => _SchemaStatus.NoJson,
            let enm: reflect.Enum => {
                if let idx: int = self.enum_index.get(enm.as_type()) {
                    return self.defs[idx].status;
                }
                self._enum_leaf_status(enm)
            },
            let ev: reflect.EnumVariant => {
                if (_naming_shows(self.naming, ev.value().has_tag<sap.Skip>())) {
                    _SchemaStatus.Json
                } else {
                    _SchemaStatus.NoJson
                }
            },
            let u: reflect.Union => {
                let members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (let m in members) {
                    if (self.status(m) == _SchemaStatus.Json) {
                        return _SchemaStatus.Json;
                    }
                }
                _SchemaStatus.NoJson
            },
            let arr: reflect.Array => match (self.status(arr.element_type())) {
                _SchemaStatus.Json | _SchemaStatus.Empty => _SchemaStatus.Json,
                _SchemaStatus.NoJson => _SchemaStatus.NoJson,
            },
            let m: reflect.Map => match (self.status(m.value_type())) {
                _SchemaStatus.Json | _SchemaStatus.Empty => _SchemaStatus.Json,
                _SchemaStatus.NoJson => _SchemaStatus.NoJson,
            },
            let tup: reflect.Tuple => {
                for (let elem in tup.element_types()) {
                    if (self.status(elem) != _SchemaStatus.Json) {
                        return _SchemaStatus.NoJson;
                    }
                }
                _SchemaStatus.Json
            },
            let cls: reflect.Class => {
                let cls_ty = cls.as_type();
                if (_media_kind(cls_ty) != null) {
                    return _SchemaStatus.Json;
                }
                if let idx: int = self.class_index.get(cls_ty) {
                    return self.defs[idx].status;
                }
                _SchemaStatus.Json
            },
            let alias: reflect.TypeAlias => {
                if let idx: int = self._find_alias_index(alias) {
                    return self.defs[idx].status;
                }
                _SchemaStatus.Json
            },
        }
    }

    function _finite(self, ty: reflect.Type, finite: bool[]) -> bool throws never {
        match (ty.kind()) {
            let prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => true,
                _ => false,
            },
            let _: reflect.Literal => true,
            let _: reflect.Array => true,
            let _: reflect.Map => true,
            let _: reflect.Function => false,
            let _: reflect.Interface => false,
            let _: reflect.GenericInterface => false,
            let _: reflect.GenericClass => false,
            let enm: reflect.Enum => {
                if let idx: int = self.enum_index.get(enm.as_type()) {
                    return finite[idx];
                }
                self._enum_leaf_status(enm) == _SchemaStatus.Json
            },
            let ev: reflect.EnumVariant =>
                _naming_shows(self.naming, ev.value().has_tag<sap.Skip>()),
            let u: reflect.Union => {
                let members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (let m in members) {
                    if (self.status(m) == _SchemaStatus.Json && self._finite(m, finite)) {
                        return true;
                    }
                }
                false
            },
            let tup: reflect.Tuple => {
                for (let elem in tup.element_types()) {
                    if (!self._finite(elem, finite)) {
                        return false;
                    }
                }
                true
            },
            let cls: reflect.Class => {
                let cls_ty = cls.as_type();
                if (_media_kind(cls_ty) != null) {
                    return true;
                }
                if let idx: int = self.class_index.get(cls_ty) {
                    return finite[idx];
                }
                true
            },
            let alias: reflect.TypeAlias => {
                if let idx: int = self._find_alias_index(alias) {
                    return finite[idx];
                }
                true
            },
        }
    }

    function _body_inhabited(self, idx: int) -> bool throws never {
        match (self.defs[idx].kind) {
            _SchemaDefKind.Class => {
                for (let f in self.defs[idx].fields) {
                    if (!self.inhabited(f.ty)) {
                        return false;
                    }
                }
                true
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if let target: reflect.Type = self.defs[idx].target {
                    return self.inhabited(target);
                }
                true
            },
            _SchemaDefKind.RuntimeOwned => true,
        }
    }

    function _body_status(self, idx: int) -> _SchemaStatus throws never {
        match (self.defs[idx].kind) {
            _SchemaDefKind.Class => {
                if (self.defs[idx].unfillable_field != null) {
                    return _SchemaStatus.NoJson;
                }
                for (let f in self.defs[idx].fields) {
                    if (self.status(f.ty) != _SchemaStatus.Json) {
                        return _SchemaStatus.NoJson;
                    }
                }
                _SchemaStatus.Json
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if let target: reflect.Type = self.defs[idx].target {
                    return self.status(target);
                }
                _SchemaStatus.Json
            },
            _SchemaDefKind.RuntimeOwned => _SchemaStatus.NoJson,
        }
    }

    function _body_finite(self, idx: int, finite: bool[]) -> bool throws never {
        match (self.defs[idx].kind) {
            _SchemaDefKind.Class => {
                if (self.defs[idx].unfillable_field != null) {
                    return false;
                }
                for (let f in self.defs[idx].fields) {
                    if (!self._finite(f.ty, finite)) {
                        return false;
                    }
                }
                true
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if let target: reflect.Type = self.defs[idx].target {
                    return self._finite(target, finite);
                }
                true
            },
            _SchemaDefKind.RuntimeOwned => false,
        }
    }

    /// Produces the witness reason for a `NoJson` type, matching
    /// `baml_type::json_inhabit::Witness::reason`.
    function witness_reason(self, ty: reflect.Type) -> string throws never {
        let steps: string[] = [];
        let seen: set<int> = set.new();
        let cause = self._witness_walk(ty, mut steps, mut seen);
        steps.join("") + cause
    }

    function _witness_walk(self, ty: reflect.Type, mut steps: string[], mut seen: set<int>) -> string
        throws never
    {
        let st = self.status(ty);
        match (ty.kind()) {
            let u: reflect.Union => {
                let members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (let m in members) {
                    if (self.status(m) == st) {
                        return self._witness_walk(m, mut steps, mut seen);
                    }
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            let arr: reflect.Array => self._witness_walk(arr.element_type(), mut steps, mut seen),
            let m: reflect.Map => self._witness_walk(m.value_type(), mut steps, mut seen),
            let tup: reflect.Tuple => {
                for (let elem in tup.element_types()) {
                    let is_culprit = if (st == _SchemaStatus.Empty) {
                        !self.inhabited(elem)
                    } else {
                        self.status(elem) == _SchemaStatus.NoJson
                    };
                    if (is_culprit) {
                        return self._witness_walk(elem, mut steps, mut seen);
                    }
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            let enm: reflect.Enum => {
                if let idx: int = self.enum_index.get(enm.as_type()) {
                    return self._witness_def(idx, ty, st, mut steps, mut seen);
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            let cls: reflect.Class => {
                if let idx: int = self.class_index.get(cls.as_type()) {
                    return self._witness_def(idx, ty, st, mut steps, mut seen);
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            let alias: reflect.TypeAlias => {
                if let idx: int = self._find_alias_index(alias) {
                    return self._witness_def(idx, ty, st, mut steps, mut seen);
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            _ => `\`${ty.to_string()}\` has no JSON form`,
        }
    }

    function _witness_def(
        self,
        idx: int,
        ty: reflect.Type,
        st: _SchemaStatus,
        mut steps: string[],
        mut seen: set<int>,
    ) -> string throws never {
        if (!seen.add(idx)) {
            return `every value of \`${self.defs[idx].display_name}\` is cyclic`;
        }
        match (self.defs[idx].kind) {
            _SchemaDefKind.Class => {
                if (st != _SchemaStatus.Empty) {
                    if let unfillable: string = self.defs[idx].unfillable_field {
                        return `field \`${self.defs[idx].display_name}.${unfillable}\` is \`@sap.Skip\`, so JSON leaves it out, and its type has no empty value to hold`;
                    }
                }
                for (let f in self.defs[idx].fields) {
                    let is_culprit = if (st == _SchemaStatus.Empty) {
                        !self.inhabited(f.ty)
                    } else {
                        self.status(f.ty) == _SchemaStatus.NoJson
                    };
                    if (is_culprit) {
                        steps.push(`field \`${self.defs[idx].display_name}.${f.name}\`: `);
                        return self._witness_walk(f.ty, mut steps, mut seen);
                    }
                }
                `every value of \`${self.defs[idx].display_name}\` is cyclic, and JSON holds only finite values`
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if let target: reflect.Type = self.defs[idx].target {
                    return self._witness_walk(target, mut steps, mut seen);
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            _SchemaDefKind.RuntimeOwned => `\`${ty.to_string()}\` has no JSON form`,
        }
    }
}

// ─── JSON Schema emission ────────────────────────────────────────────────────

/// (internal) Tracks a `reflect.TypeAlias` definition key and build state in
/// `_SchemaBuilder` by `same_declaration`.
class _AliasKeyEntry {
    alias: reflect.TypeAlias,
    key: string,
    building: bool,
    referenced: bool,
}

/// (internal) Sets `doc` as the schema's `description`. A schema that already
/// has one (such as an enum documenting its variants, or a shaped type) keeps
/// its existing description after `doc`, separated by `"\n\n"`.
function _describe_json(mut schema: json, doc: string?) -> void throws never {
    let text: string = doc else {
        return;
    };
    if (schema is map<string, json>) {
        if let existing: string = schema.get("description") {
            let _ = schema.set("description", `${text}\n\n${existing}`);
        } else {
            let _ = schema.set("description", text);
        }
    }
}

/// (internal) Widens a schema to accept `null`. A plain `type` becomes a type
/// list `[kind, "null"]` (and an `enum` gains `null`); a `const` or `$ref`
/// becomes `anyOf`.
function _with_null(move base: json) -> json throws never {
    if (base is map<string, json>) {
        if (!base.has("const")) {
            if let kind: string = base.get("type") {
                let widened: json[] = [kind, "null"];
                let _ = base.set("type", move widened);
                if let values: json[] = base.get("enum") {
                    let updated = values;
                    updated.push(null);
                    let _ = base.set("enum", move updated);
                }
                return base;
            }
        }
        let null_schema: map<string, json> = { "type": "null" };
        let arms: json[] = [base, null_schema];
        let wrapper: map<string, json> = { "anyOf": arms };
        return wrapper;
    }
    let null_schema: map<string, json> = { "type": "null" };
    let arms: json[] = [base, null_schema];
    let wrapper: map<string, json> = { "anyOf": arms };
    wrapper
}

/// (internal) The tagged JSON object schema for a built-in concrete media type.
function _media_schema(kind: string) -> json throws never {
    let kind_prop: map<string, json> = { "type": "string", "const": kind };
    let source_enum: json[] = ["url", "base64"];
    let source_prop: map<string, json> = { "type": "string", "enum": source_enum };
    let value_prop: map<string, json> = { "type": "string" };
    let mime_types: json[] = ["string", "null"];
    let mime_prop: map<string, json> = { "type": mime_types };
    let name_prop: map<string, json> = { "type": "string" };
    let props: map<string, json> = {
        "kind": kind_prop,
        "source": source_prop,
        "value": value_prop,
        "mime": mime_prop,
        "name": name_prop,
    };
    let req: json[] = ["kind", "source", "value", "mime"];
    let out: map<string, json> = { "type": "object", "properties": props, "required": req };
    out
}

/// (internal) Enum documentation: the enum's own documentation, followed by
/// `- <variant>: <documentation>` lines for documented shown variants.
function _enum_documentation(enm: reflect.Enum, naming: Naming) -> string? throws never {
    let variant_lines: string[] = [];
    for (let v in enm.values()) {
        if (!_naming_shows(naming, v.has_tag<sap.Skip>())) {
            continue;
        }
        let desc_tag = v.tag<sap.Description>();
        let desc: string? = if let tag: sap.Description = desc_tag {
            tag.text
        } else {
            null
        };
        if let vdoc: string = _variant_documentation(desc, v.docstring()) {
            let alias_tag = v.tag<sap.Alias>();
            let alias_name: string? = if let tag: sap.Alias = alias_tag {
                tag.name
            } else {
                null
            };
            let rename_tag = v.tag<Rename>();
            let rename_key: string? = if let tag: Rename = rename_tag {
                tag.key
            } else {
                null
            };
            let key = _naming_key(naming, v.name, alias_name, rename_key);
            variant_lines.push(`- ${key}: ${vdoc}`);
        }
    }
    let enum_desc_tag = enm.tag<sap.Description>();
    let enum_desc: string? = if let tag: sap.Description = enum_desc_tag {
        tag.text
    } else {
        null
    };
    let own_doc = _documentation(enum_desc, enm.docstring());
    let variant_block: string? = if (variant_lines.is_empty()) {
        null
    } else {
        variant_lines.join("\n")
    };
    let sections: string[] = [];
    if let d: string = own_doc {
        sections.push(d);
    }
    if let vb: string = variant_block {
        sections.push(vb);
    }
    if (sections.is_empty()) {
        return null;
    }
    sections.join("\n\n")
}

/// (internal) Shallow-copies a `map<string, json>` so a recursive root class's
/// entry in `$defs` does not alias the root object when `"$defs"` is added.
function _shallow_copy_json_map(src: map<string, json>) -> map<string, json> throws never {
    let out: map<string, json> = {};
    for (let (let k, let v) in src.entries()) {
        let _ = out.set(k, move v);
    }
    out
}

/// (internal) Builds the provider-neutral JSON Schema document and its `$defs`.
class _SchemaBuilder {
    naming: Naming,
    analysis: _SchemaAnalysis,
    class_keys: map<reflect.Type, string>,
    alias_entries: _AliasKeyEntry[],
    used_keys: set<string>,
    definitions: map<string, json>,
    building_classes: set<reflect.Type>,
    referenced_classes: set<reflect.Type>,
    shaping: set<reflect.Type>,

    function new(naming: Naming, move analysis: _SchemaAnalysis) -> _SchemaBuilder throws never {
        let class_keys: map<reflect.Type, string> = {};
        let definitions: map<string, json> = {};
        _SchemaBuilder {
            naming: naming,
            analysis: analysis,
            class_keys: class_keys,
            alias_entries: [],
            used_keys: set.new(),
            definitions: definitions,
            building_classes: set.new(),
            referenced_classes: set.new(),
            shaping: set.new(),
        }
    }

    function _allocate_key(mut self, name: string) -> string throws never {
        let candidate = name;
        let n = 2;
        while (self.used_keys.has(candidate)) {
            candidate = `${name}_${n}`;
            n += 1;
        }
        let _ = self.used_keys.add(candidate);
        candidate
    }

    function _class_def_key(mut self, cls: reflect.Class) -> string throws never {
        let cls_ty = cls.as_type();
        if let existing: string = self.class_keys.get(cls_ty) {
            return existing;
        }
        let key = self._allocate_key(cls.name());
        let _ = self.class_keys.set(cls_ty, key);
        key
    }

    function _alias_entry_idx(mut self, alias: reflect.TypeAlias) -> int throws never {
        for (let i = 0; i < self.alias_entries.length(); i += 1) {
            if (alias.same_declaration(self.alias_entries[i].alias)) {
                return i;
            }
        }
        let key = self._allocate_key(alias.name());
        let idx = self.alias_entries.length();
        self.alias_entries.push(_AliasKeyEntry {
            alias: alias,
            key: key,
            building: false,
            referenced: false,
        });
        idx
    }

    function emit(mut self, ty: reflect.Type) -> json throws root.errors.Unsupported {
        if let shape: reflect.Type = _llm_shape(ty) {
            return self.shaped(ty, shape);
        }
        match (ty.kind()) {
            let u: reflect.Union => {
                let flat: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut flat);
                self.union_schema(flat)
            },
            let arr: reflect.Array => {
                let inner = arr.element_type();
                match (self.analysis.status(inner)) {
                    _SchemaStatus.Json => {
                        let out: map<string, json> = { "type": "array", "items": self.emit(inner) };
                        out
                    },
                    _ => {
                        let out: map<string, json> = { "type": "array", "maxItems": 0 };
                        out
                    },
                }
            },
            let tup: reflect.Tuple => {
                let elements = tup.element_types();
                let prefix_items: json[] = [];
                for (let elem in elements) {
                    prefix_items.push(self.emit(elem));
                }
                let count = elements.length();
                let out: map<string, json> = {
                    "type": "array",
                    "prefixItems": prefix_items,
                    "items": false,
                    "minItems": count,
                    "maxItems": count,
                };
                out
            },
            let m: reflect.Map => {
                let keys = _map_keys(m.key_type(), self.naming);
                let val_ty = m.value_type();
                let additional: json = match (self.analysis.status(val_ty)) {
                    _SchemaStatus.Json => self.emit(val_ty),
                    _ => false,
                };
                let out: map<string, json> =
                    { "type": "object", "additionalProperties": additional };
                if (!keys.any_string) {
                    if (keys.int_pattern && keys.literals.is_empty()) {
                        let prop_names: map<string, json> = { "pattern": _bigint_pattern() };
                        let _ = out.set("propertyNames", move prop_names);
                    } else if (!keys.int_pattern) {
                        let enum_vals: json[] = [];
                        for (let k in keys.literals) {
                            enum_vals.push(k);
                        }
                        let prop_names: map<string, json> = { "enum": enum_vals };
                        let _ = out.set("propertyNames", move prop_names);
                    } else {
                        let enum_vals: json[] = [];
                        for (let k in keys.literals) {
                            enum_vals.push(k);
                        }
                        let pattern_branch: map<string, json> = { "pattern": _bigint_pattern() };
                        let enum_branch: map<string, json> = { "enum": enum_vals };
                        let branches: json[] = [pattern_branch, enum_branch];
                        let prop_names: map<string, json> = { "anyOf": branches };
                        let _ = out.set("propertyNames", move prop_names);
                    }
                }
                out
            },
            let cls: reflect.Class => {
                let cls_ty = cls.as_type();
                if let mk: string = _media_kind(cls_ty) {
                    return _media_schema(mk);
                }
                self.reference_class(cls)
            },
            let alias: reflect.TypeAlias => self.reference_alias(alias),
            let prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Int => {
                    let out: map<string, json> = {
                        "type": "integer",
                        "minimum": int.min_value(),
                        "maximum": int.max_value(),
                    };
                    out
                },
                reflect.primitive.Kind.Bigint => {
                    let out: map<string, json> = { "type": "string", "pattern": _bigint_pattern() };
                    out
                },
                reflect.primitive.Kind.Float => {
                    let out: map<string, json> = { "type": "number" };
                    out
                },
                reflect.primitive.Kind.String => {
                    let out: map<string, json> = { "type": "string" };
                    out
                },
                reflect.primitive.Kind.Bool => {
                    let out: map<string, json> = { "type": "boolean" };
                    out
                },
                reflect.primitive.Kind.Null => {
                    let out: map<string, json> = { "type": "null" };
                    out
                },
                _ => {
                    throw root.errors.Unsupported {
                        message: `json_schema: \`${ty.to_string()}\` has no JSON form`,
                    };
                },
            },
            let lit: reflect.Literal => match (lit.value()) {
                let i: int => {
                    let out: map<string, json> = { "type": "integer", "const": i };
                    out
                },
                let n: bigint => {
                    let out: map<string, json> = { "type": "string", "const": `${n}` };
                    out
                },
                let s: string => {
                    let out: map<string, json> = { "type": "string", "const": s };
                    out
                },
                let b: bool => {
                    let out: map<string, json> = { "type": "boolean", "const": b };
                    out
                },
                let _: float => {
                    throw root.errors.Unsupported {
                        message: `json_schema: \`${ty.to_string()}\` has no JSON form`,
                    };
                },
            },
            let enm: reflect.Enum => {
                let variants: json[] = [];
                for (let v in enm.values()) {
                    if (!_naming_shows(self.naming, v.has_tag<sap.Skip>())) {
                        continue;
                    }
                    let alias_tag = v.tag<sap.Alias>();
                    let alias_name: string? = if let tag: sap.Alias = alias_tag {
                        tag.name
                    } else {
                        null
                    };
                    let rename_tag = v.tag<Rename>();
                    let rename_key: string? = if let tag: Rename = rename_tag {
                        tag.key
                    } else {
                        null
                    };
                    variants.push(_naming_key(self.naming, v.name, alias_name, rename_key));
                }
                let out: json = map { "type": "string", "enum": variants };
                _describe_json(mut out, _enum_documentation(enm, self.naming));
                out
            },
            let ev: reflect.EnumVariant => {
                let v = ev.value();
                let alias_tag = v.tag<sap.Alias>();
                let alias_name: string? = if let tag: sap.Alias = alias_tag {
                    tag.name
                } else {
                    null
                };
                let rename_tag = v.tag<Rename>();
                let rename_key: string? = if let tag: Rename = rename_tag {
                    tag.key
                } else {
                    null
                };
                let key = _naming_key(self.naming, v.name, alias_name, rename_key);
                let out: map<string, json> = { "type": "string", "const": key };
                out
            },
            _ => {
                throw root.errors.Unsupported {
                    message: `json_schema: \`${ty.to_string()}\` has no JSON form`,
                };
            },
        }
    }

    function shaped(mut self, ty: reflect.Type, shape: reflect.Type) -> json
        throws root.errors.Unsupported
    {
        if (!self.shaping.add(ty)) {
            throw root.errors.Unsupported {
                message: `json_schema: the \`sap.FromLlmOutput\` shape of \`${ty.to_string()}\` holds \`${ty.to_string()}\` itself`,
            };
        }
        let schema = self.emit(shape);
        let _ = self.shaping.remove(ty);
        _describe_json(mut schema, _llm_shape_hint(ty));
        schema
    }

    function union_schema(mut self, members: reflect.Type[]) -> json throws root.errors.Unsupported {
        let has_null = false;
        let kept: reflect.Type[] = [];
        for (let m in members) {
            if (_is_null_type(m)) {
                has_null = true;
            } else if (self.analysis.status(m) == _SchemaStatus.Json) {
                kept.push(m);
            }
        }
        let schemas: json[] = [];
        for (let m in kept) {
            schemas.push(self.emit(m));
        }
        if (schemas.is_empty()) {
            let out: map<string, json> = { "type": "null" };
            return out;
        }
        if (schemas.length() == 1) {
            let only = schemas.pop() ?? root.sys.panic("non-empty schemas");
            if (has_null) {
                return _with_null(move only);
            }
            return only;
        }
        if (has_null) {
            let null_schema: map<string, json> = { "type": "null" };
            schemas.push(move null_schema);
        }
        let out: map<string, json> = { "anyOf": schemas };
        out
    }

    function reference_class(mut self, cls: reflect.Class) -> json throws root.errors.Unsupported {
        let cls_ty = cls.as_type();
        let _ = self.referenced_classes.add(cls_ty);
        let key = self._class_def_key(cls);
        if (!self.definitions.has(key) && !self.building_classes.has(cls_ty)) {
            let _ = self.building_classes.add(cls_ty);
            // A shape that holds its own type through a class definition ends
            // at the `$ref` back to it, so clear the active shape guard while
            // building the definition body.
            let saved_shaping = self.shaping.clone();
            self.shaping = set.new();
            let def_schema = self.class_object(cls);
            self.shaping = saved_shaping;
            let _ = self.building_classes.remove(cls_ty);
            let _ = self.definitions.set(key, move def_schema);
        }
        let out: map<string, json> = { "$ref": `#/$defs/${_json_pointer_escape(key)}` };
        out
    }

    function reference_alias(mut self, alias: reflect.TypeAlias) -> json
        throws root.errors.Unsupported
    {
        let idx = self._alias_entry_idx(alias);
        self.alias_entries[idx].referenced = true;
        let key = self.alias_entries[idx].key;
        if (!self.definitions.has(key) && !self.alias_entries[idx].building) {
            self.alias_entries[idx].building = true;
            let saved_shaping = self.shaping.clone();
            self.shaping = set.new();
            let def_schema = self.emit(alias.target());
            self.shaping = saved_shaping;
            self.alias_entries[idx].building = false;
            let _ = self.definitions.set(key, move def_schema);
        }
        let out: map<string, json> = { "$ref": `#/$defs/${_json_pointer_escape(key)}` };
        out
    }

    function class_object(mut self, cls: reflect.Class) -> json throws root.errors.Unsupported {
        if (_is_runtime_owned_class(cls)) {
            throw root.errors.Unsupported {
                message: `json_schema: \`${cls.name()}\` has no JSON form`,
            };
        }
        let class_fields = cls.fields();
        let fallback = false;
        let flatten = false;
        for (let f in class_fields) {
            if (f.has_tag<Fallback>()) {
                fallback = true;
            }
            if (f.has_tag<Flatten>()) {
                flatten = true;
            }
        }
        let properties: map<string, json> = {};
        let required: json[] = [];
        for (let f in class_fields) {
            if (
                !_naming_shows(self.naming, f.has_tag<sap.Skip>())
                    || f.has_tag<Flatten>()
                    || f.has_tag<Fallback>()
            ) {
                continue;
            }
            let alias_tag = f.tag<sap.Alias>();
            let alias_name: string? = if let tag: sap.Alias = alias_tag {
                tag.name
            } else {
                null
            };
            let rename_tag = f.tag<Rename>();
            let rename_key: string? = if let tag: Rename = rename_tag {
                tag.key
            } else {
                null
            };
            let key = _naming_key(self.naming, f.name, alias_name, rename_key);
            let property = self.emit(f.type);
            // A fallback class's literal fields name its tag: any value of the
            // tag's kind matches, which is what makes it the fallback arm.
            if (fallback) {
                if (property is map<string, json>) {
                    if (property.has("const")) {
                        let const_val = property.delete("const");
                        let kind = match (const_val) {
                            let _: bool => "boolean",
                            let _: int => "number",
                            let _: float => "number",
                            let _: bigint => "number",
                            _ => "string",
                        };
                        let _ = property.set("type", kind);
                    }
                }
            }
            let field_desc_tag = f.tag<sap.Description>();
            let field_desc: string? = if let tag: sap.Description = field_desc_tag {
                tag.text
            } else {
                null
            };
            _describe_json(mut property, _documentation(field_desc, f.docstring()));
            let _ = properties.set(key, move property);
            if (!_accepts_null(f.type)) {
                required.push(key);
            }
        }
        let out: json = map {
            "type": "object",
            "properties": properties,
            "required": required,
        };
        if (flatten || fallback) {
            if (out is map<string, json>) {
                let _ = out.set("additionalProperties", true);
            }
        }
        let cls_desc_tag = cls.tag<sap.Description>();
        let cls_desc: string? = if let tag: sap.Description = cls_desc_tag {
            tag.text
        } else {
            null
        };
        _describe_json(mut out, _documentation(cls_desc, cls.docstring()));
        out
    }
}

/// (internal) Entry point backing `baml.json.schema`.
function _build_schema(t: reflect.Type, naming: Naming) -> json throws root.errors.Unsupported {
    let analysis = _SchemaAnalysis.new(naming);
    analysis.discover(t);
    analysis.solve();
    match (analysis.status(t)) {
        _SchemaStatus.Json => {},
        _SchemaStatus.NoJson => {
            throw root.errors.Unsupported {
                message: `json_schema: no value of \`${t.to_string()}\` has a JSON form: ${analysis.witness_reason(t)}`,
            };
        },
        _SchemaStatus.Empty => {
            throw root.errors.Unsupported {
                message: `json_schema: \`${t.to_string()}\` has no values`,
            };
        },
    }

    let builder = _SchemaBuilder.new(naming, move analysis);
    let root_class: reflect.Class? = match (t.kind()) {
        let cls: reflect.Class => {
            if (_llm_shape(cls.as_type()) == null && _media_kind(cls.as_type()) == null) {
                cls
            } else {
                null
            }
        },
        _ => null,
    };

    let root_schema: json = if let cls: reflect.Class = root_class {
        let cls_ty = cls.as_type();
        let _ = builder.building_classes.add(cls_ty);
        let s = builder.class_object(cls);
        let _ = builder.building_classes.remove(cls_ty);
        s
    } else {
        builder.emit(t)
    };

    if let cls: reflect.Class = root_class {
        let cls_ty = cls.as_type();
        if (builder.referenced_classes.has(cls_ty)) {
            let key = builder._class_def_key(cls);
            if let root_obj: map<string, json> = root_schema {
                let _ = builder.definitions.set(key, _shallow_copy_json_map(root_obj));
            }
        }
    }

    if (builder.definitions.length() > 0) {
        if (root_schema is map<string, json>) {
            let _ = root_schema.set("$defs", move builder.definitions);
        } else {
            throw root.errors.Unsupported {
                message: "json_schema: schema root must be a JSON object",
            };
        }
    }

    root_schema
}
