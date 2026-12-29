//! Model construction, validation, JSON inhabitance analysis, and default value
//! derivation for pure-BAML Schema-Aligned Parsing.

/// (internal) JSON inhabitance status of a type (`baml_type::json_inhabit::JsonStatus`).
enum _JsonStatus {
    /// Some values have a JSON form.
    Json,
    /// The type has values, but none has a JSON form (e.g. `uint8array`, functions, cyclic classes).
    NoJson,
    /// The type has no values at all (e.g. `never`, interfaces, empty enums).
    Empty,
}

/// (internal) Recognised built-in media classes (`baml.media.*`).
enum _MediaKind {
    Image,
    Audio,
    Pdf,
    Video,
}

/// (internal) Precomputed metadata for one non-skipped field of a class.
class _FieldInfo {
    name: string,
    ty: reflect.Type,
    aliases: string[],
    stream_done: bool,
    must_exist: bool,
}

/// (internal) Precomputed metadata for one `@sap.Skip` field of a class.
class _SkippedFieldInfo {
    name: string,
    ty: reflect.Type,
}

/// (internal) Precomputed parse metadata for one concrete class instantiation.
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

/// (internal) Precomputed metadata for one non-skipped variant of an enum.
class _VariantInfo {
    name: string,
    aliases: string[],
    description: string?,
}

/// (internal) Precomputed parse metadata for an enum.
class _EnumInfo {
    ty: reflect.Type,
    name: string,
    /// Non-skipped variants (what SAP reads).
    variants: _VariantInfo[],
    /// Total declared variants (including `@sap.Skip`) to distinguish empty vs all-skipped.
    declared_count: int,
}

/// (internal) Precomputed model for parsing a target `reflect.Type`.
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

/// (internal) Maximum distinct shaped types or class instantiations one walk follows.
function _max_reach_types() -> int throws never {
    1024
}

/// (internal) Returns the built-in media kind of `ty`, or `null` if not one of the four media classes.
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

/// (internal) True iff `cls` is a runtime-owned class that SAP cannot instantiate.
function _is_runtime_owned_class(cls: reflect.Class) -> bool throws never {
    match (cls.class_kind()) {
        reflect.class.Kind.Rust => {
            return true;
        },
        reflect.class.Kind.Baml => {},
    };
    let ty = cls.as_type();
    if (ty == reflect.Type.of<reflect.Package>() || ty == reflect.Type.of<baml.host.Value>()) {
        return true;
    }
    let decl = cls.declaration_name();
    decl == "ai.Prompt"
}

/// (internal) Checks if `ty` implements `baml.media.Media` (built-in or user-defined).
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
    mut active_aliases: reflect.TypeAlias[],
) -> bool throws never {
    if (under_ctor && outer == inner) {
        return true;
    }
    match (outer.kind()) {
        let a: reflect.Array => _contains_under_ctor(
            a.element_type(),
            inner,
            true,
            mut active_aliases,
        ),
        let m: reflect.Map => {
            _contains_under_ctor(m.key_type(), inner, true, mut active_aliases)
                || _contains_under_ctor(m.value_type(), inner, true, mut active_aliases)
        },
        let t: reflect.Tuple => {
            for (let elem in t.element_types()) {
                if (_contains_under_ctor(elem, inner, true, mut active_aliases)) {
                    return true;
                }
            }
            false
        },
        let c: reflect.Class => {
            for (let arg in c.type_args()) {
                if (_contains_under_ctor(arg, inner, true, mut active_aliases)) {
                    return true;
                }
            }
            false
        },
        let iface: reflect.Interface => {
            for (let arg in iface.type_args()) {
                if (_contains_under_ctor(arg, inner, true, mut active_aliases)) {
                    return true;
                }
            }
            false
        },
        let u: reflect.Union => {
            for (let mem in u.member_types()) {
                if (_contains_under_ctor(mem, inner, under_ctor, mut active_aliases)) {
                    return true;
                }
            }
            false
        },
        let ta: reflect.TypeAlias => {
            for (let seen in active_aliases) {
                if (seen.same_declaration(ta)) {
                    return false;
                }
            }
            active_aliases.push(ta);
            let res = _contains_under_ctor(ta.target(), inner, under_ctor, mut active_aliases);
            let _ = active_aliases.pop();
            res
        },
        _ => false,
    }
}

/// (internal) True iff `cls` expands some type argument of `anc` under a non-union constructor.
function _args_expand_non_regularly(anc: reflect.Class, cls: reflect.Class) -> bool throws never {
    let anc_args = anc.type_args();
    let cls_args = cls.type_args();
    if (anc_args.is_empty() || cls_args.is_empty()) {
        return false;
    }
    for (let ca in cls_args) {
        for (let aa in anc_args) {
            let active: reflect.TypeAlias[] = [];
            if (_contains_under_ctor(ca, aa, false, mut active)) {
                return true;
            }
        }
    }
    false
}

/// (internal) Mutable state used while walking a target type to build a `_ParseModel`.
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
        for (let seen in self.seen_aliases) {
            if (seen.same_declaration(ta)) {
                return true;
            }
        }
        false
    }

    function _find_alias_index(self, ta: reflect.TypeAlias) -> int? throws never {
        let i = 0;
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
    function visit_shaped(mut self, ty: reflect.Type) -> bool throws baml.errors.ParseError {
        if let cached: bool = self.shape_checked.get(ty) {
            return cached;
        }
        if (_is_media_class(ty)) {
            let _ = self.shape_checked.set(ty, false);
            return false;
        }
        let shape_opt = ty.associated_type(self.from_llm_output_iface, "Shape");
        match (shape_opt) {
            null => {
                let _ = self.shape_checked.set(ty, false);
                false
            },
            let shape: reflect.Type => {
                let _ = self.shape_checked.set(ty, true);
                if (self.shapes.length() >= _max_reach_types()) {
                    throw baml.errors.ParseError {
                        message: `schema-aligned parsing cannot model this type: the \`sap.FromLlmOutput\` shapes reached from \`${ty.to_string()}\` reach more than ${_max_reach_types()} types`,
                    };
                }
                let _ = self.shapes.set(ty, shape);
                let _ = self.def_is_shaped.set(ty, true);
                self.def_order.push(ty);
                self.visit(shape);
                true
            },
        }
    }

    function visit(mut self, ty: reflect.Type) -> void throws baml.errors.ParseError {
        match (ty.kind()) {
            let gc: reflect.GenericClass => {
                let expected = gc.type_param_count();
                let arg_word = if (expected == 1) {
                    "argument"
                } else {
                    "arguments"
                };
                throw baml.errors.ParseError {
                    message: `schema-aligned parsing cannot model this type: class \`${gc.declaration_name()}\` takes ${expected} type ${arg_word}, but is given 0`,
                };
            },
            let cls: reflect.Class => {
                self.visit_class(cls);
            },
            let en: reflect.Enum => {
                if (self.visit_shaped(ty)) {
                    return;
                }
                self.visit_enum(en);
            },
            let ev: reflect.EnumVariant => {
                self.visit_enum(ev.enum_type());
            },
            let ta: reflect.TypeAlias => {
                if (self._has_seen_alias(ta)) {
                    return;
                }
                let target = ta.target();
                self.seen_aliases.push(ta);
                self.alias_targets.push(target);
                self.visit(target);
            },
            let arr: reflect.Array => {
                self.visit(arr.element_type());
            },
            let tup: reflect.Tuple => {
                for (let elem in tup.element_types()) {
                    self.visit(elem);
                }
            },
            let m: reflect.Map => {
                self.visit(m.key_type());
                self.visit(m.value_type());
            },
            let u: reflect.Union => {
                for (let mem in u.member_types()) {
                    self.visit(mem);
                }
            },
            let p: reflect.Primitive => {
                match (p.kind()) {
                    reflect.primitive.Kind.Unknown => {
                        throw baml.errors.ParseError {
                            message: "schema-aligned parsing cannot model this type: Non-parsable type: unknown",
                        };
                    },
                    _ => {},
                }
            },
            let _: reflect.Interface => {},
            let _: reflect.GenericInterface => {},
            let _: reflect.Literal => {},
            let _: reflect.Function => {},
        }
    }

    function visit_enum(mut self, en: reflect.Enum) -> void throws never {
        let ty = en.as_type();
        if (self.seen_enums.has(ty)) {
            return;
        }
        let _ = self.seen_enums.add(ty);
        let declared = en.values();
        let variants: _VariantInfo[] = [];
        for (let v in declared) {
            if (v.has_tag<Skip>()) {
                continue;
            }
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
            let desc = _rendered_variant_description(v);
            variants.push(_VariantInfo {
                name: v.name,
                aliases: aliases,
                description: desc,
            });
        }
        let _ = self.enums.set(ty, _EnumInfo {
            ty: ty,
            name: en.name(),
            variants: variants,
            declared_count: declared.length(),
        });
    }

    function visit_class(mut self, cls: reflect.Class) -> void throws baml.errors.ParseError {
        let ty = cls.as_type();
        if (self.visit_shaped(ty)) {
            return;
        }
        if (self.seen_classes.has(ty)) {
            return;
        }
        // Check non-regular recursive generic expansion on the active ancestry stack.
        for (let anc in self.ancestry) {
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

        // Media classes: built-in four stay media targets; generic user media classes are rejected.
        let builtin_media = _builtin_media_kind(ty);
        if (builtin_media != null) {
            let _ = self.seen_classes.add(ty);
            let _ = self.classes.set(ty, _ClassInfo {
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
            let _ = self.seen_classes.add(ty);
            let _ = self.classes.set(ty, _ClassInfo {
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

        let _ = self.seen_classes.add(ty);
        let declared_fields = cls.fields();
        let fields: _FieldInfo[] = [];
        let skipped_fields: _SkippedFieldInfo[] = [];
        let unfillable_field: string? = null;
        for (let f in declared_fields) {
            if (f.has_tag<Skip>()) {
                skipped_fields.push(_SkippedFieldInfo {
                    name: f.name,
                    ty: f.type,
                });
                if (unfillable_field == null && !_has_empty_value(f.type)) {
                    unfillable_field = f.name;
                }
            } else {
                let aliases: string[] = [];
                if let a: Alias = f.tag<Alias>() {
                    aliases.push(a.name);
                }
                if let r: baml.json.Rename = f.tag<baml.json.Rename>() {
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
        let field_tys: reflect.Type[] = [];
        for (let f in fields) {
            field_tys.push(f.ty);
        }
        let info = _ClassInfo {
            ty: ty,
            name: cls.name(),
            fields: fields,
            skipped_fields: skipped_fields,
            stream_done: cls.has_tag<root.stream.Done>(),
            runtime_owned: false,
            media: null,
            unfillable_field: unfillable_field,
        };
        let _ = self.classes.set(ty, move info);
        self.def_order.push(ty);

        self.ancestry.push(cls);
        for (let ft in field_tys) {
            self.visit(ft);
        }
        let _ = self.ancestry.pop();
    }
}

/// (internal) Combines `@sap.Description` and `///` docstring on an enum variant,
/// matching `sys_types::rendered_enum_variant_description`.
function _rendered_variant_description(v: reflect.enum.Value) -> string? throws never {
    let parts: string[] = [];
    if let d: Description = v.tag<Description>() {
        let trimmed = d.text.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if let doc: string = v.docstring() {
        let trimmed = doc.trim();
        if (!trimmed.is_empty()) {
            parts.push(trimmed);
        }
    }
    if (parts.is_empty()) {
        return null;
    }
    parts.join(" ")
}

/// (internal) Checks if `shape_ty` reaches `target_shaped` without passing through a non-shaped class.
function _shape_reaches(
    shapes: map<reflect.Type, reflect.Type>,
    ty: reflect.Type,
    target_shaped: reflect.Type,
    mut seen_shaped: set<reflect.Type>,
    mut seen_aliases: reflect.TypeAlias[],
) -> bool throws never {
    match (ty.kind()) {
        let _: reflect.Class => {
            if (ty == target_shaped) {
                return true;
            }
            if let inner_shape: reflect.Type = shapes.get(ty) {
                if (seen_shaped.add(ty)) {
                    return _shape_reaches(
                        shapes,
                        inner_shape,
                        target_shaped,
                        mut seen_shaped,
                        mut seen_aliases,
                    );
                }
            }
            false
        },
        let _: reflect.Enum => {
            if (ty == target_shaped) {
                return true;
            }
            if let inner_shape: reflect.Type = shapes.get(ty) {
                if (seen_shaped.add(ty)) {
                    return _shape_reaches(
                        shapes,
                        inner_shape,
                        target_shaped,
                        mut seen_shaped,
                        mut seen_aliases,
                    );
                }
            }
            false
        },
        let ta: reflect.TypeAlias => {
            for (let s in seen_aliases) {
                if (s.same_declaration(ta)) {
                    return false;
                }
            }
            seen_aliases.push(ta);
            let res = _shape_reaches(
                shapes,
                ta.target(),
                target_shaped,
                mut seen_shaped,
                mut seen_aliases,
            );
            let _ = seen_aliases.pop();
            res
        },
        let a: reflect.Array => _shape_reaches(
            shapes,
            a.element_type(),
            target_shaped,
            mut seen_shaped,
            mut seen_aliases,
        ),
        let m: reflect.Map => {
            _shape_reaches(
                shapes,
                m.key_type(),
                target_shaped,
                mut seen_shaped,
                mut seen_aliases,
            ) || _shape_reaches(
                shapes,
                m.value_type(),
                target_shaped,
                mut seen_shaped,
                mut seen_aliases,
            )
        },
        let u: reflect.Union => {
            for (let mem in u.member_types()) {
                if (_shape_reaches(shapes, mem, target_shaped, mut seen_shaped, mut seen_aliases)) {
                    return true;
                }
            }
            false
        },
        _ => false,
    }
}

/// (internal) Rejects any `FromLlmOutput` shape that reaches its own type without a class in between.
function _reject_self_holding_shapes(shapes: map<reflect.Type, reflect.Type>) -> void
    throws baml.errors.ParseError
{
    for (let (let ty, let shape) in shapes.entries()) {
        let seen_shaped: set<reflect.Type> = set.new();
        let seen_aliases: reflect.TypeAlias[] = [];
        if (_shape_reaches(shapes, shape, ty, mut seen_shaped, mut seen_aliases)) {
            throw baml.errors.ParseError {
                message: `schema-aligned parsing cannot model this type: The sap.FromLlmOutput shape of '${ty.to_string()}' holds '${ty.to_string()}' itself`,
            };
        }
    }
}

/// (internal) Builds and validates the `_ParseModel` for `target`.
function _build_model(target: reflect.Type) -> ReadOnly<_ParseModel> throws baml.errors.ParseError {
    let iface = reflect.Type.of<FromLlmOutput<Shape = unknown>>();
    let builder = _ModelBuilder {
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

    // Solve JSON inhabitance fixpoints over reached classes, shaped types, and type aliases.
    let def_count = builder.def_order.length();
    let alias_count = builder.seen_aliases.length();

    // 1. Greatest fixpoint of "has a value" (inhabited).
    let def_inhabited: map<reflect.Type, bool> = {};
    for (let d in builder.def_order) {
        let _ = def_inhabited.set(d, true);
    }
    let alias_inhabited: bool[] = baml.Array.filled(alias_count, true);

    let changed = true;
    while (changed) {
        changed = false;
        let i = 0;
        while (i < def_count) {
            let d = builder.def_order[i];
            if (def_inhabited.get(d) == true) {
                let ok = if let shape: reflect.Type = builder.shapes.get(d) {
                    _ty_inhabited(shape, builder, def_inhabited, alias_inhabited)
                } else if let info: _ClassInfo = builder.classes.get(d) {
                    if (info.runtime_owned) {
                        true
                    } else {
                        let all_ok = true;
                        for (let f in info.fields) {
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
                    let _ = def_inhabited.set(d, false);
                    changed = true;
                }
            }
            i += 1;
        }
        let j = 0;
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

    // Initialize statuses from inhabitance.
    let def_status: map<reflect.Type, _JsonStatus> = {};
    for (let d in builder.def_order) {
        let st = if (def_inhabited.get(d) == true) {
            _JsonStatus.Json
        } else {
            _JsonStatus.Empty
        };
        let _ = def_status.set(d, st);
    }
    let alias_status: _JsonStatus[] = [];
    let j = 0;
    while (j < alias_count) {
        alias_status.push(if (alias_inhabited[j]) {
            _JsonStatus.Json
        } else {
            _JsonStatus.Empty
        });
        j += 1;
    }

    // 2. Alternate greatest fixpoint of Json and least fixpoint of finite JSON value.
    let outer_changed = true;
    while (outer_changed) {
        outer_changed = false;
        // Greatest fixpoint of Json among inhabited definitions.
        let inner_changed = true;
        while (inner_changed) {
            inner_changed = false;
            let i = 0;
            while (i < def_count) {
                let d = builder.def_order[i];
                if (_status_is_json(def_status.get(d))) {
                    let body_st = _def_body_status(d, builder, def_status, alias_status);
                    if (_status_is_no_json(body_st)) {
                        let _ = def_status.set(d, _JsonStatus.NoJson);
                        inner_changed = true;
                    }
                }
                i += 1;
            }
            let k = 0;
            while (k < alias_count) {
                if (_status_is_json(alias_status[k])) {
                    let body_st =
                        _ty_status(builder.alias_targets[k], builder, def_status, alias_status);
                    if (_status_is_no_json(body_st)) {
                        alias_status[k] = _JsonStatus.NoJson;
                        inner_changed = true;
                    }
                }
                k += 1;
            }
        }

        // Least fixpoint of "has a finite JSON value" among Json definitions.
        let def_finite: map<reflect.Type, bool> = {};
        for (let d in builder.def_order) {
            let _ = def_finite.set(d, false);
        }
        let alias_finite: bool[] = baml.Array.filled(alias_count, false);
        let fin_changed = true;
        while (fin_changed) {
            fin_changed = false;
            let i = 0;
            while (i < def_count) {
                let d = builder.def_order[i];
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
                        let _ = def_finite.set(d, true);
                        fin_changed = true;
                    }
                }
                i += 1;
            }
            let k = 0;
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
        let i = 0;
        while (i < def_count) {
            let d = builder.def_order[i];
            if (_status_is_json(def_status.get(d)) && def_finite.get(d) != true) {
                let _ = def_status.set(d, _JsonStatus.NoJson);
                outer_changed = true;
            }
            i += 1;
        }
        let k = 0;
        while (k < alias_count) {
            if (_status_is_json(alias_status[k]) && !alias_finite[k]) {
                alias_status[k] = _JsonStatus.NoJson;
                outer_changed = true;
            }
            k += 1;
        }
    }

    let model = _ParseModel {
        target: target,
        has_shapes: builder.shapes.length() > 0,
        shapes: builder.shapes,
        classes: builder.classes,
        enums: builder.enums,
        def_status: def_status,
        alias_decls: builder.seen_aliases,
        alias_status: alias_status,
        from_llm_output_iface: iface,
    }.readonly();

    // Reject unparsable root targets.
    let root_status = _model_status(model, target);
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
    if let info: _EnumInfo = enums.get(en.as_type()) {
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
        let p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Never => false,
                _ => true,
            }
        },
        let _: reflect.Literal => true,
        let _: reflect.Array => true,
        let _: reflect.Map => true,
        let _: reflect.Function => true,
        let _: reflect.Interface => false,
        let _: reflect.GenericInterface => false,
        let _: reflect.GenericClass => false,
        let tup: reflect.Tuple => {
            for (let elem in tup.element_types()) {
                if (!_ty_inhabited(elem, builder, def_inhabited, alias_inhabited)) {
                    return false;
                }
            }
            true
        },
        let u: reflect.Union => {
            for (let mem in u.member_types()) {
                if (_ty_inhabited(mem, builder, def_inhabited, alias_inhabited)) {
                    return true;
                }
            }
            false
        },
        let en: reflect.Enum => {
            if (builder.shapes.has(ty)) {
                return def_inhabited.get(ty) ?? true;
            }
            match (_enum_status(en, builder.enums)) {
                _JsonStatus.Empty => false,
                _ => true,
            }
        },
        let _: reflect.EnumVariant => true,
        let _: reflect.Class => {
            if (_builtin_media_kind(ty) != null) {
                return true;
            }
            def_inhabited.get(ty) ?? true
        },
        let ta: reflect.TypeAlias => {
            if let idx: int = builder._find_alias_index(ta) {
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
        let p: reflect.Primitive => {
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
        let _: reflect.Literal => _JsonStatus.Json,
        let _: reflect.Function => _JsonStatus.NoJson,
        let _: reflect.Interface => _JsonStatus.Empty,
        let _: reflect.GenericInterface => _JsonStatus.Empty,
        let _: reflect.GenericClass => _JsonStatus.NoJson,
        let a: reflect.Array => {
            match (_ty_status(a.element_type(), builder, def_status, alias_status)) {
                _JsonStatus.NoJson => _JsonStatus.NoJson,
                _ => _JsonStatus.Json,
            }
        },
        let m: reflect.Map => {
            match (_ty_status(m.value_type(), builder, def_status, alias_status)) {
                _JsonStatus.NoJson => _JsonStatus.NoJson,
                _ => _JsonStatus.Json,
            }
        },
        let tup: reflect.Tuple => {
            let has_no_json = false;
            for (let elem in tup.element_types()) {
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
        let u: reflect.Union => {
            let all_empty = true;
            for (let mem in u.member_types()) {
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
        let en: reflect.Enum => {
            if (builder.shapes.has(ty)) {
                return def_status.get(ty) ?? _JsonStatus.Json;
            }
            _enum_status(en, builder.enums)
        },
        let ev: reflect.EnumVariant => _enum_variant_status(ev),
        let _: reflect.Class => {
            if (_builtin_media_kind(ty) != null) {
                return _JsonStatus.Json;
            }
            def_status.get(ty) ?? _JsonStatus.Json
        },
        let ta: reflect.TypeAlias => {
            if let idx: int = builder._find_alias_index(ta) {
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
    if let shape: reflect.Type = builder.shapes.get(d) {
        return _ty_status(shape, builder, def_status, alias_status);
    }
    if let info: _ClassInfo = builder.classes.get(d) {
        if (info.runtime_owned || info.unfillable_field != null) {
            return _JsonStatus.NoJson;
        }
        for (let f in info.fields) {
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
        let p: reflect.Primitive => {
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
        let _: reflect.Literal => true,
        let _: reflect.Array => true,
        let _: reflect.Map => true,
        let tup: reflect.Tuple => {
            for (let elem in tup.element_types()) {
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
        let u: reflect.Union => {
            for (let mem in u.member_types()) {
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
        let en: reflect.Enum => {
            if (builder.shapes.has(ty)) {
                return def_finite.get(ty) ?? true;
            }
            _status_is_json(_enum_status(en, builder.enums))
        },
        let ev: reflect.EnumVariant => _status_is_json(_enum_variant_status(ev)),
        let _: reflect.Class => {
            if (_builtin_media_kind(ty) != null) {
                return true;
            }
            def_finite.get(ty) ?? true
        },
        let ta: reflect.TypeAlias => {
            if let idx: int = builder._find_alias_index(ta) {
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
    if let shape: reflect.Type = builder.shapes.get(d) {
        return _ty_finite(
            shape,
            builder,
            def_status,
            alias_status,
            def_finite,
            alias_finite,
        );
    }
    if let info: _ClassInfo = builder.classes.get(d) {
        if (info.runtime_owned || info.unfillable_field != null) {
            return false;
        }
        for (let f in info.fields) {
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

/// (internal) Queries the solved JSON inhabitance status of `ty` in a built `_ParseModel`.
function _model_status(model: ReadOnly<_ParseModel>, ty: reflect.Type) -> _JsonStatus throws never {
    match (ty.kind()) {
        let p: reflect.Primitive => {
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
        let _: reflect.Literal => _JsonStatus.Json,
        let _: reflect.Function => _JsonStatus.NoJson,
        let _: reflect.Interface => _JsonStatus.Empty,
        let _: reflect.GenericInterface => _JsonStatus.Empty,
        let _: reflect.GenericClass => _JsonStatus.NoJson,
        let a: reflect.Array => {
            match (_model_status(model, a.element_type())) {
                _JsonStatus.NoJson => _JsonStatus.NoJson,
                _ => _JsonStatus.Json,
            }
        },
        let m: reflect.Map => {
            match (_model_status(model, m.value_type())) {
                _JsonStatus.NoJson => _JsonStatus.NoJson,
                _ => _JsonStatus.Json,
            }
        },
        let tup: reflect.Tuple => {
            let has_no_json = false;
            for (let elem in tup.element_types()) {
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
        let u: reflect.Union => {
            let all_empty = true;
            for (let mem in u.member_types()) {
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
        let en: reflect.Enum => {
            if (model.shapes.has(ty)) {
                return model.def_status.get(ty) ?? _JsonStatus.Json;
            }
            if let info: ReadOnly<_EnumInfo> = model.enums.get(en.as_type()) {
                if (info.declared_count == 0) {
                    return _JsonStatus.Empty;
                }
                if (info.variants.is_empty()) {
                    return _JsonStatus.NoJson;
                }
            }
            _JsonStatus.Json
        },
        let ev: reflect.EnumVariant => _enum_variant_status(ev),
        let _: reflect.Class => {
            if (_builtin_media_kind(ty) != null) {
                return _JsonStatus.Json;
            }
            model.def_status.get(ty) ?? _JsonStatus.Json
        },
        let ta: reflect.TypeAlias => {
            let i = 0;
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

// ─── Empty value (for `@sap.Skip` fields) ────────────────────────────────────

/// (internal) True iff `ty` has an empty value that a `@sap.Skip` field can hold.
function _has_empty_value(ty: reflect.Type) -> bool throws never {
    let within_classes: reflect.Class[] = [];
    let within_aliases: reflect.TypeAlias[] = [];
    _has_empty_value_rec(ty, mut within_classes, mut within_aliases)
}

function _has_empty_value_rec(
    ty: reflect.Type,
    mut within_classes: reflect.Class[],
    mut within_aliases: reflect.TypeAlias[],
) -> bool throws never {
    match (ty.kind()) {
        let p: reflect.Primitive => {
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
        let _: reflect.Literal => true,
        let _: reflect.Array => true,
        let _: reflect.Map => true,
        let tup: reflect.Tuple => {
            for (let elem in tup.element_types()) {
                if (!_has_empty_value_rec(elem, mut within_classes, mut within_aliases)) {
                    return false;
                }
            }
            true
        },
        let en: reflect.Enum => {
            for (let v in en.values()) {
                if (!v.has_tag<Skip>()) {
                    return true;
                }
            }
            false
        },
        let _: reflect.EnumVariant => true,
        let u: reflect.Union => {
            let members = u.member_types();
            for (let mem in members) {
                if (_is_null_type(mem)) {
                    return true;
                }
            }
            for (let mem in members) {
                if (_has_empty_value_rec(mem, mut within_classes, mut within_aliases)) {
                    return true;
                }
            }
            false
        },
        let cls: reflect.Class => {
            for (let seen in within_classes) {
                if (seen.same_declaration(cls)) {
                    return false;
                }
            }
            if (_is_media_class(ty) || _is_runtime_owned_class(cls)) {
                return false;
            }
            within_classes.push(cls);
            let ok = true;
            for (let f in cls.fields()) {
                if (!_has_empty_value_rec(f.type, mut within_classes, mut within_aliases)) {
                    ok = false;
                    break;
                }
            }
            let _ = within_classes.pop();
            ok
        },
        let ta: reflect.TypeAlias => {
            for (let seen in within_aliases) {
                if (seen.same_declaration(ta)) {
                    return false;
                }
            }
            within_aliases.push(ta);
            let ok = _has_empty_value_rec(ta.target(), mut within_classes, mut within_aliases);
            let _ = within_aliases.pop();
            ok
        },
        _ => false,
    }
}

/// (internal) Wrapper distinguishing "present default `null`" from "no default".
class _DefaultBox {
    value: unknown,
}

/// (internal) Allocates a typed empty array `E[]` for a runtime `reflect.Type` `elem_ty`.
function _make_empty_array(elem_ty: reflect.Type) -> unknown throws never {
    let type E = elem_ty;
    let out: E[] = [];
    out
}

/// (internal) Allocates a typed empty map `map<K, V>` for runtime key & value types.
function _make_empty_map(key_ty: reflect.Type, val_ty: reflect.Type) -> unknown throws never {
    let type K = key_ty;
    let type V = val_ty;
    let out: map<K, V> = {};
    out
}

/// (internal) Produces the empty value of `ty` for filling a `@sap.Skip` field,
/// or `null` (absent `_DefaultBox`) if `ty` has none.
function _empty_value(ty: reflect.Type) -> _DefaultBox? throws never {
    let within_classes: reflect.Class[] = [];
    let within_aliases: reflect.TypeAlias[] = [];
    _empty_value_rec(ty, mut within_classes, mut within_aliases)
}

function _empty_value_rec(
    ty: reflect.Type,
    mut within_classes: reflect.Class[],
    mut within_aliases: reflect.TypeAlias[],
) -> _DefaultBox? throws never {
    match (ty.kind()) {
        let p: reflect.Primitive => {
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
        let lit: reflect.Literal => _DefaultBox { value: lit.value() },
        let a: reflect.Array => _DefaultBox {
            value: _make_empty_array(a.element_type()),
        },
        let m: reflect.Map => _DefaultBox {
            value: _make_empty_map(m.key_type(), m.value_type()),
        },
        let tup: reflect.Tuple => {
            let items: unknown[] = [];
            for (let elem in tup.element_types()) {
                match (_empty_value_rec(elem, mut within_classes, mut within_aliases)) {
                    null => {
                        return null;
                    },
                    let b: _DefaultBox => {
                        items.push(move b.value);
                    },
                }
            }
            let type T = ty;
            let built: unknown = reflect.Tuple.instantiate<T>(items) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            _DefaultBox { value: built }
        },
        let en: reflect.Enum => {
            let type E = ty;
            for (let v in en.values()) {
                if (!v.has_tag<Skip>()) {
                    let built: unknown = reflect.Enum.value_of<E>(v.name) catch (_) {
                        reflect.errors.InvalidArgument => {
                            return null;
                        },
                    };
                    return _DefaultBox { value: built };
                }
            }
            null
        },
        let ev: reflect.EnumVariant => _DefaultBox {
            value: ev.variant_value(),
        },
        let u: reflect.Union => {
            let members = u.member_types();
            for (let mem in members) {
                if (_is_null_type(mem)) {
                    return _DefaultBox { value: null };
                }
            }
            for (let mem in members) {
                if let b: _DefaultBox = _empty_value_rec(mem, mut within_classes, mut within_aliases) {
                    return b;
                }
            }
            null
        },
        let cls: reflect.Class => {
            for (let seen in within_classes) {
                if (seen.same_declaration(cls)) {
                    return null;
                }
            }
            if (_is_media_class(ty) || _is_runtime_owned_class(cls)) {
                return null;
            }
            within_classes.push(cls);
            let field_map: map<string, unknown> = {};
            for (let f in cls.fields()) {
                match (_empty_value_rec(f.type, mut within_classes, mut within_aliases)) {
                    null => {
                        let _ = within_classes.pop();
                        return null;
                    },
                    let b: _DefaultBox => {
                        let _ = field_map.set(f.name, move b.value);
                    },
                }
            }
            let _ = within_classes.pop();
            let type C = ty;
            let inst: unknown = reflect.Class.instantiate<C>(field_map) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            _DefaultBox { value: inst }
        },
        let ta: reflect.TypeAlias => {
            for (let seen in within_aliases) {
                if (seen.same_declaration(ta)) {
                    return null;
                }
            }
            within_aliases.push(ta);
            let res = _empty_value_rec(ta.target(), mut within_classes, mut within_aliases);
            let _ = within_aliases.pop();
            res
        },
        _ => null,
    }
}

// ─── BEP-075 streaming partial & missing defaults ────────────────────────────

/// (internal) True iff `ty` is the `null` primitive type (expanding type aliases).
function _is_null_type(ty: reflect.Type) -> bool throws never {
    match (ty.kind()) {
        let p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null => true,
                _ => false,
            }
        },
        _ => false,
    }
}

/// (internal) True iff `ty` admits `null` (is `null` or a union containing `null`).
function _is_optional_type(ty: reflect.Type) -> bool throws never {
    let active_aliases: reflect.TypeAlias[] = [];
    _is_optional_type_rec(ty, mut active_aliases)
}

function _is_optional_type_rec(ty: reflect.Type, mut active_aliases: reflect.TypeAlias[]) -> bool
    throws never
{
    match (ty.kind()) {
        let p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null => true,
                _ => false,
            }
        },
        let u: reflect.Union => {
            for (let mem in u.member_types()) {
                if (_is_optional_type_rec(mem, mut active_aliases)) {
                    return true;
                }
            }
            false
        },
        let ta: reflect.TypeAlias => {
            for (let seen in active_aliases) {
                if (seen.same_declaration(ta)) {
                    return false;
                }
            }
            active_aliases.push(ta);
            let res = _is_optional_type_rec(ta.target(), mut active_aliases);
            let _ = active_aliases.pop();
            res
        },
        _ => false,
    }
}

/// (internal) BEP-075 field partial default while an enclosing object/tuple is incomplete.
/// Returns `null` (no default -> `DefaultValue::Never`) when the container must wait.
function _partial_default(model: ReadOnly<_ParseModel>, ty: reflect.Type) -> _DefaultBox? throws never {
    let within_classes: set<reflect.Type> = set.new();
    let within_aliases: reflect.TypeAlias[] = [];
    _partial_default_rec(model, ty, mut within_classes, mut within_aliases)
}

function _partial_default_rec(
    model: ReadOnly<_ParseModel>,
    ty: reflect.Type,
    mut within_classes: set<reflect.Type>,
    mut within_aliases: reflect.TypeAlias[],
) -> _DefaultBox? throws never {
    if (!_status_is_json(_model_status(model, ty))) {
        return null;
    }
    if (model.shapes.has(ty)) {
        return null;
    }
    match (ty.kind()) {
        let p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null => _DefaultBox { value: null },
                reflect.primitive.Kind.String => _DefaultBox { value: "" },
                _ => null,
            }
        },
        let lit: reflect.Literal => _DefaultBox { value: lit.value() },
        let a: reflect.Array => _DefaultBox {
            value: _make_empty_array(a.element_type()),
        },
        let m: reflect.Map => _DefaultBox {
            value: _make_empty_map(m.key_type(), m.value_type()),
        },
        let en: reflect.Enum => {
            if let info: ReadOnly<_EnumInfo> = model.enums.get(ty) {
                if (info.variants.length() == 1) {
                    let type E = ty;
                    let built: unknown = reflect.Enum.value_of<E>(info.variants[0].name) catch (_) {
                        reflect.errors.InvalidArgument => {
                            return null;
                        },
                    };
                    return _DefaultBox { value: built };
                }
            }
            null
        },
        let ev: reflect.EnumVariant => _DefaultBox {
            value: ev.variant_value(),
        },
        let u: reflect.Union => {
            for (let mem in u.member_types()) {
                if (_is_optional_type(mem)) {
                    return _DefaultBox { value: null };
                }
            }
            null
        },
        let tup: reflect.Tuple => {
            let items: unknown[] = [];
            for (let elem in tup.element_types()) {
                match (_partial_default_rec(model, elem, mut within_classes, mut within_aliases)) {
                    null => {
                        return null;
                    },
                    let b: _DefaultBox => {
                        items.push(move b.value);
                    },
                }
            }
            let type T = ty;
            let built: unknown = reflect.Tuple.instantiate<T>(items) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            _DefaultBox { value: built }
        },
        let _: reflect.Class => {
            if (within_classes.has(ty)) {
                return null;
            }
            let info: ReadOnly<_ClassInfo> = model.classes.get(ty) else {
                return null;
            };
            if (info.runtime_owned || info.media != null) {
                return null;
            }
            let _ = within_classes.add(ty);
            let field_map: map<string, unknown> = {};
            for (let fi = 0; fi < info.fields.length(); fi += 1) {
                let f = info.fields[fi];
                if (f.must_exist) {
                    let _ = within_classes.remove(ty);
                    return null;
                }
                match (_partial_default_rec(model, f.ty, mut within_classes, mut within_aliases)) {
                    null => {
                        let _ = within_classes.remove(ty);
                        return null;
                    },
                    let b: _DefaultBox => {
                        let _ = field_map.set(f.name, move b.value);
                    },
                }
            }
            for (let sfi = 0; sfi < info.skipped_fields.length(); sfi += 1) {
                let sf = info.skipped_fields[sfi];
                match (_empty_value(sf.ty)) {
                    null => {
                        let _ = within_classes.remove(ty);
                        return null;
                    },
                    let b: _DefaultBox => {
                        let _ = field_map.set(sf.name, move b.value);
                    },
                }
            }
            let _ = within_classes.remove(ty);
            let type C = ty;
            let inst: unknown = reflect.Class.instantiate<C>(field_map) catch (_) {
                reflect.errors.InvalidArgument => {
                    return null;
                },
            };
            _DefaultBox { value: inst }
        },
        let ta: reflect.TypeAlias => {
            for (let seen in within_aliases) {
                if (seen.same_declaration(ta)) {
                    return null;
                }
            }
            within_aliases.push(ta);
            let res = _partial_default_rec(model, ta.target(), mut within_classes, mut within_aliases);
            let _ = within_aliases.pop();
            res
        },
        _ => null,
    }
}

/// (internal) What a complete object/tuple may omit: `null` for nullable types,
/// empty array for lists, and empty map for maps.
function _missing_default(model: ReadOnly<_ParseModel>, ty: reflect.Type) -> _DefaultBox? throws never {
    let within_aliases: reflect.TypeAlias[] = [];
    _missing_default_rec(model, ty, mut within_aliases)
}

function _missing_default_rec(
    model: ReadOnly<_ParseModel>,
    ty: reflect.Type,
    mut within_aliases: reflect.TypeAlias[],
) -> _DefaultBox? throws never {
    if (!_status_is_json(_model_status(model, ty))) {
        return null;
    }
    if (model.shapes.has(ty)) {
        return null;
    }
    match (ty.kind()) {
        let p: reflect.Primitive => {
            match (p.kind()) {
                reflect.primitive.Kind.Null => _DefaultBox { value: null },
                _ => null,
            }
        },
        let a: reflect.Array => _DefaultBox {
            value: _make_empty_array(a.element_type()),
        },
        let m: reflect.Map => _DefaultBox {
            value: _make_empty_map(m.key_type(), m.value_type()),
        },
        let u: reflect.Union => {
            for (let mem in u.member_types()) {
                if (_is_optional_type(mem)) {
                    return _DefaultBox { value: null };
                }
            }
            null
        },
        let ta: reflect.TypeAlias => {
            for (let seen in within_aliases) {
                if (seen.same_declaration(ta)) {
                    return null;
                }
            }
            within_aliases.push(ta);
            let res = _missing_default_rec(model, ta.target(), mut within_aliases);
            let _ = within_aliases.pop();
            res
        },
        _ => null,
    }
}
