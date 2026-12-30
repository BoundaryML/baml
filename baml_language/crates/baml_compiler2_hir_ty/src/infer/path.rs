//! Value paths: locals, items, statics and qualified references.

use super::*;
use crate::interfaces::Determination;

impl<'db> InferenceContext<'db> {
    /// Types a path in value position. The readings of a path are tried in
    /// order, and the first that answers wins: a binding or a
    /// tagged-template parameter, a function, an enum variant, a
    /// type-qualified static, `default.m`, then a global or a variant that
    /// the path goes on from.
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
        let function = match self.lower.resolve_value(head, segments) {
            Some(ResolvedValue::Source(Definition::Function(function))) => {
                Some(DeclRef::Source(function))
            }
            Some(ResolvedValue::External(function)) => Some(DeclRef::External(function)),
            Some(ResolvedValue::Source(_) | ResolvedValue::ExternalLet(_)) | None => None,
        };
        // The AST cannot split `b.v` into base and member before name
        // resolution, so the segments after the root are member accesses.
        // The semantic index cannot register a tagged template's parameters
        // (the tag is a cross-file item); they shadow items as locals do.
        let names_item = function.is_some() && self.qualified_path_root_is_top_level_let(segments);
        let scoped = if self.path_resolves_locally(expr) && !names_item {
            Some(self.infer_path(expr))
        } else {
            self.template_param_head_ty(head, segments)
        };
        if let Some(base_ty) = scoped {
            return self.members_of_base(expr, PathBase::Local, base_ty, segments);
        }
        if let Some(function) = function {
            return self.function_value(function, body, expr, segments, expected);
        }
        // An enum variant as a value (`Shape.Rectangle`) has the variant's
        // literal type, which the same path names as a type. A variant comes
        // before a method of the same name, as it does in a pattern and in a
        // path that goes on (`Shape.Rectangle.area()`).
        if let Some(ty) = self.enum_variant_value(head, segments, expr) {
            return ty;
        }
        // A type-qualified static as a VALUE (`let f = float.nan;`,
        // `Array.filled`): the same tier the call spellings use, with
        // the own suffix fresh (only a call site can spell turbofish).
        if segments.len() >= 2 {
            let (prefix, member) = segments.split_at(segments.len() - 1);
            if let Some(fn_ty) = self
                .interface_static_value(head, prefix, &member[0], OwnArgs::Fresh, expr, expr)
                .or_else(|| {
                    self.class_static_value(head, prefix, &member[0], OwnArgs::Fresh, expr, expr)
                })
            {
                return fn_ty;
            }
        }
        // `default.m` as a VALUE: the delegation target as a bound
        // method value (same scoped-receiver rule as the callee road).
        if let [root, member, rest @ ..] = segments
            && root.as_str() == "default"
            && let Some(found) = self.default_member(member)
        {
            // A field is read through `self` seen as the interface.
            if let MemberResolution::InterfaceVirtualField { view, .. } = &found.resolution {
                let base_ty = view.clone();
                let (ty, members) = self.walk_path_members(expr, found.ty.clone(), rest);
                let field = ResolvedPathSegment {
                    ty: found.ty,
                    resolution: Some(found.resolution),
                };
                let members = std::iter::once(field).chain(members).collect();
                self.write_resolved_path(expr, PathBase::Local, base_ty, members);
                return ty;
            }
            if rest.is_empty() {
                return self.interface_member_value(found, expr);
            }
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
        // Every reading of the whole path runs before its prefixes are read
        // as a value, so a global named like a type never captures its
        // statics: `float.nan` stays the static.
        if let Some((base, base_ty)) = self.value_base(head, segments) {
            let Some(base_ty) = base_ty else {
                // Recorded without its members: a reference whose type is
                // cyclic is still an edge the initialization-order analysis
                // must see.
                self.write_resolved_path(expr, base, Ty::error(), Vec::new());
                return Ty::error();
            };
            return self.members_of_base(expr, base, base_ty, segments);
        }
        self.report_unresolved_path(expr, head, segments);
        Ty::error()
    }

    /// Reads the segments after `base` as member accesses on it, and records
    /// the path.
    fn members_of_base(
        &mut self,
        expr: ExprId,
        base: PathBase<'db>,
        base_ty: Ty,
        segments: &[baml_type::Name],
    ) -> Ty {
        let members = &segments[base.written_segments()..];
        let (ty, members) = self.walk_path_members(expr, base_ty.clone(), members);
        self.write_resolved_path(expr, base, base_ty, members);
        ty
    }

    /// A free function as a first-class value (`let c: (x: int) -> int throws
    /// never = inc;`), instantiated with a fresh variable per generic
    /// parameter. A contextual function type may solve those variables;
    /// without one, a generic function must be explicitly specialized before
    /// it can become a value.
    fn function_value(
        &mut self,
        callable: FunctionRef<'db>,
        body: &ExprBody,
        expr: ExprId,
        segments: &[baml_type::Name],
        expected: &Expectation,
    ) -> Ty {
        let signature = callable_signature(self.db, callable);
        // A free function has no owner, so its own parameters are its frame.
        let instantiation: Vec<Ty> = signature
            .generic_params
            .iter()
            .map(|param| self.fresh_generic_arg(param))
            .collect();
        let value_ty = instantiate_callable_signature(self.db, callable, &instantiation);
        let (user_params, user_bounds): (Vec<_>, Vec<_>) =
            callable_user_generic_params(self.db, callable)
                .into_iter()
                .unzip();
        if !user_params.is_empty() {
            let had_context =
                expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
            // Read off the declaration in source: a written bound that did
            // not lower is still one the example might not meet.
            let is_unbounded = match callable {
                DeclRef::Source(function) => {
                    baml_compiler2_hir::item_data::function_data(self.db, function)
                        .generic_params
                        .iter()
                        .all(|param| param.bounds.is_empty())
                }
                DeclRef::External(_) => user_bounds.iter().all(Vec::is_empty),
            };
            let throws = callable_throws_of(self.db, callable);
            let has_phantom_param = user_params
                .iter()
                .any(|param| !signature_mentions_param(signature, throws, param));
            let function_shape = if has_phantom_param {
                None
            } else {
                generic_function_value_shape(&self.viewpoint(), self.db, callable, false)
            };
            let user_args: Vec<Ty> = user_params
                .iter()
                .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                .collect();
            self.report(PendingDiag::GenericFunctionValueNotSpecialized {
                expr,
                name: callable_display_name(self.db, callable).clone(),
                reference: dotted(segments).as_str().to_owned(),
                inference_evidence: user_args.clone(),
                specialization_args: Some(user_args),
                unconditional: !had_context,
                had_expected_type: had_context,
                generic_params: user_params
                    .iter()
                    .map(|param| param.name().clone())
                    .collect(),
                binding_name: initializer_binding_name(body, expr),
                function_shape,
                annotation_ty: (is_unbounded && !has_phantom_param).then(|| value_ty.clone()),
                specialization_example_is_safe: is_unbounded,
                specialization_syntax_available: true,
            });
            // A function VALUE has no call site to seed its frame: the
            // instantiation inference settles rides with the value, and its
            // bounds are judged where the value is taken, as a call's are at
            // the call.
            self.write_call_type_args(expr, &instantiation, 0);
            self.register_callable_instantiation(callable, &instantiation, expr);
        }
        self.write_member_resolution(expr, MemberResolution::Free { func: callable });
        value_ty
    }

    /// Reports a value path that names nothing.
    fn report_unresolved_path(
        &mut self,
        expr: ExprId,
        head: PathHead,
        segments: &[baml_type::Name],
    ) {
        // When a proper prefix resolves (`baml.media.Image.missing` has the
        // valid type `baml.media.Image`), the segment after the longest one
        // is what failed: it is reported alone. Otherwise the whole path is,
        // with the `root.…` paths it may have meant.
        //
        // A served dependency's interface cannot tell a declaration it does
        // not carry from a misspelling, so a path into one reports as a path
        // into a source package does.
        let class_static = |prefix: &[baml_type::Name]| {
            let (member, class @ [_, ..]) = prefix.split_last()? else {
                return None;
            };
            let class = self.declared_class(&self.lower.resolve_type(head, class)?)?;
            crate::method_resolution::class_method(self.db, class, member)
        };
        let failed = (1..segments.len()).rev().find(|&cut| {
            let prefix = &segments[..cut];
            self.lower.resolve_type(head, prefix).is_some()
                || self.lower.resolve_value(head, prefix).is_some()
                || class_static(prefix).is_some()
        });
        let (name, suggestions) = match failed {
            Some(cut) => (segments[cut].clone(), Box::default()),
            None => (dotted(segments), self.lower.value_suggestions(segments)),
        };
        if let Some(package) = self.lower.package_shadowed_by_item(head, segments) {
            self.report_error(expr, TirTypeError::ItemShadowsPackage { name: package });
        }
        if let Some(name) = self.property_shorthand_values.get(&expr).cloned() {
            let locals = self.local_binding_names_at(expr);
            let suggestions = crate::diagnostics::similar_name_suggestions(&name, locals.iter());
            self.report_error(
                expr,
                TirTypeError::UnresolvedPropertyShorthand { name, suggestions },
            );
        } else {
            self.report_error(expr, TirTypeError::UnresolvedName { name, suggestions });
        }
    }

    /// The own-generic slots of a member spelled at `anchor`: written at a
    /// call site, or fresh for a value reference. A slot nothing solves is
    /// E0002 at the anchor. A call reaches that too: when the qualifier
    /// consumed the written arguments (`Bin<int>.pick()`, and equally
    /// `Bin.pick<int>()`, which the call's one list cannot tell from it), the
    /// member's own generics have no written source at all.
    fn own_instantiation(
        &mut self,
        own: OwnArgs,
        params: &[baml_type::ParamTy],
        callee: &baml_type::Name,
        anchor: ExprId,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        match own.call_with_skip() {
            Some((call, skip)) => {
                self.instantiation_args_at_offset(call, skip, params, Some(callee), position)
            }
            None => params
                .iter()
                .map(|param| self.fresh_required_arg(param, anchor))
                .collect(),
        }
    }

    /// Records a type-qualified reference's instantiation, whose first
    /// `own_offset` slots the qualifier pinned. A VALUE has no call site and
    /// no receiver, so its whole frame, owner prefix included, rides with it:
    /// MIR needs the solved frame to resolve the callable.
    fn write_reference_plan(
        &mut self,
        own: OwnArgs,
        anchor: ExprId,
        instantiation: &[Ty],
        own_offset: usize,
    ) {
        match own.call_with_skip() {
            Some((call, skip)) => {
                self.write_call_type_args_with_skip(call, instantiation, own_offset, skip);
            }
            None if instantiation.is_empty() => {}
            None => {
                self.write_call_type_args(anchor, instantiation, 0);
            }
        }
    }

    /// Commits a type argument written in expression position, already
    /// lowered: its diagnostics, its well-formedness, and its holes, which
    /// report at `anchor`.
    fn commit_written_type(
        &mut self,
        type_ref: BodyTypeRefId,
        (lowered, diagnostics): (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>),
        anchor: ExprId,
    ) -> Ty {
        self.queue_body_lowering_diagnostics(diagnostics);
        self.check_body_type_ref_wf(type_ref, &lowered);
        self.reject_expr_position_holes(&lowered, anchor)
    }

    /// TIER: an ITEM PROJECTION - the `(Self type, interface, item)` triple,
    /// with either half optionally left to inference. The spellings differ
    /// only in which halves are written:
    ///
    /// | spelling            | `qself`  | interface arguments |
    /// |---------------------|----------|---------------------|
    /// | `Interface.item`    | inferred | inferred            |
    /// | `Alias.item`        | inferred | the alias's         |
    /// | `(Base as I).item`  | written  | written             |
    /// | `C.item`            | written  | determined by `C`   |
    ///
    /// `Self` is slot 0 of an interface method's generic frame
    /// (`lower::interface_frame`). A written `qself` PINS it; an inferred one
    /// leaves a fresh variable whose implements-bound rides along through
    /// `function_generic_bounds` and is discharged by the call's arguments.
    ///
    /// A turbofish binds the method's own generics, never `Self`, which has
    /// its own written position in the qualified spelling and is inferred in
    /// the other.
    ///
    /// The receiver is never bound: `self` stays the written first argument,
    /// the UFCS shape `Type.method(recv, ..)` already uses.
    fn item_projection_value(
        &mut self,
        interface: InterfaceRef<'db>,
        written: &WrittenQualifier,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: ExprId,
    ) -> Option<Ty> {
        // The interface's own declaration of `member`, required and default
        // alike. Its frame is `[Self] ++ interface generics ++ the method's
        // own generics`.
        let method = crate::method_resolution::interface_method(self.db, interface, member)?;
        let interface_name = crate::layout::interface_head(self.db, interface);
        let frame = callable_generic_frame(self.db, method);
        let (owner_params, own_params) = frame.params.split_at(frame.own_start);
        let Some((self_param, interface_params)) = owner_params.split_first() else {
            unreachable!("an interface method's generic frame always opens with `Self`")
        };
        debug_assert_eq!(
            self_param.name().as_str(),
            "Self",
            "interface method frame must open with the `Self` slot"
        );

        let mut instantiation = Vec::with_capacity(frame.params.len());
        let self_slot = match &written.qself {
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
        self.report(PendingDiag::ItemProjectionSelfSlot {
            expr: anchor,
            var: self_slot.clone(),
            // The WRITTEN/alias-carried arguments: `Conv<int>` and `Conv<string>`
            // are different interfaces, so a message naming a bare `Conv` would
            // not say which one the reference meant. Associated types stay
            // empty — they are determined rather than written, and naming them
            // would over-specify the message.
            interface: InferInterface::new(
                interface_name.clone(),
                written.generics.clone().into(),
                Box::new([]),
            ),
            member: member.clone(),
            dispatch: crate::callable::callable_self_dispatch(self.db, method),
            value_position: matches!(own, OwnArgs::Fresh),
        });
        instantiation.push(self_slot);
        // A written qualifier PINS the interface's generics: `Conv<int>` and
        // `Conv<string>` are different interfaces a type may implement both
        // of, so leaving their slots to inference would let two calls in one
        // body unify against the same hole. The bare `Interface.item`
        // spelling has no subject to realize against, and the call's
        // arguments solve its slots. Associated types are not slots -
        // signature references to them are projections over `Self`, reduced
        // once `Self` is known.
        for (index, param) in interface_params.iter().enumerate() {
            instantiation.push(match written.generics.get(index) {
                Some(arg) => arg.clone(),
                None => self.fresh_required_arg(param, anchor),
            });
        }
        let view = InferInterface::new(
            interface_name.clone(),
            instantiation[1..].into(),
            Box::new([]),
        )
        .existential();
        instantiation.extend(self.own_instantiation(
            own,
            own_params,
            member,
            anchor,
            crate::lower::TypePosition::Existential,
        ));
        self.write_reference_plan(own, anchor, &instantiation, 0);
        self.register_callable_instantiation_with_self_pins(
            method,
            &instantiation,
            anchor,
            Some((&interface_name, written.associated_types.as_slice())),
        );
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
        Some(instantiate_callable_signature(
            self.db,
            method,
            &instantiation,
        ))
    }

    /// [`Self::item_projection_value`] at the interface `member` was
    /// determined to come from for the `Self` type `qself`.
    fn determined_item_value(
        &mut self,
        qself: Ty,
        interface: &baml_type::Interface,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: ExprId,
    ) -> Option<Ty> {
        let written = WrittenQualifier {
            qself: Some(qself),
            generics: interface.generics.iter().map(Ty::from_plain).collect(),
            associated_types: Vec::new(),
        };
        let interface = crate::layout::interface_ref_of(self.db, &interface.name)?;
        self.item_projection_value(interface, &written, member, own, anchor, record_at)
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
    ) -> Ty {
        let Some(anchors) = self.type_refs.qualified_path_anchors.get(&expr).copied() else {
            // The parser builds this node only with both halves present, so a
            // missing anchor is a malformed body, already reported upstream.
            return Ty::error();
        };

        let lower = |this: &mut Self, type_ref, position| {
            let lowered =
                this.lower_body_type_ref_at(type_ref, position, crate::lower::HolePolicy::Allowed);
            this.commit_written_type(type_ref, lowered, expr)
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
        if !matches!(interface.kind(), InferTy::Interface(..)) {
            self.report(PendingDiag::QualifierNotInterface {
                expr,
                target: interface,
            });
            return Ty::error();
        }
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
            member,
            crate::interfaces::MemberNamespace::Value,
        );
        for error in diagnostics {
            self.report_error(anchors.interface, error);
        }
        let value = match determination {
            Determination::Determined(realized) => {
                self.determined_item_value(qself, &realized, member, own, expr, expr)
            }
            Determination::SubjectDoesNotImplementQualifier { .. } => {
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
            Determination::Undeclared { .. }
            | Determination::Ambiguous(_)
            | Determination::InvalidBase => None,
            // An already-poisoned input was reported where it was lowered.
            Determination::Poisoned => return Ty::error(),
        };
        // Determination proved the member exists in the VALUE namespace, so
        // a miss below it is a FIELD, which has no static spelling - reading
        // one needs a receiver to read it from.
        value.unwrap_or_else(|| {
            if !self.suppressed(Suppress::MemberProbe) {
                self.report(PendingDiag::UnresolvedMember {
                    expr,
                    base: interface,
                    member: member.clone(),
                });
            }
            Ty::error()
        })
    }

    /// The `Interface.item` spelling: the prefix names an interface, directly
    /// or through an alias (`IqDescribable.describe`, `IntSink.consume`,
    /// `MySink<int>.consume`), and `Self` is inferred from the call's
    /// arguments.
    pub(super) fn interface_static_value(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: ExprId,
    ) -> Option<Ty> {
        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        if self.scoped_type_param_heads(head, prefix) {
            return None;
        }
        let resolved = self.lower.resolve_type(head, prefix)?;
        let declared = match &resolved {
            ResolvedTypeDefinition::Source(Definition::Interface(interface)) => {
                Some(DeclRef::Source(*interface))
            }
            ResolvedTypeDefinition::Source(_) => None,
            ResolvedTypeDefinition::Exported(exported) => match exported {
                ExportedType::Interface { qtn, .. } => {
                    crate::extern_loc::mounted_interface_loc(self.db, qtn).map(DeclRef::External)
                }
                _ => None,
            },
        };
        let ((interface, written), consumed) = match declared {
            Some(interface) => ((interface, WrittenQualifier::default()), 0),
            None => {
                let alias = self.resolved_type_alias_info(&resolved)?;
                self.instantiate_qualifier_alias(&alias, prefix, own, anchor, |this, target| {
                    let InferTy::Interface(name, generics, associated_types) = target.kind() else {
                        return None;
                    };
                    let interface = crate::layout::interface_ref_of(this.db, name)?;
                    crate::method_resolution::interface_method(this.db, interface, member)?;
                    let written = WrittenQualifier {
                        qself: None,
                        generics: generics.to_vec(),
                        associated_types: associated_types.to_vec(),
                    };
                    Some((interface, written))
                })?
            }
        };
        let own = own.with_consumed(consumed);
        self.item_projection_value(interface, &written, member, own, anchor, record_at)
    }

    /// TIER: a class-qualified static (`Array.filled`, `float.nan`,
    /// alias and keyword qualifiers included). The class prefix takes
    /// the qualifier's pinned args when it carries them (an alias
    /// expansion), else fresh vars; the own suffix follows `own`.
    /// `record_at` keys the recorded resolution: the callee expression
    /// for calls.
    pub(super) fn class_static_value(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: ExprId,
    ) -> Option<Ty> {
        let Some((class, pinned, consumed)) = self.static_class_for(head, prefix, own, anchor)
        else {
            let target = self.static_path_ty(head, prefix);
            return self.impl_static_value(target, member, own, anchor, record_at);
        };
        let own = own.with_consumed(consumed);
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
        let method = crate::method_resolution::class_method(self.db, class, member);
        if static_only && method.is_none_or(|method| callable_takes_self(self.db, method)) {
            return None;
        }
        match method {
            Some(method) => {
                Some(self.inherent_static_value(method, pinned, member, own, anchor, record_at))
            }
            None => self.class_impl_static_value(class, pinned, member, own, anchor, record_at),
        }
    }

    /// The inherent tier of [`Self::class_static_value`].
    fn inherent_static_value(
        &mut self,
        method: FunctionRef<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: ExprId,
    ) -> Ty {
        let frame = callable_generic_frame(self.db, method);
        let position = if self.is_reflect_package_function_lookup(method) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        // A static class method supplies the whole declared frame at the
        // call site: owner params first, then its own. A qualifier that pins
        // the owner prefix leaves only the method's suffix writable.
        let (mut instantiation, own_offset) =
            pinned.map_or((Vec::new(), 0), |owner_args| (owner_args, frame.own_start));
        instantiation.extend(self.own_instantiation(
            own,
            &frame.params[own_offset..],
            member,
            anchor,
            position,
        ));
        self.write_reference_plan(own, anchor, &instantiation, own_offset);
        self.register_callable_instantiation(method, &instantiation, anchor);
        self.write_member_resolution(
            record_at,
            MemberResolution::Method {
                callee: MethodCallee::Inherent(method),
                receiver: Receiver::Unbound,
            },
        );
        instantiate_callable_signature(self.db, method, &instantiation)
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
    fn class_impl_static_value(
        &mut self,
        class: ClassRef<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: ExprId,
    ) -> Option<Ty> {
        let arity = crate::layout::class_generic_params(self.db, class).len();
        let (args, own) = match pinned {
            Some(args) => (args, own),
            None if arity == 0 => (Vec::new(), own),
            None => {
                let (call, _) = own.call_with_skip()?;
                let written = self.type_refs.expr_type_args.get(&call)?.clone();
                // The whole prefix must be written and static: a partial or
                // runtime instantiation cannot ground the receiver here.
                if written.len() != arity {
                    return None;
                }
                // Lowered WITHOUT call-plan slot recording: these args live
                // inside the `Self` template, and the interface-item road
                // reads recorded slots as the method's OWN suffix.
                let args = written
                    .iter()
                    .map(|&type_ref| {
                        let lowered = self.lower_body_type_ref_at(
                            type_ref,
                            crate::lower::TypePosition::Existential,
                            crate::lower::HolePolicy::Allowed,
                        );
                        self.commit_written_type(type_ref, lowered, anchor)
                    })
                    .collect();
                (args, own.with_consumed(arity))
            }
        };
        let head = crate::layout::class_head(self.db, class);
        let qself = crate::lower::class_ty(self.lang(), head, args);
        self.impl_static_value(qself, member, own, anchor, record_at)
    }

    /// `T.item` where one interface `T` implements declares `item`.
    fn impl_static_value(
        &mut self,
        qself: Ty,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: ExprId,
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
        match determination {
            Determination::Determined(realized) => {
                self.determined_item_value(qself, &realized, member, own, anchor, record_at)
            }
            Determination::Ambiguous(candidates) => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: anchor,
                        base: qself,
                        member: member.clone(),
                        sources: candidates
                            .iter()
                            .map(InferInterface::from_constraint)
                            .collect(),
                        is_field: false,
                        includes_inherent: false,
                    });
                }
                Some(Ty::error())
            }
            Determination::Undeclared { .. }
            | Determination::SubjectDoesNotImplementQualifier { .. }
            | Determination::InvalidBase
            | Determination::Poisoned => None,
        }
    }

    /// TIER: an enum variant value (`Shape.Rectangle`) - the singleton
    /// literal type, the same product the type position gives.
    /// `record_at` keys the recorded resolution, as in
    /// [`Self::class_static_value`].
    fn enum_variant_value(
        &mut self,
        head: PathHead,
        segments: &[baml_type::Name],
        record_at: ExprId,
    ) -> Option<Ty> {
        let (enum_loc, variant) = self.enum_variant_at(head, segments)?;
        let ty = self.variant_ty(enum_loc, &variant);
        self.write_member_resolution(record_at, MemberResolution::Variant { enum_loc, variant });
        Some(ty)
    }

    /// The enum variant the whole of `segments` names.
    fn enum_variant_at(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> Option<(EnumRef<'db>, Name)> {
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
    fn variant_ty(&self, enum_loc: EnumRef<'db>, variant: &Name) -> Ty {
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
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        record_at: ExprId,
    ) -> Option<Ty> {
        let own = OwnArgs::Call(call);
        self.interface_static_value(head, prefix, member, own, call, record_at)
            .or_else(|| self.class_static_value(head, prefix, member, own, call, record_at))
            .or_else(|| {
                let mut full = prefix.to_vec();
                full.push(member.clone());
                self.enum_variant_value(head, &full, record_at)
            })
    }

    /// The class owning a TYPE-QUALIFIED static path's members: a
    /// resolved class path (`Array.filled`, `baml.Array.generate`), an alias
    /// of one, or a primitive KEYWORD head (`float.nan()`, `int.max_value()`),
    /// whose class is the one that owns its values' methods.
    /// A `None` args component means the qualifier wrote no
    /// instantiation (a bare class path - the call site fills fresh
    /// vars); `Some` pins it (an alias expansion carries its target's
    /// args). The count is how many of the call's written type arguments the
    /// qualifier consumed.
    fn static_class_for(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        own: OwnArgs,
        anchor: ExprId,
    ) -> Option<(ClassRef<'db>, Option<Vec<Ty>>, usize)> {
        use baml_type::compiler_aliases;

        if self.scoped_type_param_heads(head, prefix) {
            return None;
        }
        let resolved = self.lower.resolve_type(head, prefix);
        if let Some(definition) = &resolved {
            if let Some(class) = self.declared_class(definition) {
                return Some((class, None, 0));
            }
            if let Some(alias) = self
                .resolved_type_alias_info(definition)
                .filter(|alias| !alias.params.is_empty())
            {
                let ((class, args), consumed) =
                    self.instantiate_qualifier_alias(&alias, prefix, own, anchor, |this, ty| {
                        crate::method_resolution::receiver_class(this.db, &this.facts, ty)
                    })?;
                return Some((class, Some(args), consumed));
            }
        }
        // A keyword is annotation grammar, not a path. One that spells a
        // language package's class (`image`, `set`) leaves it unpinned, so
        // `set.new<int>()`, `set.from([...])` and `set<int>.new()` all
        // instantiate the class's parameter at the call site.
        let keyword = match prefix {
            [single] => compiler_aliases::by_spelling(single.as_str()),
            _ => None,
        };
        if let Some(keyword) = keyword
            && matches!(keyword.construction, compiler_aliases::Construction::Class)
            && (keyword.arity == 0 || resolved.is_none())
            && let Some(name) = keyword
                .definition
                .and_then(|definition| definition.decl_name(self.lang()))
            && let Some(class) = crate::layout::class_ref_of(self.db, &name)
        {
            return Some((class, None, 0));
        }
        let ty = keyword
            .and_then(|keyword| keyword.lower_class(&[]))
            .unwrap_or_else(|| self.static_path_ty(head, prefix));
        if ty.has_error() {
            return None;
        }
        let (class, args) = crate::method_resolution::receiver_class(self.db, &self.facts, &ty)?;
        Some((class, Some(args), 0))
    }

    /// The class `def` declares, if it is one.
    pub(super) fn declared_class(
        &self,
        def: &crate::lower::ResolvedTypeDefinition<'db>,
    ) -> Option<ClassRef<'db>> {
        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        match def {
            ResolvedTypeDefinition::Source(Definition::Class(class)) => {
                Some(DeclRef::Source(*class))
            }
            ResolvedTypeDefinition::Source(_) => None,
            ResolvedTypeDefinition::Exported(exported) => match exported {
                ExportedType::Class { qtn, .. } => {
                    mounted_class_loc(self.db, qtn).map(DeclRef::External)
                }
                _ => None,
            },
        }
    }

    /// The type a static path's prefix names.
    fn static_path_ty(&self, head: PathHead, prefix: &[baml_type::Name]) -> Ty {
        crate::impls::interned_ty(&crate::lower::reject_holes(
            &self.lower_scoped_type_path(head, prefix),
        ))
    }

    /// The parameters, bounds and body of `def` if it is a type alias,
    /// wherever it is declared.
    pub(super) fn resolved_type_alias_info(
        &self,
        def: &crate::lower::ResolvedTypeDefinition<'db>,
    ) -> Option<ResolvedTypeAliasInfo> {
        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        match def {
            ResolvedTypeDefinition::Source(Definition::TypeAlias(alias)) => {
                Some(ResolvedTypeAliasInfo {
                    params: crate::lower::type_alias_generic_frame(self.db, *alias),
                    bounds: crate::lower::type_alias_generic_bounds(self.db, *alias),
                    body: crate::lower::type_alias_value(self.db, *alias),
                })
            }
            ResolvedTypeDefinition::Exported(exported) => match exported {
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

    /// What a type alias qualifier (`Alias<T>.member`) names, read by
    /// `accept` off its expanded body, and how many of the call's written
    /// type arguments the alias consumed.
    ///
    /// `accept` first probes the expansion with the unwritten arguments left
    /// as errors. Only a target it accepts commits the written arguments'
    /// diagnostics, fresh variables for the unwritten ones, and the alias's
    /// declared bounds: a declined qualifier falls to the next tier.
    fn instantiate_qualifier_alias<T>(
        &mut self,
        alias: &ResolvedTypeAliasInfo,
        prefix: &[baml_type::Name],
        own: OwnArgs,
        anchor: ExprId,
        accept: impl Fn(&Self, &Ty) -> Option<T>,
    ) -> Option<(T, usize)> {
        let arity = alias.params.len();
        let body = crate::impls::interned_ty(&alias.body);
        let expand = |this: &Self, args: Vec<Ty>| {
            let bindings: FxHashMap<baml_type::ParamTy, Ty> =
                alias.params.iter().cloned().zip(args).collect();
            this.expand_alias_ty(&body.substitute_bindings(&bindings))
        };
        let written = own
            .call_with_skip()
            .and_then(|(call, _)| self.type_refs.expr_type_args.get(&call).cloned())
            .unwrap_or_default();
        let lowered: Vec<_> = written
            .iter()
            .take(arity)
            .map(|&type_ref| {
                self.lower_body_type_ref_at(
                    type_ref,
                    crate::lower::TypePosition::Existential,
                    crate::lower::HolePolicy::Allowed,
                )
            })
            .collect();
        let probe_args = lowered
            .iter()
            .map(|(lowered, _)| crate::impls::interned_ty(&crate::lower::reject_holes(lowered)))
            .chain(std::iter::repeat_with(Ty::error))
            .take(arity)
            .collect();
        accept(self, &expand(self, probe_args))?;

        let consumed = lowered.len();
        if !written.is_empty() && consumed < arity {
            let callee = prefix.last().expect("a resolved type path has a segment");
            self.report_error(
                anchor,
                TirTypeError::WrongTypeArgArity {
                    callee_name: callee.clone(),
                    expected: arity,
                    got: consumed,
                },
            );
        }
        let mut args = Vec::with_capacity(arity);
        for (&type_ref, lowered) in written.iter().zip(lowered) {
            args.push(self.commit_written_type(type_ref, lowered, anchor));
        }
        for param in &alias.params[consumed..] {
            args.push(if written.is_empty() {
                self.fresh_required_arg(param, anchor)
            } else {
                Ty::error()
            });
        }
        self.register_param_bounds(&alias.bounds, &args, anchor);
        Some((accept(self, &expand(self, args))?, consumed))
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

    /// The type of the tagged-template body parameter a path starts at, if its
    /// first segment names one and the path is read in scope at all — a path
    /// the compiler wrote into a language package (`PathHead::Lang`) is not.
    fn template_param_head_ty(&self, head: PathHead, segments: &[baml_type::Name]) -> Option<Ty> {
        match head {
            PathHead::Lang(_) => None,
            PathHead::Package(_) | PathHead::Plain => self.template_param_ty(segments.first()?),
        }
    }

    pub(super) fn template_param_heads(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> bool {
        self.template_param_head_ty(head, segments).is_some()
    }

    /// Whether a path goes on from a name that is also a top-level `let` of
    /// this namespace. The item reading of such a path wins even when a
    /// local claims the name.
    pub(super) fn qualified_path_root_is_top_level_let(
        &self,
        segments: &[baml_type::Name],
    ) -> bool {
        let [root, _, ..] = segments else {
            return false;
        };
        matches!(
            self.lower
                .resolve_value(PathHead::Plain, std::slice::from_ref(root)),
            Some(ResolvedValue::Source(Definition::Let(_)))
        )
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
        let end = self
            .index
            .scopes
            .get(owner.index() as usize)?
            .descendants
            .end;
        // Scopes are numbered in preorder: the subtree is one range.
        (owner.index()..end.index())
            .map(FileScopeId::new)
            .find_map(|scope| {
                let scope_bindings = self.index.scope_bindings.get(scope.index() as usize)?;
                let index = scope_bindings
                    .bindings
                    .iter()
                    .position(|binding| binding.bind_pattern == pattern)?;
                Some(BindingId::local(scope, index))
            })
    }

    /// The type a path that starts at a local binding or a parameter reads
    /// there. Every other path goes through `resolve_value_path`.
    pub(super) fn infer_path(&self, expr: ExprId) -> Ty {
        match self.path_resolution(expr) {
            Some(PathResolution::Local(binding)) => self.binding_flow_ty(binding),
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
