//! Value paths: locals, items, statics and qualified references.

use super::*;

impl<'db> InferenceContext<'db> {
    /// The one home for value-position path typing (rust-analyzer's
    /// `infer/path.rs` shape): a local/parameter root followed by field
    /// accesses, or a package-level FUNCTION as a first-class value (`let c:
    /// (x: int) -> int throws never = inc;`), instantiated with fresh
    /// variables per generic param. A contextual function type may resolve
    /// those variables; without one, a generic function must be explicitly
    /// specialized before it can become a value.
    /// Constants and enum variants join as later slices land.
    pub(super) fn resolve_value_path(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        segments: &[baml_type::Name],
        expected: &Expectation,
    ) -> Ty {
        let head = self.item_head(expr, segments);
        // A type parameter or scoped `type` binding at the head shadows
        // every item, as in Rust: the path names members of that type
        // variable, never a package's or namespace's items — so below, the
        // head is read as a plain name and no package lane answers.
        let lexical_head = self.scoped_type_param_heads(head, segments);
        let head = if lexical_head { PathHead::Plain } else { head };
        let top_level_let_qualified_item = self.qualified_path_root_is_top_level_let(segments)
            && matches!(
                self.lower.resolve_value(head, segments),
                Some(ResolvedValue::Source(Definition::Function(_)) | ResolvedValue::External(_))
            );
        if self.path_resolves_locally(expr) && !top_level_let_qualified_item {
            // The root resolves through the semantic index; the remaining
            // segments are member accesses (the AST cannot split `b.v` into
            // base+member before name resolution).
            let base_ty = self.infer_path(expr);
            let (ty, members) = self.walk_path_members(expr, base_ty.clone(), &segments[1..]);
            self.write_resolved_path(expr, PathBase::Local, base_ty, members);
            return ty;
        }
        // Tagged-template body params (`prompt`'s `role`/`ctx`): the
        // semantic index cannot register them (the tag is a cross-file
        // item), so they resolve here, shadowing package items exactly as
        // locals do, with the same root + member-access fold.
        if self.template_param_heads(head, segments)
            && let Some(base_ty) = segments
                .first()
                .and_then(|root| self.template_param_ty(root))
        {
            let (ty, members) = self.walk_path_members(expr, base_ty.clone(), &segments[1..]);
            self.write_resolved_path(expr, PathBase::Local, base_ty, members);
            return ty;
        }
        if let Some(ResolvedValue::Source(
            baml_compiler2_hir::contributions::Definition::Function(function),
        )) = self.lower.resolve_value(head, segments)
        {
            let had_context =
                expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
            let signature = function_signature(self.db, function);
            let instantiation: Vec<Ty> = signature
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let data = baml_compiler2_hir::item_data::function_data(self.db, function);
            if data.generic_params.is_empty() {
                // Synthetic callback-effect parameters are inference-only;
                // they do not make an otherwise non-generic function value
                // require explicit specialization.
            } else {
                let user_params = function_user_generic_params(self.db, function, signature);
                let generic_params = user_params
                    .iter()
                    .map(|param| param.name().clone())
                    .collect();
                let specialization_example_is_safe = data
                    .generic_params
                    .iter()
                    .all(|param| param.bounds.is_empty());
                let has_phantom_param = user_params.iter().any(|param| {
                    !signature_mentions_param(
                        callable_signature(self.db, DeclRef::Source(function)),
                        &signature.throws,
                        param,
                    )
                });
                let inference_evidence = user_params
                    .iter()
                    .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                    .collect();
                self.report(PendingDiag::GenericFunctionValueNotSpecialized {
                    expr,
                    name: data.name.clone(),
                    reference: segments
                        .iter()
                        .map(baml_type::Name::as_str)
                        .collect::<Vec<_>>()
                        .join("."),
                    inference_evidence,
                    specialization_args: Some(
                        user_params
                            .iter()
                            .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                            .collect(),
                    ),
                    unconditional: !had_context,
                    had_expected_type: had_context,
                    generic_params,
                    binding_name: initializer_binding_name(body, expr),
                    function_shape: (!has_phantom_param)
                        .then(|| {
                            generic_function_value_shape(
                                &self.viewpoint(),
                                self.db,
                                DeclRef::Source(function),
                                user_params,
                                false,
                                false,
                            )
                        })
                        .flatten(),
                    annotation_ty: (specialization_example_is_safe && !has_phantom_param).then(
                        || {
                            instantiate_callable_signature(
                                self.db,
                                DeclRef::Source(function),
                                &instantiation,
                            )
                        },
                    ),
                    specialization_example_is_safe,
                    specialization_syntax_available: true,
                });
            }
            if !data.generic_params.is_empty() {
                // A function VALUE has no call site to seed its frame: the
                // instantiation inference settles rides with the value, and
                // its bounds are judged where the value is taken, as a
                // call's are at the call.
                self.write_call_type_args(expr, &instantiation, 0);
                self.register_callable_instantiation(
                    DeclRef::Source(function),
                    &instantiation,
                    expr,
                );
            }
            self.write_member_resolution(
                expr,
                MemberResolution::Free {
                    func: DeclRef::Source(function),
                },
            );
            return instantiate_callable_signature(
                self.db,
                DeclRef::Source(function),
                &instantiation,
            );
        }
        if let Some(ResolvedValue::External(function)) = self.lower.resolve_value(head, segments) {
            let had_context =
                expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
            let callable = DeclRef::External(function);
            let row = extern_function_row(self.db, function);
            let instantiation: Vec<Ty> = row
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let user = callable_user_generic_params(self.db, callable);
            if !user.is_empty() {
                let user_params: Vec<_> = user.iter().map(|(param, _)| param.clone()).collect();
                let generic_params = user_params
                    .iter()
                    .map(|param| param.name().clone())
                    .collect();
                let specialization_example_is_safe =
                    user.iter().all(|(_, bounds)| bounds.is_empty());
                let shape_ty =
                    generic_function_value_ty(self.db, callable, &user_params, false, false);
                let has_phantom_param = user_params
                    .iter()
                    .any(|param| !ty_mentions_param(&shape_ty, param));
                let inference_evidence = user_params
                    .iter()
                    .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                    .collect();
                self.report(PendingDiag::GenericFunctionValueNotSpecialized {
                    expr,
                    name: row.name.clone(),
                    reference: segments
                        .iter()
                        .map(baml_type::Name::as_str)
                        .collect::<Vec<_>>()
                        .join("."),
                    inference_evidence,
                    specialization_args: Some(
                        user_params
                            .iter()
                            .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                            .collect(),
                    ),
                    unconditional: !had_context,
                    had_expected_type: had_context,
                    generic_params,
                    binding_name: initializer_binding_name(body, expr),
                    function_shape: (!has_phantom_param)
                        .then(|| {
                            self.viewpoint()
                                .source_text(&rendered_plain(&shape_ty))
                                .ok()
                        })
                        .flatten(),
                    annotation_ty: (specialization_example_is_safe && !has_phantom_param)
                        .then(|| instantiate_callable_signature(self.db, callable, &instantiation)),
                    specialization_example_is_safe,
                    specialization_syntax_available: true,
                });
            }
            if !user.is_empty() {
                // As for a source function value: the instantiation rides
                // with the value, and its bounds are judged here.
                self.write_call_type_args(expr, &instantiation, 0);
                self.register_callable_instantiation(callable, &instantiation, expr);
            }
            self.write_member_resolution(expr, MemberResolution::Free { func: callable });
            return instantiate_callable_signature(self.db, callable, &instantiation);
        }
        // An enum variant as a value (`Shape.Rectangle`) has the variant's
        // literal type, which the same path names as a type. A variant comes
        // before a method of the same name, as it does in a pattern and in a
        // path that goes on (`Shape.Rectangle.area()`).
        if let Some(ty) = self.enum_variant_value(head, segments, Some(expr)) {
            return ty;
        }
        // A type-qualified static as a VALUE (`let f = float.nan;`,
        // `Array.filled`): the same tier the call spellings use, with
        // the own suffix fresh (only a call site can spell turbofish).
        if segments.len() >= 2 {
            let (prefix, member) = segments.split_at(segments.len() - 1);
            if let Some(fn_ty) = self
                .interface_static_value(head, prefix, &member[0], OwnArgs::Fresh, expr, Some(expr))
                .or_else(|| {
                    self.class_static_value(
                        head,
                        prefix,
                        &member[0],
                        OwnArgs::Fresh,
                        expr,
                        Some(expr),
                    )
                })
            {
                return fn_ty;
            }
        }
        // `default.m` as a VALUE: the delegation target as a bound
        // method value (same scoped-receiver rule as the callee road).
        if let [root, member] = segments
            && root.as_str() == "default"
            && let Some(interface_member) = self.default_member(&member.clone())
        {
            return self.interface_member_value(interface_member, expr);
        }
        // Every reading of a type variable's members has declined above
        // (a static through its bound, `T.from_json`): the path names a
        // member the variable does not have — never the package item its
        // spelling would otherwise reach.
        if lexical_head
            && let [root, member, ..] = segments
            && let Some(param) = self
                .scoped_type_param(root)
                .or_else(|| self.lower.lexical_generic(root))
                .cloned()
        {
            self.report(PendingDiag::UnresolvedMember {
                expr,
                base: Ty::from_plain(&baml_type::Ty::TypeVar(param)),
                member: member.clone(),
            });
            return Ty::error();
        }
        // Members of a value that the leading segments name: an enum variant
        // (`Side.Left`), or a global variable, bare (`x`) in its own namespace
        // or qualified from a package head (`root.ns.x`, `dep.x`) anywhere
        // else. Every reading of the whole path runs first (functions, exported
        // values, variants, statics, `default.m`), so a global named like a
        // type never captures its statics: `float.nan` stays the static. A
        // global named like a package is an item of its namespace, and `head`
        // already reads `reflect.x` as that item there, as for any item (#4543).
        if let Some((base, base_ty)) = self.value_base(head, segments) {
            let Some(base_ty) = base_ty else {
                // Recorded without its members: a reference whose type is
                // cyclic is still an edge the initialization-order analysis
                // must see.
                self.write_resolved_path(expr, base, Ty::error(), Vec::new());
                return Ty::error();
            };
            let (ty, members) =
                self.walk_path_members(expr, base_ty.clone(), &segments[base.written_segments()..]);
            self.write_resolved_path(expr, base, base_ty, members);
            return ty;
        }
        // A name that RESOLVES to a definition kind this road doesn't
        // type (a global whose initializer is missing or untyped) is not
        // unresolved - it stays the silent sentinel it always was.
        if self.lower.resolve_value(head, segments).is_none() {
            // When a proper prefix resolves (`baml.media.Image.missing`
            // has the valid type `baml.media.Image`), the segment AFTER
            // the longest valid prefix is what failed - report it alone,
            // not the whole dotted path (TIR's first-invalid-segment
            // rule). A path with no valid prefix reports in full.
            let failed = (1..segments.len()).rev().find_map(|cut| {
                let prefix = &segments[..cut];
                (self.lower.resolve_type_definition(head, prefix).is_some()
                    || self
                        .lower
                        .resolve_exported_type_definition(head, prefix)
                        .is_some()
                    || self.lower.resolve_value(head, prefix).is_some())
                .then(|| segments[cut].clone())
            });
            // A served dependency answers from its interface alone
            // (`LowerCtx::resolve_value`), and that interface cannot tell a
            // declaration it does not carry from a misspelling — so a path
            // into a served package that names nothing reports exactly as
            // the source lane reports it, never under a lane-dependent code.
            // (A dedicated "declared but not exported" report needs the
            // interface to carry those names.)
            // The whole path names nothing: when it is a path this package
            // would spell `root.…`, say so.
            let suggestions = match &failed {
                Some(_) => Box::default(),
                None => self.lower.value_suggestions(segments),
            };
            let name = failed.unwrap_or_else(|| dotted(segments));
            if let Some(package) = self.lower.package_shadowed_by_item(head, segments) {
                self.report_error(expr, TirTypeError::ItemShadowsPackage { name: package });
            }
            if let Some(shorthand_name) = self.property_shorthand_values.get(&expr).cloned() {
                let locals = self.local_binding_names_at(expr);
                let suggestions =
                    crate::diagnostics::similar_name_suggestions(&shorthand_name, locals.iter());
                self.report_error(
                    expr,
                    TirTypeError::UnresolvedPropertyShorthand {
                        name: shorthand_name,
                        suggestions,
                    },
                );
            } else {
                self.report_error(expr, TirTypeError::UnresolvedName { name, suggestions });
            }
        }
        Ty::error()
    }

    /// The own-generic slots of a member spelled at `anchor`: written at a
    /// call site, or fresh for a value reference. A fresh slot nothing
    /// solves is E0002 at the anchor - this lane is reachable from a CALL
    /// too, since a consumed type-arg channel (`Bin<int>.pick()`, and
    /// equally the turbofish `Bin.pick<int>()`, which the channel cannot
    /// distinguish from it) hands the written args to the CLASS frame and
    /// leaves the member's own generics with no written source at all.
    pub(super) fn own_instantiation_with_bounds(
        &mut self,
        own: OwnArgs,
        params: &[baml_type::ParamTy],
        callee: &baml_type::Name,
        anchor: ExprId,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        match own {
            OwnArgs::Call(call) => {
                self.instantiation_args_at_offset(call, 0, params, Some(callee), position)
            }
            OwnArgs::CallSkip(call, skip) => {
                self.instantiation_args_at_offset(call, skip, params, Some(callee), position)
            }
            OwnArgs::Fresh => params
                .iter()
                .map(|param| self.fresh_required_arg(param, anchor))
                .collect(),
        }
    }

    /// TIER: an ITEM PROJECTION - the `(Self type, interface, item)` triple,
    /// with either half optionally left to inference. The spellings differ
    /// only in which halves are written:
    ///
    /// | spelling            | `qself`  | `qualifier` |
    /// |---------------------|----------|-------------|
    /// | `Interface.item`    | inferred | written     |
    /// | `(Base as I).item`  | written  | written     |
    ///
    /// `Self` is slot 0 of an interface method's generic frame
    /// (`lower::interface_frame`). A written `qself` PINS it; an inferred one
    /// leaves a fresh variable whose implements-bound rides along through
    /// `function_generic_bounds` and is discharged by the call's arguments.
    /// That one slot is the entire difference between the spellings - which
    /// is why they are one tier and not two.
    ///
    /// A turbofish binds the slots AFTER `Self`: the method's own generics
    /// and the interface's, never `Self` itself, which has its own written
    /// position in the qualified spelling and is inferred in the other.
    ///
    /// The receiver is never bound: `self` stays the written first argument,
    /// the UFCS shape `Type.method(recv, ..)` already uses.
    pub(super) fn item_projection_value(
        &mut self,
        interface: InterfaceRef<'db>,
        written: Option<&WrittenQualifier>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let qself = written.and_then(|written| written.qself.as_ref());
        // The interface's own declaration of `member` (required and default
        // alike), its frame, the interface's declared generic count, and the
        // interface's head, wherever the interface is declared. The frame is
        // `[Self] ++ interface generics ++ the method's own generics`
        // (`lower::interface_frame`) in both lanes: an exported row's own
        // generics keep their frame indices and its owner frame is the
        // interface's (`extern_owner_generics`).
        let (method, frame, pinned, iface_qtn): (
            FunctionRef<'db>,
            std::borrow::Cow<'db, [baml_type::ParamTy]>,
            usize,
            baml_type::DeclName,
        ) = match interface {
            DeclRef::Source(interface) => {
                let method = self.interface_method_loc(interface, member)?;
                (
                    DeclRef::Source(method),
                    std::borrow::Cow::Borrowed(
                        function_signature(self.db, method)
                            .generic_params
                            .as_slice(),
                    ),
                    baml_compiler2_hir::item_data::interface_data(self.db, interface)
                        .generic_params
                        .len(),
                    crate::interfaces::interface_loc_qtn(self.db, interface).unwrap_or_else(|| {
                        unreachable!("a resolved interface item has a source QTN")
                    }),
                )
            }
            DeclRef::External(interface) => {
                let method = extern_interface_method(self.db, interface.head(self.db), member)?;
                (
                    DeclRef::External(method),
                    callable_generic_frame(self.db, DeclRef::External(method)).params,
                    crate::extern_loc::extern_interface_row(self.db, interface)
                        .generic_params
                        .len(),
                    interface.head(self.db).clone(),
                )
            }
        };
        let Some((self_param, after_self)) = frame.split_first() else {
            unreachable!("an interface method's generic frame always opens with `Self`")
        };
        debug_assert_eq!(
            self_param.name().as_str(),
            "Self",
            "interface method frame must open with the `Self` slot"
        );

        // A written qualifier realizes the interface generics group and it
        // is PINNED from it: `Conv<int>` and `Conv<string>` are different
        // interfaces a type may implement both of, so leaving their slots to
        // inference would let two calls in one body unify against the same
        // hole. Associated types are not slots - signature references to
        // them are projections over `Self`, reduced once `Self` is known.
        // The frame appends the method's own generics after the two groups,
        // so it is always at least this long.
        debug_assert!(
            pinned <= after_self.len(),
            "interface method frame is shorter than the interface it was built from"
        );
        // The clamp is an explicitly-marked release-mode net for that
        // invariant, never a resolution strategy: `debug_assert` above fails
        // the tests if it is ever load-bearing.
        let (frame_params, own_params) = after_self.split_at(pinned.min(after_self.len()));

        let mut instantiation = Vec::with_capacity(frame.len());
        let self_slot = match qself {
            Some(written) => written.clone(),
            None => self.fresh_required_arg(self_param, anchor),
        };
        // Guards on the `Self` slot, deferred until inference resolves it
        // (the inferred spelling only pins `Self` through the arguments):
        // an ERASED `Self` — an interface-existential or a union — is
        // admitted only where the one-`Self` rule lets the call dispatch on
        // it (`callable_self_dispatch`): the one required `Self`-typed
        // parameter, wherever it is declared, from whose runtime type the VM
        // derives `Self`. The receiver is not special here — `self` is just
        // such a parameter. An UNRESOLVED `Self` is a hard error: rustc's
        // E0790, whose fix is the fully-qualified spelling.
        let dispatch = crate::callable::callable_self_dispatch(self.db, method);
        let iface_ref = InferInterface::new(
            iface_qtn.clone(),
            // The WRITTEN/alias-carried arguments: `Conv<int>` and `Conv<string>`
            // are different interfaces, so a message naming a bare `Conv` would
            // not say which one the reference meant. Empty for the inferred
            // spelling, which wrote none. Associated types stay empty — they
            // are determined rather than written, and naming them would
            // over-specify the message.
            written.map_or_else(Box::default, |written| {
                written.generics.iter().cloned().collect()
            }),
            Box::new([]),
        );
        self.report(PendingDiag::ItemProjectionSelfSlot {
            expr: anchor,
            var: self_slot.clone(),
            interface: iface_ref,
            member: member.clone(),
            dispatch,
            value_position: matches!(own, OwnArgs::Fresh),
        });
        instantiation.push(self_slot);
        for (index, param) in frame_params.iter().enumerate() {
            // Realized generics first (from a written qualifier or an interface
            // alias); an unrealized slot (the bare `Interface.item` spelling,
            // which has no subject to realize against) stays a fresh variable
            // the call's arguments solve.
            // The pinned group IS the declared generics — associated types
            // are not frame slots, so the index maps 1:1; a realization that
            // comes up short leaves the slot fresh.
            let realized_arg = written.and_then(|written| written.generics.get(index).cloned());
            instantiation.push(match realized_arg {
                Some(arg) => arg,
                None => self.fresh_required_arg(param, anchor),
            });
        }
        // The slot's interface at the frame's generics group (`Self` is slot 0).
        let view = InferInterface::new(iface_qtn.clone(), instantiation[1..].into(), Box::new([]))
            .existential();
        let own_args = self.own_instantiation_with_bounds(
            own,
            own_params,
            member,
            anchor,
            crate::lower::TypePosition::Existential,
        );
        instantiation.extend(own_args);
        if let Some((call, skip)) = own.call_with_skip() {
            instantiation = self.write_call_type_args_with_skip(call, &instantiation, 0, skip);
        } else {
            // A VALUE reference has no call site, but MIR still needs the
            // (eventually solved) frame to resolve the callable — record
            // it as a plan keyed by the reference expression itself, the
            // same channel a call's instantiation rides. Writeback
            // grounds it once inference finishes.
            let plan = self.result.call_plans.entry(anchor).or_default();
            plan.type_args.clone_from(&instantiation);
            plan.own_offset = 0;
        }
        let self_pins = written
            .filter(|written| !written.associated_types.is_empty())
            .map(|written| (&iface_qtn, written.associated_types.as_slice()));
        self.register_callable_instantiation_with_self_pins(
            method,
            &instantiation,
            anchor,
            self_pins,
        );
        if let Some(record_at) = record_at {
            // The slot is what is statically known - interface plus member -
            // recorded for default and required methods alike, and UNBOUND:
            // every spelling of this tier is type-rooted, so `self` (when the
            // method takes one) is the written first argument. Resolving the
            // slot to a concrete impl is downstream's job: the VM keys on the
            // receiver's runtime type and caches the target. A written `Self`
            // narrows WHICH interface slot, never who answers it.
            self.write_member_resolution(
                record_at,
                MemberResolution::Method {
                    callee: MethodCallee::Virtual {
                        interface,
                        view,
                        method: member.clone(),
                    },
                    receiver: Receiver::Unbound,
                },
            );
        }
        Some(instantiate_callable_signature(
            self.db,
            method,
            &instantiation,
        ))
    }

    /// The `(Base as I).item` spelling: both halves written. Validates them
    /// and hands the same tier its pinned `Self`.
    ///
    /// This is the only spelling that reaches two otherwise-unreachable
    /// members - one declared by several implemented interfaces (the bare
    /// `base.item` is E0121-ambiguous), and one whose `Self` appears in a
    /// parameter (the existential `base.upcast<I>().item` is object-safety
    /// rejected, and a written `Self` removes the need for a receiver).
    pub(super) fn qualified_path_value(
        &mut self,
        expr: ExprId,
        member: &baml_type::Name,
        own: OwnArgs,
        record_at: Option<ExprId>,
    ) -> Ty {
        let Some(anchors) = self.type_refs.qualified_path_anchors.get(&expr).copied() else {
            // The parser builds this node only with both halves present, so a
            // missing anchor is a malformed body, already reported upstream.
            return Ty::error();
        };
        let member = member.clone();

        let lower = |this: &mut Self, type_ref, position| {
            let (ty, diagnostics) =
                this.lower_body_type_ref_at(type_ref, position, crate::lower::HolePolicy::Allowed);
            this.queue_body_lowering_diagnostics(diagnostics);
            this.check_body_type_ref_wf(type_ref, &ty);
            this.reject_expr_position_holes(&ty, expr)
        };
        let qself = lower(self, anchors.qself, crate::lower::TypePosition::Existential);
        // The qualifier is a CONSTRAINT HEAD, not an existential: its
        // associated types are determined by `Self` and need not be written,
        // exactly as in a bound (`T extends I`). The existential position's
        // pin-them-all demand would reject `(int as I)` for any interface
        // with an associated type.
        let interface = lower(
            self,
            anchors.interface,
            crate::lower::TypePosition::ConstraintHead,
        );
        if qself.has_error() || interface.has_error() {
            return Ty::error();
        }
        // The interface-view gate is a STRUCTURE demand, as it is for
        // `.upcast<I>()`: an alias naming an interface answers as the interface.
        let interface = self.expand_alias_ty(&interface);
        let Some(qualifier) = InferInterface::of_ty(&interface) else {
            self.report(PendingDiag::QualifierNotInterface {
                expr,
                target: interface,
            });
            return Ty::error();
        };
        let qself = self.structurally_resolve(&qself);
        // Determination runs the impl matcher and the canonical algebra,
        // neither of which admits an unresolved inference variable. Both
        // halves are WRITTEN types, ground at lowering — the only way a
        // variable survives to here is a written hole (`(Wrapper<_> as I).m`)
        // that `reject_expr_position_holes` already reported and replaced with
        // a fresh var. So this bail never introduces a silent `Ty::error()`:
        // the diagnostic invariant is upheld by construction, and the assert
        // pins that reading.
        if qself.has_infer() || interface.has_infer() {
            debug_assert!(
                self.journals
                    .pending_diags
                    .contains(&PendingDiag::Final(TirDiagnostic::error(
                        expr,
                        TirTypeError::CannotInferType
                    ))),
                "an inference variable in a written qualifier must come from a reported hole"
            );
            return Ty::error();
        }

        // Which half is at fault, from the SHARED determination road: the
        // qualifier must be an interface `qself` implements, and it must
        // declare `member` DIRECTLY (`requires` is a bound, not inheritance).
        // Written generic arguments are load-bearing here - `Bar<int>` and
        // `Bar<string>` are different interfaces and a type may implement
        // both - while associated types need not be written, being uniquely
        // determined once `Self` is known.
        let qself_plain = self.materialize_ty(&qself);
        let interface_plain = self.materialize_ty(&interface);
        let (determination, diagnostics) = crate::interfaces::determine_member_interface_with_facts(
            self.db,
            self.viewer(),
            &self.facts,
            &qself_plain,
            Some(interface_plain),
            &member,
            crate::interfaces::MemberNamespace::Value,
        );
        for error in diagnostics {
            self.report_error(anchors.interface, error);
        }
        let unresolved_member = |this: &mut Self| {
            if !this.suppressed(Suppress::MemberProbe) {
                this.report(PendingDiag::UnresolvedMember {
                    expr,
                    base: interface.clone(),
                    member: member.clone(),
                });
            }
            Ty::error()
        };
        let realized = match determination {
            crate::interfaces::Determination::Determined(realized) => realized,
            crate::interfaces::Determination::SubjectDoesNotImplementQualifier { .. } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::DoesNotImplement {
                        expr,
                        value: qself,
                        interface,
                        required_for: Vec::new(),
                    });
                }
                return Ty::error();
            }
            crate::interfaces::Determination::Undeclared { .. }
            | crate::interfaces::Determination::Ambiguous(_)
            | crate::interfaces::Determination::InvalidBase => return unresolved_member(self),
            // An already-poisoned input was reported where it was lowered.
            crate::interfaces::Determination::Poisoned => return Ty::error(),
        };

        // Determination proved the member exists in the VALUE namespace, so
        // a miss below it is a FIELD, which has no static spelling - reading
        // one needs a receiver to read it from.
        let Some(interface) = self.interface_ref_for(&qualifier.name) else {
            return unresolved_member(self);
        };
        self.item_projection_value(
            interface,
            Some(&WrittenQualifier {
                qself: Some(qself),
                generics: realized.generics.iter().map(Ty::from_plain).collect(),
                associated_types: Vec::new(),
            }),
            &member,
            own,
            expr,
            record_at,
        )
        .unwrap_or_else(|| unresolved_member(self))
    }

    /// The interface a qualified type name denotes, wherever it is declared.
    pub(super) fn interface_ref_for(&self, qtn: &baml_type::DeclName) -> Option<InterfaceRef<'db>> {
        match self.facts.definition_of(qtn) {
            Some(baml_compiler2_hir::contributions::Definition::Interface(loc)) => {
                Some(DeclRef::Source(loc))
            }
            Some(_) => None,
            None => crate::extern_loc::mounted_interface_loc(self.db, qtn).map(DeclRef::External),
        }
    }

    /// The interface's method item named `member`. Required and default
    /// methods alike - they are one item kind.
    pub(super) fn interface_method_loc(
        &self,
        interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
        member: &baml_type::Name,
    ) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
        baml_compiler2_hir::item_data::interface_data(self.db, interface)
            .methods
            .iter()
            .copied()
            .find(|&method| {
                baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
            })
    }

    /// The `Interface.item` spelling: the interface is written, `Self` is
    /// inferred from the call's arguments. Bounds register at the
    /// instantiation, whatever the spelling.
    pub(super) fn interface_static_value(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let (interface, pinned, consumed) =
            self.interface_static_method(head, prefix, member, own, anchor)?;
        let own = match (own, consumed) {
            (OwnArgs::Call(call), skip) if skip > 0 => OwnArgs::CallSkip(call, skip),
            (own, _) => own,
        };
        self.item_projection_value(interface, pinned.as_ref(), member, own, anchor, record_at)
    }

    /// TIER: a class-qualified static (`Array.filled`, `float.nan`,
    /// alias and keyword qualifiers included). The class prefix takes
    /// the qualifier's pinned args when it carries them (an alias
    /// expansion), else fresh vars; the own suffix follows `own`.
    /// `record_at` keys the recorded resolution (the callee expression
    /// for calls; recording lives here because the tier is where the
    /// method is known - r-a's path inference records its resolutions
    /// the same way, deep in the resolving fn).
    pub(super) fn class_static_value(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        // The qualifier is resolved ONCE, to the class it denotes wherever
        // that class is declared; each tier below then reads that class.
        let Some((class, pinned, consumed)) = self.static_class_for(head, prefix, own, anchor)
        else {
            let written = self.lower_scoped_type_path(head, prefix);
            if written.contains_error() {
                return None;
            }
            let target = crate::impls::interned_ty(&crate::lower::reject_holes(&written));
            return self.impl_static_value(target, member, own, anchor, record_at);
        };
        let own = match (own, consumed) {
            (OwnArgs::Call(call), skip) if skip > 0 => OwnArgs::CallSkip(call, skip),
            (own, _) => own,
        };
        // When a single-segment compiler alias (`set`) is shadowed by a
        // top-level value binding (`const set: int[] = [1]`), static
        // constructors (`set.from(...)`, `set.new()`) still resolve to the
        // alias class, while instance methods (`set.length()`) fall through
        // to the global receiver instead of being hijacked as UFCS calls.
        let static_only = matches!(
            prefix,
            [single] if baml_type::compiler_aliases::by_spelling(single.as_str()).is_some()
        ) && self.lower.resolve_type(head, prefix).is_none()
            && self.lower.resolve_value(head, prefix).is_some();
        if static_only && self.class_method_takes_self(class, member) {
            return None;
        }
        let inherent = match class {
            DeclRef::Source(class) => self.source_class_static_value(
                class,
                pinned.clone(),
                member,
                own,
                anchor,
                record_at,
            ),
            DeclRef::External(class) => self.extern_class_static_value(
                class,
                pinned.clone(),
                member,
                own,
                anchor,
                record_at,
            ),
        };
        if inherent.is_some() {
            return inherent;
        }
        if static_only {
            return None;
        }
        // TIER: a type-qualified implements-block member on a class, wherever
        // it is declared - the bare spelling of the `(C as I).item` projection
        // with the interface INFERRED.
        self.class_impl_static_value(class, pinned, member, own, anchor, record_at)
    }

    /// Whether inherent method `member` on `class` takes a `self` receiver.
    pub(super) fn class_method_takes_self(
        &self,
        class: ClassRef<'db>,
        member: &baml_type::Name,
    ) -> bool {
        match class {
            DeclRef::Source(class) => baml_compiler2_hir::item_data::class_data(self.db, class)
                .methods
                .iter()
                .copied()
                .find(|&method| {
                    baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
                })
                .is_some_and(|method| {
                    function_signature(self.db, method)
                        .params
                        .first()
                        .is_some_and(|p| p.name.as_str() == "self")
                }),
            DeclRef::External(class) => extern_class_method(self.db, class.head(self.db), member)
                .is_some_and(|method| {
                    extern_function_row(self.db, method)
                        .params
                        .first()
                        .is_some_and(|p| p.name.as_deref() == Some("self"))
                }),
        }
    }

    /// The inherent tier of [`Self::class_static_value`] for a class served
    /// from its package's interface: the method's exported row.
    pub(super) fn extern_class_static_value(
        &mut self,
        class: crate::extern_loc::ExternClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let method = extern_class_method(self.db, class.head(self.db), member)?;
        let callable = DeclRef::External(method);
        let row = extern_function_row(self.db, method);
        let frame = callable_generic_frame(self.db, callable).params;
        let position = if self.is_reflect_package_function_lookup(callable) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        let (instantiation, own_offset) = match (own, pinned) {
            (OwnArgs::Call(call), Some(owner_args)) => {
                let own_args = self.instantiation_args_at_offset(
                    call,
                    0,
                    &row.generic_params,
                    Some(member),
                    position,
                );
                let own_offset = owner_args.len();
                let mut instantiation = owner_args;
                instantiation.extend(own_args);
                (instantiation, own_offset)
            }
            (OwnArgs::CallSkip(call, skip), Some(owner_args)) => {
                let own_args = self.instantiation_args_at_offset(
                    call,
                    skip,
                    &row.generic_params,
                    Some(member),
                    position,
                );
                let own_offset = owner_args.len();
                let mut instantiation = owner_args;
                instantiation.extend(own_args);
                (instantiation, own_offset)
            }
            (OwnArgs::Call(call), None) => {
                let instantiation =
                    self.instantiation_args_at(call, &frame, Some(member), position);
                (instantiation, 0)
            }
            (OwnArgs::CallSkip(call, skip), None) => {
                let instantiation =
                    self.instantiation_args_at_offset(call, skip, &frame, Some(member), position);
                (instantiation, 0)
            }
            (OwnArgs::Fresh, Some(mut owner_args)) => {
                owner_args.extend(
                    row.generic_params
                        .iter()
                        .map(|param| self.fresh_required_arg(param, anchor)),
                );
                let offset = owner_args.len() - row.generic_params.len();
                (owner_args, offset)
            }
            (OwnArgs::Fresh, None) => (
                frame
                    .iter()
                    .map(|param| self.fresh_required_arg(param, anchor))
                    .collect(),
                0,
            ),
        };
        let instantiation = if let Some((call, skip)) = own.call_with_skip() {
            let instantiation =
                self.write_call_type_args_with_skip(call, &instantiation, own_offset, skip);
            self.register_callable_instantiation(callable, &instantiation, anchor);
            instantiation
        } else {
            if !instantiation.is_empty() {
                // As for a source static method value: the whole frame
                // rides with the value.
                self.write_call_type_args(anchor, &instantiation, 0);
            }
            instantiation
        };
        if let Some(record_at) = record_at {
            self.write_member_resolution(
                record_at,
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(callable),
                    receiver: Receiver::Unbound,
                },
            );
        }
        Some(instantiate_callable_signature(
            self.db,
            callable,
            &instantiation,
        ))
    }

    /// The impl tier of [`Self::class_static_value`]: `C.item` /
    /// `C<args>.item` where `item` lives in an implements block (in-class or
    /// free alike - the block spelling is metadata, not semantics). Mirrors
    /// [`Self::qualified_path_value`] with the qualifier inferred: the
    /// determination must be UNIQUE - two declaring interfaces need the
    /// `(C as I).item` spelling (E0121's rule) - and the resolved member
    /// types exactly as the qualified spelling would, so self-less statics
    /// dispatch type-keyed and UFCS methods keep `self` as the written
    /// first argument.
    ///
    /// The receiver must be GROUND before determination runs (the impl
    /// matcher admits no inference variables), so the class arguments come
    /// only from the spelling: an alias expansion's pinned args, the hoisted
    /// receiver args (`Bin<int>.build(2)` - BEP-039 moves `<int>` onto the
    /// call channel), or an empty frame. A generic class with no written
    /// arguments does not reach this tier - which interface declares the
    /// member could depend on the very arguments inference has not solved.
    pub(super) fn class_impl_static_value(
        &mut self,
        class: ClassRef<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let frame = self.class_ref_generic_frame(class);
        // The class arguments and whether the call's written type-arg channel
        // was consumed for them (the hoisted-receiver-args spelling).
        let (args, channel_consumed) = match pinned {
            Some(args) => (args, false),
            None if frame.is_empty() => (Vec::new(), false),
            None => {
                let OwnArgs::Call(call) = own else {
                    return None;
                };
                let written = self.type_refs.expr_type_args.get(&call)?.clone();
                // The whole prefix must be written and static: a partial or
                // runtime instantiation cannot ground the receiver here.
                if written.len() != frame.len() {
                    return None;
                }
                // Lowered WITHOUT call-plan slot recording: these args live
                // inside the `Self` template, and the interface-item road
                // reads recorded slots as the method's OWN suffix.
                let args: Vec<Ty> = written
                    .iter()
                    .map(|type_ref| {
                        let (lowered, diagnostics) = self.lower_body_type_ref_at(
                            *type_ref,
                            crate::lower::TypePosition::Existential,
                            crate::lower::HolePolicy::Allowed,
                        );
                        self.queue_body_lowering_diagnostics(diagnostics);
                        self.check_body_type_ref_wf(*type_ref, &lowered);
                        self.reject_expr_position_holes(&lowered, anchor)
                    })
                    .collect();
                (args, true)
            }
        };
        let qself = crate::lower::class_ty(self.lang(), self.class_ref_name(class), args);
        let own = if channel_consumed {
            OwnArgs::Fresh
        } else {
            own
        };
        self.impl_static_value(qself, member, own, anchor, record_at)
    }

    pub(super) fn impl_static_value(
        &mut self,
        qself: Ty,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        if qself.has_infer() || qself.has_error() {
            return None;
        }
        // In an expression `Side.Left` is a value, so a member after it is the
        // value's. A variant's type has no statics of its own.
        if matches!(qself.kind(), InferTy::EnumVariant(..)) {
            return None;
        }
        let (determination, _) = crate::interfaces::determine_member_interface_with_facts(
            self.db,
            self.viewer(),
            &self.facts,
            &rendered_plain(&qself),
            None,
            member,
            crate::interfaces::MemberNamespace::Value,
        );
        let realized = match determination {
            crate::interfaces::Determination::Determined(realized) => realized,
            crate::interfaces::Determination::Ambiguous(candidates) => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: anchor,
                        base: qself,
                        member: member.clone(),
                        sources: candidates
                            .iter()
                            .map(|iface| {
                                InferInterface::new(
                                    iface.name.clone(),
                                    iface.generics.iter().map(Ty::from_plain).collect(),
                                    iface
                                        .associated_types
                                        .iter()
                                        .map(|(name, ty)| (name.clone(), Ty::from_plain(ty)))
                                        .collect(),
                                )
                            })
                            .collect(),
                        is_field: false,
                        includes_inherent: false,
                    });
                }
                return Some(Ty::error());
            }
            crate::interfaces::Determination::Undeclared { .. }
            | crate::interfaces::Determination::SubjectDoesNotImplementQualifier { .. }
            | crate::interfaces::Determination::InvalidBase
            | crate::interfaces::Determination::Poisoned => return None,
        };
        let interface = self.interface_ref_for(&realized.name)?;
        self.item_projection_value(
            interface,
            Some(&WrittenQualifier {
                qself: Some(qself),
                generics: realized.generics.iter().map(Ty::from_plain).collect(),
                associated_types: Vec::new(),
            }),
            member,
            own,
            anchor,
            record_at,
        )
    }

    pub(super) fn source_class_static_value(
        &mut self,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let method = baml_compiler2_hir::item_data::class_data(self.db, class)
            .methods
            .iter()
            .copied()
            .find(|&method| {
                baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
            })?;
        let signature = function_signature(self.db, method);
        let frame = crate::lower::class_generic_frame(self.db, class);
        let position = if self.is_reflect_package_function_lookup(DeclRef::Source(method)) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        // An unbound/static class method supplies the whole declared frame at
        // the call site: owner params first, then function params (TIR's
        // `UnboundMethod` rule). An alias-qualified class already pins the
        // owner prefix, so only the method suffix remains writable.
        let (instantiation, own_offset) = match pinned {
            Some(owner_args) => {
                let own_params = &signature.generic_params[frame.len()..];
                let mut instantiation = owner_args;
                instantiation.extend(
                    self.own_instantiation_with_bounds(own, own_params, member, anchor, position),
                );
                (instantiation, frame.len())
            }
            None => (
                self.own_instantiation_with_bounds(
                    own,
                    &signature.generic_params,
                    member,
                    anchor,
                    position,
                ),
                0,
            ),
        };
        if let Some((call, skip)) = own.call_with_skip() {
            let instantiation =
                self.write_call_type_args_with_skip(call, &instantiation, own_offset, skip);
            self.register_callable_instantiation(DeclRef::Source(method), &instantiation, anchor);
            if let Some(record_at) = record_at {
                self.write_member_resolution(
                    record_at,
                    MemberResolution::Method {
                        callee: MethodCallee::Inherent(DeclRef::Source(method)),
                        receiver: Receiver::Unbound,
                    },
                );
            }
            return Some(instantiate_callable_signature(
                self.db,
                DeclRef::Source(method),
                &instantiation,
            ));
        }
        self.register_callable_instantiation(DeclRef::Source(method), &instantiation, anchor);
        if !instantiation.is_empty() {
            // A static method VALUE has no receiver and no call site: its
            // whole frame (owner prefix included) rides with the value.
            self.write_call_type_args(anchor, &instantiation, 0);
        }
        if let Some(record_at) = record_at {
            self.write_member_resolution(
                record_at,
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(DeclRef::Source(method)),
                    receiver: Receiver::Unbound,
                },
            );
        }
        Some(instantiate_callable_signature(
            self.db,
            DeclRef::Source(method),
            &instantiation,
        ))
    }

    /// TIER: an enum variant value (`Shape.Rectangle`) - the singleton
    /// literal type, the same product the type position gives.
    /// `record_at` keys the recorded resolution (r-a's deep-recording
    /// discipline, as in `class_static_value`).
    pub(super) fn enum_variant_value(
        &mut self,
        head: PathHead,
        segments: &[baml_type::Name],
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let (enum_loc, variant) = self.enum_variant_at(head, segments)?;
        let ty = self.variant_ty(enum_loc, &variant);
        if let Some(record_at) = record_at {
            self.write_member_resolution(
                record_at,
                MemberResolution::Variant { enum_loc, variant },
            );
        }
        Some(ty)
    }

    /// The enum variant the whole of `segments` names.
    pub(super) fn enum_variant_at(
        &mut self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> Option<(crate::extern_loc::EnumRef<'db>, Name)> {
        if segments.len() < 2 {
            return None;
        }
        let baml_type::LoweringTy::EnumVariant(name, variant) =
            self.lower_scoped_type_path(head, segments)
        else {
            return None;
        };
        Some((crate::layout::enum_ref_of(self.db, &name)?, variant))
    }

    /// The type of one variant's value as a path writes it: fresh, so it
    /// widens to its enum where a fresh literal widens to its primitive.
    pub(super) fn variant_ty(
        &self,
        enum_loc: crate::extern_loc::EnumRef<'db>,
        variant: &Name,
    ) -> Ty {
        Ty::intern(InferTy::FreshEnumVariant(
            crate::layout::enum_head(self.db, enum_loc),
            variant.clone(),
        ))
    }

    /// The `MemberAccess` spelling of a type-qualified callee uses the
    /// same interface, inherent, and impl lookup as a path spelling.
    pub(super) fn type_qualified_member_callee(
        &mut self,
        call: ExprId,
        _base_expr: ExprId,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        record_at: ExprId,
    ) -> Option<Ty> {
        let own = OwnArgs::Call(call);
        self.interface_static_value(head, prefix, member, own, call, Some(record_at))
            .or_else(|| self.class_static_value(head, prefix, member, own, call, Some(record_at)))
            .or_else(|| {
                let mut full = prefix.to_vec();
                full.push(member.clone());
                self.enum_variant_value(head, &full, Some(record_at))
            })
    }

    /// The class owning a TYPE-QUALIFIED static path's members: a
    /// resolved class path (`Array.filled`, `baml.Array.generate`), or a
    /// primitive KEYWORD head (`float.nan()`, `int.max_value()`) mapped
    /// through the language's builtin-class correspondence - the same
    /// rule the S11 receiver-class table applies to VALUES, applied to
    /// the written primitive name (`float`'s statics live on
    /// `class baml.Float`).
    /// A `None` args component means the qualifier wrote no
    /// instantiation (a bare class path - the call site fills fresh
    /// vars); `Some` pins it (an alias expansion carries its target's
    /// args).
    pub(super) fn static_class_for(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        own: OwnArgs,
        anchor: ExprId,
    ) -> Option<(ClassRef<'db>, Option<Vec<Ty>>, usize)> {
        use baml_compiler2_hir::contributions::Definition;

        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        if self.scoped_type_param_heads(head, prefix) {
            return None;
        }
        let resolved = self.lower.resolve_type(head, prefix);
        let alias_info = match resolved {
            Some(ResolvedTypeDefinition::Source(Definition::Class(class))) => {
                return Some((DeclRef::Source(class), None, 0));
            }
            Some(ResolvedTypeDefinition::Exported(ref exported))
                if matches!(exported.as_ref(), ExportedType::Class { .. }) =>
            {
                let ExportedType::Class { qtn, .. } = exported.as_ref() else {
                    unreachable!()
                };
                if let Some(class) = mounted_class_loc(self.db, qtn) {
                    return Some((DeclRef::External(class), None, 0));
                }
                None
            }
            Some(ref def) => self
                .resolved_type_alias_info(def)
                .filter(|info| !info.params.is_empty()),
            None => {
                // Generic class aliases like `set` -> `baml.Set<T>` resolve
                // unpinned so static calls (`set.new<int>()`, `set.from([...])`,
                // `set<int>.new()`) instantiate the class's generic parameter
                // at the call site.
                if let [single] = prefix
                    && let Some(alias) = baml_type::compiler_aliases::by_spelling(single.as_str())
                    && matches!(
                        alias.construction,
                        baml_type::compiler_aliases::Construction::Class
                    )
                    && alias.arity > 0
                    && let Some(name) = alias.definition.and_then(|d| d.decl_name(self.lang()))
                {
                    let probe = Ty::intern(baml_type::interned::InferTy::Class(name, [].into()));
                    if let Some((class_ref, _)) = self.class_ref_for_ty(&probe) {
                        return Some((class_ref, None, 0));
                    }
                }
                None
            }
        };
        if let Some(alias_info) = alias_info {
            let (_, target, consumed) = self.instantiate_qualifier_generic_alias(
                alias_info,
                prefix,
                own,
                anchor,
                |this, probed| {
                    this.class_ref_for_ty(probed)
                        .map(|(class_ref, _)| class_ref)
                },
            )?;
            let (class_ref, pinned) = self.class_ref_for_ty(&target)?;
            return Some((class_ref, Some(pinned), consumed));
        }
        let ty = self.static_qualifier_ty(head, prefix)?;
        let (class_ref, args) = self.class_ref_for_ty(&ty)?;
        Some((class_ref, Some(args), 0))
    }

    pub(super) fn class_ref_for_ty(&self, ty: &Ty) -> Option<(ClassRef<'db>, Vec<Ty>)> {
        if let Some((class, args)) = crate::method_resolution::receiver_class(&self.facts, ty, 8) {
            return Some((DeclRef::Source(class), args));
        }
        let (qtn, args) = crate::method_resolution::external_class_for_type(&self.facts, ty, 8)?;
        let class = mounted_class_loc(self.db, &qtn)?;
        Some((DeclRef::External(class), args))
    }

    /// A class's generic frame, wherever it is declared.
    pub(super) fn class_ref_generic_frame(&self, class: ClassRef<'db>) -> Vec<baml_type::ParamTy> {
        match class {
            DeclRef::Source(class) => crate::lower::class_generic_frame(self.db, class),
            DeclRef::External(class) => extern_class_row(self.db, class).generic_params.to_vec(),
        }
    }

    /// A class's head, wherever it is declared.
    pub(super) fn class_ref_name(&self, class: ClassRef<'db>) -> baml_type::DeclName {
        match class {
            DeclRef::Source(class) => crate::lower::class_qualified_name(self.db, class),
            DeclRef::External(class) => class.head(self.db).clone(),
        }
    }

    /// Anything else a static qualifier can denote: a primitive or media
    /// KEYWORD (annotation-grammar tokens, not paths), or an ALIAS (chains
    /// included). It becomes the TYPE it names, and the S11 receiver-class
    /// correspondence maps type to class, the same table instance receivers
    /// use. rust-analyzer expands aliases at lowering so every consumer sees
    /// the target; our lazy-alias design expands at the demand point.
    pub(super) fn static_qualifier_ty(
        &self,
        head: PathHead,
        prefix: &[baml_type::Name],
    ) -> Option<Ty> {
        let builtin = match prefix {
            [single] => {
                baml_type::compiler_aliases::by_spelling(single.as_str()).and_then(|alias| {
                    match alias.construction {
                        // `image` names its 0-arity class, wherever the qualifier is.
                        baml_type::compiler_aliases::Construction::Class if alias.arity == 0 => {
                            let name = alias.definition?.decl_name(self.lang())?;
                            Some(crate::lower::class_ty(self.lang(), name, Vec::new()))
                        }
                        _ => alias.lower_class(&[]),
                    }
                })
            }
            _ => None,
        };
        let ty = builtin.unwrap_or_else(|| {
            crate::impls::interned_ty(&crate::lower::reject_holes(
                &self.lower_scoped_type_path(head, prefix),
            ))
        });
        if ty.has_error() {
            return None;
        }
        Some(ty)
    }

    /// Extracts `(generic_params, bounds, body)` if `def` is a source or
    /// exported type alias.
    pub(super) fn resolved_type_alias_info(
        &self,
        def: &crate::lower::ResolvedTypeDefinition<'db>,
    ) -> Option<ResolvedTypeAliasInfo> {
        use baml_compiler2_hir::contributions::Definition;

        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        match def {
            ResolvedTypeDefinition::Source(Definition::TypeAlias(alias)) => {
                Some(ResolvedTypeAliasInfo {
                    params: crate::lower::type_alias_generic_frame(self.db, *alias),
                    bounds: crate::lower::type_alias_generic_bounds(self.db, *alias),
                    body: crate::lower::type_alias_value(self.db, *alias),
                })
            }
            ResolvedTypeDefinition::Exported(exported) => match exported.as_ref() {
                ExportedType::TypeAlias {
                    generic_params,
                    generic_param_bounds,
                    resolved,
                    ..
                } => {
                    let bounds = generic_params
                        .iter()
                        .cloned()
                        .zip(generic_param_bounds.iter().cloned())
                        .collect();
                    Some(ResolvedTypeAliasInfo {
                        params: generic_params.clone(),
                        bounds,
                        body: resolved.clone(),
                    })
                }
                _ => None,
            },
            ResolvedTypeDefinition::Source(_) => None,
        }
    }

    /// Probes a generic type alias qualifier (`Alias<T>.member`) before
    /// committing diagnostics, fresh type variables, or bounds: if `accept`
    /// recognizes the expanded probe target, commits the written/fresh args,
    /// registers the alias's declared bounds, and returns `(accepted,
    /// expanded_target, consumed_type_args)`.
    pub(super) fn instantiate_qualifier_generic_alias<T>(
        &mut self,
        alias: ResolvedTypeAliasInfo,
        prefix: &[baml_type::Name],
        own: OwnArgs,
        anchor: ExprId,
        accept: impl FnOnce(&Self, &Ty) -> Option<T>,
    ) -> Option<(T, Ty, usize)> {
        let written = own
            .call_id()
            .and_then(|call| self.type_refs.expr_type_args.get(&call).cloned())
            .unwrap_or_default();
        let lowered_written: Vec<_> = written
            .iter()
            .take(alias.params.len())
            .map(|&type_ref| {
                self.lower_body_type_ref_at(
                    type_ref,
                    crate::lower::TypePosition::Existential,
                    crate::lower::HolePolicy::Allowed,
                )
            })
            .collect();
        let probe_bindings: FxHashMap<baml_type::ParamTy, Ty> = alias
            .params
            .iter()
            .enumerate()
            .map(|(idx, param)| {
                let arg = if let Some((lowered, _)) = lowered_written.get(idx) {
                    crate::impls::interned_ty(&crate::lower::reject_holes(lowered))
                } else if !written.is_empty() {
                    Ty::error()
                } else {
                    Ty::intern(InferTy::TypeVar(param.clone()))
                };
                (param.clone(), arg)
            })
            .collect();
        let interned_body = crate::impls::interned_ty(&alias.body);
        let probed = self.expand_alias_ty(&interned_body.substitute_bindings(&probe_bindings));
        let accepted = accept(self, &probed)?;

        let consumed = written.len().min(alias.params.len());
        if !written.is_empty() && written.len() < alias.params.len() {
            let callee = prefix
                .last()
                .cloned()
                .unwrap_or_else(|| baml_type::Name::new(""));
            self.report_error(
                anchor,
                TirTypeError::WrongTypeArgArity {
                    callee_name: callee,
                    expected: alias.params.len(),
                    got: written.len(),
                },
            );
        }
        let mut alias_args = Vec::with_capacity(alias.params.len());
        let mut lowered_iter = written.iter().copied().zip(lowered_written);
        for param in &alias.params {
            if let Some((type_ref, (lowered, diagnostics))) = lowered_iter.next() {
                self.queue_body_lowering_diagnostics(diagnostics);
                self.check_body_type_ref_wf(type_ref, &lowered);
                alias_args.push(self.reject_expr_position_holes(&lowered, anchor));
            } else if !written.is_empty() {
                alias_args.push(Ty::error());
            } else {
                alias_args.push(self.fresh_required_arg(param, anchor));
            }
        }
        self.register_param_bounds(&alias.bounds, &alias_args, anchor);
        let bindings: FxHashMap<baml_type::ParamTy, Ty> =
            alias.params.into_iter().zip(alias_args).collect();
        let target = self.expand_alias_ty(&interned_body.substitute_bindings(&bindings));
        Some((accepted, target, consumed))
    }

    pub(super) fn interface_has_method(
        &self,
        interface: InterfaceRef<'db>,
        member: &baml_type::Name,
    ) -> bool {
        match interface {
            DeclRef::Source(interface) => self.interface_method_loc(interface, member).is_some(),
            DeclRef::External(interface) => {
                extern_interface_method(self.db, interface.head(self.db), member).is_some()
            }
        }
    }

    /// The interface (and any alias-carried generic arguments / associated-type
    /// pins, plus how many written turbofish arguments the alias consumed) that
    /// a TYPE-QUALIFIED interface path names (`IqDescribable.describe`,
    /// `IntSink.consume`, `MySink<int>.consume`), wherever the interface or
    /// alias is declared.
    pub(super) fn interface_static_method(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
    ) -> Option<(InterfaceRef<'db>, Option<WrittenQualifier>, usize)> {
        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        if self.scoped_type_param_heads(head, prefix) {
            return None;
        }
        let resolved = self.lower.resolve_type(head, prefix)?;
        match resolved {
            ResolvedTypeDefinition::Source(Definition::Interface(interface)) => {
                let interface = DeclRef::Source(interface);
                self.interface_has_method(interface, member)
                    .then_some((interface, None, 0))
            }
            ResolvedTypeDefinition::Exported(ref exported)
                if matches!(exported.as_ref(), ExportedType::Interface { .. }) =>
            {
                let ExportedType::Interface { qtn, .. } = exported.as_ref() else {
                    unreachable!()
                };
                let interface =
                    DeclRef::External(crate::extern_loc::mounted_interface_loc(self.db, qtn)?);
                self.interface_has_method(interface, member)
                    .then_some((interface, None, 0))
            }
            other => {
                let alias_info = self.resolved_type_alias_info(&other)?;
                let (interface, target, consumed) = if alias_info.params.is_empty() {
                    let target = self.expand_alias_ty(&crate::impls::interned_ty(&alias_info.body));
                    let InferTy::Interface(qtn, ..) = target.kind() else {
                        return None;
                    };
                    let interface = self.interface_ref_for(qtn)?;
                    if !self.interface_has_method(interface, member) {
                        return None;
                    }
                    (interface, target, 0)
                } else {
                    self.instantiate_qualifier_generic_alias(
                        alias_info,
                        prefix,
                        own,
                        anchor,
                        |this, probed| {
                            let InferTy::Interface(qtn, ..) = probed.kind() else {
                                return None;
                            };
                            let interface = this.interface_ref_for(qtn)?;
                            this.interface_has_method(interface, member)
                                .then_some(interface)
                        },
                    )?
                };
                let InferTy::Interface(_, generics, associated_types) = target.kind() else {
                    return None;
                };
                let qualifier = WrittenQualifier {
                    qself: None,
                    generics: generics.to_vec(),
                    associated_types: associated_types.to_vec(),
                };
                Some((interface, Some(qualifier), consumed))
            }
        }
    }

    pub(super) fn template_param_root(&self, name: &baml_type::Name) -> bool {
        self.template_param_ty(name).is_some()
    }

    /// The top-level `let` a path's leading segments name, read from `head`,
    /// with how many segments name it: a plain path's first segment, an item
    /// of the current namespace (`x`), or the SHORTEST `<namespace*>.<item>`
    /// after a package head (`root.ns.x`, `dep.ns.x`).
    pub(super) fn global_base(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> Option<(crate::extern_loc::GlobalRef<'db>, usize)> {
        // A plain head names an item of this namespace in one segment; a
        // package head is followed by `<namespace*>.<item>`.
        let lengths = match head {
            PathHead::Plain => 1..=1,
            PathHead::Package(_) | PathHead::Lang(_) => 2..=segments.len(),
        };
        lengths.into_iter().find_map(|len| {
            match self.lower.resolve_value(head, &segments[..len])? {
                ResolvedValue::Source(Definition::Let(binding)) => {
                    Some((DeclRef::Source(binding), len))
                }
                // A package served from its interface: the exported row
                // stands in for the declaration, as for its functions.
                ResolvedValue::ExternalLet(binding) => Some((DeclRef::External(binding), len)),
                ResolvedValue::Source(_) | ResolvedValue::External(_) => None,
            }
        })
    }

    /// The value declared outside any body that a path starts with: the enum
    /// variant that its shortest prefix names, or else a global. With the
    /// value's type, which is `None` (after diagnosing) for a global whose
    /// type depends on itself.
    pub(super) fn value_base(
        &mut self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> Option<(PathBase<'db>, Option<Ty>)> {
        let variant = (2..=segments.len()).find_map(|len| {
            let (enum_loc, variant) = self.enum_variant_at(head, &segments[..len])?;
            let ty = self.variant_ty(enum_loc, &variant);
            let base = PathBase::Variant {
                enum_loc,
                variant,
                segments: len,
            };
            Some((base, Some(ty)))
        });
        variant.or_else(|| {
            let (binding, segments) = self.global_base(head, segments)?;
            let ty = self.global_value_ty(binding);
            Some((PathBase::Global { binding, segments }, ty))
        })
    }

    /// The type a read of global `binding` has: its annotation when it has
    /// one — read without inferring the initializer, which is what lets an
    /// annotated global appear in its own initializer's call graph — else
    /// the initializer's type, widened like any binding site.
    ///
    /// `None` (after diagnosing) when an unannotated global's type depends
    /// on itself.
    pub(super) fn global_value_ty(
        &mut self,
        binding: crate::extern_loc::GlobalRef<'db>,
    ) -> Option<Ty> {
        let binding = match binding {
            DeclRef::Source(binding) => binding,
            DeclRef::External(binding) => {
                return Some(Ty::from_plain(
                    &crate::extern_loc::extern_let_row(self.db, binding).ty,
                ));
            }
        };
        if let Some(declared) = crate::lower::let_declared_type(self.db, binding) {
            return Some(Ty::from_plain(declared));
        }
        if self.owner == BodyOwnerId::Let(binding) || let_owner_is_in_flight(self.db, binding) {
            // A source global's type can only depend on itself through
            // references its initializer (or a function it reaches) makes,
            // and each of those is an initialization edge: the cycle is
            // reported once, deterministically, as E0181 by
            // `crate::globals`. Reporting it here too would be order-
            // dependent and would advise an annotation that cannot help.
            return None;
        }
        // The initializer's own type is the EXPRESSION type, so a fresh
        // literal arrives unwidened - `let n = 5` would bind `5` and
        // `n.to_string()` would be E0007 on a type with no members. A
        // top-level let is a binding site like any other, so
        // `global_value_type` widens it (an annotation is how a global opts
        // out), and the package interface exports the same type.
        crate::globals::global_value_type(self.db, binding).map(|ty| Ty::from_plain(&ty))
    }

    /// Whether a path starts at a tagged-template body parameter: its first
    /// segment names one, and the path is read in scope at all — a path the
    /// compiler wrote into a language package (`PathHead::Lang`) is not.
    pub(super) fn template_param_heads(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> bool {
        match head {
            PathHead::Lang(_) => false,
            PathHead::Package(_) | PathHead::Plain => segments
                .first()
                .is_some_and(|root| self.template_param_root(root)),
        }
    }

    pub(super) fn qualified_path_root_is_top_level_let(
        &self,
        segments: &[baml_type::Name],
    ) -> bool {
        segments.len() > 1
            && segments.first().is_some_and(|root| {
                matches!(
                    self.lower
                        .resolve_value(PathHead::Plain, std::slice::from_ref(root)),
                    Some(ResolvedValue::Source(Definition::Let(_)))
                )
            })
    }

    /// Whether a path expression names a local binding or parameter (which
    /// shadows any package-level name at a call site). Keyed under
    /// `current_scope`: a lambda body's expressions live in the semantic
    /// index under the LAMBDA's scope, not the owner's.
    pub(super) fn path_resolves_locally(&self, expr: ExprId) -> bool {
        matches!(self.path_resolution(expr), Some(PathResolution::Local(_)))
    }

    /// HIR's recorded reading of a value path's first segment.
    pub(super) fn path_resolution(&self, expr: ExprId) -> Option<PathResolution> {
        self.metadata_key(expr)
            .and_then(|key| self.index.path_resolution(key))
    }

    /// The head an ITEM reading of a value path is read from: HIR's
    /// recorded reading when no binding claims the path. A binding-headed
    /// path is read as an item in exactly one case — a top-level `let`
    /// spelled like a package path (`qualified_path_root_is_top_level_let`)
    /// — and then the head is the one its name has.
    pub(super) fn item_head(&self, expr: ExprId, segments: &[baml_type::Name]) -> PathHead {
        match self.path_resolution(expr) {
            Some(PathResolution::Item(head)) => head,
            Some(PathResolution::Local(_)) | None => self.lower.path_head(segments),
        }
    }

    /// The `BindingId` a pattern introduces, searched within the current
    /// owner's scope subtree (`PatIds` are per-body arenas; the subtree
    /// restriction keeps other bodies' ids apart). The reverse of
    /// `LocalBinding.bind_pattern`, for bindings introduced by non-let
    /// constructs (catch clauses).
    pub(super) fn binding_for_pattern(
        &self,
        pattern: baml_compiler2_ast::PatId,
    ) -> Option<BindingId> {
        let owner = self.owner_scope?;
        let descendants = self
            .index
            .scopes
            .get(owner.index() as usize)?
            .descendants
            .clone();
        let subtree = std::iter::once(owner).chain(
            (descendants.start.index()..descendants.end.index())
                .map(baml_compiler2_hir::scope::FileScopeId::new),
        );
        for scope_id in subtree {
            let bindings = self.index.scope_bindings.get(scope_id.index() as usize)?;
            for (index, binding) in bindings.bindings.iter().enumerate() {
                if binding.bind_pattern == pattern {
                    return Some(BindingId::local(scope_id, index));
                }
            }
        }
        None
    }

    /// Resolves a path expression to a local binding or a parameter through
    /// the semantic index. Owner parameters come from the lowered signature;
    /// lambda parameters from the signatures `infer_lambda` deduced.
    /// Non-local names go through `resolve_value_path`.
    pub(super) fn infer_path(&mut self, expr: ExprId) -> Ty {
        let Some(key) = self.metadata_key(expr) else {
            return Ty::error();
        };
        match self.index.path_resolution(key) {
            Some(PathResolution::Local(binding_id)) => match binding_id.kind {
                BindingKind::Local(_) => {
                    // The flow overlay wins over the declared/widened
                    // binding type (narrowed within a match arm).
                    if let Some(narrowed) = self.flow.get(&binding_id) {
                        return narrowed.clone();
                    }
                    self.index
                        .local_binding(binding_id)
                        .and_then(|binding| self.result.type_of_pat.get(&binding.bind_pattern))
                        .cloned()
                        .unwrap_or_else(Ty::error)
                }
                BindingKind::Parameter(param_index) => {
                    if let Some(narrowed) = self.flow.get(&binding_id) {
                        return narrowed.clone();
                    }
                    let params = if Some(binding_id.scope) == self.owner_scope {
                        Some(&self.param_tys)
                    } else {
                        self.lambda_params.get(&binding_id.scope)
                    };
                    params
                        .and_then(|params| params.get(param_index))
                        .cloned()
                        .unwrap_or_else(|| {
                            debug_assert!(
                                false,
                                "a parameter the index resolved has a lowered type \
                                 ({binding_id:?}, index {param_index})"
                            );
                            Ty::error()
                        })
                }
            },
            // The index said the path resolves locally; anything else here
            // is an inconsistency between the index and this walk, which the
            // runtime lowering boundary refuses loudly in release builds.
            Some(PathResolution::Item(_)) | None => {
                debug_assert!(
                    false,
                    "infer_path is only reached for a locally resolving path"
                );
                Ty::error()
            }
        }
    }
}
