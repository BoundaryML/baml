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
    if (borrow renamed: string = rename) {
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
    if (borrow a: string = first) {
        own trimmed = a.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if (borrow b: string = second) {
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
        borrow _: reflect.Class => ty.associated_type(
            reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
            "Shape",
        ),
        borrow _: reflect.Enum => ty.associated_type(
            reflect.Type.of<sap.FromLlmOutput<Shape = unknown>>(),
            "Shape",
        ),
        _ => null,
    }
}

function _llm_shape_hint(ty: reflect.Type) -> string? throws never {
    own desc_tag: sap.Description? = match (ty.kind()) {
        borrow cls: reflect.Class => cls.tag<sap.Description>(),
        borrow enm: reflect.Enum => enm.tag<sap.Description>(),
        _ => null,
    };
    if (borrow tag: sap.Description = desc_tag) {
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
        borrow prim: reflect.Primitive => match (prim.kind()) {
            reflect.primitive.Kind.Null => true,
            _ => false,
        },
        _ => false,
    }
}

function _flatten_union(ty: reflect.Type, mut out: reflect.Type[]) -> void throws never {
    match (ty.kind()) {
        borrow u: reflect.Union => {
            for (borrow member in u.member_types()) {
                _flatten_union(member, mut out);
            }
        },
        _ => {
            out.push(ty.as_type());
        },
    }
}

/// (internal) Returns whether `alias` already appears in `within`, using
/// `same_declaration` because `reflect.Type` equality expands type aliases.
function _alias_stack_contains(within: reflect.TypeAlias[], alias: reflect.TypeAlias) -> bool
    throws never
{
    for (own i = 0; i < within.length(); i += 1) {
        if (alias.same_declaration(within[i])) {
            return true;
        }
    }
    false
}

class _MapKeyConstraint {
    mut any_string: bool,
    mut int_pattern: bool,
    mut literals: string[],
}

function _push_unique_str(mut list: string[], value: string) -> void throws never {
    for (own i = 0; i < list.length(); i += 1) {
        if (list[i] == value) {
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
    match (own ty.kind()) {
        borrow u: reflect.Union => {
            own members = u.member_types();
            if (members.is_empty()) {
                throw _unsupported_map_key(root_key);
            }
            for (borrow member in members) {
                _map_keys_walk(root_key, member, naming, mut within, mut out);
            }
        },
        own alias: reflect.TypeAlias => {
            if (_alias_stack_contains(within, alias)) {
                throw _unsupported_map_key(root_key);
            }
            own target = alias.target();
            within.push(own alias);
            _map_keys_walk(root_key, target, naming, mut within, mut out);
            own _ = within.pop();
        },
        borrow prim: reflect.Primitive => match (prim.kind()) {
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
        borrow lit: reflect.Literal => match (lit.value()) {
            borrow s: string => {
                _push_unique_str(mut out.literals, s);
            },
            borrow i: int => {
                _push_unique_str(mut out.literals, i.to_string());
            },
            borrow bi: bigint => {
                _push_unique_str(mut out.literals, bi.to_string());
            },
            borrow b: bool => {
                _push_unique_str(mut out.literals, if (b) { "true" } else { "false" });
            },
            _ => {
                throw _unsupported_map_key(root_key);
            },
        },
        borrow enm: reflect.Enum => {
            for (borrow v in enm.values()) {
                if (!_naming_shows(naming, v.has_tag<sap.Skip>())) {
                    continue;
                }
                own alias_tag = v.tag<sap.Alias>();
                own alias_name: string? = if (borrow tag: sap.Alias = alias_tag) {
                    tag.name
                } else {
                    null
                };
                own rename_tag = v.tag<Rename>();
                own rename_key: string? = if (borrow tag: Rename = rename_tag) {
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
        borrow ev: reflect.EnumVariant => {
            own v = ev.value();
            if (_naming_shows(naming, v.has_tag<sap.Skip>())) {
                own alias_tag = v.tag<sap.Alias>();
                own alias_name: string? = if (borrow tag: sap.Alias = alias_tag) {
                    tag.name
                } else {
                    null
                };
                own rename_tag = v.tag<Rename>();
                own rename_key: string? = if (borrow tag: Rename = rename_tag) {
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

function _accepts_null(ty: reflect.Type) -> bool throws never {
    own within: reflect.TypeAlias[] = [];
    _accepts_null_within(ty, mut within)
}

function _accepts_null_within(ty: reflect.Type, mut within: reflect.TypeAlias[]) -> bool
    throws never
{
    match (own ty.kind()) {
        borrow prim: reflect.Primitive => match (prim.kind()) {
            reflect.primitive.Kind.Null | reflect.primitive.Kind.Unknown => true,
            _ => false,
        },
        borrow u: reflect.Union => {
            own members = u.member_types();
            for (own i = 0; i < members.length(); i += 1) {
                if (_accepts_null_within(members[i], mut within)) {
                    return true;
                }
            }
            false
        },
        own alias: reflect.TypeAlias => {
            if (_alias_stack_contains(within, alias)) {
                return false;
            }
            own target = alias.target();
            within.push(own alias);
            own result = _accepts_null_within(target, mut within);
            own _ = within.pop();
            result
        },
        _ => false,
    }
}

function _has_empty_value(ty: reflect.Type) -> bool throws never {
    own seen_classes: set<reflect.Type> = set.new();
    own seen_aliases: reflect.TypeAlias[] = [];
    _has_empty_value_within(ty, mut seen_classes, mut seen_aliases)
}

function _has_empty_value_within(
    ty: reflect.Type,
    mut seen_classes: set<reflect.Type>,
    mut seen_aliases: reflect.TypeAlias[],
) -> bool throws never {
    match (own ty.kind()) {
        borrow prim: reflect.Primitive => match (prim.kind()) {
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
        borrow _: reflect.Literal => true,
        borrow _: reflect.Array => true,
        borrow _: reflect.Map => true,
        borrow enm: reflect.Enum => {
            own values = enm.values();
            for (own i = 0; i < values.length(); i += 1) {
                if (!values[i].has_tag<sap.Skip>()) {
                    return true;
                }
            }
            false
        },
        borrow _: reflect.EnumVariant => true,
        borrow u: reflect.Union => {
            own members = u.member_types();
            for (own i = 0; i < members.length(); i += 1) {
                if (_is_null_type(members[i])) {
                    return true;
                }
            }
            for (own i = 0; i < members.length(); i += 1) {
                if (_has_empty_value_within(members[i], mut seen_classes, mut seen_aliases)) {
                    return true;
                }
            }
            false
        },
        borrow cls: reflect.Class => {
            own cls_ty = cls.as_type();
            if (_media_kind(cls_ty) != null || _is_runtime_owned_class(cls)) {
                return false;
            }
            if (!seen_classes.add(own cls_ty)) {
                return false;
            }
            own all_have_empty = true;
            for (own field in cls.fields()) {
                if (!_has_empty_value_within(field.type, mut seen_classes, mut seen_aliases)) {
                    all_have_empty = false;
                    break;
                }
            }
            own _ = seen_classes.remove(cls.as_type());
            all_have_empty
        },
        borrow tup: reflect.Tuple => {
            own elems = tup.element_types();
            for (own i = 0; i < elems.length(); i += 1) {
                if (!_has_empty_value_within(elems[i], mut seen_classes, mut seen_aliases)) {
                    return false;
                }
            }
            true
        },
        own alias: reflect.TypeAlias => {
            if (_alias_stack_contains(seen_aliases, alias)) {
                return false;
            }
            own target = alias.target();
            seen_aliases.push(own alias);
            own result = _has_empty_value_within(target, mut seen_classes, mut seen_aliases);
            own _ = seen_aliases.pop();
            result
        },
        borrow _: reflect.Function => false,
        borrow _: reflect.Interface => false,
        borrow _: reflect.GenericInterface => false,
        borrow _: reflect.GenericClass => false,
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
    mut inhabited: bool,
    mut status: _SchemaStatus,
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
    mut defs: _SchemaDef[],
    mut class_index: map<reflect.Type, int>,
    mut enum_index: map<reflect.Type, int>,
    mut alias_index: _AliasIndexEntry[],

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
        for (own i = 0; i < self.alias_index.length(); i += 1) {
            if (alias.same_declaration(self.alias_index[i].alias)) {
                return self.alias_index[i].def_index;
            }
        }
        null
    }

    function _insert_def(mut self, own def: _SchemaDef) -> int throws never {
        own idx = self.defs.length();
        self.defs.push(own def);
        idx
    }

    function discover(mut self, ty: reflect.Type) -> void throws root.errors.Unsupported {
        match (own ty.kind()) {
            borrow prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Unknown => {
                    throw root.errors.Unsupported {
                        message: "json_schema: `unknown` admits every value, which no schema describes",
                    };
                },
                _ => {},
            },
            borrow _: reflect.Interface => {
                throw root.errors.Unsupported {
                    message: `json_schema: interface type \`${ty.to_string()}\` admits values of types not known here, which no schema describes`,
                };
            },
            borrow _: reflect.GenericInterface => {
                throw root.errors.Unsupported {
                    message: `json_schema: interface type \`${ty.to_string()}\` admits values of types not known here, which no schema describes`,
                };
            },
            borrow _: reflect.GenericClass => {
                throw root.errors.Unsupported {
                    message: `json_schema: \`${ty.to_string()}\` is not a resolved type`,
                };
            },
            borrow _: reflect.Literal => {},
            borrow _: reflect.Function => {},
            borrow _: reflect.EnumVariant => {},
            borrow arr: reflect.Array => {
                self.discover(arr.element_type());
            },
            borrow m: reflect.Map => {
                own _ = _map_keys(m.key_type(), self.naming);
                self.discover(m.value_type());
            },
            borrow tup: reflect.Tuple => {
                for (borrow elem in tup.element_types()) {
                    self.discover(elem);
                }
            },
            borrow u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (borrow member in members) {
                    self.discover(member);
                }
            },
            borrow enm: reflect.Enum => {
                own enm_ty = enm.as_type();
                if (self.enum_index.has(enm_ty)) {
                    return;
                }
                if (own shape: reflect.Type = _llm_shape(enm_ty)) {
                    own shape_for_discover = shape.as_type();
                    own idx = self._insert_def(own _SchemaDef {
                        kind: _SchemaDefKind.Shaped,
                        display_name: enm.name(),
                        fields: [],
                        unfillable_field: null,
                        target: shape,
                        inhabited: true,
                        status: _SchemaStatus.Json,
                    });
                    own _ = self.enum_index.set(own enm_ty, idx);
                    self.discover(shape_for_discover);
                }
            },
            borrow cls: reflect.Class => {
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
                if (own s: reflect.Type = shape) {
                    own s_for_discover = s.as_type();
                    own idx = self._insert_def(own _SchemaDef {
                        kind: _SchemaDefKind.Shaped,
                        display_name: cls.name(),
                        fields: [],
                        unfillable_field: null,
                        target: s,
                        inhabited: true,
                        status: _SchemaStatus.Json,
                    });
                    own _ = self.class_index.set(own cls_ty, idx);
                    self.discover(s_for_discover);
                    return;
                }
                if (_is_runtime_owned_class(cls)) {
                    own idx = self._insert_def(own _SchemaDef {
                        kind: _SchemaDefKind.RuntimeOwned,
                        display_name: cls.name(),
                        fields: [],
                        unfillable_field: null,
                        target: null,
                        inhabited: true,
                        status: _SchemaStatus.Json,
                    });
                    own _ = self.class_index.set(own cls_ty, idx);
                    return;
                }
                own shown_fields: _SchemaFieldInfo[] = [];
                own field_tys: reflect.Type[] = [];
                own unfillable: string? = null;
                for (own field in cls.fields()) {
                    if (_naming_shows(self.naming, field.has_tag<sap.Skip>())) {
                        shown_fields.push(own _SchemaFieldInfo {
                            name: field.name,
                            ty: field.type.as_type(),
                        });
                        field_tys.push(field.type.as_type());
                    } else if (unfillable == null) {
                        if (!_has_empty_value(field.type)) {
                            unfillable = field.name;
                        }
                    }
                }
                own idx = self._insert_def(own _SchemaDef {
                    kind: _SchemaDefKind.Class,
                    display_name: cls.name(),
                    fields: shown_fields,
                    unfillable_field: unfillable,
                    target: null,
                    inhabited: true,
                    status: _SchemaStatus.Json,
                });
                own _ = self.class_index.set(own cls_ty, idx);
                for (borrow fty in field_tys) {
                    self.discover(fty);
                }
            },
            own alias: reflect.TypeAlias => {
                if (self._find_alias_index(alias) != null) {
                    return;
                }
                own target = alias.target();
                own target_for_discover = target.as_type();
                own alias_name = alias.name();
                own idx = self._insert_def(own _SchemaDef {
                    kind: _SchemaDefKind.Alias,
                    display_name: alias_name,
                    fields: [],
                    unfillable_field: null,
                    target: target,
                    inhabited: true,
                    status: _SchemaStatus.Json,
                });
                self.alias_index.push(own _AliasIndexEntry {
                    alias: alias,
                    def_index: idx,
                });
                self.discover(target_for_discover);
            },
        }
    }

    function solve(mut self) -> void throws never {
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
        for (own i = 0; i < variants.length(); i += 1) {
            if (_naming_shows(self.naming, variants[i].has_tag<sap.Skip>())) {
                return _SchemaStatus.Json;
            }
        }
        _SchemaStatus.NoJson
    }

    function inhabited(self, ty: reflect.Type) -> bool throws never {
        match (ty.kind()) {
            borrow prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Never => false,
                _ => true,
            },
            borrow _: reflect.Literal => true,
            borrow _: reflect.Array => true,
            borrow _: reflect.Map => true,
            borrow _: reflect.Function => true,
            borrow _: reflect.Interface => true,
            borrow _: reflect.GenericInterface => true,
            borrow _: reflect.GenericClass => true,
            borrow _: reflect.EnumVariant => true,
            borrow enm: reflect.Enum => {
                if (borrow idx: int = self.enum_index.get(enm.as_type())) {
                    return self.defs[idx].inhabited;
                }
                !enm.values().is_empty()
            },
            borrow u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (own i = 0; i < members.length(); i += 1) {
                    if (self.inhabited(members[i])) {
                        return true;
                    }
                }
                false
            },
            borrow tup: reflect.Tuple => {
                own elems = tup.element_types();
                for (own i = 0; i < elems.length(); i += 1) {
                    if (!self.inhabited(elems[i])) {
                        return false;
                    }
                }
                true
            },
            borrow cls: reflect.Class => {
                own cls_ty = cls.as_type();
                if (_media_kind(cls_ty) != null) {
                    return true;
                }
                if (borrow idx: int = self.class_index.get(cls_ty)) {
                    return self.defs[idx].inhabited;
                }
                true
            },
            borrow alias: reflect.TypeAlias => {
                if (borrow idx: int = self._find_alias_index(alias)) {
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
            borrow prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => _SchemaStatus.Json,
                reflect.primitive.Kind.Never => _SchemaStatus.Empty,
                _ => _SchemaStatus.NoJson,
            },
            borrow lit: reflect.Literal => match (lit.value()) {
                borrow _: float => _SchemaStatus.NoJson,
                _ => _SchemaStatus.Json,
            },
            borrow _: reflect.Function => _SchemaStatus.NoJson,
            borrow _: reflect.Interface => _SchemaStatus.NoJson,
            borrow _: reflect.GenericInterface => _SchemaStatus.NoJson,
            borrow _: reflect.GenericClass => _SchemaStatus.NoJson,
            borrow enm: reflect.Enum => {
                if (borrow idx: int = self.enum_index.get(enm.as_type())) {
                    return self.defs[idx].status;
                }
                self._enum_leaf_status(enm)
            },
            borrow ev: reflect.EnumVariant => {
                if (_naming_shows(self.naming, ev.value().has_tag<sap.Skip>())) {
                    _SchemaStatus.Json
                } else {
                    _SchemaStatus.NoJson
                }
            },
            borrow u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (own i = 0; i < members.length(); i += 1) {
                    if (self.status(members[i]) == _SchemaStatus.Json) {
                        return _SchemaStatus.Json;
                    }
                }
                _SchemaStatus.NoJson
            },
            borrow arr: reflect.Array => match (self.status(arr.element_type())) {
                _SchemaStatus.Json | _SchemaStatus.Empty => _SchemaStatus.Json,
                _SchemaStatus.NoJson => _SchemaStatus.NoJson,
            },
            borrow m: reflect.Map => match (self.status(m.value_type())) {
                _SchemaStatus.Json | _SchemaStatus.Empty => _SchemaStatus.Json,
                _SchemaStatus.NoJson => _SchemaStatus.NoJson,
            },
            borrow tup: reflect.Tuple => {
                own elems = tup.element_types();
                for (own i = 0; i < elems.length(); i += 1) {
                    if (self.status(elems[i]) != _SchemaStatus.Json) {
                        return _SchemaStatus.NoJson;
                    }
                }
                _SchemaStatus.Json
            },
            borrow cls: reflect.Class => {
                own cls_ty = cls.as_type();
                if (_media_kind(cls_ty) != null) {
                    return _SchemaStatus.Json;
                }
                if (borrow idx: int = self.class_index.get(cls_ty)) {
                    return self.defs[idx].status;
                }
                _SchemaStatus.Json
            },
            borrow alias: reflect.TypeAlias => {
                if (borrow idx: int = self._find_alias_index(alias)) {
                    return self.defs[idx].status;
                }
                _SchemaStatus.Json
            },
        }
    }

    function _finite(self, ty: reflect.Type, finite: bool[]) -> bool throws never {
        match (ty.kind()) {
            borrow prim: reflect.Primitive => match (prim.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => true,
                _ => false,
            },
            borrow _: reflect.Literal => true,
            borrow _: reflect.Array => true,
            borrow _: reflect.Map => true,
            borrow _: reflect.Function => false,
            borrow _: reflect.Interface => false,
            borrow _: reflect.GenericInterface => false,
            borrow _: reflect.GenericClass => false,
            borrow enm: reflect.Enum => {
                if (borrow idx: int = self.enum_index.get(enm.as_type())) {
                    return finite[idx];
                }
                self._enum_leaf_status(enm) == _SchemaStatus.Json
            },
            borrow ev: reflect.EnumVariant =>
                _naming_shows(self.naming, ev.value().has_tag<sap.Skip>()),
            borrow u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (own i = 0; i < members.length(); i += 1) {
                    if (self.status(members[i]) == _SchemaStatus.Json && self._finite(members[i], finite)) {
                        return true;
                    }
                }
                false
            },
            borrow tup: reflect.Tuple => {
                own elems = tup.element_types();
                for (own i = 0; i < elems.length(); i += 1) {
                    if (!self._finite(elems[i], finite)) {
                        return false;
                    }
                }
                true
            },
            borrow cls: reflect.Class => {
                own cls_ty = cls.as_type();
                if (_media_kind(cls_ty) != null) {
                    return true;
                }
                if (borrow idx: int = self.class_index.get(cls_ty)) {
                    return finite[idx];
                }
                true
            },
            borrow alias: reflect.TypeAlias => {
                if (borrow idx: int = self._find_alias_index(alias)) {
                    return finite[idx];
                }
                true
            },
        }
    }

    function _body_inhabited(self, idx: int) -> bool throws never {
        borrow def = self.defs[idx];
        match (def.kind) {
            _SchemaDefKind.Class => {
                for (own i = 0; i < def.fields.length(); i += 1) {
                    if (!self.inhabited(def.fields[i].ty)) {
                        return false;
                    }
                }
                true
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if (borrow target: reflect.Type = def.target) {
                    return self.inhabited(target);
                }
                true
            },
            _SchemaDefKind.RuntimeOwned => true,
        }
    }

    function _body_status(self, idx: int) -> _SchemaStatus throws never {
        borrow def = self.defs[idx];
        match (def.kind) {
            _SchemaDefKind.Class => {
                if (def.unfillable_field != null) {
                    return _SchemaStatus.NoJson;
                }
                for (own i = 0; i < def.fields.length(); i += 1) {
                    if (self.status(def.fields[i].ty) != _SchemaStatus.Json) {
                        return _SchemaStatus.NoJson;
                    }
                }
                _SchemaStatus.Json
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if (borrow target: reflect.Type = def.target) {
                    return self.status(target);
                }
                _SchemaStatus.Json
            },
            _SchemaDefKind.RuntimeOwned => _SchemaStatus.NoJson,
        }
    }

    function _body_finite(self, idx: int, finite: bool[]) -> bool throws never {
        borrow def = self.defs[idx];
        match (def.kind) {
            _SchemaDefKind.Class => {
                if (def.unfillable_field != null) {
                    return false;
                }
                for (own i = 0; i < def.fields.length(); i += 1) {
                    if (!self._finite(def.fields[i].ty, finite)) {
                        return false;
                    }
                }
                true
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if (borrow target: reflect.Type = def.target) {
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
        own cause = self._witness_walk(ty, mut steps, mut seen);
        steps.join("") + cause
    }

    function _witness_walk(
        self,
        ty: reflect.Type,
        mut steps: string[],
        mut seen: set<int>,
    ) -> string throws never {
        own st = self.status(ty);
        match (ty.kind()) {
            borrow u: reflect.Union => {
                own members: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut members);
                for (own i = 0; i < members.length(); i += 1) {
                    if (self.status(members[i]) == st) {
                        return self._witness_walk(members[i], mut steps, mut seen);
                    }
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            borrow arr: reflect.Array => self._witness_walk(arr.element_type(), mut steps, mut seen),
            borrow m: reflect.Map => self._witness_walk(m.value_type(), mut steps, mut seen),
            borrow tup: reflect.Tuple => {
                own elems = tup.element_types();
                for (own i = 0; i < elems.length(); i += 1) {
                    own is_culprit = if (st == _SchemaStatus.Empty) {
                        !self.inhabited(elems[i])
                    } else {
                        self.status(elems[i]) == _SchemaStatus.NoJson
                    };
                    if (is_culprit) {
                        return self._witness_walk(elems[i], mut steps, mut seen);
                    }
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            borrow enm: reflect.Enum => {
                if (borrow idx: int = self.enum_index.get(enm.as_type())) {
                    return self._witness_def(idx, ty, st, mut steps, mut seen);
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            borrow cls: reflect.Class => {
                if (borrow idx: int = self.class_index.get(cls.as_type())) {
                    return self._witness_def(idx, ty, st, mut steps, mut seen);
                }
                `\`${ty.to_string()}\` has no JSON form`
            },
            borrow alias: reflect.TypeAlias => {
                if (borrow idx: int = self._find_alias_index(alias)) {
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
        borrow def = self.defs[idx];
        if (!seen.add(idx)) {
            return `every value of \`${def.display_name}\` is cyclic`;
        }
        match (def.kind) {
            _SchemaDefKind.Class => {
                if (st != _SchemaStatus.Empty) {
                    if (borrow unfillable: string = def.unfillable_field) {
                        return `field \`${def.display_name}.${unfillable}\` is \`@sap.Skip\`, so JSON leaves it out, and its type has no empty value to hold`;
                    }
                }
                for (own i = 0; i < def.fields.length(); i += 1) {
                    borrow f = def.fields[i];
                    own is_culprit = if (st == _SchemaStatus.Empty) {
                        !self.inhabited(f.ty)
                    } else {
                        self.status(f.ty) == _SchemaStatus.NoJson
                    };
                    if (is_culprit) {
                        steps.push(`field \`${def.display_name}.${f.name}\`: `);
                        return self._witness_walk(f.ty, mut steps, mut seen);
                    }
                }
                `every value of \`${def.display_name}\` is cyclic, and JSON holds only finite values`
            },
            _SchemaDefKind.Alias | _SchemaDefKind.Shaped => {
                if (borrow target: reflect.Type = def.target) {
                    return self._witness_walk(target, mut steps, mut seen);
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
    mut building: bool,
    mut referenced: bool,
}

function _describe_json_map(mut obj: map<string, json>, doc: string?) -> void throws never {
    own text: string = doc else {
        return;
    };
    own existing: string? = if (borrow s: string = obj.get("description")) { s } else { null };
    if (own existing_str: string = existing) {
        own _ = obj.set("description", `${text}\n\n${existing_str}`);
    } else {
        own _ = obj.set("description", text);
    }
}

function _describe_json(mut schema: json, doc: string?) -> void throws never {
    if (borrow mut obj: map<string, json> = schema) {
        _describe_json_map(mut obj, doc);
    }
}

function _with_null(own base: json) -> json throws never {
    match (own base) {
        own obj: map<string, json> => {
            if (!obj.has("const")) {
                own kind: string? = if (borrow k: string = obj.get("type")) { k } else { null };
                if (own kind_str: string = kind) {
                    own widened: json[] = [kind_str, "null"];
                    own _ = obj.set("type", own widened);
                    if (obj.has("enum")) {
                        match (borrow mut obj["enum"]) {
                            borrow mut values: json[] => {
                                values.push(null);
                            },
                            _ => {},
                        }
                    }
                    return obj;
                }
            }
            own null_schema: map<string, json> = { "type": "null" };
            own arms: json[] = [obj, null_schema];
            own wrapper: map<string, json> = { "anyOf": arms };
            wrapper
        },
        own other => {
            own null_schema: map<string, json> = { "type": "null" };
            own arms: json[] = [other, null_schema];
            own wrapper: map<string, json> = { "anyOf": arms };
            wrapper
        },
    }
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
    for (borrow v in enm.values()) {
        if (!_naming_shows(naming, v.has_tag<sap.Skip>())) {
            continue;
        }
        own desc_tag = v.tag<sap.Description>();
        own desc: string? = if (borrow tag: sap.Description = desc_tag) {
            tag.text
        } else {
            null
        };
        if (borrow vdoc: string = _variant_documentation(desc, v.docstring())) {
            own alias_tag = v.tag<sap.Alias>();
            own alias_name: string? = if (borrow tag: sap.Alias = alias_tag) {
                tag.name
            } else {
                null
            };
            own rename_tag = v.tag<Rename>();
            own rename_key: string? = if (borrow tag: Rename = rename_tag) {
                tag.key
            } else {
                null
            };
            own key = _naming_key(naming, v.name, alias_name, rename_key);
            variant_lines.push(`- ${key}: ${vdoc}`);
        }
    }
    own enum_desc_tag = enm.tag<sap.Description>();
    own enum_desc: string? = if (borrow tag: sap.Description = enum_desc_tag) {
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
    if (borrow d: string = own_doc) {
        sections.push(d);
    }
    if (borrow vb: string = variant_block) {
        sections.push(vb);
    }
    if (sections.is_empty()) {
        return null;
    }
    sections.join("\n\n")
}

function _clone_json(v: json) -> json throws never {
    match (v) {
        borrow p: null | bool | int | bigint | float | string => p,
        borrow arr: json[] => {
            own out: json[] = [];
            for (borrow item in arr) {
                out.push(_clone_json(item));
            }
            out
        },
        borrow obj: map<string, json> => _shallow_copy_json_map(obj),
    }
}

/// (internal) Copies a `map<string, json>` so a recursive root class's
/// entry in `$defs` does not alias the root object when `"$defs"` is added.
function _shallow_copy_json_map(src: map<string, json>) -> map<string, json> throws never {
    own out: map<string, json> = {};
    for (own (k, v) in src.entries()) {
        own _ = out.set(k, _clone_json(v));
    }
    out
}

class _SchemaBuilder {
    naming: Naming,
    analysis: _SchemaAnalysis,
    mut class_keys: map<reflect.Type, string>,
    mut alias_entries: _AliasKeyEntry[],
    mut used_keys: set<string>,
    mut definitions: map<string, json>,
    mut building_classes: set<reflect.Type>,
    mut referenced_classes: set<reflect.Type>,
    mut shaping: reflect.Type[][],

    function new(naming: Naming, own analysis: _SchemaAnalysis) -> _SchemaBuilder throws never {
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
            shaping: [[]],
        }
    }

    function _allocate_key(mut self, name: string) -> string throws never {
        own candidate = name;
        own n = 2;
        while (self.used_keys.has(candidate)) {
            candidate = `${name}_${n}`;
            n += 1;
        }
        own _ = self.used_keys.add(candidate);
        candidate
    }

    function _class_def_key(mut self, cls: reflect.Class) -> string throws never {
        own cls_ty = cls.as_type();
        if (borrow existing: string = self.class_keys.get(cls_ty)) {
            return existing;
        }
        own key = self._allocate_key(cls.name());
        own _ = self.class_keys.set(own cls_ty, key);
        key
    }

    function _alias_entry_index(mut self, own alias: reflect.TypeAlias) -> int throws never {
        for (own i = 0; i < self.alias_entries.length(); i += 1) {
            if (alias.same_declaration(self.alias_entries[i].alias)) {
                return i;
            }
        }
        own key = self._allocate_key(alias.name());
        own idx = self.alias_entries.length();
        self.alias_entries.push(own _AliasKeyEntry {
            alias: alias,
            key: key,
            building: false,
            referenced: false,
        });
        idx
    }

    function emit(mut self, ty: reflect.Type) -> json throws root.errors.Unsupported {
        if (borrow shape: reflect.Type = _llm_shape(ty)) {
            return self.shaped(ty, shape);
        }
        match (own ty.kind()) {
            borrow u: reflect.Union => {
                own flat: reflect.Type[] = [];
                _flatten_union(u.as_type(), mut flat);
                self.union_schema(flat)
            },
            borrow arr: reflect.Array => {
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
            borrow tup: reflect.Tuple => {
                own elements = tup.element_types();
                own prefix_items: json[] = [];
                for (borrow elem in elements) {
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
            borrow m: reflect.Map => {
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
                        own _ = out.set("propertyNames", own prop_names);
                    } else if (!keys.int_pattern) {
                        own enum_vals: json[] = [];
                        for (borrow k in keys.literals) {
                            enum_vals.push(k);
                        }
                        own prop_names: map<string, json> = { "enum": enum_vals };
                        own _ = out.set("propertyNames", own prop_names);
                    } else {
                        own enum_vals: json[] = [];
                        for (borrow k in keys.literals) {
                            enum_vals.push(k);
                        }
                        own pattern_branch: map<string, json> = { "pattern": _bigint_pattern() };
                        own enum_branch: map<string, json> = { "enum": enum_vals };
                        own branches: json[] = [pattern_branch, enum_branch];
                        own prop_names: map<string, json> = { "anyOf": branches };
                        own _ = out.set("propertyNames", own prop_names);
                    }
                }
                out
            },
            borrow cls: reflect.Class => {
                own cls_ty = cls.as_type();
                if (borrow mk: string = _media_kind(cls_ty)) {
                    return _media_schema(mk);
                }
                self.reference_class(cls)
            },
            own alias: reflect.TypeAlias => self.reference_alias(own alias),
            borrow prim: reflect.Primitive => match (prim.kind()) {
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
            borrow lit: reflect.Literal => match (lit.value()) {
                borrow i: int => {
                    own out: map<string, json> = { "type": "integer", "const": i };
                    out
                },
                borrow n: bigint => {
                    own out: map<string, json> = { "type": "string", "const": `${n}` };
                    out
                },
                borrow s: string => {
                    own out: map<string, json> = { "type": "string", "const": s };
                    out
                },
                borrow b: bool => {
                    own out: map<string, json> = { "type": "boolean", "const": b };
                    out
                },
                borrow _: float => {
                    throw root.errors.Unsupported {
                        message: `json_schema: \`${ty.to_string()}\` has no JSON form`,
                    };
                },
            },
            borrow enm: reflect.Enum => {
                own variants: json[] = [];
                for (borrow v in enm.values()) {
                    if (!_naming_shows(self.naming, v.has_tag<sap.Skip>())) {
                        continue;
                    }
                    own alias_tag = v.tag<sap.Alias>();
                    own alias_name: string? = if (borrow tag: sap.Alias = alias_tag) {
                        tag.name
                    } else {
                        null
                    };
                    own rename_tag = v.tag<Rename>();
                    own rename_key: string? = if (borrow tag: Rename = rename_tag) {
                        tag.key
                    } else {
                        null
                    };
                    variants.push(_naming_key(self.naming, v.name, alias_name, rename_key));
                }
                own out: map<string, json> = { "type": "string", "enum": variants };
                _describe_json_map(mut out, _enum_documentation(enm, self.naming));
                out
            },
            borrow ev: reflect.EnumVariant => {
                own v = ev.value();
                own alias_tag = v.tag<sap.Alias>();
                own alias_name: string? = if (borrow tag: sap.Alias = alias_tag) {
                    tag.name
                } else {
                    null
                };
                own rename_tag = v.tag<Rename>();
                own rename_key: string? = if (borrow tag: Rename = rename_tag) {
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

    function shaped(mut self, ty: reflect.Type, shape: reflect.Type) -> json
        throws root.errors.Unsupported
    {
        own top = self.shaping.length() - 1;
        for (own i = 0; i < self.shaping[top].length(); i += 1) {
            if (self.shaping[top][i] == ty) {
                throw root.errors.Unsupported {
                    message: `json_schema: the \`sap.FromLlmOutput\` shape of \`${ty.to_string()}\` holds \`${ty.to_string()}\` itself`,
                };
            }
        }
        self.shaping[top].push(ty.as_type());
        own schema = self.emit(shape);
        own _ = self.shaping[top].pop();
        _describe_json(mut schema, _llm_shape_hint(ty));
        schema
    }

    function union_schema(mut self, members: reflect.Type[]) -> json
        throws root.errors.Unsupported
    {
        own has_null = false;
        own kept: reflect.Type[] = [];
        for (borrow m in members) {
            if (_is_null_type(m)) {
                has_null = true;
            } else if (self.analysis.status(m) == _SchemaStatus.Json) {
                kept.push(m.as_type());
            }
        }
        own schemas: json[] = [];
        for (borrow m in kept) {
            schemas.push(self.emit(m));
        }
        if (schemas.is_empty()) {
            own out: map<string, json> = { "type": "null" };
            return out;
        }
        if (schemas.length() == 1) {
            own first = schemas.remove(0) catch (_) {
                _ => null,
            };
            if (has_null) {
                return _with_null(own first);
            }
            return first;
        }
        if (has_null) {
            own null_schema: map<string, json> = { "type": "null" };
            schemas.push(own null_schema);
        }
        own out: map<string, json> = { "anyOf": schemas };
        out
    }

    function reference_class(mut self, cls: reflect.Class) -> json throws root.errors.Unsupported {
        own cls_ty = cls.as_type();
        own _ = self.referenced_classes.add(cls.as_type());
        own key = self._class_def_key(cls);
        if (!self.definitions.has(key) && !self.building_classes.has(cls_ty)) {
            own _ = self.building_classes.add(cls.as_type());
            // A shape that holds its own type through a class definition ends
            // at the `$ref` back to it, so clear the active shape guard while
            // building the definition body.
            self.shaping.push([]);
            own def_schema = self.class_object(cls);
            own _ = self.shaping.pop();
            own _ = self.building_classes.remove(cls_ty);
            own _ = self.definitions.set(key, own def_schema);
        }
        own out: map<string, json> = { "$ref": `#/$defs/${_json_pointer_escape(key)}` };
        out
    }

    function reference_alias(mut self, own alias: reflect.TypeAlias) -> json
        throws root.errors.Unsupported
    {
        own target = alias.target();
        own idx = self._alias_entry_index(own alias);
        self.alias_entries[idx].referenced = true;
        own key = self.alias_entries[idx].key;
        if (!self.definitions.has(key) && !self.alias_entries[idx].building) {
            self.alias_entries[idx].building = true;
            self.shaping.push([]);
            own def_schema = self.emit(target);
            own _ = self.shaping.pop();
            self.alias_entries[idx].building = false;
            own _ = self.definitions.set(key, own def_schema);
        }
        own out: map<string, json> = { "$ref": `#/$defs/${_json_pointer_escape(key)}` };
        out
    }

    function class_object(mut self, cls: reflect.Class) -> json throws root.errors.Unsupported {
        if (_is_runtime_owned_class(cls)) {
            throw root.errors.Unsupported {
                message: `json_schema: \`${cls.name()}\` has no JSON form`,
            };
        }
        own class_fields = cls.fields();
        own fallback = false;
        own flatten = false;
        for (borrow f in class_fields) {
            if (f.has_tag<Fallback>()) {
                fallback = true;
            }
            if (f.has_tag<Flatten>()) {
                flatten = true;
            }
        }
        own properties: map<string, json> = {};
        own required: json[] = [];
        for (borrow f in class_fields) {
            if (
                !_naming_shows(self.naming, f.has_tag<sap.Skip>())
                    || f.has_tag<Flatten>()
                    || f.has_tag<Fallback>()
            ) {
                continue;
            }
            own alias_tag = f.tag<sap.Alias>();
            own alias_name: string? = if (borrow tag: sap.Alias = alias_tag) {
                tag.name
            } else {
                null
            };
            own rename_tag = f.tag<Rename>();
            own rename_key: string? = if (borrow tag: Rename = rename_tag) {
                tag.key
            } else {
                null
            };
            own key = _naming_key(self.naming, f.name, alias_name, rename_key);
            own property = self.emit(f.type);
            // A fallback class's literal fields name its tag: any value of the
            // tag's kind matches, which is what makes it the fallback arm.
            if (fallback) {
                if (borrow mut tag_obj: map<string, json> = property) {
                    if (tag_obj.has("const")) {
                        own const_val = tag_obj.delete("const");
                        own kind = match (const_val) {
                            borrow _: bool => "boolean",
                            borrow _: int => "number",
                            borrow _: float => "number",
                            borrow _: bigint => "number",
                            _ => "string",
                        };
                        own _ = tag_obj.set("type", kind);
                    }
                }
            }
            own field_desc_tag = f.tag<sap.Description>();
            own field_desc: string? = if (borrow tag: sap.Description = field_desc_tag) {
                tag.text
            } else {
                null
            };
            _describe_json(mut property, _documentation(field_desc, f.docstring()));
            own _ = properties.set(key, own property);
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
        own cls_desc: string? = if (borrow tag: sap.Description = cls_desc_tag) {
            tag.text
        } else {
            null
        };
        _describe_json_map(mut out, _documentation(cls_desc, cls.docstring()));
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

    own builder = _SchemaBuilder.new(naming, own analysis);
    own root_class: reflect.Class? = match (own t.kind()) {
        own cls: reflect.Class => {
            if (_llm_shape(cls.as_type()) == null && _media_kind(cls.as_type()) == null) {
                cls
            } else {
                null
            }
        },
        _ => null,
    };

    own root_schema: json = if (borrow cls: reflect.Class = root_class) {
        own cls_ty = cls.as_type();
        own _ = builder.building_classes.add(cls.as_type());
        own s = builder.class_object(cls);
        own _ = builder.building_classes.remove(cls_ty);
        s
    } else {
        builder.emit(t)
    };

    if (borrow cls: reflect.Class = root_class) {
        own cls_ty = cls.as_type();
        if (builder.referenced_classes.has(cls_ty)) {
            own key = builder._class_def_key(cls);
            if (borrow root_obj: map<string, json> = root_schema) {
                own _ = builder.definitions.set(key, _shallow_copy_json_map(root_obj));
            }
        }
    }

    if (builder.definitions.length() > 0) {
        own _SchemaBuilder { definitions } = builder;
        if (borrow mut root_obj: map<string, json> = root_schema) {
            own _ = root_obj.set("$defs", own definitions);
        } else {
            throw root.errors.Unsupported {
                message: "json_schema: schema root must be a JSON object",
            };
        }
    }

    root_schema
}
