//! Object and class construction.

use super::*;

impl<'db> InferenceContext<'db> {
    /// Shared completeness check for local and mounted class constructors.
    /// A valid spread has the exact class type and therefore supplies every
    /// slot; without one, each omitted slot must admit its `null` initializer.
    pub(super) fn report_missing_required_object_fields(
        &mut self,
        object: ExprId,
        class_name: &baml_type::DeclName,
        field_types: &[(baml_type::Name, baml_type::Ty)],
        instantiation: &[Ty],
        fields: &[ObjectExprField],
        has_spread: bool,
    ) {
        if has_spread {
            return;
        }

        let mut missing = Vec::new();
        for (name, field_ty) in field_types {
            if fields.iter().any(|field| field.name == *name) {
                continue;
            }
            // Declaration types are plain; the engine ingests them here (the
            // total direction) to substitute and resolve.
            let field_ty = substitute_params(&crate::impls::interned_ty(field_ty), instantiation);
            let resolved = self.structurally_resolve(&field_ty);
            // An error sentinel means the declaration's rule is unknown, not
            // that the field is non-nullable. Its source diagnostic is the
            // actionable error; continue checking independently valid slots.
            // `null` must be a value of the type, by meaning: `unknown` and
            // an alias whose union holds `null` (`baml.json.json`) admit it.
            // Solved inference variables are resolved above; an
            // unconstrained type parameter admits nothing, because not every
            // instantiation admits `null`.
            let admits_null = baml_type::accepts_null::accepts_null(&resolved, &|name| {
                baml_type::normalize::TypeContext::alias_def(&self.facts, name)
            });
            if !resolved.has_error() && !admits_null {
                missing.push(name.clone());
            }
        }
        if !missing.is_empty() {
            self.report_error(
                object,
                TirTypeError::MissingRequiredClassFields {
                    class_name: class_name.clone(),
                    field_names: missing,
                },
            );
        }
    }

    /// An entry naming no field of the constructed class, anchored at the
    /// written name.
    fn report_unknown_object_field<'a>(
        &mut self,
        object: ExprId,
        field: &ObjectExprField,
        class_name: baml_type::DeclName,
        declared: impl IntoIterator<Item = &'a baml_type::Name>,
    ) {
        let name = field.name.clone();
        let suggestions = crate::diagnostics::similar_name_suggestions(&name, declared);
        let error = if field.syntax == PropertySyntax::Shorthand {
            TirTypeError::UnknownClassPropertyShorthand {
                class_name,
                name,
                suggestions,
            }
        } else {
            TirTypeError::UnknownClassField {
                class_name,
                field_name: name,
                suggestions,
            }
        };
        self.report_error(
            crate::diagnostics::DiagnosticLocation::ObjectFieldName(object, field.value),
            error,
        );
    }

    /// Object-constructor typing: resolve the written head to the class it
    /// denotes, instantiate that class's generics (explicit args or fresh
    /// vars - `Box<_> { .. }` holes are vars too - or the arguments an alias
    /// pins), check each written field against its substituted type. A
    /// written head is legal wherever the type it denotes would be, so an
    /// alias of a class constructs that class.
    pub(super) fn infer_object(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        expected: &Expectation,
        type_name: &baml_base::Path,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        let (class, pinned) = match self.constructor_head(object, type_name) {
            Ok(head) => head,
            Err(miss) => {
                // A WRITTEN constructor head that denotes no class reports as
                // an unresolved type with near-match suggestions
                // (`ValidationIssu { .. }` suggests the class), unless the
                // head itself was already reported.
                let segments: Vec<baml_type::Name> = type_name
                    .segments()
                    .iter()
                    .map(|segment| baml_type::Name::new(segment.as_str()))
                    .collect();
                let name = || dotted(&segments);
                match miss {
                    ConstructorMiss::Unresolved if !segments.is_empty() => {
                        self.report_error(
                            object,
                            TirTypeError::UnresolvedType {
                                name: name(),
                                suggestions: self.lower.type_suggestions(&segments),
                            },
                        );
                    }
                    ConstructorMiss::TypeParameter => {
                        self.report_error(
                            object,
                            TirTypeError::ConstructedTypeParameter { name: name() },
                        );
                    }
                    // `Unresolved` with no segments is parse recovery's
                    // shape, and the parse error is its report.
                    ConstructorMiss::Unresolved | ConstructorMiss::Reported => {}
                }
                for field in fields {
                    self.infer_expr(body, field.value, &Expectation::None);
                }
                for spread in spreads {
                    self.infer_expr(body, spread.expr, &Expectation::None);
                }
                return Ty::error();
            }
        };
        match class {
            DeclRef::Source(class) => self.infer_source_object(
                body, object, expected, type_name, class, pinned, fields, spreads,
            ),
            DeclRef::External(class) => {
                self.infer_exported_object(body, object, expected, class, pinned, fields, spreads)
            }
        }
    }

    /// The class a written constructor head denotes, wherever it is
    /// declared, with the instantiation an alias pins (`None` when the head
    /// names the class itself and the arguments are the object's own). A
    /// scoped type parameter or a lexical generic parameter shadows every
    /// item and denotes no class; an alias of anything but a class denotes
    /// none either.
    pub(super) fn constructor_head(
        &mut self,
        object: ExprId,
        type_name: &baml_base::Path,
    ) -> Result<(ClassRef<'db>, Option<Vec<Ty>>), ConstructorMiss> {
        use baml_compiler2_hir::contributions::Definition;

        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        let head = self
            .lower
            .type_path_head(type_name.origin(), type_name.segments());
        if self.scoped_type_param_heads(head, type_name.segments()) {
            return Err(ConstructorMiss::TypeParameter);
        }
        let db = self.db;
        let resolved = self
            .lower
            .resolve_type(head, type_name.segments())
            .ok_or(ConstructorMiss::Unresolved)?;
        if let ResolvedTypeDefinition::Source(Definition::Class(class)) = resolved {
            return Ok((DeclRef::Source(class), None));
        }
        if let ResolvedTypeDefinition::Exported(ref exported) = resolved
            && let ExportedType::Class { qtn, .. } = exported.as_ref()
        {
            return mounted_class_loc(db, qtn)
                .map(|class| (DeclRef::External(class), None))
                .ok_or(ConstructorMiss::Unresolved);
        }
        let ResolvedTypeAliasInfo {
            params: alias_params,
            bounds: alias_bounds,
            body: alias_value,
        } = self
            .resolved_type_alias_info(&resolved)
            .ok_or(ConstructorMiss::Unresolved)?;
        let short = baml_type::Name::new(type_name.leaf().as_str());
        let alias_args = if alias_params.is_empty() {
            // A non-generic alias takes no arguments of its own: written ones
            // are an arity error, and the class's come from the alias's body.
            let written = self
                .type_refs
                .expr_type_args
                .get(&object)
                .map_or(0, |args| args.len());
            if written > 0 {
                self.report_error(
                    object,
                    TirTypeError::WrongNumberOfTypeArgs {
                        type_name: short.clone(),
                        expected: 0,
                        got: written,
                    },
                );
            }
            Vec::new()
        } else {
            let args = self.instantiation_args(object, &alias_params, Some(&short));
            self.register_param_bounds(&alias_bounds, &args, object);
            args
        };
        let bindings: FxHashMap<baml_type::ParamTy, Ty> = alias_params
            .into_iter()
            .zip(alias_args.iter().cloned())
            .collect();
        let interned_body = crate::impls::interned_ty(&alias_value);
        let substituted = if bindings.is_empty() {
            interned_body
        } else {
            interned_body.substitute_bindings(&bindings)
        };
        let Some((head, pinned)) = self.class_denoted_by(&substituted) else {
            for arg in &alias_args {
                self.table.taint_vars_in(arg);
            }
            let denotes = ClosedTy::try_from(&substituted)
                .map(|closed| closed.to_plain())
                .unwrap_or(alias_value);
            self.report_error(
                object,
                TirTypeError::CannotConstructAlias {
                    name: short,
                    denotes,
                },
            );
            return Err(ConstructorMiss::Reported);
        };
        let pinned = Some(pinned);
        match crate::facts::definition_of(db, &head) {
            Some(Definition::Class(class)) => Ok((DeclRef::Source(class), pinned)),
            Some(_) => Err(ConstructorMiss::Unresolved),
            None => mounted_class_loc(db, &head)
                .map(|class| (DeclRef::External(class), pinned))
                .ok_or(ConstructorMiss::Unresolved),
        }
    }

    /// The class `ty` denotes once aliases are expanded: a class itself, or
    /// an alias chain ending in one. A cyclic alias chain never reaches a
    /// class and denotes none.
    pub(super) fn class_denoted_by(&self, ty: &Ty) -> Option<(baml_type::DeclName, Vec<Ty>)> {
        let expanded = self.expand_alias_ty(ty);
        match expanded.kind() {
            InferTy::Class(head, args) => Some((head.clone(), args.to_vec())),
            _ => None,
        }
    }

    /// A source class under construction: at `pinned` arguments when the
    /// head was an alias (the object is then the class the alias denotes),
    /// else at the object's own written or inferred ones.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn infer_source_object(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        expected: &Expectation,
        type_name: &baml_base::Path,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        let db = self.db;
        let class_name = crate::lower::class_qualified_name(db, class);
        if baml_type::type_kind::is_type_kind_class_decl(self.lang(), &class_name) {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report_error(
                object,
                TirTypeError::CannotConstructReflectionKind { class_name },
            );
            return Ty::error();
        }
        if let Some(companion) =
            baml_type::type_kind::builtin_companion_of_decl(self.lang(), &class_name)
        {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report_error(
                object,
                TirTypeError::CannotConstructBuiltinCompanion {
                    class_name,
                    companion,
                },
            );
            return Ty::error();
        }
        let class_data = baml_compiler2_hir::item_data::class_data(db, class);
        if class_data.rust_type.is_some() {
            return self.refuse_opaque_construction(body, object, class_name, fields, spreads);
        }
        let field_types = crate::lower::class_field_types(db, class);
        let generic_count = class_data.generic_params.len();
        let generic_names: Vec<baml_type::ParamTy> = crate::lower::class_generic_frame(db, class);
        let through_alias = pinned.is_some();
        let mut instantiation = match pinned {
            Some(pinned) => pinned,
            None => self.instantiation_args(object, &generic_names, None),
        };
        instantiation.truncate(generic_count);
        while instantiation.len() < generic_count {
            instantiation.push(self.table.new_var_ty());
        }
        self.register_class_bounds(class, &instantiation, object);
        // The object's head: the written spelling, or through an alias the class
        // the alias denotes.
        let object_head = if through_alias {
            class_name.clone()
        } else {
            let short = type_name.leaf();
            self.lower.qualify_definition(
                baml_compiler2_hir::contributions::Definition::Class(class),
                short,
            )
        };
        let hints = self.constructor_arg_hints(expected, &object_head, &instantiation);
        for field in fields {
            let name = &field.name;
            let value = field.value;
            match field_types.iter().find(|(field, _)| field == name) {
                Some((_, field_ty)) => {
                    let field_ty = crate::impls::interned_ty(field_ty);
                    self.check_object_field(
                        body,
                        value,
                        &field_ty,
                        &instantiation,
                        hints.as_deref(),
                    );
                }
                None => {
                    // An INTERFACE field of an implemented interface is not
                    // a constructor key - interface fields are satisfied by
                    // class-owned fields (or explicit `field as class_field`
                    // links). Name the backing class field, and still type
                    // the value against it so a wrong value ALSO reports
                    // (both diagnostics carry signal).
                    if let Some(class_field) = self.constructor_interface_field_link(class, name) {
                        self.report_error(
                            object,
                            TirTypeError::InterfaceFieldRequiresQualifiedConstruction {
                                field_name: name.clone(),
                                qualified_name: class_field.clone(),
                            },
                        );
                        match field_types.iter().find(|(field, _)| *field == class_field) {
                            Some((_, field_ty)) => {
                                let field_ty = crate::impls::interned_ty(field_ty);
                                self.check_object_field(
                                    body,
                                    value,
                                    &field_ty,
                                    &instantiation,
                                    hints.as_deref(),
                                );
                            }
                            None => {
                                self.infer_expr(body, value, &Expectation::None);
                            }
                        }
                        continue;
                    }
                    self.infer_expr(body, value, &Expectation::None);
                    let class_name = crate::lower::qualify_def(
                        db,
                        baml_compiler2_hir::contributions::Definition::Class(class),
                        &baml_compiler2_hir::item_data::class_data(db, class).name,
                    );
                    self.report_unknown_object_field(
                        object,
                        field,
                        class_name,
                        field_types.iter().map(|(field, _)| field),
                    );
                }
            }
        }
        self.report_missing_required_object_fields(
            object,
            &class_name,
            &field_types,
            &instantiation,
            fields,
            !spreads.is_empty(),
        );
        let object_ty = crate::lower::class_ty(self.lang(), object_head, instantiation);
        // A spread source must BE the constructed class at the same
        // arguments (fields are invariant slots): checking against the
        // object's own type both enforces that and lets `Left {
        // ...source }` solve open instantiation slots from the source.
        for spread in spreads {
            self.check_expr(body, spread.expr, &object_ty);
        }
        object_ty
    }

    /// A class literal for a `rust class`. Only the class's own native
    /// functions create its state, so the literal is refused. The members are
    /// still walked, so their own errors report.
    pub(super) fn refuse_opaque_construction(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        class_name: baml_type::DeclName,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        for member in fields {
            self.infer_expr(body, member.value, &Expectation::None);
        }
        for spread in spreads {
            self.infer_expr(body, spread.expr, &Expectation::None);
        }
        self.report_error(
            object,
            TirTypeError::CannotConstructOpaqueClass { class_name },
        );
        Ty::error()
    }

    /// A served class under construction: at `pinned` arguments when the
    /// head was an alias, else at the object's own written or inferred
    /// ones.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn infer_exported_object(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        expected: &Expectation,
        class: crate::extern_loc::ExternClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        let db = self.db;
        let row = crate::extern_loc::extern_class_row(db, class);
        let class_name = class.head(db).clone();
        let generic_params = row.generic_params;
        let generic_param_bounds = row.generic_param_bounds;
        if baml_type::type_kind::is_type_kind_class_decl(self.lang(), &class_name) {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report_error(
                object,
                TirTypeError::CannotConstructReflectionKind { class_name },
            );
            return Ty::error();
        }
        if let Some(companion) =
            baml_type::type_kind::builtin_companion_of_decl(self.lang(), &class_name)
        {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report_error(
                object,
                TirTypeError::CannotConstructBuiltinCompanion {
                    class_name,
                    companion,
                },
            );
            return Ty::error();
        }
        let exported_fields = match row.body {
            crate::extern_loc::ClassRowBody::RustType(_) => {
                return self.refuse_opaque_construction(body, object, class_name, fields, spreads);
            }
            crate::extern_loc::ClassRowBody::Fields(fields) => fields,
        };
        let mut instantiation = match pinned {
            Some(pinned) => pinned,
            None => self.instantiation_args(object, generic_params, None),
        };
        instantiation.truncate(generic_params.len());
        while instantiation.len() < generic_params.len() {
            instantiation.push(self.table.new_var_ty());
        }
        for (index, param) in generic_params.iter().enumerate() {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in generic_param_bounds.get(index).into_iter().flatten() {
                let bound = InferInterface::from_constraint(bound);
                let interface = InferInterface::new(
                    bound.name.clone(),
                    bound
                        .generics
                        .iter()
                        .map(|ty| substitute_params(ty, &instantiation))
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                    bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), substitute_params(ty, &instantiation)))
                        .collect(),
                );
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    object,
                    obligations::GoalPurpose::Bound,
                ));
            }
        }
        let field_types: Vec<(baml_type::Name, Ty)> = exported_fields
            .iter()
            .map(|(name, ty, _)| (name.clone(), Ty::from_plain(ty)))
            .collect();
        let hints = self.constructor_arg_hints(expected, &class_name, &instantiation);
        for field in fields {
            let name = &field.name;
            let value = field.value;
            if let Some((_, field_ty)) = field_types.iter().find(|(field, _)| field == name) {
                self.check_object_field(body, value, field_ty, &instantiation, hints.as_deref());
            } else {
                self.infer_expr(body, value, &Expectation::None);
                self.report_unknown_object_field(
                    object,
                    field,
                    class_name.clone(),
                    field_types.iter().map(|(field, _)| field),
                );
            }
        }
        let plain_field_types: Vec<(baml_type::Name, baml_type::Ty)> = exported_fields
            .iter()
            .map(|(name, ty, _)| (name.clone(), ty.clone()))
            .collect();
        self.report_missing_required_object_fields(
            object,
            &class_name,
            &plain_field_types,
            &instantiation,
            fields,
            !spreads.is_empty(),
        );
        let object_ty = crate::lower::class_ty(self.lang(), class_name, instantiation);
        for spread in spreads {
            self.check_expr(body, spread.expr, &object_ty);
        }
        object_ty
    }
}
