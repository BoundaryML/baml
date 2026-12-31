function _bigint_pattern() -> string throws never {
    "^-?(0|[1-9][0-9]*)$"
}

function _naming_shows(naming: Naming, skip: bool) -> bool throws never {
    match (naming) {
        Naming.Declared => true,
        Naming.Aliased => !skip,
    }
}

function _naming_key(naming: Naming, name: string, alias: string?, rename: string?) -> string
    throws never
{
    if own renamed: string = rename {
        return renamed;
    }
    match (naming) {
        Naming.Declared => name,
        Naming.Aliased => alias ?? name,
    }
}

function _json_pointer_escape(value: string) -> string throws never {
    value.replace_all("~", "~0").replace_all("/", "~1")
}

function _join_docs(first: string?, second: string?, separator: string) -> string? throws never {
    own parts: string[] = [];
    if own a: string = first {
        own trimmed = a.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if own b: string = second {
        own trimmed = b.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if (parts.is_empty()) {
        return null;
    }
    parts.join(separator)
}

function _documentation(description: string?, docstring: string?) -> string? throws never {
    _join_docs(description, docstring, "\n")
}

function _variant_documentation(description: string?, docstring: string?) -> string? throws never {
    _join_docs(description, docstring, " ")
}

function _llm_shape(ty: reflect.Type) -> reflect.Type? throws never {
    match (ty.kind()) {
        own _: reflect.Class => ty.associated_type(
            reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
            "Shape",
        ),
        own _: reflect.Enum => ty.associated_type(
            reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
            "Shape",
        ),
        _ => null,
    }
}

function _llm_shape_hint(ty: reflect.Type) -> string? throws never {
    own desc_tag: sap.Description? = match (ty.kind()) {
        own cls: reflect.Class => cls.tag<sap.Description>(),
        own enm: reflect.Enum => enm.tag<sap.Description>(),
        _ => null,
    };
    if own tag: sap.Description = desc_tag {
        own trimmed = tag.text.trim();
        if (!trimmed.is_empty()) {
            return trimmed;
        }
    }
    null
}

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

function _is_runtime_owned_class(cls: reflect.Class) -> bool throws never {
    match (cls.class_kind()) {
        reflect.class.Kind.Rust => true,
        reflect.class.Kind.Baml => cls.as_type() == reflect.Package.type(),
    }
}

function _is_null_type(ty: reflect.Type) -> bool throws never {
    match (ty.kind()) {
        own prim: reflect.Primitive => match (prim.kind()) {
            reflect.primitive.Kind.Null => true,
            _ => false,
        },
        _ => false,
    }
}

function _flatten_union(ty: reflect.Type, out: reflect.Type[]) -> void throws never {
    match (ty.kind()) {
        own u: reflect.Union => {
            for (own member in u.member_types()) {
                _flatten_union(member, out);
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
    for (own seen in within) {
        if (alias.same_declaration(seen)) {
            return true;
        }
    }
    false
}

class _MapKeyConstraint {
    any_string: bool,
    int_pattern: bool,
    literals: string[],
}

function _push_unique_str(list: string[], value: string) -> void throws never {
    for (own existing in list) {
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

function _map_keys(key: reflect.Type, naming: Naming) -> _MapKeyConstraint
    throws root.errors.Unsupported
{
    own out = _MapKeyConstraint {
        any_string: false,
        int_pattern: false,
        literals: [],
    };
    own within: reflect.TypeAlias[] = [];
    _map_keys_walk(key, key, naming, within, out);
    out
}

function _map_keys_walk(
    root_key: reflect.Type,
    ty: reflect.Type,
    naming: Naming,
    within: reflect.TypeAlias[],
    out: _MapKeyConstraint,
) -> void throws root.errors.Unsupported {
    match (ty.kind()) {
        own u: reflect.Union => {
            own members = u.member_types();
            if (members.is_empty()) {
                throw _unsupported_map_key(root_key);
            }
            for (own member in members) {
                _map_keys_walk(root_key, member, naming, within, out);
            }
        },
        own alias: reflect.TypeAlias => {
            if (_alias_stack_contains(within, alias)) {
                throw _unsupported_map_key(root_key);
            }
            within.push(alias);
            _map_keys_walk(root_key, alias.target(), naming, within, out);
            own _ = within.pop();
        },
        own prim: reflect.Primitive => match (prim.kind()) {
            reflect.primitive.Kind.String | reflect.primitive.Kind.Unknown => {
                out.any_string = true;
            },
            reflect.primitive.Kind.Int | reflect.primitive.Kind.Bigint => {
                out.int_pattern = true;
            },
            reflect.primitive.Kind.Bool => {
                _push_unique_str(out.literals, "false");
                _push_unique_str(out.literals, "true");
            },
            reflect.primitive.Kind.Never => {},
            _ => {
                throw _unsupported_map_key(root_key);
            },
        },
        own lit: reflect.Literal => match (lit.value()) {
            own s: string => {
                _push_unique_str(out.literals, s);
            },
            own i: int => {
                _push_unique_str(out.literals, i.to_string());
            },
            own bi: bigint => {
                _push_unique_str(out.literals, bi.to_string());
            },
            own b: bool => {
                _push_unique_str(out.literals, if (b) { "true" } else { "false" });
            },
            _ => {
                throw _unsupported_map_key(root_key);
            },
        },
        own enm: reflect.Enum => {
            for (own v in enm.values()) {
                if (!_naming_shows(naming, v.has_tag<sap.Skip>())) {
                    continue;
                }
                own alias_tag = v.tag<sap.Alias>();
                own alias_name: string? = if own tag: sap.Alias = alias_tag {
                    tag.name
                } else {
                    null
                };
                own rename_tag = v.tag<Rename>();
                own rename_key: string? = if own tag: Rename = rename_tag {
                    tag.key
                } else {
                    null
                };
                _push_unique_str(
                    out.literals,
                    _naming_key(naming, v.name, alias_name, rename_key),
                );
            }
        },
        own ev: reflect.EnumVariant => {
            own v = ev.value();
            if (_naming_shows(naming, v.has_tag<sap.Skip>())) {
                own alias_tag = v.tag<sap.Alias>();
                own alias_name: string? = if own tag: sap.Alias = alias_tag {
                    tag.name
                } else {
                    null
                };
                own rename_tag = v.tag<Rename>();
                own rename_key: string? = if own tag: Rename = rename_tag {
                    tag.key
                } else {
                    null
                };
                _push_unique_str(
                    out.literals,
                    _naming_key(naming, v.name, alias_name, rename_key),
                );
            }
        },
        _ => {
            throw _unsupported_map_key(root_key);
        },
    }
}

function _accepts_null(ty: reflect.Type) -> bool throws never {
    own within: reflect.TypeAlias[] = [];
    _accepts_null_within(ty, within)
}

function _accepts_null_within(ty: reflect.Type, within: reflect.TypeAlias[]) -> bool throws never {
    match (ty.kind()) {
        own prim: reflect.Primitive => match (prim.kind()) {
            reflect.primitive.Kind.Null | reflect.primitive.Kind.Unknown => true,
            _ => false,
        },
        own u: reflect.Union => {
            for (own member in u.member_types()) {
                if (_accepts_null_within(member, within)) {
                    return true;
                }
            }
            false
        },
        own alias: reflect.TypeAlias => {
            if (_alias_stack_contains(within, alias)) {
                return false;
            }
            within.push(alias);
            own result = _accepts_null_within(alias.target(), within);
            own _ = within.pop();
            result
        },
        _ => false,
    }
}

function _has_empty_value(ty: reflect.Type) -> bool throws never {
    own seen_classes: set<reflect.Type> = set.new();
    own seen_aliases: reflect.TypeAlias[] = [];
    _has_empty_value_within(ty, seen_classes, seen_aliases)
}

function _has_empty_value_within(
    ty: reflect.Type,
    seen_classes: set<reflect.Type>,
    seen_aliases: reflect.TypeAlias[],
) -> bool throws never {
    match (ty.kind()) {
        own prim: reflect.Primitive => match (prim.kind()) {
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
        own _: reflect.Literal => true,
        own _: reflect.Array => true,
        own _: reflect.Map => true,
        own enm: reflect.Enum => {
            for (own v in enm.values()) {
                if (!v.has_tag<sap.Skip>()) {
                    return true;
                }
            }
            false
        },
        own _: reflect.EnumVariant => true,
        own u: reflect.Union => {
            own members = u.member_types();
            for (own m in members) {
                if (_is_null_type(m)) {
                    return true;
                }
            }
            for (own m in members) {
                if (_has_empty_value_within(m, seen_classes, seen_aliases)) {
                    return true;
                }
            }
            false
        },
        own cls: reflect.Class => {
            own cls_ty = cls.as_type();
            if (_media_kind(cls_ty) != null || _is_runtime_owned_class(cls)) {
                return false;
            }
            if (!seen_classes.add(cls_ty)) {
                return false;
            }
            own all_have_empty = true;
            for (own field in cls.fields()) {
                if (!_has_empty_value_within(field.type, seen_classes, seen_aliases)) {
                    all_have_empty = false;
                    break;
                }
            }
            own _ = seen_classes.remove(cls_ty);
            all_have_empty
        },
        own tup: reflect.Tuple => {
            for (own elem in tup.element_types()) {
                if (!_has_empty_value_within(elem, seen_classes, seen_aliases)) {
                    return false;
                }
            }
            true
        },
        own alias: reflect.TypeAlias => {
            if (_alias_stack_contains(seen_aliases, alias)) {
                return false;
            }
            seen_aliases.push(alias);
            own result = _has_empty_value_within(alias.target(), seen_classes, seen_aliases);
            own _ = seen_aliases.pop();
            result
        },
        own _: reflect.Function => false,
        own _: reflect.Interface => false,
        own _: reflect.GenericInterface => false,
        own _: reflect.GenericClass => false,
    }
}

enum _SchemaStatus {
    Json,
    NoJson,
    Empty,
}

class _SchemaFieldInfo {
    name: string,
    ty: reflect.Type,
}

enum _SchemaDefKind {
    Class,
    RuntimeOwned,
    Alias,
    Shaped,
}

class _SchemaDef {
    kind: _SchemaDefKind,
    display_name: string,
    fields: _SchemaFieldInfo[],
    unfillable_field: string?,
    target: reflect.Type?,
    inhabited: bool,
    status: _SchemaStatus,
}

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
        own class_index: map<reflect.Type, int> = {};
        own enum_index: map<reflect.Type, int> = {};
        _SchemaAnalysis {
            naming: naming,
            defs: [],
            class_index: class_index,
            enum_index: enum_index,
            alias_index: [],
        }
    }

    function _find_alias_index(self, alias: reflect.TypeAlias) -> int? throws never {
        for (own entry in self.alias_index) {
            if (alias.same_declaration(entry.alias)) {
                return entry.def_index;
            }
        }
        null
    }

    function _insert_def(self, def: _SchemaDef) -> int throws never {
        own idx = self.defs.length();
        self.defs.push(def);
        idx
    }

    function discover(self, ty: reflect.Type) -> void throws root.errors.Unsupported {
        match (ty.kind()) {
            own prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Unknown => {
                    throw root.errors.Unsupported {
                        message: "json_schema: `unknown` admits every value, which no schema describes",
                    };
                },
                _ => {},
            },
            own _: reflect.Interface => {
                throw root.errors.Unsupported {
                    message: `json_schema: interface type \`${ty.to_string()}\` admits values of types not known here, which no schema describes`,
                };
            },
            own _: reflect.GenericInterface => {
                throw root.errors.Unsupported {
                    message: `json_schema: interface type \`${ty.to_string()}\` admits values of types not known here, which no schema describes`,
                };
            },
            own _: reflect.GenericClass => {
                throw root.errors.Unsupported {
                    message: `json_schema: \`${ty.to_string()}\` is not a resolved type`,
                };
            },
            own _: reflect.Literal => {},
            own _: reflect.Function => {},
            own _: reflect.EnumVariant => {},
            own arr: reflect.Array => {
                self.discover(arr.element_type());
            },
            own m: reflect.Map => {
                own _ = _map_keys(m.key_type(), self.naming);
                self.discover(m.value_type());
            },
            own tup: reflect.Tuple => {
                for (own elem in tup.element_types()) {
                    self.discover(elem);
                }
            },
            own u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), members);
                for (own member in members) {
                    self.discover(member);
                }
            },
            own enm: reflect.Enum => {
                own enm_ty = enm.as_type();
                if (self.enum_index.has(enm_ty)) {
                    return;
                }
                if own shape: reflect.Type = _llm_shape(enm_ty) {
                    own idx = self._insert_def(_SchemaDef {
                        kind: _SchemaDefKind.Shaped,
                        display_name: enm.name(),
                        fields: [],
                        unfillable_field: null,
                        target: shape,
                        inhabited: true,
                        status: _SchemaStatus.Json,
                    });
                    own _ = self.enum_index.set(enm_ty, idx);
                    self.discover(shape);
                }
            },
            own cls: reflect.Class => {
                own cls_ty = cls.as_type();
                own shape = _llm_shape(cls_ty);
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
                if own s: reflect.Type = shape {
                    own idx = self._insert_def(_SchemaDef {
                        kind: _SchemaDefKind.Shaped,
                        display_name: cls.name(),
                        fields: [],
                        unfillable_field: null,
                        target: s,
                        inhabited: true,
                        status: _SchemaStatus.Json,
                    });
                    own _ = self.class_index.set(cls_ty, idx);
                    self.discover(s);
                    return;
                }
                if (_is_runtime_owned_class(cls)) {
                    own idx = self._insert_def(_SchemaDef {
                        kind: _SchemaDefKind.RuntimeOwned,
                        display_name: cls.name(),
                        fields: [],
                        unfillable_field: null,
                        target: null,
                        inhabited: true,
                        status: _SchemaStatus.Json,
                    });
                    own _ = self.class_index.set(cls_ty, idx);
                    return;
                }
                own shown_fields: _SchemaFieldInfo[] = [];
                own unfillable: string? = null;
                for (own field in cls.fields()) {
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
                own idx = self._insert_def(_SchemaDef {
                    kind: _SchemaDefKind.Class,
                    display_name: cls.name(),
                    fields: shown_fields,
                    unfillable_field: unfillable,
                    target: null,
                    inhabited: true,
                    status: _SchemaStatus.Json,
                });
                own _ = self.class_index.set(cls_ty, idx);
                for (own f in shown_fields) {
                    self.discover(f.ty);
                }
            },
            own alias: reflect.TypeAlias => {
                if (self._find_alias_index(alias) != null) {
                    return;
                }
                own target = alias.target();
                own idx = self._insert_def(_SchemaDef {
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

    function solve(self) -> void throws never {
        own count = self.defs.length();

        while (true) {
            own changed = false;
            for (own i = 0; i < count; i += 1) {
                if (self.defs[i].inhabited && !self._body_inhabited(i)) {
                    self.defs[i].inhabited = false;
                    changed = true;
                }
            }
            if (!changed) {
                break;
            }
        }
        for (own i = 0; i < count; i += 1) {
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
                own changed = false;
                for (own i = 0; i < count; i += 1) {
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

            own finite = root.Array.filled(count, false);
            while (true) {
                own changed = false;
                for (own i = 0; i < count; i += 1) {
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

            own found_cyclic = false;
            for (own i = 0; i < count; i += 1) {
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
        own variants = enm.values();
        if (variants.is_empty()) {
            return _SchemaStatus.Empty;
        }
        for (own v in variants) {
            if (_naming_shows(self.naming, v.has_tag<sap.Skip>())) {
                return _SchemaStatus.Json;
            }
        }
        _SchemaStatus.NoJson
    }

    function inhabited(self, ty: reflect.Type) -> bool throws never {
        match (ty.kind()) {
            own prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Never => false,
                _ => true,
            },
            own _: reflect.Literal => true,
            own _: reflect.Array => true,
            own _: reflect.Map => true,
            own _: reflect.Function => true,
            own _: reflect.Interface => true,
            own _: reflect.GenericInterface => true,
            own _: reflect.GenericClass => true,
            own _: reflect.EnumVariant => true,
            own enm: reflect.Enum => {
                if own idx: int = self.enum_index.get(enm.as_type()) {
                    return self.defs[idx].inhabited;
                }
                !enm.values().is_empty()
            },
            own u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), members);
                for (own m in members) {
                    if (self.inhabited(m)) {
                        return true;
                    }
                }
                false
            },
            own tup: reflect.Tuple => {
                for (own elem in tup.element_types()) {
                    if (!self.inhabited(elem)) {
                        return false;
                    }
                }
                true
            },
            own cls: reflect.Class => {
                own cls_ty = cls.as_type();
                if (_media_kind(cls_ty) != null) {
                    return true;
                }
                if own idx: int = self.class_index.get(cls_ty) {
                    return self.defs[idx].inhabited;
                }
                true
            },
            own alias: reflect.TypeAlias => {
                if own idx: int = self._find_alias_index(alias) {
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
            own prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => _SchemaStatus.Json,
                reflect.primitive.Kind.Never => _SchemaStatus.Empty,
                _ => _SchemaStatus.NoJson,
            },
            own lit: reflect.Literal => match (lit.value()) {
                own _: float => _SchemaStatus.NoJson,
                _ => _SchemaStatus.Json,
            },
            own _: reflect.Function => _SchemaStatus.NoJson,
            own _: reflect.Interface => _SchemaStatus.NoJson,
            own _: reflect.GenericInterface => _SchemaStatus.NoJson,
            own _: reflect.GenericClass => _SchemaStatus.NoJson,
            own enm: reflect.Enum => {
                if own idx: int = self.enum_index.get(enm.as_type()) {
                    return self.defs[idx].status;
                }
                self._enum_leaf_status(enm)
            },
            own ev: reflect.EnumVariant => {
                if (_naming_shows(self.naming, ev.value().has_tag<sap.Skip>())) {
                    _SchemaStatus.Json
                } else {
                    _SchemaStatus.NoJson
                }
            },
            own u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), members);
                for (own m in members) {
                    if (self.status(m) == _SchemaStatus.Json) {
                        return _SchemaStatus.Json;
                    }
                }
                _SchemaStatus.NoJson
            },
            own arr: reflect.Array => match (self.status(arr.element_type())) {
                _SchemaStatus.Json | _SchemaStatus.Empty => _SchemaStatus.Json,
                _SchemaStatus.NoJson => _SchemaStatus.NoJson,
            },
            own m: reflect.Map => match (self.status(m.value_type())) {
                _SchemaStatus.Json | _SchemaStatus.Empty => _SchemaStatus.Json,
                _SchemaStatus.NoJson => _SchemaStatus.NoJson,
            },
            own tup: reflect.Tuple => {
                for (own elem in tup.element_types()) {
                    if (self.status(elem) != _SchemaStatus.Json) {
                        return _SchemaStatus.NoJson;
                    }
                }
                _SchemaStatus.Json
            },
            own cls: reflect.Class => {
                own cls_ty = cls.as_type();
                if (_media_kind(cls_ty) != null) {
                    return _SchemaStatus.Json;
                }
                if own idx: int = self.class_index.get(cls_ty) {
                    return self.defs[idx].status;
                }
                _SchemaStatus.Json
            },
            own alias: reflect.TypeAlias => {
                if own idx: int = self._find_alias_index(alias) {
                    return self.defs[idx].status;
                }
                _SchemaStatus.Json
            },
        }
    }

    function _finite(self, ty: reflect.Type, finite: bool[]) -> bool throws never {
        match (ty.kind()) {
            own prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => true,
                _ => false,
            },
            own _: reflect.Literal => true,
            own _: reflect.Array => true,
            own _: reflect.Map => true,
            own _: reflect.Function => false,
            own _: reflect.Interface => false,
            own _: reflect.GenericInterface => false,
            own _: reflect.GenericClass => false,
            own enm: reflect.Enum => {
                if own idx: int = self.enum_index.get(enm.as_type()) {
                    return finite[idx];
                }
                self._enum_leaf_status(enm) == _SchemaStatus.Json
            },
            own ev: reflect.EnumVariant =>
                _naming_shows(self.naming, ev.value().has_tag<sap.Skip>()),
            own u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), members);
                for (own m in members) {
                    if (self.status(m) == _SchemaStatus.Json && self._finite(m, finite)) {
                        return true;
                    }
                }
                false
            },
            own tup: reflect.Tuple => {
                for (own elem in tup.element_types()) {
                    if (!self._finite(elem, finite)) {
                        return false;
                    }
                }
                true
            },
            own cls: reflect.Class => {
                own cls_ty = cls.as_type();
                if (_media_kind(cls_ty) != null) {
                    return true;
                }
                if own idx: int = self.class_index.get(cls_ty) {
                    return finite[idx];
                }
                true
            },
            own alias: reflect.TypeAlias => {
                if own idx: int = self._find_alias_index(alias) {
                    return finite[idx];
                }
                true
            },
        }
    }

    function _body_inhabited(self, idx: int) -> bool throws never {
        own def = self.defs[idx];
        match (def.kind) {
            _SchemaDefKind.Class => {
                for (own f in def.fields) {
                    if (!self.inhabited(f.ty)) {
                        return false;
                    }
                }
                true
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if own target: reflect.Type = def.target {
                    return self.inhabited(target);
                }
                true
            },
            _SchemaDefKind.RuntimeOwned => true,
        }
    }

    function _body_status(self, idx: int) -> _SchemaStatus throws never {
        own def = self.defs[idx];
        match (def.kind) {
            _SchemaDefKind.Class => {
                if (def.unfillable_field != null) {
                    return _SchemaStatus.NoJson;
                }
                for (own f in def.fields) {
                    if (self.status(f.ty) != _SchemaStatus.Json) {
                        return _SchemaStatus.NoJson;
                    }
                }
                _SchemaStatus.Json
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if own target: reflect.Type = def.target {
                    return self.status(target);
                }
                _SchemaStatus.Json
            },
            _SchemaDefKind.RuntimeOwned => _SchemaStatus.NoJson,
        }
    }

    function _body_finite(self, idx: int, finite: bool[]) -> bool throws never {
        own def = self.defs[idx];
        match (def.kind) {
            _SchemaDefKind.Class => {
                if (def.unfillable_field != null) {
                    return false;
                }
                for (own f in def.fields) {
                    if (!self._finite(f.ty, finite)) {
                        return false;
                    }
                }
                true
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if own target: reflect.Type = def.target {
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
        own steps: string[] = [];
        own seen: set<int> = set.new();
        own cause = self._witness_walk(ty, steps, seen);
        steps.join("") + cause
    }

    function _witness_walk(self, ty: reflect.Type, steps: string[], seen: set<int>) -> string
        throws never
    {
        own st = self.status(ty);
        match (ty.kind()) {
            own u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), members);
                for (own m in members) {
                    if (self.status(m) == st) {
                        return self._witness_walk(m, steps, seen);
                    }
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            own arr: reflect.Array => self._witness_walk(arr.element_type(), steps, seen),
            own m: reflect.Map => self._witness_walk(m.value_type(), steps, seen),
            own tup: reflect.Tuple => {
                for (own elem in tup.element_types()) {
                    own is_culprit = if (st == _SchemaStatus.Empty) {
                        !self.inhabited(elem)
                    } else {
                        self.status(elem) == _SchemaStatus.NoJson
                    };
                    if (is_culprit) {
                        return self._witness_walk(elem, steps, seen);
                    }
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            own enm: reflect.Enum => {
                if own idx: int = self.enum_index.get(enm.as_type()) {
                    return self._witness_def(idx, ty, st, steps, seen);
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            own cls: reflect.Class => {
                if own idx: int = self.class_index.get(cls.as_type()) {
                    return self._witness_def(idx, ty, st, steps, seen);
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            own alias: reflect.TypeAlias => {
                if own idx: int = self._find_alias_index(alias) {
                    return self._witness_def(idx, ty, st, steps, seen);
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
        steps: string[],
        seen: set<int>,
    ) -> string throws never {
        own def = self.defs[idx];
        if (!seen.add(idx)) {
            return `every value of \`${def.display_name}\` is cyclic`;
        }
        match (def.kind) {
            _SchemaDefKind.Class => {
                if (st != _SchemaStatus.Empty) {
                    if own unfillable: string = def.unfillable_field {
                        return `field \`${def.display_name}.${unfillable}\` is \`@sap.Skip\`, so JSON leaves it out, and its type has no empty value to hold`;
                    }
                }
                for (own f in def.fields) {
                    own is_culprit = if (st == _SchemaStatus.Empty) {
                        !self.inhabited(f.ty)
                    } else {
                        self.status(f.ty) == _SchemaStatus.NoJson
                    };
                    if (is_culprit) {
                        steps.push(`field \`${def.display_name}.${f.name}\`: `);
                        return self._witness_walk(f.ty, steps, seen);
                    }
                }
                `every value of \`${def.display_name}\` is cyclic, and JSON holds only finite values`
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if own target: reflect.Type = def.target {
                    return self._witness_walk(target, steps, seen);
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            _SchemaDefKind.RuntimeOwned => `\`${ty.to_string()}\` has no JSON form`,
        }
    }
}

class _AliasKeyEntry {
    alias: reflect.TypeAlias,
    key: string,
    building: bool,
    referenced: bool,
}

function _describe_json(schema: json, doc: string?) -> void throws never {
    own text: string = doc else {
        return;
    };
    if own obj: map<string, json> = schema {
        if own existing: string = obj.get("description") {
            own _ = obj.set("description", `${text}\n\n${existing}`);
        } else {
            own _ = obj.set("description", text);
        }
    }
}

function _with_null(base: json) -> json throws never {
    if own obj: map<string, json> = base {
        if (!obj.has("const")) {
            if own kind: string = obj.get("type") {
                own widened: json[] = [kind, "null"];
                own _ = obj.set("type", widened);
                if own values: json[] = obj.get("enum") {
                    values.push(null);
                }
                return obj;
            }
        }
        own null_schema: map<string, json> = { "type": "null" };
        own arms: json[] = [obj, null_schema];
        own wrapper: map<string, json> = { "anyOf": arms };
        return wrapper;
    }
    own null_schema: map<string, json> = { "type": "null" };
    own arms: json[] = [base, null_schema];
    own wrapper: map<string, json> = { "anyOf": arms };
    wrapper
}

function _media_schema(kind: string) -> json throws never {
    own kind_prop: map<string, json> = { "type": "string", "const": kind };
    own source_enum: json[] = ["url", "base64"];
    own source_prop: map<string, json> = { "type": "string", "enum": source_enum };
    own value_prop: map<string, json> = { "type": "string" };
    own mime_types: json[] = ["string", "null"];
    own mime_prop: map<string, json> = { "type": mime_types };
    own name_prop: map<string, json> = { "type": "string" };
    own props: map<string, json> = {
        "kind": kind_prop,
        "source": source_prop,
        "value": value_prop,
        "mime": mime_prop,
        "name": name_prop,
    };
    own req: json[] = ["kind", "source", "value", "mime"];
    own out: map<string, json> = { "type": "object", "properties": props, "required": req };
    out
}

function _enum_documentation(enm: reflect.Enum, naming: Naming) -> string? throws never {
    own variant_lines: string[] = [];
    for (own v in enm.values()) {
        if (!_naming_shows(naming, v.has_tag<sap.Skip>())) {
            continue;
        }
        own desc_tag = v.tag<sap.Description>();
        own desc: string? = if own tag: sap.Description = desc_tag {
            tag.text
        } else {
            null
        };
        if own vdoc: string = _variant_documentation(desc, v.docstring()) {
            own alias_tag = v.tag<sap.Alias>();
            own alias_name: string? = if own tag: sap.Alias = alias_tag {
                tag.name
            } else {
                null
            };
            own rename_tag = v.tag<Rename>();
            own rename_key: string? = if own tag: Rename = rename_tag {
                tag.key
            } else {
                null
            };
            own key = _naming_key(naming, v.name, alias_name, rename_key);
            variant_lines.push(`- ${key}: ${vdoc}`);
        }
    }
    own enum_desc_tag = enm.tag<sap.Description>();
    own enum_desc: string? = if own tag: sap.Description = enum_desc_tag {
        tag.text
    } else {
        null
    };
    own own_doc = _documentation(enum_desc, enm.docstring());
    own variant_block: string? = if (variant_lines.is_empty()) {
        null
    } else {
        variant_lines.join("\n")
    };
    own sections: string[] = [];
    if own d: string = own_doc {
        sections.push(d);
    }
    if own vb: string = variant_block {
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
    own out: map<string, json> = {};
    for (own (k, v) in src.entries()) {
        own _ = out.set(k, v);
    }
    out
}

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

    function new(naming: Naming, analysis: _SchemaAnalysis) -> _SchemaBuilder throws never {
        own class_keys: map<reflect.Type, string> = {};
        own definitions: map<string, json> = {};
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

    function _allocate_key(self, name: string) -> string throws never {
        own candidate = name;
        own n = 2;
        while (self.used_keys.has(candidate)) {
            candidate = `${name}_${n}`;
            n += 1;
        }
        own _ = self.used_keys.add(candidate);
        candidate
    }

    function _class_def_key(self, cls: reflect.Class) -> string throws never {
        own cls_ty = cls.as_type();
        if own existing: string = self.class_keys.get(cls_ty) {
            return existing;
        }
        own key = self._allocate_key(cls.name());
        own _ = self.class_keys.set(cls_ty, key);
        key
    }

    function _alias_entry(self, alias: reflect.TypeAlias) -> _AliasKeyEntry throws never {
        for (own entry in self.alias_entries) {
            if (alias.same_declaration(entry.alias)) {
                return entry;
            }
        }
        own key = self._allocate_key(alias.name());
        own entry = _AliasKeyEntry {
            alias: alias,
            key: key,
            building: false,
            referenced: false,
        };
        self.alias_entries.push(entry);
        entry
    }

    function emit(self, ty: reflect.Type) -> json throws root.errors.Unsupported {
        if own shape: reflect.Type = _llm_shape(ty) {
            return self.shaped(ty, shape);
        }
        match (ty.kind()) {
            own u: reflect.Union => {
                own flat: reflect.Type[] = [];
                _flatten_union(u.as_type(), flat);
                self.union_schema(flat)
            },
            own arr: reflect.Array => {
                own inner = arr.element_type();
                match (self.analysis.status(inner)) {
                    _SchemaStatus.Json => {
                        own out: map<string, json> = { "type": "array", "items": self.emit(inner) };
                        out
                    },
                    _ => {
                        own out: map<string, json> = { "type": "array", "maxItems": 0 };
                        out
                    },
                }
            },
            own tup: reflect.Tuple => {
                own elements = tup.element_types();
                own prefix_items: json[] = [];
                for (own elem in elements) {
                    prefix_items.push(self.emit(elem));
                }
                own count = elements.length();
                own out: map<string, json> = {
                    "type": "array",
                    "prefixItems": prefix_items,
                    "items": false,
                    "minItems": count,
                    "maxItems": count,
                };
                out
            },
            own m: reflect.Map => {
                own keys = _map_keys(m.key_type(), self.naming);
                own val_ty = m.value_type();
                own additional: json = match (self.analysis.status(val_ty)) {
                    _SchemaStatus.Json => self.emit(val_ty),
                    _ => false,
                };
                own out: map<string, json> =
                    { "type": "object", "additionalProperties": additional };
                if (!keys.any_string) {
                    if (keys.int_pattern && keys.literals.is_empty()) {
                        own prop_names: map<string, json> = { "pattern": _bigint_pattern() };
                        own _ = out.set("propertyNames", prop_names);
                    } else if (!keys.int_pattern) {
                        own enum_vals: json[] = [];
                        for (own k in keys.literals) {
                            enum_vals.push(k);
                        }
                        own prop_names: map<string, json> = { "enum": enum_vals };
                        own _ = out.set("propertyNames", prop_names);
                    } else {
                        own enum_vals: json[] = [];
                        for (own k in keys.literals) {
                            enum_vals.push(k);
                        }
                        own pattern_branch: map<string, json> = { "pattern": _bigint_pattern() };
                        own enum_branch: map<string, json> = { "enum": enum_vals };
                        own branches: json[] = [pattern_branch, enum_branch];
                        own prop_names: map<string, json> = { "anyOf": branches };
                        own _ = out.set("propertyNames", prop_names);
                    }
                }
                out
            },
            own cls: reflect.Class => {
                own cls_ty = cls.as_type();
                if own mk: string = _media_kind(cls_ty) {
                    return _media_schema(mk);
                }
                self.reference_class(cls)
            },
            own alias: reflect.TypeAlias => self.reference_alias(alias),
            own prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Int => {
                    own out: map<string, json> = {
                        "type": "integer",
                        "minimum": int.min_value(),
                        "maximum": int.max_value(),
                    };
                    out
                },
                reflect.primitive.Kind.Bigint => {
                    own out: map<string, json> = { "type": "string", "pattern": _bigint_pattern() };
                    out
                },
                reflect.primitive.Kind.Float => {
                    own out: map<string, json> = { "type": "number" };
                    out
                },
                reflect.primitive.Kind.String => {
                    own out: map<string, json> = { "type": "string" };
                    out
                },
                reflect.primitive.Kind.Bool => {
                    own out: map<string, json> = { "type": "boolean" };
                    out
                },
                reflect.primitive.Kind.Null => {
                    own out: map<string, json> = { "type": "null" };
                    out
                },
                _ => {
                    throw root.errors.Unsupported {
                        message: `json_schema: \`${ty.to_string()}\` has no JSON form`,
                    };
                },
            },
            own lit: reflect.Literal => match (lit.value()) {
                own i: int => {
                    own out: map<string, json> = { "type": "integer", "const": i };
                    out
                },
                own n: bigint => {
                    own out: map<string, json> = { "type": "string", "const": `${n}` };
                    out
                },
                own s: string => {
                    own out: map<string, json> = { "type": "string", "const": s };
                    out
                },
                own b: bool => {
                    own out: map<string, json> = { "type": "boolean", "const": b };
                    out
                },
                own _: float => {
                    throw root.errors.Unsupported {
                        message: `json_schema: \`${ty.to_string()}\` has no JSON form`,
                    };
                },
            },
            own enm: reflect.Enum => {
                own variants: json[] = [];
                for (own v in enm.values()) {
                    if (!_naming_shows(self.naming, v.has_tag<sap.Skip>())) {
                        continue;
                    }
                    own alias_tag = v.tag<sap.Alias>();
                    own alias_name: string? = if own tag: sap.Alias = alias_tag {
                        tag.name
                    } else {
                        null
                    };
                    own rename_tag = v.tag<Rename>();
                    own rename_key: string? = if own tag: Rename = rename_tag {
                        tag.key
                    } else {
                        null
                    };
                    variants.push(_naming_key(self.naming, v.name, alias_name, rename_key));
                }
                own out: map<string, json> = { "type": "string", "enum": variants };
                _describe_json(out, _enum_documentation(enm, self.naming));
                out
            },
            own ev: reflect.EnumVariant => {
                own v = ev.value();
                own alias_tag = v.tag<sap.Alias>();
                own alias_name: string? = if own tag: sap.Alias = alias_tag {
                    tag.name
                } else {
                    null
                };
                own rename_tag = v.tag<Rename>();
                own rename_key: string? = if own tag: Rename = rename_tag {
                    tag.key
                } else {
                    null
                };
                own key = _naming_key(self.naming, v.name, alias_name, rename_key);
                own out: map<string, json> = { "type": "string", "const": key };
                out
            },
            _ => {
                throw root.errors.Unsupported {
                    message: `json_schema: \`${ty.to_string()}\` has no JSON form`,
                };
            },
        }
    }

    function shaped(self, ty: reflect.Type, shape: reflect.Type) -> json
        throws root.errors.Unsupported
    {
        if (!self.shaping.add(ty)) {
            throw root.errors.Unsupported {
                message: `json_schema: the \`sap.FromLlmOutput\` shape of \`${ty.to_string()}\` holds \`${ty.to_string()}\` itself`,
            };
        }
        own schema = self.emit(shape);
        own _ = self.shaping.remove(ty);
        _describe_json(schema, _llm_shape_hint(ty));
        schema
    }

    function union_schema(self, members: reflect.Type[]) -> json throws root.errors.Unsupported {
        own has_null = false;
        own kept: reflect.Type[] = [];
        for (own m in members) {
            if (_is_null_type(m)) {
                has_null = true;
            } else if (self.analysis.status(m) == _SchemaStatus.Json) {
                kept.push(m);
            }
        }
        own schemas: json[] = [];
        for (own m in kept) {
            schemas.push(self.emit(m));
        }
        if (schemas.is_empty()) {
            own out: map<string, json> = { "type": "null" };
            return out;
        }
        if (schemas.length() == 1) {
            if (has_null) {
                return _with_null(schemas[0]);
            }
            return schemas[0];
        }
        if (has_null) {
            own null_schema: map<string, json> = { "type": "null" };
            schemas.push(null_schema);
        }
        own out: map<string, json> = { "anyOf": schemas };
        out
    }

    function reference_class(self, cls: reflect.Class) -> json throws root.errors.Unsupported {
        own cls_ty = cls.as_type();
        own _ = self.referenced_classes.add(cls_ty);
        own key = self._class_def_key(cls);
        if (!self.definitions.has(key) && !self.building_classes.has(cls_ty)) {
            own _ = self.building_classes.add(cls_ty);
            // A shape that holds its own type through a class definition ends
            // at the `$ref` back to it, so clear the active shape guard while
            // building the definition body.
            own saved_shaping = self.shaping;
            self.shaping = set.new();
            own def_schema = self.class_object(cls);
            self.shaping = saved_shaping;
            own _ = self.building_classes.remove(cls_ty);
            own _ = self.definitions.set(key, def_schema);
        }
        own out: map<string, json> = { "$ref": `#/$defs/${_json_pointer_escape(key)}` };
        out
    }

    function reference_alias(self, alias: reflect.TypeAlias) -> json
        throws root.errors.Unsupported
    {
        own entry = self._alias_entry(alias);
        entry.referenced = true;
        own key = entry.key;
        if (!self.definitions.has(key) && !entry.building) {
            entry.building = true;
            own saved_shaping = self.shaping;
            self.shaping = set.new();
            own def_schema = self.emit(alias.target());
            self.shaping = saved_shaping;
            entry.building = false;
            own _ = self.definitions.set(key, def_schema);
        }
        own out: map<string, json> = { "$ref": `#/$defs/${_json_pointer_escape(key)}` };
        out
    }

    function class_object(self, cls: reflect.Class) -> json throws root.errors.Unsupported {
        if (_is_runtime_owned_class(cls)) {
            throw root.errors.Unsupported {
                message: `json_schema: \`${cls.name()}\` has no JSON form`,
            };
        }
        own class_fields = cls.fields();
        own fallback = false;
        own flatten = false;
        for (own f in class_fields) {
            if (f.has_tag<Fallback>()) {
                fallback = true;
            }
            if (f.has_tag<Flatten>()) {
                flatten = true;
            }
        }
        own properties: map<string, json> = {};
        own required: json[] = [];
        for (own f in class_fields) {
            if (
                !_naming_shows(self.naming, f.has_tag<sap.Skip>())
                    || f.has_tag<Flatten>()
                    || f.has_tag<Fallback>()
            ) {
                continue;
            }
            own alias_tag = f.tag<sap.Alias>();
            own alias_name: string? = if own tag: sap.Alias = alias_tag {
                tag.name
            } else {
                null
            };
            own rename_tag = f.tag<Rename>();
            own rename_key: string? = if own tag: Rename = rename_tag {
                tag.key
            } else {
                null
            };
            own key = _naming_key(self.naming, f.name, alias_name, rename_key);
            own property = self.emit(f.type);
            // A fallback class's literal fields name its tag: any value of the
            // tag's kind matches, which is what makes it the fallback arm.
            if (fallback) {
                if own tag_obj: map<string, json> = property {
                    if (tag_obj.has("const")) {
                        own const_val = tag_obj.delete("const");
                        own kind = match (const_val) {
                            own _: bool => "boolean",
                            own _: int => "number",
                            own _: float => "number",
                            own _: bigint => "number",
                            _ => "string",
                        };
                        own _ = tag_obj.set("type", kind);
                    }
                }
            }
            own field_desc_tag = f.tag<sap.Description>();
            own field_desc: string? = if own tag: sap.Description = field_desc_tag {
                tag.text
            } else {
                null
            };
            _describe_json(property, _documentation(field_desc, f.docstring()));
            own _ = properties.set(key, property);
            if (!_accepts_null(f.type)) {
                required.push(key);
            }
        }
        own out: map<string, json> = {
            "type": "object",
            "properties": properties,
            "required": required,
        };
        if (flatten || fallback) {
            own _ = out.set("additionalProperties", true);
        }
        own cls_desc_tag = cls.tag<sap.Description>();
        own cls_desc: string? = if own tag: sap.Description = cls_desc_tag {
            tag.text
        } else {
            null
        };
        _describe_json(out, _documentation(cls_desc, cls.docstring()));
        out
    }
}

function _build_schema(t: reflect.Type, naming: Naming) -> json throws root.errors.Unsupported {
    own analysis = _SchemaAnalysis.new(naming);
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

    own builder = _SchemaBuilder.new(naming, analysis);
    own root_class: reflect.Class? = match (t.kind()) {
        own cls: reflect.Class => {
            if (_llm_shape(cls.as_type()) == null && _media_kind(cls.as_type()) == null) {
                cls
            } else {
                null
            }
        },
        _ => null,
    };

    own root_schema: json = if own cls: reflect.Class = root_class {
        own cls_ty = cls.as_type();
        own _ = builder.building_classes.add(cls_ty);
        own s = builder.class_object(cls);
        own _ = builder.building_classes.remove(cls_ty);
        s
    } else {
        builder.emit(t)
    };

    if own cls: reflect.Class = root_class {
        own cls_ty = cls.as_type();
        if (builder.referenced_classes.has(cls_ty)) {
            own key = builder._class_def_key(cls);
            if own root_obj: map<string, json> = root_schema {
                own _ = builder.definitions.set(key, _shallow_copy_json_map(root_obj));
            }
        }
    }

    if (builder.definitions.length() > 0) {
        if own root_obj: map<string, json> = root_schema {
            own _ = root_obj.set("$defs", builder.definitions);
        } else {
            throw root.errors.Unsupported {
                message: "json_schema: schema root must be a JSON object",
            };
        }
    }

    root_schema
}
