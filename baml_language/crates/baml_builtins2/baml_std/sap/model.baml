enum _JsonStatus {
    /// Some values have a JSON form.
    Json,
    /// The type has values, but none has a JSON form (e.g. `uint8array`, functions, cyclic classes).
    NoJson,
    /// The type has no values at all (e.g. `never`, interfaces, empty enums).
    Empty,
}

enum _MediaKind {
    Image,
    Audio,
    Pdf,
    Video,
}

class _FieldInfo {
    name: string,
    ty: reflect.Type,
    aliases: string[],
    stream_done: bool,
    must_exist: bool,
}

class _SkippedFieldInfo {
    name: string,
    ty: reflect.Type,
}

class _ClassInfo {
    ty: reflect.Type,
    name: string,
    fields: _FieldInfo[],
    skipped_fields: _SkippedFieldInfo[],
    stream_done: bool,
    runtime_owned: bool,
    media: _MediaKind?,
    unfillable_field: string?,
}

class _VariantInfo {
    name: string,
    aliases: string[],
    description: string?,
}

class _EnumInfo {
    ty: reflect.Type,
    name: string,
    /// Non-skipped variants (what SAP reads).
    variants: _VariantInfo[],
    /// Total declared variants (including `@sap.Skip`) to distinguish empty vs all-skipped.
    declared_count: int,
}

class _ParseModel {
    target: reflect.Type,
    has_shapes: bool,
    /// Maps a shaped class/enum `reflect.Type` to its realized `FromLlmOutput.Shape`.
    shapes: map<reflect.Type, reflect.Type>,
    /// Precomputed class metadata keyed by concrete `reflect.Type`.
    classes: map<reflect.Type, _ClassInfo>,
    /// Precomputed enum metadata keyed by `reflect.Type`.
    enums: map<reflect.Type, _EnumInfo>,
    /// Precomputed JSON inhabitance status for reached classes and shaped enums.
    def_status: map<reflect.Type, _JsonStatus>,
    /// Precomputed JSON inhabitance status for reached type aliases (parallel lists
    /// checked via `same_declaration` because `reflect.Type` equality expands aliases).
    alias_decls: reflect.TypeAlias[],
    alias_status: _JsonStatus[],
    /// Convenience sentinel for `FromLlmOutput` lookup.
    from_llm_output_iface: reflect.Type,
}

function _max_reach_types() -> int throws never {
    1024
}

function _builtin_media_kind(ty: reflect.Type) -> _MediaKind? throws never {
    if (ty == reflect.Type.of<baml.media.Image>()) {
        return _MediaKind.Image;
    }
    if (ty == reflect.Type.of<baml.media.Audio>()) {
        return _MediaKind.Audio;
    }
    if (ty == reflect.Type.of<baml.media.Pdf>()) {
        return _MediaKind.Pdf;
    }
    if (ty == reflect.Type.of<baml.media.Video>()) {
        return _MediaKind.Video;
    }
    null
}

function _is_runtime_owned_class(cls: reflect.Class) -> bool throws never {
    match (cls.class_kind()) {
        reflect.class.Kind.Rust => {
            return true;
        },
        reflect.class.Kind.Baml => {},
    };
    own ty = cls.as_type();
    if (ty == reflect.Type.of<reflect.Package>() || ty == reflect.Type.of<baml.host.Value>()) {
        return true;
    }
    own decl = cls.declaration_name();
    decl == "ai.Prompt"
}

function _is_media_class(ty: reflect.Type) -> bool throws never {
    if (_builtin_media_kind(ty) != null) {
        return true;
    }
    ty.implements(reflect.Type.of<baml.media.Media>())
}

/// (internal) Checks if `outer` strictly contains `inner` beneath a non-union type constructor
/// (`Array`, `Map`, `Tuple`, `Class` type args, `Interface` type args).
/// Used to detect non-regular recursive generic classes such as `Nest<T> -> Nest<T[]>`.
function _contains_under_ctor(
    outer: reflect.Type,
    inner: reflect.Type,
    under_ctor: bool,
    active_aliases: reflect.TypeAlias[],
) -> bool throws never {
    if (under_ctor && outer == inner) {
        return true;
    }
    match (outer.kind()) {
        own a: reflect.Array => _contains_under_ctor(a.element_type(), inner, true, active_aliases),
        own m: reflect.Map => {
            _contains_under_ctor(m.key_type(), inner, true, active_aliases)
                || _contains_under_ctor(m.value_type(), inner, true, active_aliases)
        },
        own t: reflect.Tuple => {
            for (own elem in t.element_types()) {
                if (_contains_under_ctor(elem, inner, true, active_aliases)) {
                    return true;
                }
            }
            false
        },
        own c: reflect.Class => {
            for (own arg in c.type_args()) {
                if (_contains_under_ctor(arg, inner, true, active_aliases)) {
                    return true;
                }
            }
            false
        },
        own iface: reflect.Interface => {
            for (own arg in iface.type_args()) {
                if (_contains_under_ctor(arg, inner, true, active_aliases)) {
                    return true;
                }
            }
            false
        },
        own u: reflect.Union => {
            for (own mem in u.member_types()) {
                if (_contains_under_ctor(mem, inner, under_ctor, active_aliases)) {
                    return true;
                }
            }
            false
        },
        own ta: reflect.TypeAlias => {
            for (own seen in active_aliases) {
                if (seen.same_declaration(ta)) {
                    return false;
                }
            }
            active_aliases.push(ta);
            own res = _contains_under_ctor(ta.target(), inner, under_ctor, active_aliases);
            own _ = active_aliases.pop();
            res
        },
        _ => false,
    }
}

function _args_expand_non_regularly(anc: reflect.Class, cls: reflect.Class) -> bool throws never {
    own anc_args = anc.type_args();
    own cls_args = cls.type_args();
    if (anc_args.is_empty() || cls_args.is_empty()) {
        return false;
    }
    for (own ca in cls_args) {
        for (own aa in anc_args) {
            own active: reflect.TypeAlias[] = [];
            if (_contains_under_ctor(ca, aa, false, active)) {
                return true;
            }
        }
    }
    false
}

class _ModelBuilder {
    from_llm_output_iface: reflect.Type,
    shapes: map<reflect.Type, reflect.Type>,
    shape_checked: map<reflect.Type, bool>,
    classes: map<reflect.Type, _ClassInfo>,
    enums: map<reflect.Type, _EnumInfo>,
    seen_classes: set<reflect.Type>,
    seen_enums: set<reflect.Type>,
    seen_aliases: reflect.TypeAlias[],
    ancestry: reflect.Class[],
    def_order: reflect.Type[],
    def_is_shaped: map<reflect.Type, bool>,
    alias_targets: reflect.Type[],

    function _has_seen_alias(self, ta: reflect.TypeAlias) -> bool throws never {
        for (own seen in self.seen_aliases) {
            if (seen.same_declaration(ta)) {
                return true;
            }
        }
        false
    }

    function _find_alias_index(self, ta: reflect.TypeAlias) -> int? throws never {
        own i = 0;
        while (i < self.seen_aliases.length()) {
            if (self.seen_aliases[i].same_declaration(ta)) {
                return i;
            }
            i += 1;
        }
        null
    }

    /// Checks whether `ty` (a class or enum) implements `sap.FromLlmOutput`.
    /// On first sight, records its `Shape` and walks it.
    function visit_shaped(self, ty: reflect.Type) -> bool throws baml.errors.ParseError {
        if own cached: bool = self.shape_checked.get(ty) {
            return cached;
        }
        if (_is_media_class(ty)) {
            own _ = self.shape_checked.set(ty, false);
            return false;
        }
        own shape_opt = ty.associated_type(self.from_llm_output_iface, "Shape");
        match (shape_opt) {
            null => {
                own _ = self.shape_checked.set(ty, false);
                false
            },
            own shape: reflect.Type => {
                own _ = self.shape_checked.set(ty, true);
                if (self.shapes.length() >= _max_reach_types()) {
                    throw baml.errors.ParseError {
                        message: `schema-aligned parsing cannot model this type: the \`sap.FromLlmOutput\` shapes reached from \`${ty.to_string()}\` reach more than ${_max_reach_types()} types`,
                    };
                }
                own _ = self.shapes.set(ty, shape);
                own _ = self.def_is_shaped.set(ty, true);
                self.def_order.push(ty);
                self.visit(shape);
                true
            },
        }
    }

    function visit(self, ty: reflect.Type) -> void throws baml.errors.ParseError {
        match (ty.kind()) {
            own gc: reflect.GenericClass => {
                own expected = gc.type_param_count();
                own arg_word = if (expected == 1) {
                    "argument"
                } else {
                    "arguments"
                };
                throw baml.errors.ParseError {
                    message: `schema-aligned parsing cannot model this type: class \`${gc.declaration_name()}\` takes ${expected} type ${arg_word}, but is given 0`,
                };
            },
            own cls: reflect.Class => {
                self.visit_class(cls);
            },
            own en: reflect.Enum => {
                if (self.visit_shaped(ty)) {
                    return;
                }
                self.visit_enum(en);
            },
            own ev: reflect.EnumVariant => {
                self.visit_enum(ev.enum_type());
            },
            own ta: reflect.TypeAlias => {
                if (self._has_seen_alias(ta)) {
                    return;
                }
                own target = ta.target();
                self.seen_aliases.push(ta);
                self.alias_targets.push(target);
                self.visit(target);
            },
            own arr: reflect.Array => {
                self.visit(arr.element_type());
            },
            own tup: reflect.Tuple => {
                for (own elem in tup.element_types()) {
                    self.visit(elem);
                }
            },
            own m: reflect.Map => {
                self.visit(m.key_type());
                self.visit(m.value_type());
            },
            own u: reflect.Union => {
                for (own mem in u.member_types()) {
                    self.visit(mem);
                }
            },
            own p: reflect.Primitive => {
                match (p.kind()) {
                    reflect.primitive.Kind.Unknown => {
                        throw baml.errors.ParseError {
                            message: "schema-aligned parsing cannot model this type: Non-parsable type: unknown",
                        };
                    },
                    _ => {},
                }
            },
            own _: reflect.Interface => {},
            own _: reflect.GenericInterface => {},
            own _: reflect.Literal => {},
            own _: reflect.Function => {},
        }
    }

    function visit_enum(self, en: reflect.Enum) -> void throws never {
        own ty = en.as_type();
        if (self.seen_enums.has(ty)) {
            return;
        }
        own _ = self.seen_enums.add(ty);
        own declared = en.values();
        own variants: _VariantInfo[] = [];
        for (own v in declared) {
            if (v.has_tag<Skip>()) {
                continue;
            }
            own aliases: string[] = [];
            if own a: Alias = v.tag<Alias>() {
                aliases.push(a.name);
            }
            if own r: baml.json.Rename = v.tag<baml.json.Rename>() {
                if (aliases.is_empty()) {
                    aliases.push(v.name);
                }
                aliases.push(r.key);
            }
            own desc = _rendered_variant_description(v);
            variants.push(_VariantInfo {
                name: v.name,
                aliases: aliases,
                description: desc,
            });
        }
        own _ = self.enums.set(ty, _EnumInfo {
            ty: ty,
            name: en.name(),
            variants: variants,
            declared_count: declared.length(),
        });
    }

    function visit_class(self, cls: reflect.Class) -> void throws baml.errors.ParseError {
        own ty = cls.as_type();
        if (self.visit_shaped(ty)) {
            return;
        }
        if (self.seen_classes.has(ty)) {
            return;
        }
        for (own anc in self.ancestry) {
            if (anc.same_declaration(cls) && _args_expand_non_regularly(anc, cls)) {
                throw baml.errors.ParseError {
                    message: `schema-aligned parsing cannot model this type: non-regular recursive generic class \`${cls.declaration_name()}\` expands from \`${anc.name()}\` to \`${cls.name()}\``,
                };
            }
        }
        if (self.seen_classes.length() >= _max_reach_types()) {
            throw baml.errors.ParseError {
                message: `schema-aligned parsing cannot model this type: generic class \`${cls.declaration_name()}\` reached more than ${_max_reach_types()} instantiations`,
            };
        }

        own builtin_media = _builtin_media_kind(ty);
        if (builtin_media != null) {
            own _ = self.seen_classes.add(ty);
            own _ = self.classes.set(ty, _ClassInfo {
                ty: ty,
                name: cls.name(),
                fields: [],
                skipped_fields: [],
                stream_done: false,
                runtime_owned: false,
                media: builtin_media,
                unfillable_field: null,
            });
            return;
        }
        if (ty.implements(reflect.Type.of<baml.media.Media>())) {
            throw baml.errors.ParseError {
                message: "schema-aligned parsing cannot model this type: Unknown media kind",
            };
        }

        if (_is_runtime_owned_class(cls)) {
            own _ = self.seen_classes.add(ty);
            own _ = self.classes.set(ty, _ClassInfo {
                ty: ty,
                name: cls.name(),
                fields: [],
                skipped_fields: [],
                stream_done: false,
                runtime_owned: true,
                media: null,
                unfillable_field: null,
            });
            self.def_order.push(ty);
            return;
        }

        own _ = self.seen_classes.add(ty);
        own declared_fields = cls.fields();
        own fields: _FieldInfo[] = [];
        own skipped_fields: _SkippedFieldInfo[] = [];
        own unfillable_field: string? = null;
        for (own f in declared_fields) {
            if (f.has_tag<Skip>()) {
                skipped_fields.push(_SkippedFieldInfo {
                    name: f.name,
                    ty: f.type,
                });
                if (unfillable_field == null && !_has_empty_value(f.type, [], [])) {
                    unfillable_field = f.name;
                }
            } else {
                own aliases: string[] = [];
                if own a: Alias = f.tag<Alias>() {
                    aliases.push(a.name);
                }
                if own r: baml.json.Rename = f.tag<baml.json.Rename>() {
                    if (aliases.is_empty()) {
                        aliases.push(f.name);
                    }
                    aliases.push(r.key);
                }
                fields.push(_FieldInfo {
                    name: f.name,
                    ty: f.type,
                    aliases: aliases,
                    stream_done: f.has_tag<root.stream.Done>(),
                    must_exist: f.has_tag<root.stream.MustExist>(),
                });
            }
        }
        own info = _ClassInfo {
            ty: ty,
            name: cls.name(),
            fields: fields,
            skipped_fields: skipped_fields,
            stream_done: cls.has_tag<root.stream.Done>(),
            runtime_owned: false,
            media: null,
            unfillable_field: unfillable_field,
        };
        own _ = self.classes.set(ty, info);
        self.def_order.push(ty);

        self.ancestry.push(cls);
        for (own f in fields) {
            self.visit(f.ty);
        }
        own _ = self.ancestry.pop();
    }
}

function _rendered_variant_description(v: reflect.enum.Value) -> string? throws never {
    own parts: string[] = [];
    if own d: Description = v.tag<Description>() {
        own trimmed = d.text.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if own doc: string = v.docstring() {
        own trimmed = doc.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if (parts.is_empty()) {
        return null;
    }
    parts.join(" ")
}

function _shape_reaches(
    shapes: map<reflect.Type, reflect.Type>,
    ty: reflect.Type,
    target_shaped: reflect.Type,
    seen_shaped: set<reflect.Type>,
    seen_aliases: reflect.TypeAlias[],
) -> bool throws never {
    match (ty.kind()) {
        own _: reflect.Class => {
            if (ty == target_shaped) {
                return true;
            }
            if own inner_shape: reflect.Type = shapes.get(ty) {
                if (seen_shaped.add(ty)) {
                    return _shape_reaches(
                        shapes,
                        inner_shape,
                        target_shaped,
                        seen_shaped,
                        seen_aliases,
                    );
                }
            }
            false
        },
        own _: reflect.Enum => {
            if (ty == target_shaped) {
                return true;
            }
            if own inner_shape: reflect.Type = shapes.get(ty) {
                if (seen_shaped.add(ty)) {
                    return _shape_reaches(
                        shapes,
                        inner_shape,
                        target_shaped,
                        seen_shaped,
                        seen_aliases,
                    );
                }
            }
            false
        },
        own ta: reflect.TypeAlias => {
            for (own s in seen_aliases) {
                if (s.same_declaration(ta)) {
                    return false;
                }
            }
            seen_aliases.push(ta);
            own res = _shape_reaches(
                shapes,
                ta.target(),
                target_shaped,
                seen_shaped,
                seen_aliases,
            );
            own _ = seen_aliases.pop();
            res
        },
        own a: reflect.Array => _shape_reaches(
            shapes,
            a.element_type(),
            target_shaped,
            seen_shaped,
            seen_aliases,
        ),
        own m: reflect.Map => {
            _shape_reaches(
                shapes,
                m.key_type(),
                target_shaped,
                seen_shaped,
                seen_aliases,
            ) || _shape_reaches(
                shapes,
                m.value_type(),
                target_shaped,
                seen_shaped,
                seen_aliases,
            )
        },
        own u: reflect.Union => {
            for (own mem in u.member_types()) {
                if (_shape_reaches(shapes, mem, target_shaped, seen_shaped, seen_aliases)) {
                    return true;
                }
            }
            false
        },
        _ => false,
    }
}

function _reject_self_holding_shapes(shapes: map<reflect.Type, reflect.Type>) -> void
    throws baml.errors.ParseError
{
    for (own (ty, shape) in shapes.entries()) {
        own seen_shaped: set<reflect.Type> = set.new();
        own seen_aliases: reflect.TypeAlias[] = [];
        if (_shape_reaches(shapes, shape, ty, seen_shaped, seen_aliases)) {
            throw baml.errors.ParseError {
                message: `schema-aligned parsing cannot model this type: The sap.FromLlmOutput shape of '${ty.to_string()}' holds '${ty.to_string()}' itself`,
            };
        }
    }
}

function _build_model(target: reflect.Type) -> _ParseModel throws baml.errors.ParseError {
    own iface = reflect.Type.of<FromLlmOutput<Shape = unknown>>();
    own builder = _ModelBuilder {
        from_llm_output_iface: iface,
        shapes: {},
        shape_checked: {},
        classes: {},
        enums: {},
        seen_classes: set.new(),
        seen_enums: set.new(),
        seen_aliases: [],
        ancestry: [],
        def_order: [],
        def_is_shaped: {},
        alias_targets: [],
    };
    builder.visit(target);
    _reject_self_holding_shapes(builder.shapes);

    own def_count = builder.def_order.length();
    own alias_count = builder.seen_aliases.length();

    own def_inhabited: map<reflect.Type, bool> = {};
    for (own d in builder.def_order) {
        own _ = def_inhabited.set(d, true);
    }
    own alias_inhabited: bool[] = baml.Array.filled(alias_count, true);

    own changed = true;
    while (changed) {
        changed = false;
        own i = 0;
        while (i < def_count) {
            own d = builder.def_order[i];
            if (def_inhabited.get(d) == true) {
                own ok = if own shape: reflect.Type = builder.shapes.get(d) {
                    _ty_inhabited(shape, builder, def_inhabited, alias_inhabited)
                } else if own info: _ClassInfo = builder.classes.get(d) {
                    if (info.runtime_owned) {
                        true
                    } else {
                        own all_ok = true;
                        for (own f in info.fields) {
                            if (!_ty_inhabited(f.ty, builder, def_inhabited, alias_inhabited)) {
                                all_ok = false;
                                break;
                            }
                        }
                        all_ok
                    }
                } else {
                    true
                };
                if (!ok) {
                    own _ = def_inhabited.set(d, false);
                    changed = true;
                }
            }
            i += 1;
        }
        own j = 0;
        while (j < alias_count) {
            if (alias_inhabited[j]) {
                if (
                    !_ty_inhabited(
                        builder.alias_targets[j],
                        builder,
                        def_inhabited,
                        alias_inhabited,
                    )
                ) {
                    alias_inhabited[j] = false;
                    changed = true;
                }
            }
            j += 1;
        }
    }

    own def_status: map<reflect.Type, _JsonStatus> = {};
    for (own d in builder.def_order) {
        own st = if (def_inhabited.get(d) == true) {
            _JsonStatus.Json
        } else {
            _JsonStatus.Empty
        };
        own _ = def_status.set(d, st);
    }
    own alias_status: _JsonStatus[] = [];
    own j = 0;
    while (j < alias_count) {
        alias_status.push(if (alias_inhabited[j]) {
            _JsonStatus.Json
        } else {
            _JsonStatus.Empty
        });
        j += 1;
    }

    // 2. Alternate greatest fixpoint of Json and least fixpoint of finite JSON value.
    own outer_changed = true;
    while (outer_changed) {
        outer_changed = false;
        own inner_changed = true;
        while (inner_changed) {
            inner_changed = false;
            own i = 0;
            while (i < def_count) {
                own d = builder.def_order[i];
                if (_status_is_json(def_status.get(d))) {
                    own body_st = _def_body_status(d, builder, def_status, alias_status);
                    if (_status_is_no_json(body_st)) {
                        own _ = def_status.set(d, _JsonStatus.NoJson);
                        inner_changed = true;
                    }
                }
                i += 1;
            }
            own k = 0;
            while (k < alias_count) {
                if (_status_is_json(alias_status[k])) {
                    own body_st =
                        _ty_status(builder.alias_targets[k], builder, def_status, alias_status);
                    if (_status_is_no_json(body_st)) {
                        alias_status[k] = _JsonStatus.NoJson;
                        inner_changed = true;
                    }
                }
                k += 1;
            }
        }

        own def_finite: map<reflect.Type, bool> = {};
        for (own d in builder.def_order) {
            own _ = def_finite.set(d, false);
        }
        own alias_finite: bool[] = baml.Array.filled(alias_count, false);
        own fin_changed = true;
        while (fin_changed) {
            fin_changed = false;
            own i = 0;
            while (i < def_count) {
                own d = builder.def_order[i];
                if (_status_is_json(def_status.get(d)) && def_finite.get(d) != true) {
                    if (
                        _def_body_finite(
                            d,
                            builder,
                            def_status,
                            alias_status,
                            def_finite,
                            alias_finite,
                        )
                    ) {
                        own _ = def_finite.set(d, true);
                        fin_changed = true;
                    }
                }
                i += 1;
            }
            own k = 0;
            while (k < alias_count) {
                if (_status_is_json(alias_status[k]) && !alias_finite[k]) {
                    if (
                        _ty_finite(
                            builder.alias_targets[k],
                            builder,
                            def_status,
                            alias_status,
                            def_finite,
                            alias_finite,
                        )
                    ) {
                        alias_finite[k] = true;
                        fin_changed = true;
                    }
                }
                k += 1;
            }
        }

        // Any Json definition without a finite value has only cyclic values -> NoJson.
        own i = 0;
        while (i < def_count) {
            own d = builder.def_order[i];
            if (_status_is_json(def_status.get(d)) && def_finite.get(d) != true) {
                own _ = def_status.set(d, _JsonStatus.NoJson);
                outer_changed = true;
            }
            i += 1;
        }
        own k = 0;
        while (k < alias_count) {
            if (_status_is_json(alias_status[k]) && !alias_finite[k]) {
                alias_status[k] = _JsonStatus.NoJson;
                outer_changed = true;
            }
            k += 1;
        }
    }

    own model = _ParseModel {
        target: target,
        has_shapes: builder.shapes.length() > 0,
        shapes: builder.shapes,
        classes: builder.classes,
        enums: builder.enums,
        def_status: def_status,
        alias_decls: builder.seen_aliases,
        alias_status: alias_status,
        from_llm_output_iface: iface,
    };

    own root_status = _model_status(model, target);
    match (root_status) {
        _JsonStatus.Json => {},
        _JsonStatus.NoJson => {
            throw baml.errors.ParseError {
                message: `schema-aligned parsing cannot model this type: no value of \`${target.to_string()}\` has a JSON form`,
            };
        },
        _JsonStatus.Empty => {
            throw baml.errors.ParseError {
                message: `schema-aligned parsing cannot model this type: \`${target.to_string()}\` has no values`,
            };
        },
    };

    model
}

function _status_is_json(s: _JsonStatus?) -> bool throws never {
    match (s) {
        _JsonStatus.Json => true,
        _ => false,
    }
}

function _status_is_no_json(s: _JsonStatus?) -> bool throws never {
    match (s) {
        _JsonStatus.NoJson => true,
        _ => false,
    }
}

function _enum_status(en: reflect.Enum, enums: map<reflect.Type, _EnumInfo>) -> _JsonStatus
    throws never
{
    if own info: _EnumInfo = enums.get(en.as_type()) {
        if (info.declared_count == 0) {
            return _JsonStatus.Empty;
        }
        if (info.variants.is_empty()) {
            return _JsonStatus.NoJson;
        }
    }
    _JsonStatus.Json
}

function _enum_variant_status(ev: reflect.EnumVariant) -> _JsonStatus throws never {
    if (ev.value().has_tag<Skip>()) {
        return _JsonStatus.NoJson;
    }
    _JsonStatus.Json
}

function _ty_inhabited(
    ty: reflect.Type,
    builder: _ModelBuilder,
    def_inhabited: map<reflect.Type, bool>,
    alias_inhabited: bool[],
) -> bool throws never {
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Never => false,
                _ => true,
            }
        },
        own _: reflect.Literal => true,
        own _: reflect.Array => true,
        own _: reflect.Map => true,
        own _: reflect.Function => true,
        own _: reflect.Interface => false,
        own _: reflect.GenericInterface => false,
        own _: reflect.GenericClass => false,
        own tup: reflect.Tuple => {
            for (own elem in tup.element_types()) {
                if (!_ty_inhabited(elem, builder, def_inhabited, alias_inhabited)) {
                    return false;
                }
            }
            true
        },
        own u: reflect.Union => {
            for (own mem in u.member_types()) {
                if (_ty_inhabited(mem, builder, def_inhabited, alias_inhabited)) {
                    return true;
                }
            }
            false
        },
        own en: reflect.Enum => {
            if (builder.shapes.has(ty)) {
                return def_inhabited.get(ty) ?? true;
            }
            match (_enum_status(en, builder.enums)) {
                _JsonStatus.Empty => false,
                _ => true,
            }
        },
        own _: reflect.EnumVariant => true,
        own _: reflect.Class => {
            if (_builtin_media_kind(ty) != null) {
                return true;
            }
            def_inhabited.get(ty) ?? true
        },
        own ta: reflect.TypeAlias => {
            if own idx: int = builder._find_alias_index(ta) {
                return alias_inhabited[idx];
            }
            true
        },
    }
}

function _ty_status(
    ty: reflect.Type,
    builder: _ModelBuilder,
    def_status: map<reflect.Type, _JsonStatus>,
    alias_status: _JsonStatus[],
) -> _JsonStatus throws never {
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => _JsonStatus.Json,
                reflect.primitive.Kind.Never => _JsonStatus.Empty,
                _ => _JsonStatus.NoJson,
            }
        },
        own _: reflect.Literal => _JsonStatus.Json,
        own _: reflect.Function => _JsonStatus.NoJson,
        own _: reflect.Interface => _JsonStatus.Empty,
        own _: reflect.GenericInterface => _JsonStatus.Empty,
        own _: reflect.GenericClass => _JsonStatus.NoJson,
        own a: reflect.Array => {
            match (_ty_status(a.element_type(), builder, def_status, alias_status)) {
                _JsonStatus.NoJson => _JsonStatus.NoJson,
                _ => _JsonStatus.Json,
            }
        },
        own m: reflect.Map => {
            match (_ty_status(m.value_type(), builder, def_status, alias_status)) {
                _JsonStatus.NoJson => _JsonStatus.NoJson,
                _ => _JsonStatus.Json,
            }
        },
        own tup: reflect.Tuple => {
            own has_no_json = false;
            for (own elem in tup.element_types()) {
                match (_ty_status(elem, builder, def_status, alias_status)) {
                    _JsonStatus.Empty => {
                        return _JsonStatus.Empty;
                    },
                    _JsonStatus.NoJson => {
                        has_no_json = true;
                    },
                    _JsonStatus.Json => {},
                }
            }
            if (has_no_json) {
                _JsonStatus.NoJson
            } else {
                _JsonStatus.Json
            }
        },
        own u: reflect.Union => {
            own all_empty = true;
            for (own mem in u.member_types()) {
                match (_ty_status(mem, builder, def_status, alias_status)) {
                    _JsonStatus.Json => {
                        return _JsonStatus.Json;
                    },
                    _JsonStatus.NoJson => {
                        all_empty = false;
                    },
                    _JsonStatus.Empty => {},
                }
            }
            if (all_empty) {
                _JsonStatus.Empty
            } else {
                _JsonStatus.NoJson
            }
        },
        own en: reflect.Enum => {
            if (builder.shapes.has(ty)) {
                return def_status.get(ty) ?? _JsonStatus.Json;
            }
            _enum_status(en, builder.enums)
        },
        own ev: reflect.EnumVariant => _enum_variant_status(ev),
        own _: reflect.Class => {
            if (_builtin_media_kind(ty) != null) {
                return _JsonStatus.Json;
            }
            def_status.get(ty) ?? _JsonStatus.Json
        },
        own ta: reflect.TypeAlias => {
            if own idx: int = builder._find_alias_index(ta) {
                return alias_status[idx];
            }
            _JsonStatus.Json
        },
    }
}

function _def_body_status(
    d: reflect.Type,
    builder: _ModelBuilder,
    def_status: map<reflect.Type, _JsonStatus>,
    alias_status: _JsonStatus[],
) -> _JsonStatus throws never {
    if own shape: reflect.Type = builder.shapes.get(d) {
        return _ty_status(shape, builder, def_status, alias_status);
    }
    if own info: _ClassInfo = builder.classes.get(d) {
        if (info.runtime_owned || info.unfillable_field != null) {
            return _JsonStatus.NoJson;
        }
        for (own f in info.fields) {
            if (!_status_is_json(_ty_status(f.ty, builder, def_status, alias_status))) {
                return _JsonStatus.NoJson;
            }
        }
        return _JsonStatus.Json;
    }
    _JsonStatus.Json
}

function _ty_finite(
    ty: reflect.Type,
    builder: _ModelBuilder,
    def_status: map<reflect.Type, _JsonStatus>,
    alias_status: _JsonStatus[],
    def_finite: map<reflect.Type, bool>,
    alias_finite: bool[],
) -> bool throws never {
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => true,
                _ => false,
            }
        },
        own _: reflect.Literal => true,
        own _: reflect.Array => true,
        own _: reflect.Map => true,
        own tup: reflect.Tuple => {
            for (own elem in tup.element_types()) {
                if (
                    !_ty_finite(
                        elem,
                        builder,
                        def_status,
                        alias_status,
                        def_finite,
                        alias_finite,
                    )
                ) {
                    return false;
                }
            }
            true
        },
        own u: reflect.Union => {
            for (own mem in u.member_types()) {
                if (
                    _status_is_json(_ty_status(mem, builder, def_status, alias_status))
                        && _ty_finite(
                            mem,
                            builder,
                            def_status,
                            alias_status,
                            def_finite,
                            alias_finite,
                        )
                ) {
                    return true;
                }
            }
            false
        },
        own en: reflect.Enum => {
            if (builder.shapes.has(ty)) {
                return def_finite.get(ty) ?? true;
            }
            _status_is_json(_enum_status(en, builder.enums))
        },
        own ev: reflect.EnumVariant => _status_is_json(_enum_variant_status(ev)),
        own _: reflect.Class => {
            if (_builtin_media_kind(ty) != null) {
                return true;
            }
            def_finite.get(ty) ?? true
        },
        own ta: reflect.TypeAlias => {
            if own idx: int = builder._find_alias_index(ta) {
                return alias_finite[idx];
            }
            true
        },
        _ => false,
    }
}

function _def_body_finite(
    d: reflect.Type,
    builder: _ModelBuilder,
    def_status: map<reflect.Type, _JsonStatus>,
    alias_status: _JsonStatus[],
    def_finite: map<reflect.Type, bool>,
    alias_finite: bool[],
) -> bool throws never {
    if own shape: reflect.Type = builder.shapes.get(d) {
        return _ty_finite(
            shape,
            builder,
            def_status,
            alias_status,
            def_finite,
            alias_finite,
        );
    }
    if own info: _ClassInfo = builder.classes.get(d) {
        if (info.runtime_owned || info.unfillable_field != null) {
            return false;
        }
        for (own f in info.fields) {
            if (
                !_ty_finite(
                    f.ty,
                    builder,
                    def_status,
                    alias_status,
                    def_finite,
                    alias_finite,
                )
            ) {
                return false;
            }
        }
        return true;
    }
    true
}

function _model_status(model: _ParseModel, ty: reflect.Type) -> _JsonStatus throws never {
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.Null => _JsonStatus.Json,
                reflect.primitive.Kind.Never => _JsonStatus.Empty,
                _ => _JsonStatus.NoJson,
            }
        },
        own _: reflect.Literal => _JsonStatus.Json,
        own _: reflect.Function => _JsonStatus.NoJson,
        own _: reflect.Interface => _JsonStatus.Empty,
        own _: reflect.GenericInterface => _JsonStatus.Empty,
        own _: reflect.GenericClass => _JsonStatus.NoJson,
        own a: reflect.Array => {
            match (_model_status(model, a.element_type())) {
                _JsonStatus.NoJson => _JsonStatus.NoJson,
                _ => _JsonStatus.Json,
            }
        },
        own m: reflect.Map => {
            match (_model_status(model, m.value_type())) {
                _JsonStatus.NoJson => _JsonStatus.NoJson,
                _ => _JsonStatus.Json,
            }
        },
        own tup: reflect.Tuple => {
            own has_no_json = false;
            for (own elem in tup.element_types()) {
                match (_model_status(model, elem)) {
                    _JsonStatus.Empty => {
                        return _JsonStatus.Empty;
                    },
                    _JsonStatus.NoJson => {
                        has_no_json = true;
                    },
                    _JsonStatus.Json => {},
                }
            }
            if (has_no_json) {
                _JsonStatus.NoJson
            } else {
                _JsonStatus.Json
            }
        },
        own u: reflect.Union => {
            own all_empty = true;
            for (own mem in u.member_types()) {
                match (_model_status(model, mem)) {
                    _JsonStatus.Json => {
                        return _JsonStatus.Json;
                    },
                    _JsonStatus.NoJson => {
                        all_empty = false;
                    },
                    _JsonStatus.Empty => {},
                }
            }
            if (all_empty) {
                _JsonStatus.Empty
            } else {
                _JsonStatus.NoJson
            }
        },
        own en: reflect.Enum => {
            if (model.shapes.has(ty)) {
                return model.def_status.get(ty) ?? _JsonStatus.Json;
            }
            _enum_status(en, model.enums)
        },
        own ev: reflect.EnumVariant => _enum_variant_status(ev),
        own _: reflect.Class => {
            if (_builtin_media_kind(ty) != null) {
                return _JsonStatus.Json;
            }
            model.def_status.get(ty) ?? _JsonStatus.Json
        },
        own ta: reflect.TypeAlias => {
            own i = 0;
            while (i < model.alias_decls.length()) {
                if (model.alias_decls[i].same_declaration(ta)) {
                    return model.alias_status[i];
                }
                i += 1;
            }
            _JsonStatus.Json
        },
    }
}

function _has_empty_value(
    ty: reflect.Type,
    within_classes: reflect.Class[],
    within_aliases: reflect.TypeAlias[],
) -> bool throws never {
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null
                | reflect.primitive.Kind.Unknown
                | reflect.primitive.Kind.Int
                | reflect.primitive.Kind.Bigint
                | reflect.primitive.Kind.Float
                | reflect.primitive.Kind.Bool
                | reflect.primitive.Kind.String
                | reflect.primitive.Kind.Uint8Array => true,
                _ => false,
            }
        },
        own _: reflect.Literal => true,
        own _: reflect.Array => true,
        own _: reflect.Map => true,
        own tup: reflect.Tuple => {
            for (own elem in tup.element_types()) {
                if (!_has_empty_value(elem, within_classes, within_aliases)) {
                    return false;
                }
            }
            true
        },
        own en: reflect.Enum => {
            for (own v in en.values()) {
                if (!v.has_tag<Skip>()) {
                    return true;
                }
            }
            false
        },
        own _: reflect.EnumVariant => true,
        own u: reflect.Union => {
            own members = u.member_types();
            for (own mem in members) {
                if (_is_null_type(mem)) {
                    return true;
                }
            }
            for (own mem in members) {
                if (_has_empty_value(mem, within_classes, within_aliases)) {
                    return true;
                }
            }
            false
        },
        own cls: reflect.Class => {
            for (own seen in within_classes) {
                if (seen.same_declaration(cls)) {
                    return false;
                }
            }
            if (_is_media_class(ty) || _is_runtime_owned_class(cls)) {
                return false;
            }
            within_classes.push(cls);
            own ok = true;
            for (own f in cls.fields()) {
                if (!_has_empty_value(f.type, within_classes, within_aliases)) {
                    ok = false;
                    break;
                }
            }
            own _ = within_classes.pop();
            ok
        },
        own ta: reflect.TypeAlias => {
            for (own seen in within_aliases) {
                if (seen.same_declaration(ta)) {
                    return false;
                }
            }
            within_aliases.push(ta);
            own ok = _has_empty_value(ta.target(), within_classes, within_aliases);
            own _ = within_aliases.pop();
            ok
        },
        _ => false,
    }
}

/// (internal) Wrapper distinguishing "present default `null`" from "no default".
class _DefaultBox {
    value: unknown,
}

function _make_empty_array(elem_ty: reflect.Type) -> unknown throws never {
    type E = elem_ty;
    own out: E[] = [];
    out
}

function _make_empty_map(key_ty: reflect.Type, val_ty: reflect.Type) -> unknown throws never {
    type K = key_ty;
    type V = val_ty;
    own out: map<K, V> = {};
    out
}

function _empty_value(
    ty: reflect.Type,
    within_classes: reflect.Class[],
    within_aliases: reflect.TypeAlias[],
) -> _DefaultBox? throws never {
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null | reflect.primitive.Kind.Unknown =>
                    _DefaultBox { value: null },
                reflect.primitive.Kind.Int => _DefaultBox { value: 0 },
                reflect.primitive.Kind.Bigint => _DefaultBox { value: 0n },
                reflect.primitive.Kind.Float => _DefaultBox { value: 0.0 },
                reflect.primitive.Kind.Bool => _DefaultBox { value: false },
                reflect.primitive.Kind.String => _DefaultBox { value: "" },
                reflect.primitive.Kind.Uint8Array => _DefaultBox { value: b"" },
                _ => null,
            }
        },
        own lit: reflect.Literal => _DefaultBox { value: lit.value() },
        own a: reflect.Array => _DefaultBox {
            value: _make_empty_array(a.element_type()),
        },
        own m: reflect.Map => _DefaultBox {
            value: _make_empty_map(m.key_type(), m.value_type()),
        },
        own tup: reflect.Tuple => {
            own items: unknown[] = [];
            for (own elem in tup.element_types()) {
                match (_empty_value(elem, within_classes, within_aliases)) {
                    null => {
                        return null;
                    },
                    own b: _DefaultBox => {
                        items.push(b.value);
                    },
                }
            }
            type T = ty;
            own built: unknown = reflect.Tuple.instantiate<T>(items) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            _DefaultBox { value: built }
        },
        own en: reflect.Enum => {
            type E = ty;
            for (own v in en.values()) {
                if (!v.has_tag<Skip>()) {
                    own built: unknown = reflect.Enum.value_of<E>(v.name) catch (_) {
                        reflect.errors.InvalidArgument => {
                            return null;
                        },
                    };
                    return _DefaultBox { value: built };
                }
            }
            null
        },
        own ev: reflect.EnumVariant => _DefaultBox {
            value: ev.variant_value(),
        },
        own u: reflect.Union => {
            own members = u.member_types();
            for (own mem in members) {
                if (_is_null_type(mem)) {
                    return _DefaultBox { value: null };
                }
            }
            for (own mem in members) {
                if own b: _DefaultBox = _empty_value(mem, within_classes, within_aliases) {
                    return b;
                }
            }
            null
        },
        own cls: reflect.Class => {
            for (own seen in within_classes) {
                if (seen.same_declaration(cls)) {
                    return null;
                }
            }
            if (_is_media_class(ty) || _is_runtime_owned_class(cls)) {
                return null;
            }
            within_classes.push(cls);
            own field_map: map<string, unknown> = {};
            for (own f in cls.fields()) {
                match (_empty_value(f.type, within_classes, within_aliases)) {
                    null => {
                        own _ = within_classes.pop();
                        return null;
                    },
                    own b: _DefaultBox => {
                        own _ = field_map.set(f.name, b.value);
                    },
                }
            }
            own _ = within_classes.pop();
            type C = ty;
            own inst: unknown = reflect.Class.instantiate<C>(field_map) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            _DefaultBox { value: inst }
        },
        own ta: reflect.TypeAlias => {
            for (own seen in within_aliases) {
                if (seen.same_declaration(ta)) {
                    return null;
                }
            }
            within_aliases.push(ta);
            own res = _empty_value(ta.target(), within_classes, within_aliases);
            own _ = within_aliases.pop();
            res
        },
        _ => null,
    }
}

function _is_null_type(ty: reflect.Type) -> bool throws never {
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null => true,
                _ => false,
            }
        },
        _ => false,
    }
}

function _is_optional_type(ty: reflect.Type, active_aliases: reflect.TypeAlias[]) -> bool
    throws never
{
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null => true,
                _ => false,
            }
        },
        own u: reflect.Union => {
            for (own mem in u.member_types()) {
                if (_is_optional_type(mem, active_aliases)) {
                    return true;
                }
            }
            false
        },
        own ta: reflect.TypeAlias => {
            for (own seen in active_aliases) {
                if (seen.same_declaration(ta)) {
                    return false;
                }
            }
            active_aliases.push(ta);
            own res = _is_optional_type(ta.target(), active_aliases);
            own _ = active_aliases.pop();
            res
        },
        _ => false,
    }
}

function _partial_default(
    model: _ParseModel,
    ty: reflect.Type,
    within_classes: set<reflect.Type>,
    within_aliases: reflect.TypeAlias[],
) -> _DefaultBox? throws never {
    if (!_status_is_json(_model_status(model, ty))) {
        return null;
    }
    if (model.shapes.has(ty)) {
        return null;
    }
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null => _DefaultBox { value: null },
                reflect.primitive.Kind.String => _DefaultBox { value: "" },
                _ => null,
            }
        },
        own lit: reflect.Literal => _DefaultBox { value: lit.value() },
        own a: reflect.Array => _DefaultBox {
            value: _make_empty_array(a.element_type()),
        },
        own m: reflect.Map => _DefaultBox {
            value: _make_empty_map(m.key_type(), m.value_type()),
        },
        own en: reflect.Enum => {
            if own info: _EnumInfo = model.enums.get(ty) {
                if (info.variants.length() == 1) {
                    type E = ty;
                    own built: unknown = reflect.Enum.value_of<E>(info.variants[0].name) catch (_) {
                        reflect.errors.InvalidArgument => {
                            return null;
                        },
                    };
                    return _DefaultBox { value: built };
                }
            }
            null
        },
        own ev: reflect.EnumVariant => _DefaultBox {
            value: ev.variant_value(),
        },
        own u: reflect.Union => {
            for (own mem in u.member_types()) {
                if (_is_optional_type(mem, [])) {
                    return _DefaultBox { value: null };
                }
            }
            null
        },
        own tup: reflect.Tuple => {
            own items: unknown[] = [];
            for (own elem in tup.element_types()) {
                match (_partial_default(model, elem, within_classes, within_aliases)) {
                    null => {
                        return null;
                    },
                    own b: _DefaultBox => {
                        items.push(b.value);
                    },
                }
            }
            type T = ty;
            own built: unknown = reflect.Tuple.instantiate<T>(items) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            _DefaultBox { value: built }
        },
        own _: reflect.Class => {
            if (within_classes.has(ty)) {
                return null;
            }
            own info: _ClassInfo = model.classes.get(ty) else {
                return null;
            };
            if (info.runtime_owned || info.media != null) {
                return null;
            }
            own _ = within_classes.add(ty);
            own field_map: map<string, unknown> = {};
            for (own f in info.fields) {
                if (f.must_exist) {
                    own _ = within_classes.remove(ty);
                    return null;
                }
                match (_partial_default(model, f.ty, within_classes, within_aliases)) {
                    null => {
                        own _ = within_classes.remove(ty);
                        return null;
                    },
                    own b: _DefaultBox => {
                        own _ = field_map.set(f.name, b.value);
                    },
                }
            }
            for (own sf in info.skipped_fields) {
                match (_empty_value(sf.ty, [], [])) {
                    null => {
                        own _ = within_classes.remove(ty);
                        return null;
                    },
                    own b: _DefaultBox => {
                        own _ = field_map.set(sf.name, b.value);
                    },
                }
            }
            own _ = within_classes.remove(ty);
            type C = ty;
            own inst: unknown = reflect.Class.instantiate<C>(field_map) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            _DefaultBox { value: inst }
        },
        own ta: reflect.TypeAlias => {
            for (own seen in within_aliases) {
                if (seen.same_declaration(ta)) {
                    return null;
                }
            }
            within_aliases.push(ta);
            own res = _partial_default(model, ta.target(), within_classes, within_aliases);
            own _ = within_aliases.pop();
            res
        },
        _ => null,
    }
}

function _missing_default(
    model: _ParseModel,
    ty: reflect.Type,
    within_aliases: reflect.TypeAlias[],
) -> _DefaultBox? throws never {
    if (!_status_is_json(_model_status(model, ty))) {
        return null;
    }
    if (model.shapes.has(ty)) {
        return null;
    }
    match (ty.kind()) {
        own p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null => _DefaultBox { value: null },
                _ => null,
            }
        },
        own a: reflect.Array => _DefaultBox {
            value: _make_empty_array(a.element_type()),
        },
        own m: reflect.Map => _DefaultBox {
            value: _make_empty_map(m.key_type(), m.value_type()),
        },
        own u: reflect.Union => {
            for (own mem in u.member_types()) {
                if (_is_optional_type(mem, [])) {
                    return _DefaultBox { value: null };
                }
            }
            null
        },
        own ta: reflect.TypeAlias => {
            for (own seen in within_aliases) {
                if (seen.same_declaration(ta)) {
                    return null;
                }
            }
            within_aliases.push(ta);
            own res = _missing_default(model, ta.target(), within_aliases);
            own _ = within_aliases.pop();
            res
        },
        _ => null,
    }
}
