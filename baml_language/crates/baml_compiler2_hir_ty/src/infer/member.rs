//! Member access on typed receivers.

use baml_compiler2_hir::item_data::{
    MethodOwner, function_data, function_has_body, interface_data, method_interface_target,
    method_owner,
};

use super::{
    DeclRef, Definition, ExprId, FunctionRef, InferInterface, InferTy, InferenceContext,
    MemberResolution, MethodCallee, Name, PendingDiag, Receiver, Spell, Suppress, TirDiagnostic,
    TirTypeError, Ty, bind_receiver, callable_display_name, callable_owner_type,
    callable_signature, callable_takes_self, extern_class_row, instantiate_callable_signature,
    is_cleanup_method_resolution, rendered_plain, substitute_params,
};
use crate::{
    lower::TypePosition,
    method_resolution::{
        InterfaceMember, MemberLookup, class_named, instantiate_member_signature, interface_named,
        lookup_member, member_on_interface,
    },
};

impl<'db> InferenceContext<'db> {
    /// Member access in value position: a class's own field first, then the
    /// methods and interface members of any receiver, a method bound to its
    /// receiver. The receiver must resolve enough to look inside (rustc's
    /// `structurally_resolve` discipline).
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

    fn report_bare_output_format_reference(&mut self, expr: ExprId, function: FunctionRef<'db>) {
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
    fn class_field_access(
        &self,
        receiver: &Ty,
        member: &Name,
    ) -> Option<(Ty, MemberResolution<'db, Ty>)> {
        let InferTy::Class(name, args) = receiver.kind() else {
            return None;
        };
        let class = class_named(self.db, &self.facts, name)?;
        let field_ty = match class {
            DeclRef::Source(class) => crate::lower::resolve_class_fields(self.db, class)
                .iter()
                .find(|(field, _)| field == member)
                .map(|(_, ty)| crate::impls::interned_ty(ty)),
            DeclRef::External(class) => extern_class_row(self.db, class)
                .body
                .fields()
                .iter()
                .find(|(field, ..)| field == member)
                .map(|(_, ty, _)| Ty::from_plain(ty)),
        }?;
        Some((
            substitute_params(&field_ty, args),
            MemberResolution::Field {
                class,
                field: member.clone(),
            },
        ))
    }

    /// [`Self::field_access`], handing the resolution back instead of
    /// recording it: a path step belongs to its path's entry.
    pub(super) fn field_access_resolved(
        &mut self,
        at: ExprId,
        base_ty: &Ty,
        member: &Name,
    ) -> (Ty, Option<MemberResolution<'db, Ty>>) {
        // Expands weak aliases, so `json` answers as its union and an alias
        // of a class as the class.
        let receiver = self.structurally_resolve(base_ty);
        if let InferTy::Tuple(elements) = receiver.kind()
            && let Ok(slot) = member.as_str().parse::<usize>()
        {
            if let Some(element) = elements.get(slot) {
                return (element.clone(), None);
            }
            self.report(PendingDiag::TupleIndexOutOfRange {
                expr: at,
                index: i64::try_from(slot).unwrap_or(i64::MAX),
                tuple: receiver,
                variant: None,
            });
            return (Ty::error(), None);
        }
        if let Some((ty, resolution)) = self.class_field_access(&receiver, member) {
            return (ty, Some(resolution));
        }
        if let Some((ty, resolution)) = self.instance_member(at, None, &receiver, member) {
            return (ty, resolution);
        }
        self.report_missing_member(at, at, &receiver, member);
        (Ty::error(), None)
    }

    /// `receiver.member` in callee position: a method, whose first parameter
    /// `receiver` fills. A FIELD holding a function value is called as
    /// `(receiver.member)(..)`. Diagnostics anchor at `member_expr`, the
    /// member access itself.
    pub(super) fn member_callee(
        &mut self,
        call: ExprId,
        member_expr: ExprId,
        receiver: &Ty,
        member: &Name,
    ) -> (Ty, Option<MemberResolution<'db, Ty>>) {
        let receiver = self.structurally_resolve(receiver);
        if member.as_str().parse::<u32>().is_ok() {
            self.report_error(member_expr, TirTypeError::FunctionFieldNeedsParens);
            return (Ty::error(), None);
        }
        if let Some(found) = self.instance_member(member_expr, Some(call), &receiver, member) {
            return found;
        }
        // The impl registry fails safe on a receiver still carrying inference
        // variables; probe the impls by unification instead. The probe cannot
        // tell concrete from virtual dispatch, so no resolution is recorded,
        // and the ban on calling `cleanup` is checked here.
        if receiver.has_infer()
            && let Some(found) = self.probe_impl_member(&receiver, member, call)
        {
            if !self.suppressed(Suppress::MemberProbe)
                && is_cleanup_method_resolution(self.db, &found.resolution)
            {
                self.report_error(member_expr, TirTypeError::ExplicitCleanupCall);
            }
            return (self.interface_member_callee(found, member_expr, call), None);
        }
        if self.class_field_access(&receiver, member).is_some() {
            self.report_error(member_expr, TirTypeError::FunctionFieldNeedsParens);
        } else {
            self.report_missing_member(member_expr, call, &receiver, member);
        }
        (Ty::error(), None)
    }

    /// What [`lookup_member`] finds for a resolved receiver: the member's
    /// type (a method read as a value is bound to its receiver, one called
    /// keeps its `self` parameter) and its resolution, or the reported reason
    /// it cannot be picked. `None` when there is no such member, for the
    /// caller to try its own tiers and report.
    fn instance_member(
        &mut self,
        at: ExprId,
        call: Option<ExprId>,
        receiver: &Ty,
        member: &Name,
    ) -> Option<(Ty, Option<MemberResolution<'db, Ty>>)> {
        let failure = match lookup_member(self.db, self.viewer(), &self.facts, receiver, member) {
            MemberLookup::NotFound => return None,
            MemberLookup::Inherent { method, class_args } => {
                if self.reject_selfless_method(method, at) {
                    return Some((Ty::error(), None));
                }
                if call.is_none() && !self.suppressed(Suppress::MemberProbe) {
                    self.report_bare_output_format_reference(at, method);
                }
                let instantiation = self.instantiate_named(method, class_args, at, call);
                let ty = instantiate_callable_signature(self.db, method, &instantiation);
                return Some((
                    if call.is_some() {
                        ty
                    } else {
                        bind_receiver(ty)
                    },
                    Some(MemberResolution::Method {
                        callee: MethodCallee::Inherent(method),
                        receiver: Receiver::Bound,
                    }),
                ));
            }
            MemberLookup::Interface(found) => {
                let resolution = found.resolution.clone();
                let ty = match call {
                    Some(call) => self.interface_member_callee(*found, at, call),
                    None => self.interface_member_value(*found, at),
                };
                return Some((ty, Some(resolution)));
            }
            // The class's own field is the one a read finds.
            MemberLookup::Ambiguous { is_field: true, .. }
            | MemberLookup::FieldRequiresProjection { .. }
                if self.class_field_access(receiver, member).is_some() =>
            {
                return None;
            }
            MemberLookup::Ambiguous {
                sources,
                is_field,
                includes_inherent,
            } => PendingDiag::AmbiguousMember {
                expr: at,
                base: receiver.clone(),
                member: member.clone(),
                sources,
                is_field,
                includes_inherent,
            },
            MemberLookup::FieldRequiresProjection { interface } => {
                PendingDiag::FieldRequiresProjection {
                    expr: at,
                    base: receiver.clone(),
                    member: member.clone(),
                    interface,
                }
            }
            MemberLookup::SelfRestricted {
                interface,
                position,
            } => PendingDiag::SelfRestrictedMember {
                expr: at,
                interface,
                member: member.clone(),
                position,
            },
            MemberLookup::AssociatedTypeConflict { is_method, types } => {
                PendingDiag::UnionAssociatedTypeConflict {
                    expr: at,
                    base: receiver.clone(),
                    member: member.clone(),
                    is_method,
                    types,
                }
            }
        };
        if !self.suppressed(Suppress::MemberProbe) {
            self.report(failure);
        }
        // `Error` keeps the failure from being restated as a type mismatch.
        Some((Ty::error(), None))
    }

    /// Reports that `receiver` has no `member`, at `missing_at`. An error
    /// receiver is a cascade of an earlier failure, and a probe leaves the
    /// report to its committed frame. A receiver not inferred yet is neither:
    /// the access is already typed `Error`, which a later solve cannot
    /// repair, so it is reported (at `at`) rather than left to reach lowering.
    fn report_missing_member(
        &mut self,
        at: ExprId,
        missing_at: ExprId,
        receiver: &Ty,
        member: &Name,
    ) {
        if self.suppressed(Suppress::MemberProbe) || receiver.has_error() {
            return;
        }
        let member = member.clone();
        // The report owns the receiver's open classes.
        self.table.taint_vars_in(receiver);
        self.report(if receiver.has_infer() {
            PendingDiag::Final(TirDiagnostic::error(
                at,
                TirTypeError::ReceiverTypeMustBeKnown { member },
            ))
        } else if matches!(receiver.kind(), InferTy::Union(_)) {
            // Each arm may well declare `member`, through different interfaces.
            PendingDiag::UnionNoCommonInterface {
                expr: missing_at,
                base: receiver.clone(),
                member,
            }
        } else {
            PendingDiag::UnresolvedMember {
                expr: missing_at,
                base: receiver.clone(),
                member,
            }
        });
    }

    /// The instantiation of a named function: `owner` (the frame prefix a
    /// receiver pins), then the function's own generics, from the call's type
    /// arguments or fresh. Records it, and registers the declared bounds,
    /// which a method read as a VALUE owes as much as a called one.
    pub(super) fn instantiate_named(
        &mut self,
        method: FunctionRef<'db>,
        owner: Vec<Ty>,
        at: ExprId,
        call: Option<ExprId>,
    ) -> Vec<Ty> {
        let own_params = &callable_signature(self.db, method).generic_params;
        let own_offset = owner.len();
        let mut instantiation = owner;
        if let Some(call) = call {
            let position = if self.is_reflect_package_function_lookup(method) {
                TypePosition::ExtractionContract
            } else {
                TypePosition::Existential
            };
            let name = callable_display_name(self.db, method);
            instantiation.extend(self.instantiation_args_at(
                call,
                own_params,
                Some(name),
                position,
            ));
            self.write_call_type_args(call, &instantiation, own_offset);
        } else {
            // An own generic nothing solves is reported as the unspecialized
            // value (`GenericFunctionValueNotSpecialized`, which names the
            // fix), not as an uninferred slot.
            for param in own_params {
                instantiation.push(self.fresh_generic_arg(param));
            }
            if !own_params.is_empty() && !self.suppressed(Suppress::MemberProbe) {
                self.write_call_type_args(at, &instantiation, own_offset);
            }
        }
        self.register_callable_instantiation(method, &instantiation, call.unwrap_or(at));
        instantiation
    }

    /// An interface member's type with a method's own generics instantiated.
    fn interface_member_type(
        &mut self,
        member: InterfaceMember<'db>,
        at: ExprId,
        call: Option<ExprId>,
    ) -> Ty {
        let Some(method) = member.method else {
            return member.ty;
        };
        if self.reject_selfless_method(method, at) {
            return Ty::error();
        }
        if callable_signature(self.db, method)
            .generic_params
            .is_empty()
        {
            if let Some(call) = call {
                self.instantiation_args(call, &[], Some(callable_display_name(self.db, method)));
            }
            // The plan of a call carries a statically resolved callee's whole
            // frame, generics of its own or not.
            if let Some(call) = call
                && matches!(
                    member.resolution,
                    MemberResolution::Method {
                        callee: MethodCallee::Concrete { .. },
                        ..
                    }
                )
            {
                self.write_call_type_args(call, &member.frame, member.frame.len());
            }
            return member.ty;
        }
        let instantiation = self.instantiate_named(method, member.frame, at, call);
        instantiate_member_signature(
            self.db,
            &self.facts,
            method,
            &instantiation,
            member.arms.as_deref(),
        )
    }

    /// An interface member in value position: a method binds its receiver.
    pub(super) fn interface_member_value(
        &mut self,
        member: InterfaceMember<'db>,
        at: ExprId,
    ) -> Ty {
        let is_method = member.method.is_some();
        let ty = self.interface_member_type(member, at, None);
        if is_method { bind_receiver(ty) } else { ty }
    }

    /// An interface member in callee position.
    pub(super) fn interface_member_callee(
        &mut self,
        member: InterfaceMember<'db>,
        at: ExprId,
        call: ExprId,
    ) -> Ty {
        if member.method.is_none() {
            self.report_error(call, TirTypeError::FunctionFieldNeedsParens);
            return Ty::error();
        }
        self.interface_member_type(member, at, Some(call))
    }

    /// Rejects a `self`-less method reached through a value receiver
    /// (`w.make(5)`), returning whether it did. The value contributes nothing
    /// such a call needs, and lowering would pass it as the first real
    /// parameter; the type-qualified spellings are the only roads. The
    /// diagnostic names the method's interface, or its class when inherent.
    fn reject_selfless_method(&mut self, method: FunctionRef<'db>, at: ExprId) -> bool {
        if callable_takes_self(self.db, method) {
            return false;
        }
        if !self.suppressed(Suppress::MemberProbe) {
            let error = TirTypeError::SelflessInstanceMember {
                interface_name: self.declaring_interface_of_method(method),
                method_name: callable_display_name(self.db, method).clone(),
            };
            self.report_error(at, error);
        }
        true
    }

    /// The interface that declares `method`, or whose `implements` block it is
    /// written in. `None` for an inherent method.
    fn declaring_interface_of_method(&self, method: FunctionRef<'db>) -> Option<Name> {
        let owner = callable_owner_type(self.db, method)?;
        interface_named(self.db, &self.facts, &owner).map(|_| owner.name().clone())
    }

    /// `default.member` inside an `implements` block: the target interface's
    /// member with `Self` the implementor, when the interface gives it
    /// MEANING, by a field or a default body. A required method has nothing
    /// to delegate to. `None` anywhere else, for ordinary resolution.
    pub(super) fn default_member(&mut self, member: &Name) -> Option<InterfaceMember<'db>> {
        let function = self.owner_function()?;
        // `default` stands for `self` seen as the interface.
        if !callable_takes_self(self.db, DeclRef::Source(function)) {
            return None;
        }
        let written = method_interface_target(self.db, function).as_ref()?;
        let target_ty = self.lower.lower_type_ref_at(
            &written.type_refs,
            written.target,
            TypePosition::ConstraintHead,
        );
        let target = InferInterface::of_ty(&crate::impls::interned_ty(
            &crate::lower::reject_holes(&target_ty),
        ))?;
        let Some(MethodOwner::Impl(block)) = method_owner(self.db, function) else {
            return None;
        };
        let self_ty = crate::impls::interned_ty(&crate::lower::impl_self_ty(self.db, block));
        // BUG: only a SOURCE interface's default is reachable here. An impl
        // of a MOUNTED interface cannot delegate to that interface's default
        // body (`default.m()` reports E0003, unresolved name), although the
        // exported row carries the method and the runtime loader binds a
        // mounted default body (`DeclPath::InterfaceBody(BodyKey::Default)`
        // at the mount's dependency slot) — resolve the member from the row.
        let Some(Definition::Interface(interface)) = self.facts.definition_of(&target.name) else {
            return None;
        };
        let data = interface_data(self.db, interface);
        let provided = data.fields.iter().any(|field| field.name == *member)
            || data.methods.iter().any(|&method| {
                function_has_body(self.db, method) && function_data(self.db, method).name == *member
            });
        if !provided {
            return None;
        }
        member_on_interface(self.db, &self.facts, &target, &self_ty, member)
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
        let self_ty = crate::lower::class_self_ty(db, class);
        for resolved in crate::impls::impls_for_type(db, pkg.root, &self_ty) {
            // Field links are source data (an interface with fields is
            // implemented in-body, so the block is in this compilation).
            let baml_compiler2_hir::loc::DeclRef::Source(impl_loc) = resolved.block else {
                continue;
            };
            let Some(Definition::Interface(interface)) =
                self.facts.definition_of(&resolved.implemented().name)
            else {
                continue;
            };
            let declares = interface_data(db, interface)
                .fields
                .iter()
                .any(|field| field.name == *name);
            if !declares {
                continue;
            }
            let link = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc)
                .field_links
                .iter()
                .find(|link| link.interface_field == *name)
                .map_or_else(|| name.clone(), |link| link.class_field.clone());
            return Some(link);
        }
        None
    }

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

    /// A realized interface rendered for a diagnostic's `upcast<I>()` hint: a
    /// local name inside a namespaced body spells its full `root...` path
    /// (the unqualified spelling may not resolve there), and generic args
    /// ride along so same-interface-different-args sources stay distinct.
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
                .map(|arg| rendered_plain(arg).spell(&vp))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{base}<{args}>")
        }
    }
}
