//! Object and class construction.

use super::*;
use crate::{
    extern_loc::ClassRowBody,
    layout::{class_fields, class_generic_params, class_head, class_ref_of},
};

impl<'db> InferenceContext<'db> {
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
        let db = self.db;
        let Some((class, class_name, pinned)) = self.constructed_class(object, type_name) else {
            // The members are still walked, so their own errors report.
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            return Ty::error();
        };

        let generic_params = class_generic_params(db, class);
        let instantiation = pinned.unwrap_or_else(|| {
            self.check_type_arg_count(object, class_name.name(), generic_params.len());
            self.instantiation_args(object, &generic_params, None)
        });
        self.register_constructed_class_bounds(class, &instantiation, object);

        let field_types = class_fields(db, class);
        let declared = |name: &Name| {
            field_types
                .iter()
                .find(|(field, _)| field == name)
                .map(|(_, ty)| Ty::from_plain(ty))
        };
        let hints = self.constructor_arg_hints(expected, &class_name, &instantiation);
        for field in fields {
            let mut field_ty = declared(&field.name);
            // An INTERFACE field of an implemented interface is not a
            // constructor key - interface fields are satisfied by class-owned
            // fields (or explicit `field as class_field` links). Name the
            // backing class field, and still type the value against it so a
            // wrong value ALSO reports (both diagnostics carry signal).
            let link = match class {
                DeclRef::Source(class) if field_ty.is_none() => {
                    self.constructor_interface_field_link(class, &field.name)
                }
                _ => None,
            };
            if let Some(class_field) = &link {
                field_ty = declared(class_field);
                self.report_error(
                    object,
                    TirTypeError::InterfaceFieldRequiresQualifiedConstruction {
                        field_name: field.name.clone(),
                        qualified_name: class_field.clone(),
                    },
                );
            }
            if let Some(field_ty) = field_ty {
                self.check_object_field(
                    body,
                    field.value,
                    &field_ty,
                    &instantiation,
                    hints.as_deref(),
                );
                continue;
            }
            self.infer_expr(body, field.value, &Expectation::None);
            if link.is_none() {
                let name = field.name.clone();
                let suggestions = crate::diagnostics::similar_name_suggestions(
                    &name,
                    field_types.iter().map(|(field, _)| field),
                );
                let class_name = class_name.clone();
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
        }
        // A valid spread has the exact class type and supplies every slot.
        if spreads.is_empty() {
            self.report_missing_required_object_fields(
                object,
                &class_name,
                &field_types,
                &instantiation,
                fields,
            );
        }
        let object_ty = crate::lower::class_ty(self.lang(), class_name, instantiation);
        // A spread source must BE the constructed class at the same
        // arguments (fields are invariant slots): checking against the
        // object's own type both enforces that and lets `Left {
        // ...source }` solve open instantiation slots from the source.
        for spread in spreads {
            self.check_expr(body, spread.expr, &object_ty);
        }
        object_ty
    }

    /// Reports a written argument list that is not one argument per parameter
    /// of the type `object` constructs. Without one, every argument is
    /// inferred.
    fn check_type_arg_count(&mut self, object: ExprId, name: &baml_type::Name, expected: usize) {
        let written = self.type_refs.expr_type_args.get(&object);
        let got = written.map_or(0, |args| args.len());
        if got != 0 && got != expected {
            self.report_error(
                object,
                TirTypeError::WrongNumberOfTypeArgs {
                    type_name: name.clone(),
                    expected,
                    got,
                },
            );
        }
    }

    /// The class an object literal constructs, with its name and the
    /// instantiation an alias pins, or `None` after reporting why the written
    /// head cannot be constructed.
    fn constructed_class(
        &mut self,
        expr: ExprId,
        type_name: &baml_base::Path,
    ) -> Option<(ClassRef<'db>, baml_type::DeclName, Option<Vec<Ty>>)> {
        let (class, pinned) = match self.constructor_head(expr, type_name) {
            Ok(head) => head,
            Err(miss) => {
                let segments = type_name.segments();
                match miss {
                    ConstructorMiss::Unresolved => self.report_error(
                        expr,
                        TirTypeError::UnresolvedType {
                            name: dotted(segments),
                            suggestions: self.lower.type_suggestions(segments),
                        },
                    ),
                    ConstructorMiss::TypeParameter => {
                        let name = dotted(segments);
                        self.report_error(expr, TirTypeError::ConstructedTypeParameter { name });
                    }
                    ConstructorMiss::Reported => {}
                }
                return None;
            }
        };
        let class_name = class_head(self.db, class);
        let is_rust_class = match class {
            DeclRef::Source(class) => baml_compiler2_hir::item_data::class_data(self.db, class)
                .rust_type
                .is_some(),
            DeclRef::External(class) => matches!(
                extern_class_row(self.db, class).body,
                ClassRowBody::RustType(_)
            ),
        };
        let refusal = if baml_type::type_kind::is_type_kind_class_decl(self.lang(), &class_name) {
            TirTypeError::CannotConstructReflectionKind { class_name }
        } else if let Some(companion) =
            baml_type::type_kind::builtin_companion_of_decl(self.lang(), &class_name)
        {
            TirTypeError::CannotConstructBuiltinCompanion {
                class_name,
                companion,
            }
        } else if is_rust_class {
            // Only the class's own native functions create its state.
            TirTypeError::CannotConstructOpaqueClass { class_name }
        } else {
            return Some((class, class_name, pinned));
        };
        self.report_error(expr, refusal);
        None
    }

    /// One Implements obligation per declared bound of the constructed class's
    /// generic frame.
    fn register_constructed_class_bounds(
        &mut self,
        class: ClassRef<'db>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        let row = match class {
            DeclRef::Source(class) => {
                return self.register_class_bounds(class, instantiation, at);
            }
            DeclRef::External(class) => extern_class_row(self.db, class),
        };
        for (arg, bounds) in instantiation.iter().zip(row.generic_param_bounds) {
            for bound in bounds {
                let bound = InferInterface::from_constraint(bound);
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    substitute_interface_params(&bound, instantiation),
                    at,
                    obligations::GoalPurpose::Bound,
                ));
            }
        }
    }

    /// Reports the fields an object without a spread leaves out: each omitted
    /// slot must admit its `null` initializer.
    fn report_missing_required_object_fields(
        &mut self,
        object: ExprId,
        class_name: &baml_type::DeclName,
        field_types: &[(baml_type::Name, baml_type::Ty)],
        instantiation: &[Ty],
        fields: &[ObjectExprField],
    ) {
        let mut missing = Vec::new();
        for (name, field_ty) in field_types {
            if fields.iter().any(|field| field.name == *name) {
                continue;
            }
            let field_ty = substitute_params(&Ty::from_plain(field_ty), instantiation);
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

    /// The class a written constructor head denotes, wherever it is
    /// declared, with the instantiation an alias pins (`None` when the head
    /// names the class itself and the arguments are the object's own). A
    /// scoped type parameter or a lexical generic parameter shadows every
    /// item and denotes no class; an alias of anything but a class denotes
    /// none either.
    fn constructor_head(
        &mut self,
        object: ExprId,
        type_name: &baml_base::Path,
    ) -> Result<(ClassRef<'db>, Option<Vec<Ty>>), ConstructorMiss> {
        let db = self.db;
        let segments = type_name.segments();
        let head = self.lower.type_path_head(type_name.origin(), segments);
        if self.scoped_type_param_heads(head, segments) {
            return Err(ConstructorMiss::TypeParameter);
        }
        let resolved = self
            .lower
            .resolve_type(head, segments)
            .ok_or(ConstructorMiss::Unresolved)?;
        if let Some(class) = self.declared_class(&resolved) {
            return Ok((class, None));
        }
        let ResolvedTypeAliasInfo {
            params: alias_params,
            bounds: alias_bounds,
            body: alias_value,
        } = self
            .resolved_type_alias_info(&resolved)
            .ok_or(ConstructorMiss::Unresolved)?;
        let short = type_name.leaf().clone();
        let alias_args = if alias_params.is_empty() {
            // A non-generic alias takes no arguments of its own: written ones
            // are an arity error, and the class's come from the alias's body.
            self.check_type_arg_count(object, &short, 0);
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
        let substituted = Ty::from_plain(&alias_value).substitute_bindings(&bindings);
        // A cyclic alias chain never reaches a class.
        let expanded = self.expand_alias_ty(&substituted);
        let InferTy::Class(head, pinned) = expanded.kind() else {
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
        // The plan holds the arguments written for the ALIAS; the value is
        // built with the class's, which its type carries.
        self.result.call_plans.remove(&object);
        class_ref_of(db, head)
            .map(|class| (class, Some(pinned.to_vec())))
            .ok_or(ConstructorMiss::Unresolved)
    }
}
