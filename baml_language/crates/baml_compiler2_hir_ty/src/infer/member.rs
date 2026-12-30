//! Member access on typed receivers.

use super::*;

impl<'db> InferenceContext<'db> {
    /// Member access in value position. Inspection site: the receiver must
    /// resolve enough to look inside (rustc's `structurally_resolve`
    /// discipline). Class fields first; then methods on any receiver kind,
    /// as full signatures (self included) with the receiver pinning the
    /// class generics and fresh variables for the method's own - value
    /// position has no turbofish.
    pub(super) fn field_access(
        &mut self,
        at: ExprId,
        base_ty: &Ty,
        member: &baml_type::Name,
    ) -> Ty {
        let (ty, resolution) = self.field_access_resolved(at, base_ty, member);
        if let Some(resolution) = resolution {
            self.write_member_resolution(at, resolution);
        }
        ty
    }

    pub(super) fn report_bare_output_format_reference(
        &mut self,
        expr: ExprId,
        function: FunctionRef<'db>,
    ) {
        let Some(class) = callable_owner_type(self.db, function) else {
            return;
        };
        let is_output_format = callable_display_name(self.db, function).as_str() == "output_format"
            && self.lang().is(baml_base::LangPackage::Ai, class.root())
            && match class.name().as_str() {
                "Context" => class.namespace().is_empty(),
                "SpecCtx" => class
                    .namespace()
                    .iter()
                    .map(baml_type::Name::as_str)
                    .eq(["internal"]),
                _ => false,
            };
        if is_output_format {
            self.report_error(expr, TirTypeError::OutputFormatNotCalled);
        }
    }

    /// Class-owned fields have the same precedence in value and callee position.
    pub(super) fn class_field_access(
        &mut self,
        receiver: &Ty,
        member: &baml_type::Name,
    ) -> Option<(Ty, Option<MemberResolution<'db, Ty>>)> {
        let InferTy::Class(qtn, args) = receiver.kind() else {
            return None;
        };
        if let Some(baml_compiler2_hir::contributions::Definition::Class(class)) =
            self.facts.definition_of(qtn)
            && let Some((_, field_ty)) = crate::lower::class_field_types(self.db, class)
                .iter()
                .find(|(field, _)| field == member)
        {
            return Some((
                substitute_params(&crate::impls::interned_ty(field_ty), args),
                Some(MemberResolution::Field {
                    class: DeclRef::Source(class),
                    field: member.clone(),
                }),
            ));
        }
        if let Some(class) = mounted_class_loc(self.db, qtn)
            && let Some((_, field_ty, _)) = extern_class_row(self.db, class)
                .body
                .fields()
                .iter()
                .find(|(field, ..)| field == member)
        {
            return Some((
                substitute_params(&Ty::from_plain(field_ty), args),
                Some(MemberResolution::Field {
                    class: DeclRef::External(class),
                    field: member.clone(),
                }),
            ));
        }
        None
    }

    /// The resolution core behind [`InferenceContext::field_access`]:
    /// hands the resolution BACK instead of recording, so the union arm
    /// can drop its per-member recursion's resolutions (one expression,
    /// one recorded entry) and `member_callee` can key a call's entry on
    /// the CALLEE expression rather than the anchor.
    pub(super) fn field_access_resolved(
        &mut self,
        at: ExprId,
        base_ty: &Ty,
        member: &baml_type::Name,
    ) -> (Ty, Option<MemberResolution<'db, Ty>>) {
        // `structurally_resolve` expands weak aliases, so `json`
        // answers as its union and an alias-of-class answers as the
        // class - every arm below sees the target.
        let resolved = self.structurally_resolve(base_ty);
        if let Ok(slot) = member.as_str().parse::<usize>() {
            if let InferTy::Tuple(elements) = resolved.kind() {
                if let Some(element) = elements.get(slot) {
                    return (element.clone(), None);
                }
                self.report(PendingDiag::TupleIndexOutOfRange {
                    expr: at,
                    index: i64::try_from(slot).unwrap_or(i64::MAX),
                    tuple: resolved,
                    variant: None,
                });
                return (Ty::error(), None);
            }
        }
        if let Some(field) = self.class_field_access(&resolved, member) {
            return field;
        }
        // A union behaves as the intersection existential over the
        // interfaces every arm provides (TIR's rule): `member` resolves
        // through the SINGLE shared interface that declares it -
        // inference sugar for `union.upcast<I>().member`, `Self` bound to the
        // union itself. An arm's own class fields/methods are never
        // reachable (they need not agree across arms); zero shared
        // declarers report "no common interface", two or more are
        // ambiguous.
        if let InferTy::Union(members) = resolved.kind() {
            let members = members.to_vec();
            return self.union_member_access(at, &resolved, &members, member);
        }
        if let Some(candidate) =
            crate::method_resolution::lookup_method(self.db, &self.facts, &resolved, member)
        {
            // An own method does not arbitrate an interface clash (E0121)
            // - see the callee road's twin check.
            if let Some((sources, is_field, includes_inherent)) =
                crate::method_resolution::concrete_member_ambiguity(
                    self.db,
                    self.viewer(),
                    &self.facts,
                    &resolved,
                    member,
                )
            {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: at,
                        base: resolved.clone(),
                        member: member.clone(),
                        sources,
                        is_field,
                        includes_inherent,
                    });
                }
                return (Ty::error(), None);
            }
            let crate::method_resolution::MethodCandidate { method, class_args } = candidate;
            if self.reject_selfless_inherent_method(method, member, at) {
                return (Ty::error(), None);
            }
            if !self.suppressed(Suppress::MemberProbe) {
                self.report_bare_output_format_reference(at, method);
            }
            let class_count = class_args.len();
            let mut instantiation = class_args;
            // A VALUE reference: an own generic nothing solves is reported
            // as the unspecialized value (`GenericFunctionValueNotSpecialized`,
            // which names the fix), not as an uninferred slot.
            let own: Vec<Ty> = callable_signature(self.db, method)
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let has_own = !own.is_empty();
            instantiation.extend(own);
            // r-a registers required obligations at EVERY value
            // instantiation, whatever the spelling - a method read as a
            // VALUE obligates its own generics' bounds exactly as a
            // call would (add_required_obligations_for_value_path).
            self.register_callable_instantiation(method, &instantiation, at);
            if has_own && !self.suppressed(Suppress::MemberProbe) {
                // The bound value carries its own instantiation: the
                // receiver supplies the owner prefix at run time.
                self.write_call_type_args(at, &instantiation, class_count);
            }
            return (
                bind_receiver(instantiate_callable_signature(
                    self.db,
                    method,
                    &instantiation,
                )),
                Some(MemberResolution::Method {
                    callee: MethodCallee::Inherent(method),
                    receiver: Receiver::Bound,
                }),
            );
        }
        match crate::method_resolution::lookup_interface_member(
            self.db,
            self.viewer(),
            &self.facts,
            &resolved,
            member,
        ) {
            crate::method_resolution::InterfaceMemberLookup::Found(interface_member) => {
                if self.reject_selfless_instance_member(&interface_member, member, at) {
                    return (Ty::error(), None);
                }
                let resolution =
                    self.declarer_resolution(&interface_member.declarer, member, Receiver::Bound);
                return (
                    self.interface_member_value(interface_member, at),
                    resolution,
                );
            }
            crate::method_resolution::InterfaceMemberLookup::Ambiguous { sources, is_field } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: at,
                        base: resolved.clone(),
                        member: member.clone(),
                        sources,
                        is_field,
                        includes_inherent: false,
                    });
                }
                return (Ty::error(), None);
            }
            crate::method_resolution::InterfaceMemberLookup::FieldRequiresProjection {
                interface,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::FieldRequiresProjection {
                        expr: at,
                        base: resolved.clone(),
                        member: member.clone(),
                        interface,
                    });
                }
                // Reported above: `Error` taints the expression so the
                // missing view is not restated as a type mismatch.
                return (Ty::error(), None);
            }
            crate::method_resolution::InterfaceMemberLookup::SelfRestricted {
                interface,
                position,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::SelfRestrictedMember {
                        expr: at,
                        interface,
                        member: member.clone(),
                        position,
                    });
                }
                return (Ty::error(), None);
            }
            crate::method_resolution::InterfaceMemberLookup::NotFound => {}
        }
        // A definitely-missing member on a KNOWN base reports; an error
        // base is a cascade of an earlier failure (rustc's
        // tainted_by_errors discipline), and a PROBE leaves the report to
        // its committed frame. A var-carrying base is no cascade: it is
        // not inferred yet, and the `Error` returned here is permanent,
        // so it must report (rustc's E0282) rather than reach lowering.
        // `unknown` reports too: it is a first-class user type that must
        // be narrowed before member access, not an error sentinel.
        if !self.suppressed(Suppress::MemberProbe) && !resolved.has_error() {
            // The report owns the receiver's open classes.
            self.table.taint_vars_in(&resolved);
            self.report(if resolved.has_infer() {
                PendingDiag::Final(TirDiagnostic::error(
                    at,
                    TirTypeError::ReceiverTypeMustBeKnown {
                        member: member.clone(),
                    },
                ))
            } else {
                PendingDiag::UnresolvedMember {
                    expr: at,
                    base: resolved.clone(),
                    member: member.clone(),
                }
            });
        }
        (Ty::error(), None)
    }

    /// The one realized declaring-interface view a UNION receiver's
    /// field access dispatches through, when every member matches an
    /// impl of the SAME realized interface declaring `field` - proper
    /// dyn dispatch (rust's `dyn Trait` field-object shape; TIR's
    /// union-receiver rule). Any member without a unique matching view,
    /// or two members with different realized views, resolves nothing:
    /// absent, so MIR falls back, never a wrong view.
    /// Member access on a UNION receiver in value position: resolve
    /// through the single interface every arm shares, or report which of
    /// the three failure shapes applies (no common declarer, ambiguous
    /// declarers, `Self`-restricted method).
    pub(super) fn union_member_access(
        &mut self,
        at: ExprId,
        union_ty: &Ty,
        members: &[Ty],
        member: &baml_type::Name,
    ) -> (Ty, Option<MemberResolution<'db, Ty>>) {
        match crate::method_resolution::lookup_union_member(
            self.db,
            self.viewer(),
            &self.facts,
            union_ty,
            members,
            member,
        ) {
            crate::method_resolution::UnionMemberLookup::Found(interface_member) => {
                if self.reject_selfless_instance_member(&interface_member, member, at) {
                    return (Ty::error(), None);
                }
                let resolution =
                    self.declarer_resolution(&interface_member.declarer, member, Receiver::Bound);
                (
                    self.interface_member_value(interface_member, at),
                    resolution,
                )
            }
            crate::method_resolution::UnionMemberLookup::AssociatedTypeConflict {
                is_method,
                types,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::UnionAssociatedTypeConflict {
                        expr: at,
                        base: union_ty.clone(),
                        member: member.clone(),
                        is_method,
                        types,
                    });
                }
                (Ty::error(), None)
            }
            crate::method_resolution::UnionMemberLookup::Ambiguous { sources, is_field } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: at,
                        base: union_ty.clone(),
                        member: member.clone(),
                        sources,
                        is_field,
                        includes_inherent: false,
                    });
                }
                (Ty::error(), None)
            }
            crate::method_resolution::UnionMemberLookup::SelfRestricted {
                interface,
                position,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::SelfRestrictedMember {
                        expr: at,
                        interface,
                        member: member.clone(),
                        position,
                    });
                }
                (Ty::error(), None)
            }
            crate::method_resolution::UnionMemberLookup::NoCommonInterface => {
                // An unsolved arm contributes no interfaces, so the miss may
                // only mean "not inferred yet" - still a permanent `Error`.
                if !self.suppressed(Suppress::MemberProbe) && !union_ty.has_error() {
                    // The report owns the receiver's open classes.
                    self.table.taint_vars_in(union_ty);
                    self.report(if union_ty.has_infer() {
                        PendingDiag::Final(TirDiagnostic::error(
                            at,
                            TirTypeError::ReceiverTypeMustBeKnown {
                                member: member.clone(),
                            },
                        ))
                    } else {
                        PendingDiag::UnionNoCommonInterface {
                            expr: at,
                            base: union_ty.clone(),
                            member: member.clone(),
                        }
                    });
                }
                (Ty::error(), None)
            }
        }
    }

    /// The recorded resolution for an interface member's declarer, when
    /// one applies (the concrete-field backing link is not resolved yet -
    /// no entry rather than a wrong one).
    // A method for call-site symmetry with the other resolution writers.
    #[expect(clippy::unused_self)]
    pub(super) fn declarer_resolution(
        &self,
        declarer: &crate::method_resolution::MemberDeclarer<'db>,
        member: &baml_type::Name,
        receiver: Receiver,
    ) -> Option<MemberResolution<'db, Ty>> {
        use crate::method_resolution::MemberDeclarer;
        match declarer {
            MemberDeclarer::VirtualField {
                interface,
                realized,
                field_index,
            } => Some(MemberResolution::InterfaceVirtualField {
                interface: *interface,
                view: realized.existential(),
                field_index: *field_index,
                field: member.clone(),
            }),
            MemberDeclarer::VirtualMethod {
                interface,
                realized,
                ..
            } => Some(MemberResolution::Method {
                callee: MethodCallee::Virtual {
                    interface: *interface,
                    view: realized.existential(),
                    method: member.clone(),
                },
                receiver,
            }),
            MemberDeclarer::ImplMethod {
                block,
                func,
                frame_type_args,
            } => Some(MemberResolution::Method {
                callee: MethodCallee::Concrete {
                    impl_block: *block,
                    func: *func,
                    frame_type_args: frame_type_args.clone(),
                },
                receiver,
            }),
            MemberDeclarer::ImplField { .. } => None,
        }
    }

    /// If `name` is a FIELD declared by an interface this class
    /// implements, the class field backing it (`field as class_field`
    /// link, else the same name). `None` when no implemented interface
    /// declares it. The class's impls are enumerated like every other
    /// receiver's, through the impl registry.
    pub(super) fn constructor_interface_field_link(
        &self,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        name: &baml_type::Name,
    ) -> Option<baml_type::Name> {
        let db = self.db;
        let pkg = baml_compiler2_hir::file_package::file_package(db, class.file(db));
        let pkg_items = baml_compiler2_hir::package::package_items(db, pkg.root);
        let self_ty = crate::lower::class_self_ty(db, class);
        for resolved in crate::impls::impls_for_type(db, pkg.root, &self_ty) {
            // Field links are source data (an interface with fields is
            // implemented in-body, so the block is in this compilation).
            let crate::impls::ResolvedImplFacts::Source {
                block: impl_loc, ..
            } = resolved.facts
            else {
                continue;
            };
            let block = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
            let Some(interface) = crate::interfaces::resolve_ref_to_interface(
                db,
                &block.type_refs,
                block.interface_target,
                pkg_items,
                &pkg.namespace_path,
            ) else {
                continue;
            };
            let declares = baml_compiler2_hir::item_data::interface_data(db, interface)
                .fields
                .iter()
                .any(|field| field.name == *name);
            if !declares {
                continue;
            }
            let link = block
                .field_links
                .iter()
                .find(|link| link.interface_field == *name)
                .map(|link| link.class_field.clone())
                .unwrap_or_else(|| name.clone());
            return Some(link);
        }
        None
    }

    /// A realized interface rendered for a diagnostic's `upcast<I>()` hint: a
    /// local name inside a namespaced body spells its full `root...` path
    /// (the unqualified spelling may not resolve there), and generic args
    /// ride along so same-interface-different-args sources stay distinct
    /// (TIR's `qualified_interface_display`).
    /// Where the language packages are installed.
    pub(super) fn lang(&self) -> baml_base::LangRoots {
        baml_compiler2_hir::package::lang_roots(self.db)
    }

    /// A declaration of an installed language package, or `None` when that
    /// package is not installed — in which case nothing it declares exists
    /// and the rule asking for it does not apply.
    pub(super) fn lang_decl(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> Option<baml_type::DeclName> {
        let root = self.lang().get(package)?;
        Some(baml_type::DeclName::in_root(
            root,
            namespace
                .iter()
                .copied()
                .map(baml_type::Name::new)
                .collect(),
            baml_type::Name::new(name),
        ))
    }

    /// A function of an installed language package, by that package's
    /// IDENTITY — the road for every path the compiler itself writes
    /// (`baml.json.to`, `baml.regex.new`), which no name in the body's scope
    /// can capture. `None` when the package is not installed or declares no
    /// such function.
    pub(super) fn lang_value(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> Option<ResolvedValue<'db>> {
        let root = self.lang().get(package)?;
        let segments: Vec<baml_type::Name> = std::iter::once(package.manifest_name())
            .chain(namespace.iter().copied())
            .chain(std::iter::once(name))
            .map(baml_type::Name::new)
            .collect();
        self.lower.resolve_value(PathHead::Lang(root), &segments)
    }

    /// The interface existential `package.namespace.name`, or the error
    /// sentinel when the package is not installed.
    pub(super) fn lang_interface_ty(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> Ty {
        match self.lang_decl(package, namespace, name) {
            Some(decl) => Ty::intern(InferTy::Interface(decl, Box::new([]), Box::new([]))),
            None => Ty::error(),
        }
    }

    /// The viewpoint this body's diagnostics spell types from: its own file,
    /// so a type reads as the file's source writes it.
    pub(super) fn viewpoint(&self) -> crate::render::Viewpoint<'db> {
        crate::render::Viewpoint::for_file(self.db, self.owner_file)
    }

    /// The package this body belongs to: what its member lookups can see and
    /// the viewpoint its diagnostics render from.
    pub(super) fn viewer(&self) -> baml_base::SourceRoot {
        baml_compiler2_hir::file_package::file_package(self.db, self.owner_file).root
    }

    pub(super) fn qualified_interface_display(
        &self,
        iface: &baml_type::interned::InferInterface,
    ) -> String {
        let qtn = &iface.name;
        let vp = self.viewpoint();
        // The hint is source the reader pastes, so the interface is spelled
        // as source in this file writes it; one the file cannot write (no
        // edge to its package) is shown as the viewpoint displays it.
        let base = match vp.source_path(qtn) {
            Ok(path) => path,
            Err(_) => qtn.spell(&vp),
        };
        if iface.generics.is_empty() {
            base
        } else {
            let args = iface
                .generics
                .iter()
                .map(|arg| rendered_plain(arg).spell(&self.viewpoint()))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{base}<{args}>")
        }
    }

    /// An interface member in VALUE position: no turbofish, so a default
    /// method's own generics instantiate fresh; methods bind their
    /// receiver. Shared by field access and the `default.` value road.
    /// Whether a resolved interface METHOD takes a `self` receiver. A
    /// `self`-less method is an associated function, not an instance member:
    /// it is reachable through the type-qualified spellings only (Rust's
    /// E0599 "associated function, not method" split), because the receiver
    /// spellings' lowering passes the receiver as `self` — which a
    /// `self`-less callee has no slot for.
    pub(super) fn interface_member_takes_self(
        &self,
        member: &crate::method_resolution::InterfaceMember<'db>,
    ) -> bool {
        use crate::method_resolution::MemberDeclarer;
        match &member.declarer {
            MemberDeclarer::VirtualMethod { method, .. }
            | MemberDeclarer::ImplMethod { func: method, .. } => {
                callable_takes_self(self.db, *method)
            }
            // Fields have no receiver-vs-associated split.
            MemberDeclarer::VirtualField { .. } | MemberDeclarer::ImplField { .. } => true,
        }
    }

    /// Reject a `self`-less interface method reached through a VALUE receiver
    /// (`f.make(5)`, `f.upcast<I>().make()`, union receivers): returns `true` and
    /// reports when the member is such a method. See
    /// [`Self::interface_member_takes_self`] for why this cannot be allowed
    /// to slide (the receiver would be passed into the first real parameter).
    /// A class-INHERENT static (`function make(seed: int) -> Widget`) reached
    /// through a value receiver. Rejected for the same reason its interface
    /// twin is: the receiver contributes nothing the call needs, and reading
    /// it as one is what allowed it to be smuggled into the first real
    /// parameter. `Widget.make(..)` is the spelling.
    pub(super) fn reject_selfless_inherent_method(
        &mut self,
        method: FunctionRef<'db>,
        member_name: &baml_type::Name,
        at: ExprId,
    ) -> bool {
        if callable_takes_self(self.db, method) {
            return false;
        }
        if !self.suppressed(Suppress::MemberProbe) {
            // An in-class `implements` method resolves as an ordinary class
            // candidate, so this road — not the member-lookup one — is where a
            // CONCRETE receiver's interface static lands. Name its interface
            // when it has one; `None` is reserved for genuinely inherent
            // statics, whose spelling is the owning type.
            let interface_name = match method {
                DeclRef::Source(method) => self.declaring_interface_of_method(method),
                // A served package's static: its row's declaring interface
                // is not on the row, so the message stays the general one.
                DeclRef::External(_) => None,
            };
            self.report_error(
                at,
                TirTypeError::SelflessInstanceMember {
                    interface_name,
                    method_name: member_name.clone(),
                },
            );
        }
        true
    }

    /// The interface a resolved member was declared by, for the diagnostic
    /// that names it. Both METHOD declarers can answer: a symbolic receiver
    /// carries the interface directly, and a concrete one carries the impl's
    /// method, whose interface target is recorded (an adopted default body
    /// is owned by the interface itself). The FIELD declarers cannot occur
    /// here — the only caller has already required `member.is_method`.
    pub(super) fn member_declaring_interface(
        &self,
        declarer: &crate::method_resolution::MemberDeclarer<'db>,
    ) -> Option<baml_type::Name> {
        use crate::method_resolution::MemberDeclarer;

        match declarer {
            MemberDeclarer::VirtualMethod { interface, .. } => Some(match interface {
                DeclRef::Source(interface) => self.interface_short_name(*interface),
                DeclRef::External(interface) => interface.head(self.db).name().clone(),
            }),
            MemberDeclarer::ImplMethod { func, .. } => match func {
                DeclRef::Source(func) => self.declaring_interface_of_method(*func),
                // A served row's dispatch slot names its interface.
                DeclRef::External(func) => match func.slot(self.db) {
                    crate::callable::ExternalCallTarget::Interface { interface, .. } => {
                        Some(interface.name().clone())
                    }
                    crate::callable::ExternalCallTarget::Free { .. }
                    | crate::callable::ExternalCallTarget::Method { .. } => None,
                },
            },
            // FIELD declarers cannot reach here — the only caller has already
            // required `member.is_method`.
            MemberDeclarer::VirtualField { .. } | MemberDeclarer::ImplField { .. } => None,
        }
    }

    pub(super) fn interface_short_name(
        &self,
        interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    ) -> baml_type::Name {
        baml_compiler2_hir::item_data::interface_data(self.db, interface)
            .name
            .clone()
    }

    /// The interface a METHOD belongs to, from the method alone: an inherited
    /// default body is owned by the interface, and a method written inside an
    /// `implements` block records that block's interface target. `None` for a
    /// genuinely inherent method, which no interface declares.
    ///
    /// Keyed on the method rather than the resolution because BOTH `self`-less
    /// rejections need the answer and reach it differently — a member lookup
    /// hands back a declarer, while an in-class `implements` method resolves
    /// as an ordinary class candidate with no declarer at all.
    pub(super) fn declaring_interface_of_method(
        &self,
        func: baml_compiler2_hir::loc::FunctionLoc<'db>,
    ) -> Option<baml_type::Name> {
        if let Some(baml_compiler2_hir::item_data::MethodOwner::Interface(interface)) =
            baml_compiler2_hir::item_data::method_owner(self.db, func)
        {
            return Some(self.interface_short_name(interface));
        }
        let target =
            baml_compiler2_hir::item_data::method_interface_target(self.db, func).as_ref()?;
        let target_ty = self.lower.lower_type_ref_at(
            &target.type_refs,
            target.target,
            crate::lower::TypePosition::ConstraintHead,
        );
        match &target_ty {
            baml_type::LoweringTy::Interface(name, ..) => Some(name.name().clone()),
            _ => None,
        }
    }

    /// A `self`-less member reached through a VALUE receiver. Rejected
    /// whatever the receiver's kind — concrete, existential, or union: the
    /// value contributes nothing the call needs, and reading it as a receiver
    /// is what let it be smuggled into the first real parameter. The
    /// type-qualified spellings are the only roads, so the receiver itself is
    /// not a parameter here.
    pub(super) fn reject_selfless_instance_member(
        &mut self,
        member: &crate::method_resolution::InterfaceMember<'db>,
        member_name: &baml_type::Name,
        at: ExprId,
    ) -> bool {
        if !member.is_method || self.interface_member_takes_self(member) {
            return false;
        }
        if !self.suppressed(Suppress::MemberProbe) {
            let interface_name = self.member_declaring_interface(&member.declarer);
            self.report_error(
                at,
                TirTypeError::SelflessInstanceMember {
                    interface_name,
                    method_name: member_name.clone(),
                },
            );
        }
        true
    }

    pub(super) fn interface_member_value(
        &mut self,
        interface_member: crate::method_resolution::InterfaceMember<'db>,
        at: ExprId,
    ) -> Ty {
        if let Some(crate::method_resolution::PendingOwnGenerics {
            callable,
            prefix,
            arms,
        }) = interface_member.pending_own
        {
            // A VALUE reference, reported as the unspecialized value (see
            // the inherent method value road), not as an uninferred slot;
            // its bounds are judged here, as a call's are at the call.
            let own: Vec<Ty> = callable_signature(self.db, callable)
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let owner_count = prefix.len();
            let has_own = !own.is_empty();
            let mut instantiation = prefix;
            instantiation.extend(own);
            self.register_callable_instantiation(callable, &instantiation, at);
            if has_own && !self.suppressed(Suppress::MemberProbe) {
                // The bound value carries its own instantiation, as the
                // inherent method value road records it: the receiver (or
                // `default`'s adopted frame) supplies the owner prefix.
                self.write_call_type_args(at, &instantiation, owner_count);
            }
            return bind_receiver(crate::method_resolution::instantiate_member_signature(
                self.db,
                &self.facts,
                callable,
                &instantiation,
                arms.as_deref(),
            ));
        }
        // Same rule as the call road: a `self`-less method binds nothing.
        if interface_member.is_method && self.interface_member_takes_self(&interface_member) {
            return bind_receiver(interface_member.ty);
        }
        interface_member.ty
    }
}
