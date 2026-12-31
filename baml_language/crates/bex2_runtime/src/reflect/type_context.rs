//! [`baml_type::normalize::TypeContext`] and open-world impl-rule selection over
//! `bex2_heap_types` [`PackageArena`](bex2_heap_types::PackageArena) objects.
//!
//! All canonical type normalization, equivalence (`==` on `reflect.Type`), and
//! subtyping (`Class.instantiate`, `Class.get_field`, `Tuple.instantiate`, etc.)
//! flow directly through `baml_type::normalize::TypeContext` — never through a
//! re-implemented subtype/equivalence fork.

use std::borrow::Cow;

use baml_type::{
    FunctionParamMode, Interface, Literal, Name, ParamTy, RealizedTy, Ty, TyTemplate,
    normalize::{ProjectionStep, TypeContext, WellKnownHead},
};
use bex2_heap_types::{
    ArenaOption, ClassObject, EnumObject, ImplRuleObject, InterfaceObject, Object, ObjectHeader,
    ObjectLayout, ThinPtr, TypeAliasObject, TypeHead,
};

use crate::static_materialize::MaterializedProgram;

const MAX_OBLIGATION_DEPTH: usize = 32;

type Obligation = (
    RealizedTy<TypeHead>,
    TypeHead,
    Vec<RealizedTy<TypeHead>>,
    Vec<(Name, RealizedTy<TypeHead>)>,
);

/// Read-only [`TypeContext`] backed directly by the immutable static
/// [`MaterializedProgram`] (`PackageArena` objects).
#[derive(Clone, Copy)]
pub(crate) struct RuntimeTypeContext<'a> {
    program: Option<&'a MaterializedProgram>,
}

impl<'a> RuntimeTypeContext<'a> {
    pub(crate) fn from_worker(worker: *const bex2_abi::OSWorker) -> Self {
        if worker.is_null() {
            return Self { program: None };
        }
        let rt = unsafe { (*worker).runtime() };
        let ptr = rt.static_program().cast::<MaterializedProgram>();
        let program = unsafe { ptr.as_ref() };
        Self { program }
    }

    pub(crate) const fn program(self) -> Option<&'a MaterializedProgram> {
        self.program
    }

    fn assoc_name(self, iface: ThinPtr<InterfaceObject>, idx: u32) -> Option<&'a Name> {
        self.program?.interface_assoc_names(iface).get(idx as usize)
    }

    fn assoc_index(self, iface: ThinPtr<InterfaceObject>, name: &Name) -> Option<u32> {
        self.program?
            .interface_assoc_names(iface)
            .iter()
            .position(|n| n == name)
            .and_then(|pos| u32::try_from(pos).ok())
    }

    /// Returns whether `concrete_ty` nominally implements `iface<requested_args, requested_assoc>`.
    pub(crate) fn type_implements(
        self,
        concrete_ty: &RealizedTy<TypeHead>,
        iface: TypeHead,
        requested_args: &[RealizedTy<TypeHead>],
        requested_assoc: &[(Name, RealizedTy<TypeHead>)],
    ) -> bool {
        let mut stack = Vec::new();
        self.prove(
            concrete_ty,
            iface,
            requested_args,
            requested_assoc,
            &mut stack,
        )
    }

    /// Whether `ty` names one run-time type, which is what an impl, even a
    /// blanket one, covers ([`Ty::is_concrete`]). A literal or enum variant
    /// passes: it stands for its [`concrete_base`].
    fn is_impl_subject(self, ty: &RealizedTy<TypeHead>) -> bool {
        match ty {
            RealizedTy::Interface(..) | RealizedTy::Unknown | RealizedTy::Never => false,
            RealizedTy::Union(..) | RealizedTy::TypeAlias(..) => {
                baml_type::normalize::normalize(ty.as_ty(), &self).is_concrete()
            }
            _ => true,
        }
    }

    fn prove(
        self,
        concrete_ty: &RealizedTy<TypeHead>,
        iface: TypeHead,
        requested_args: &[RealizedTy<TypeHead>],
        requested_assoc: &[(Name, RealizedTy<TypeHead>)],
        stack: &mut Vec<Obligation>,
    ) -> bool {
        if !self.is_impl_subject(concrete_ty) {
            return false;
        }

        // `reflect.AnyClass` membership is restricted to class values only.
        if self
            .well_known(WellKnownHead::AnyClass)
            .is_some_and(|head| head == iface)
        {
            return matches!(concrete_ty, RealizedTy::Class(..));
        }

        // `reflect.AnyFunction` membership is restricted to function values,
        // with covariant `Returns` and `Throws` associated-type pins (BEP-062).
        if self
            .well_known(WellKnownHead::AnyFunction)
            .is_some_and(|head| head == iface)
        {
            let RealizedTy::Function { ret, throws, .. } = concrete_ty else {
                return false;
            };
            return requested_args.is_empty()
                && requested_assoc.iter().all(|(name, pin_ty)| {
                    if name.as_str() == "Returns" {
                        TypeContext::is_subtype(&self, ret.as_ty(), pin_ty.as_ty())
                    } else if name.as_str() == "Throws" {
                        TypeContext::is_subtype(&self, throws.as_ty(), pin_ty.as_ty())
                    } else {
                        false
                    }
                });
        }

        let goal: Obligation = (
            concrete_base(concrete_ty).into_owned(),
            iface,
            requested_args.to_vec(),
            requested_assoc.to_vec(),
        );
        if stack.contains(&goal) || stack.len() >= MAX_OBLIGATION_DEPTH {
            return false;
        }
        stack.push(goal);

        let proven = self.prove_inner(concrete_ty, iface, requested_args, requested_assoc, stack);

        stack.pop();
        proven
    }

    fn prove_inner(
        self,
        concrete_ty: &RealizedTy<TypeHead>,
        iface: TypeHead,
        requested_args: &[RealizedTy<TypeHead>],
        requested_assoc: &[(Name, RealizedTy<TypeHead>)],
        stack: &mut Vec<Obligation>,
    ) -> bool {
        let Some(iface_ptr) = as_interface_ptr(iface) else {
            return false;
        };
        let iface_ref = unsafe { iface_ptr.as_ref() };
        let static_rules = unsafe { iface_ref.static_rules().as_slice_unchecked() };

        for rule in static_rules {
            if let Some(bindings) = self.rule_applies(rule, concrete_ty, requested_args, stack)
                && self.interface_request_matches(
                    iface_ptr,
                    rule,
                    &bindings,
                    requested_args,
                    requested_assoc,
                )
            {
                return true;
            }
        }

        if let Some(dyn_rules) = read_dynamic_rules(iface_ptr) {
            for rule_ptr in dyn_rules {
                let rule = unsafe { &*rule_ptr.as_ref() };
                if let Some(bindings) = self.rule_applies(rule, concrete_ty, requested_args, stack)
                    && self.interface_request_matches(
                        iface_ptr,
                        rule,
                        &bindings,
                        requested_args,
                        requested_assoc,
                    )
                {
                    return true;
                }
            }
        }

        // BEP-104 `default implements<T> I for T` fallback (unconditional, non-generic).
        if requested_args.is_empty()
            && requested_assoc.is_empty()
            && *iface_ref.has_default_impl() != 0
        {
            return true;
        }

        // Conditional tuple `baml.ops.Compare` derivation (no generic args, no assoc bindings).
        if requested_args.is_empty()
            && requested_assoc.is_empty()
            && *iface_ref.is_tuple_compare() != 0
        {
            return self.tuple_compare_eligible(concrete_ty, iface, stack);
        }

        false
    }

    /// Resolves `(self_ty, iface<iface_args>, method_idx)` to `(raw_fn, frame_type_args)`
    /// for `Rvalue::MakeVirtualFunction` / `Rvalue::MakeVirtualBoundMethod`.
    pub(crate) fn resolve_virtual_method(
        self,
        self_ty: &RealizedTy<TypeHead>,
        iface_ptr: ThinPtr<InterfaceObject>,
        iface_args: &[RealizedTy<TypeHead>],
        method_idx: u32,
    ) -> Option<(
        ThinPtr<bex2_heap_types::RawFunctionObject>,
        Vec<RealizedTy<TypeHead>>,
    )> {
        let iface_ref = unsafe { iface_ptr.as_ref() };
        let iface_head =
            unsafe { TypeHead::new(*iface_ref.type_tag(), iface_ptr.cast::<Object>()) };
        let idx = method_idx as usize;

        if let Some((rule, bindings)) =
            self.resolve_implements_rule(self_ty, iface_head, iface_args)
        {
            let rule_methods = unsafe { rule.methods.as_slice_unchecked() };
            if let Some(ArenaOption::Some(m)) = rule_methods.get(idx) {
                let frame_tmpls = unsafe { m.frame.as_slice_unchecked() };
                let mut frame = Vec::with_capacity(frame_tmpls.len());
                for tmpl in frame_tmpls {
                    let realized = tmpl.substitute(&bindings, &self).ok()?;
                    frame.push(realized);
                }
                return Some((m.function, frame));
            }
            if let Some(default_fn) = iface_ref.methods().get(idx).and_then(|m| m.default_fn) {
                let mut frame = Vec::with_capacity(1 + iface_args.len());
                frame.push(self_ty.clone());
                frame.extend(iface_args.iter().cloned());
                return Some((default_fn, frame));
            }
            return None;
        }

        // BEP-104 `default implements<T> I for T` fallback (frame = [Self]).
        if iface_args.is_empty()
            && *iface_ref.has_default_impl() != 0
            && let Some(default_fn) =
                unsafe { iface_ref.default_impl_methods().as_slice_unchecked() }
                    .get(idx)
                    .copied()
                    .flatten()
        {
            return Some((default_fn, vec![self_ty.clone()]));
        }

        if *iface_ref.is_tuple_compare() != 0
            && self.type_implements(self_ty, iface_head, iface_args, &[])
            && let Some(method_meta) = iface_ref.methods().get(idx)
            && let Some(default_fn) = method_meta.default_fn
        {
            let frame = if &*method_meta.name == "cmp" {
                Vec::new()
            } else {
                let mut f = Vec::with_capacity(1 + iface_args.len());
                f.push(self_ty.clone());
                f.extend(iface_args.iter().cloned());
                f
            };
            return Some((default_fn, frame));
        }

        None
    }

    /// Resolves the realized associated type `member_name` on `concrete_ty`'s
    /// implementation of `iface<iface_args>`, ignoring any associated-type pins
    /// on the interface request. Returns `None` if `concrete_ty` does not
    /// implement `iface<iface_args>` or `iface` has no such associated type.
    pub(crate) fn associated_type(
        self,
        concrete_ty: &RealizedTy<TypeHead>,
        iface: TypeHead,
        iface_args: &[RealizedTy<TypeHead>],
        member_name: &str,
    ) -> Option<RealizedTy<TypeHead>> {
        if !self.is_impl_subject(concrete_ty) {
            return None;
        }
        if self
            .well_known(WellKnownHead::AnyFunction)
            .is_some_and(|head| head == iface)
        {
            if !iface_args.is_empty() {
                return None;
            }
            let RealizedTy::Function { ret, throws, .. } = concrete_ty else {
                return None;
            };
            return match member_name {
                "Returns" => Some((**ret).clone()),
                "Throws" => Some((**throws).clone()),
                _ => None,
            };
        }
        let iface_ptr = as_interface_ptr(iface)?;
        let name = Name::new(member_name);
        let member_idx = self.assoc_index(iface_ptr, &name)?;
        let (rule, bound_args) = self.resolve_implements_rule(concrete_ty, iface, iface_args)?;
        let rule_assoc = unsafe { rule.interface_assoc.as_slice_unchecked() };
        let binding = rule_assoc.iter().find(|b| b.member.raw() == member_idx)?;
        binding.ty.substitute(&bound_args, &self).ok()
    }

    pub(crate) fn resolve_implements_rule(
        &self,
        concrete_ty: &RealizedTy<TypeHead>,
        iface: TypeHead,
        requested_args: &[RealizedTy<TypeHead>],
    ) -> Option<(&'a ImplRuleObject, Vec<RealizedTy<TypeHead>>)> {
        let iface_ptr = as_interface_ptr(iface)?;
        let iface_ref = unsafe { iface_ptr.as_ref() };
        let static_rules = unsafe { iface_ref.static_rules().as_slice_unchecked() };
        let mut stack = Vec::new();
        for rule in static_rules {
            if let Some(bindings) = self.rule_applies(rule, concrete_ty, requested_args, &mut stack)
                && self.interface_request_matches(iface_ptr, rule, &bindings, requested_args, &[])
            {
                // SAFETY: `ImplRuleObject` lives in the `'static` `PackageArena`
                // anchored by `self.program`.
                let rule_static: &'a ImplRuleObject = unsafe { &*std::ptr::from_ref(rule) };
                return Some((rule_static, bindings));
            }
        }
        if let Some(dyn_rules) = read_dynamic_rules(iface_ptr) {
            for rule_ptr in dyn_rules {
                let rule = unsafe { &*rule_ptr.as_ref() };
                if let Some(bindings) =
                    self.rule_applies(rule, concrete_ty, requested_args, &mut stack)
                    && self.interface_request_matches(
                        iface_ptr,
                        rule,
                        &bindings,
                        requested_args,
                        &[],
                    )
                {
                    let rule_static: &'a ImplRuleObject = unsafe { &*std::ptr::from_ref(rule) };
                    return Some((rule_static, bindings));
                }
            }
        }
        None
    }

    /// Resolves the first [`ImplRuleObject`] in `iface_ptr` matching `concrete_ty`
    /// regardless of the interface's type arguments (used by virtual field access
    /// on generic interfaces where field slot links depend only on the receiver).
    pub(crate) fn resolve_rule_for_field(
        self,
        concrete_ty: &RealizedTy<TypeHead>,
        iface_ptr: ThinPtr<InterfaceObject>,
    ) -> Option<&'a ImplRuleObject> {
        let iface_ref = unsafe { iface_ptr.as_ref() };
        let base = concrete_base(concrete_ty);
        let matches_rule = |rule: &ImplRuleObject| -> bool {
            let arity = max_slot_in_template(&rule.for_ty_pattern);
            let mut bindings = TemplateBindings::new(arity);
            self.match_template(&rule.for_ty_pattern, &base, &mut bindings)
        };
        let static_rules = unsafe { iface_ref.static_rules().as_slice_unchecked() };
        for rule in static_rules {
            if matches_rule(rule) {
                return Some(unsafe { &*std::ptr::from_ref(rule) });
            }
        }
        if let Some(dyn_rules) = read_dynamic_rules(iface_ptr) {
            for rule_ptr in dyn_rules {
                let rule = unsafe { &*rule_ptr.as_ref() };
                if matches_rule(rule) {
                    return Some(unsafe { &*std::ptr::from_ref(rule) });
                }
            }
        }
        None
    }

    /// Resolves the first [`ImplRuleObject`] in `iface_ptr` whose `for_ty_pattern`
    /// matches `lhs_ty` and whose single `interface_args[0]` matches `rhs_ty`.
    pub(crate) fn resolve_binary_op_rule(
        self,
        lhs_ty: &RealizedTy<TypeHead>,
        rhs_ty: &RealizedTy<TypeHead>,
        iface_ptr: ThinPtr<InterfaceObject>,
    ) -> Option<(&'a ImplRuleObject, Vec<RealizedTy<TypeHead>>)> {
        let iface_ref = unsafe { iface_ptr.as_ref() };
        let iface_head =
            unsafe { TypeHead::new(*iface_ref.type_tag(), iface_ptr.cast::<Object>()) };
        self.resolve_implements_rule(lhs_ty, iface_head, std::slice::from_ref(rhs_ty))
    }

    fn rule_applies(
        self,
        rule: &ImplRuleObject,
        concrete_ty: &RealizedTy<TypeHead>,
        requested_args: &[RealizedTy<TypeHead>],
        stack: &mut Vec<Obligation>,
    ) -> Option<Vec<RealizedTy<TypeHead>>> {
        let param_bounds = unsafe { rule.generic_param_bounds.as_slice_unchecked() };
        let rule_iface_args = unsafe { rule.interface_args.as_slice_unchecked() };
        let arity = param_bounds.len().max(
            max_slot_in_template(&rule.for_ty_pattern).max(
                rule_iface_args
                    .iter()
                    .map(max_slot_in_template)
                    .max()
                    .unwrap_or(0),
            ),
        );
        let mut bindings = TemplateBindings::new(arity);

        let base = concrete_base(concrete_ty);
        if !self.match_template(&rule.for_ty_pattern, &base, &mut bindings) {
            return None;
        }
        if rule_iface_args.len() != requested_args.len() {
            return None;
        }
        // Only unify `rule.interface_args` when `for_ty_pattern` left type parameters
        // unbound (`implements<T, E> Modifier<T, E> for Limit`). When every slot is
        // already bound, `interface_request_matches` checks semantic equivalence after
        // substituting (handling collapsed unions like `never | never == never`).
        if bindings.slots.iter().any(Option::is_none) && !requested_args.is_empty() {
            for (pat, arg) in rule_iface_args.iter().zip(requested_args.iter()) {
                if !self.match_template(pat, arg, &mut bindings) {
                    return None;
                }
            }
        }

        let realized: Vec<RealizedTy<TypeHead>> =
            bindings.slots.into_iter().collect::<Option<_>>()?;

        // Discharge every generic parameter bound recursively.
        for (slot_idx, bounds_list) in param_bounds.iter().enumerate() {
            let arg_ty = realized.get(slot_idx)?;
            let bounds = unsafe { bounds_list.as_slice_unchecked() };
            for bound in bounds {
                let bound_iface_ref = unsafe { bound.interface.as_ref() };
                let b_args_tmpls = unsafe { bound.args.as_slice_unchecked() };
                let b_assoc_tmpls = unsafe { bound.assoc.as_slice_unchecked() };
                // BEP-104: a non-generic interface with `default implements<T> I for T`
                // is unconditionally satisfied by every type argument (including
                // `unknown` and existential interfaces), matching `hir_ty`.
                if b_args_tmpls.is_empty()
                    && b_assoc_tmpls.is_empty()
                    && *bound_iface_ref.has_default_impl() != 0
                {
                    continue;
                }
                let bound_head = unsafe {
                    TypeHead::new(
                        *bound_iface_ref.type_tag(),
                        bound.interface.cast::<Object>(),
                    )
                };
                let mut b_args = Vec::with_capacity(b_args_tmpls.len());
                for t in b_args_tmpls {
                    b_args.push(t.substitute(&realized, &self).ok()?);
                }
                let mut b_assoc = Vec::with_capacity(b_assoc_tmpls.len());
                for binding in b_assoc_tmpls {
                    let name = self.assoc_name(bound.interface, binding.member.raw())?;
                    let val_ty = binding.ty.substitute(&realized, &self).ok()?;
                    b_assoc.push((name.clone(), val_ty));
                }
                if !self.prove(arg_ty, bound_head, &b_args, &b_assoc, stack) {
                    return None;
                }
            }
        }

        Some(realized)
    }

    fn interface_request_matches(
        self,
        iface_ptr: ThinPtr<InterfaceObject>,
        rule: &ImplRuleObject,
        bindings: &[RealizedTy<TypeHead>],
        requested_args: &[RealizedTy<TypeHead>],
        requested_assoc: &[(Name, RealizedTy<TypeHead>)],
    ) -> bool {
        let eq_ctx = StructuralEquivCtx(self);
        let rule_args = unsafe { rule.interface_args.as_slice_unchecked() };
        if rule_args.len() != requested_args.len() {
            return false;
        }
        for (tmpl, req) in rule_args.iter().zip(requested_args.iter()) {
            let Ok(actual) = tmpl.substitute(bindings, &self) else {
                return false;
            };
            if !eq_ctx.equivalent(actual.as_ty(), req.as_ty()) {
                return false;
            }
        }
        if requested_assoc.is_empty() {
            return true;
        }
        let rule_assoc = unsafe { rule.interface_assoc.as_slice_unchecked() };
        for (req_name, req_ty) in requested_assoc {
            let Some(req_idx) = self.assoc_index(iface_ptr, req_name) else {
                return false;
            };
            let Some(binding) = rule_assoc.iter().find(|b| b.member.raw() == req_idx) else {
                return false;
            };
            let Ok(actual) = binding.ty.substitute(bindings, &self) else {
                return false;
            };
            if !eq_ctx.equivalent(actual.as_ty(), req_ty.as_ty()) {
                return false;
            }
        }
        true
    }

    fn match_template(
        self,
        pat: &TyTemplate<TypeHead>,
        ty: &RealizedTy<TypeHead>,
        bindings: &mut TemplateBindings,
    ) -> bool {
        let eq_ctx = StructuralEquivCtx(self);
        match (pat, ty) {
            (TyTemplate::TypeArgRef(slot), concrete) => {
                let Some(entry) = bindings.slots.get_mut(*slot as usize) else {
                    return false;
                };
                match entry {
                    Some(prev) => eq_ctx.equivalent(prev.as_ty(), concrete.as_ty()),
                    None => {
                        *entry = Some(concrete.clone());
                        true
                    }
                }
            }
            (TyTemplate::Null, RealizedTy::Null)
            | (TyTemplate::Bool, RealizedTy::Bool)
            | (TyTemplate::Int, RealizedTy::Int)
            | (TyTemplate::Float, RealizedTy::Float)
            | (TyTemplate::String, RealizedTy::String)
            | (TyTemplate::Uint8Array, RealizedTy::Uint8Array)
            | (TyTemplate::Bigint, RealizedTy::Bigint)
            | (TyTemplate::Type, RealizedTy::Type)
            | (TyTemplate::Never, RealizedTy::Never)
            | (TyTemplate::Resource, RealizedTy::Resource)
            | (TyTemplate::PromptAst, RealizedTy::PromptAst) => true,
            (TyTemplate::Enum(ph), RealizedTy::Enum(ch)) => ph == ch,
            (TyTemplate::EnumVariant(ph, pv), RealizedTy::EnumVariant(ch, cv)) => {
                ph == ch && pv == cv
            }
            (TyTemplate::Class(ph, pargs), RealizedTy::Class(ch, cargs)) => {
                ph == ch
                    && pargs.len() == cargs.len()
                    && pargs
                        .iter()
                        .zip(cargs.iter())
                        .all(|(p, c)| self.match_template(p, c, bindings))
            }
            (TyTemplate::List(pe), RealizedTy::List(ce)) => self.match_template(pe, ce, bindings),
            (TyTemplate::Map { key: pk, value: pv }, RealizedTy::Map { key: ck, value: cv }) => {
                self.match_template(pk, ck, bindings) && self.match_template(pv, cv, bindings)
            }
            (TyTemplate::Tuple(pe), RealizedTy::Tuple(ce)) => {
                pe.len() == ce.len()
                    && pe
                        .iter()
                        .zip(ce.iter())
                        .all(|(p, c)| self.match_template(p, c, bindings))
            }
            (TyTemplate::Future(po, pe), RealizedTy::Future(co, ce)) => {
                self.match_template(po, co, bindings) && self.match_template(pe, ce, bindings)
            }
            (
                TyTemplate::Interface(ph, pargs, passoc),
                RealizedTy::Interface(ch, cargs, cassoc),
            ) => {
                ph == ch
                    && pargs.len() == cargs.len()
                    && pargs
                        .iter()
                        .zip(cargs.iter())
                        .all(|(p, c)| self.match_template(p, c, bindings))
                    && cassoc.iter().all(|(cn, ct)| {
                        passoc
                            .iter()
                            .find(|(an, _)| an == cn)
                            .is_some_and(|(_, at)| self.match_template(at, ct, bindings))
                    })
            }
            (
                TyTemplate::Function {
                    params,
                    ret,
                    throws,
                },
                RealizedTy::Function {
                    params: cparams,
                    ret: cret,
                    throws: cthrows,
                },
            ) => {
                // As in `normalize`: a required parameter is its position, whatever
                // it is called; an optional one is its name, in any order.
                let required = |mode: &FunctionParamMode| *mode == FunctionParamMode::Required;
                let positional = params.iter().filter(|p| required(&p.mode));
                let concrete_positional = cparams.iter().filter(|p| required(&p.mode));
                params.len() == cparams.len()
                    && positional.clone().count() == concrete_positional.clone().count()
                    && positional
                        .zip(concrete_positional)
                        .all(|(p, cp)| self.match_template(&p.ty, &cp.ty, bindings))
                    && params.iter().filter(|p| !required(&p.mode)).all(|p| {
                        cparams
                            .iter()
                            .find(|cp| !required(&cp.mode) && cp.name == p.name)
                            .is_some_and(|cp| self.match_template(&p.ty, &cp.ty, bindings))
                    })
                    && self.match_template(ret, cret, bindings)
                    && self.match_template(throws, cthrows, bindings)
            }
            (TyTemplate::Union(parts), RealizedTy::Union(cparts)) => {
                self.match_union(parts, cparts, bindings)
            }
            (TyTemplate::TypeAlias(ph), RealizedTy::TypeAlias(ch)) if ph == ch => true,
            (_, RealizedTy::TypeAlias(ch)) => {
                if let Some(alias) = as_type_alias_ref(*ch) {
                    self.match_template(pat, &alias.definition, bindings)
                } else {
                    false
                }
            }
            (TyTemplate::Literal(pl, _), RealizedTy::Literal(cl, _)) => pl == cl,
            _ => {
                // Ground pattern fallback: compare structurally via `StructuralEquivCtx`,
                // which also ends on two recursive aliases.
                if let Ok(ground) = RealizedTy::try_from(pat) {
                    eq_ctx.equivalent(ground.as_ty(), ty.as_ty())
                } else {
                    false
                }
            }
        }
    }

    /// Order-insensitive backtracking union match: every pattern member must pair
    /// with a distinct concrete member with consistent type-variable bindings
    /// (matching `bex_vm`'s `match_union`).
    fn match_union(
        self,
        patterns: &[TyTemplate<TypeHead>],
        concretes: &[RealizedTy<TypeHead>],
        bindings: &mut TemplateBindings,
    ) -> bool {
        if patterns.len() != concretes.len() {
            return false;
        }
        let mut used = vec![false; concretes.len()];
        if bindings.any_union_order {
            return can_pair_up(
                &self.union_options(patterns, concretes, &used, bindings),
                &used,
            );
        }
        self.match_union_rec(patterns, concretes, &mut used, bindings)
    }

    fn match_union_rec(
        self,
        patterns: &[TyTemplate<TypeHead>],
        concretes: &[RealizedTy<TypeHead>],
        used: &mut [bool],
        bindings: &mut TemplateBindings,
    ) -> bool {
        let Some((first, rest)) = patterns.split_first() else {
            return true;
        };
        // Give up as soon as the rest cannot all be placed, rather than after
        // trying every order of them.
        let options = self.union_options(patterns, concretes, used, bindings);
        if !can_pair_up(&options, used) {
            return false;
        }
        for &i in &options[0] {
            let snapshot = bindings.slots.clone();
            if self.match_template(first, &concretes[i], bindings) {
                used[i] = true;
                if self.match_union_rec(rest, concretes, used, bindings) {
                    return true;
                }
                used[i] = false;
            }
            bindings.slots = snapshot;
        }
        false
    }

    /// The unused concrete members each pattern could match by itself, given the
    /// variables bound so far. Never leaves out one that the search could use.
    fn union_options(
        self,
        patterns: &[TyTemplate<TypeHead>],
        concretes: &[RealizedTy<TypeHead>],
        used: &[bool],
        bindings: &TemplateBindings,
    ) -> Vec<Vec<usize>> {
        let could_match = |pattern, concrete| {
            let mut trial = TemplateBindings {
                slots: bindings.slots.clone(),
                any_union_order: true,
            };
            self.match_template(pattern, concrete, &mut trial)
        };
        patterns
            .iter()
            .map(|pattern| {
                (0..concretes.len())
                    .filter(|&i| !used[i] && could_match(pattern, &concretes[i]))
                    .collect()
            })
            .collect()
    }

    /// The interfaces `cur` lists after `requires`, with its own arguments and
    /// associated types filled in. `self_ty` is what `Self` stands for.
    fn direct_requires(
        self,
        cur: &Interface<TypeHead>,
        self_ty: &RealizedTy<TypeHead>,
    ) -> Vec<Interface<TypeHead>> {
        let (Some(program), Some(cur_iface_ptr)) = (self.program, as_interface_ptr(cur.name))
        else {
            return Vec::new();
        };
        let reqs = program.interface_requires(cur_iface_ptr);
        let iface_type_args = usize::from(unsafe { *cur_iface_ptr.as_ref().type_args() });
        if reqs.is_empty() || cur.generics.len() < iface_type_args {
            return Vec::new();
        }
        // Slots, in order: type arguments, associated types, `Self`.
        let assoc_names = program.interface_assoc_names(cur_iface_ptr);
        let mut present = Vec::with_capacity(iface_type_args + assoc_names.len() + 1);
        let mut env = Vec::with_capacity(iface_type_args + assoc_names.len() + 1);
        for a in cur.generics.iter().take(iface_type_args) {
            let Ok(r) = RealizedTy::try_from(a) else {
                return Vec::new();
            };
            present.push(true);
            env.push(r);
        }
        for aname in assoc_names {
            if let Some(Ok(r)) = cur
                .associated_types
                .iter()
                .find(|(n, _)| n == aname)
                .map(|(_, t)| RealizedTy::try_from(t))
            {
                present.push(true);
                env.push(r);
            } else {
                present.push(false);
                env.push(RealizedTy::Unknown);
            }
        }
        present.push(true);
        env.push(self_ty.clone());

        let subst = |tmpl: &TyTemplate<TypeHead>| -> Option<Ty<TypeHead>> {
            template_slots_available(tmpl, &present)
                .then(|| tmpl.substitute(&env, &self).ok().map(|r| Ty::from(&r)))
                .flatten()
        };
        reqs.iter()
            .filter_map(|req| {
                let req_args = req
                    .generics
                    .iter()
                    .map(subst)
                    .collect::<Option<Box<[_]>>>()?;
                let req_assoc: Box<[(Name, Ty<TypeHead>)]> = req
                    .associated_types
                    .iter()
                    .filter_map(|(n, t)| Some((n.clone(), subst(t)?)))
                    .collect();
                Some(Interface::new(req.name, req_args, req_assoc))
            })
            .collect()
    }

    fn tuple_compare_eligible(
        self,
        ty: &RealizedTy<TypeHead>,
        compare_iface: TypeHead,
        stack: &mut Vec<Obligation>,
    ) -> bool {
        match &*concrete_base(ty) {
            RealizedTy::Tuple(slots) => slots
                .iter()
                .all(|slot| self.prove(slot, compare_iface, &[], &[], stack)),
            _ => false,
        }
    }
}

impl TypeContext<TypeHead> for RuntimeTypeContext<'_> {
    fn well_known(&self, head: WellKnownHead) -> Option<TypeHead> {
        let name = match head {
            WellKnownHead::AnyFunction => "AnyFunction",
            WellKnownHead::AnyClass => "AnyClass",
        };
        let iface_ptr = self.program?.find_reflect_interface("", name)?;
        let iface = unsafe { iface_ptr.as_ref() };
        Some(unsafe { TypeHead::new(*iface.type_tag(), iface_ptr.cast::<Object>()) })
    }

    fn alias_def(&self, head: &TypeHead) -> Option<Ty<TypeHead>> {
        let alias = as_type_alias_ref(*head)?;
        Some(Ty::from(&alias.definition))
    }

    fn interface_has_unconditional_default(&self, interface: &Interface<TypeHead>) -> bool {
        interface.generics.is_empty()
            && interface.associated_types.is_empty()
            && as_interface_ptr(interface.name)
                .is_some_and(|iface| *unsafe { iface.as_ref() }.has_default_impl() != 0)
    }

    fn implements_interface(
        &self,
        concrete: &Ty<TypeHead>,
        interface: &Interface<TypeHead>,
    ) -> bool {
        let Ok(concrete) = RealizedTy::try_from(concrete) else {
            return false;
        };
        let Ok(args) = interface
            .generics
            .iter()
            .map(RealizedTy::try_from)
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        let Ok(assoc) = interface
            .associated_types
            .iter()
            .map(|(name, ty)| RealizedTy::try_from(ty).map(|ty| (name.clone(), ty)))
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        self.type_implements(&concrete, interface.name, &args, &assoc)
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface<TypeHead>> {
        Vec::new()
    }

    fn interface_requires(&self, sub: &Interface<TypeHead>, sup: &Interface<TypeHead>) -> bool {
        const MAX_REQUIRES_DEPTH: u32 = 64;
        let self_ty = Ty::Interface(sub.name, sub.generics.clone(), sub.associated_types.clone());
        let Ok(self_ty) = RealizedTy::try_from(&self_ty) else {
            return false;
        };
        let eq_ctx = StructuralEquivCtx(*self);
        let satisfies = |found: &Interface<TypeHead>| {
            found.name == sup.name
                && found.generics.len() == sup.generics.len()
                && found
                    .generics
                    .iter()
                    .zip(sup.generics.iter())
                    .all(|(a, b)| eq_ctx.equivalent(a, b))
                && sup.associated_types.iter().all(|(sn, st)| {
                    found
                        .associated_types
                        .iter()
                        .find(|(rn, _)| rn == sn)
                        .is_some_and(|(_, rt)| eq_ctx.equivalent(rt, st))
                })
        };
        // Breadth first, each interface once: several paths may lead to one.
        let mut seen = vec![sub.clone()];
        let mut next = 0;
        for _ in 0..MAX_REQUIRES_DEPTH {
            let level = next..seen.len();
            next = seen.len();
            for i in level {
                for found in self.direct_requires(&seen[i], &self_ty) {
                    if satisfies(&found) {
                        return true;
                    }
                    if !seen.contains(&found) {
                        seen.push(found);
                    }
                }
            }
        }
        false
    }

    fn enum_variants(&self, head: &TypeHead) -> Option<Vec<Name>> {
        let en_ptr = as_enum_ptr(*head)?;
        let en = unsafe { en_ptr.as_ref() };
        Some(
            en.variants()
                .iter()
                .map(|v| {
                    let vr = unsafe { v.as_ref() };
                    Name::new(&*vr.name)
                })
                .collect(),
        )
    }

    fn associated_type_bound(
        &self,
        _interface: &Interface<TypeHead>,
        _assoc: Name,
    ) -> Vec<Interface<TypeHead>> {
        Vec::new()
    }

    fn project(
        &self,
        base: &Ty<TypeHead>,
        interface: &Interface<TypeHead>,
        member: &Name,
        fuel: u32,
    ) -> ProjectionStep<TypeHead> {
        let Ok(base) = RealizedTy::try_from(base) else {
            return ProjectionStep::Opaque;
        };
        let Ok(iface_args) = interface
            .generics
            .iter()
            .map(RealizedTy::try_from)
            .collect::<Result<Vec<_>, _>>()
        else {
            return ProjectionStep::Opaque;
        };
        let Some(iface_ptr) = as_interface_ptr(interface.name) else {
            return ProjectionStep::Opaque;
        };
        let Some(member_idx) = self.assoc_index(iface_ptr, member) else {
            return ProjectionStep::Opaque;
        };
        let Some((rule, bound_args)) =
            self.resolve_implements_rule(&base, interface.name, &iface_args)
        else {
            return ProjectionStep::Opaque;
        };
        let rule_assoc = unsafe { rule.interface_assoc.as_slice_unchecked() };
        let Some(binding) = rule_assoc.iter().find(|b| b.member.raw() == member_idx) else {
            return ProjectionStep::Opaque;
        };
        match binding.ty.substitute_with_fuel(&bound_args, self, fuel) {
            Ok(reduced) => ProjectionStep::Reduced(reduced.into()),
            Err(_) => ProjectionStep::Opaque,
        }
    }
}

/// The type variables bound so far while matching a pattern.
struct TemplateBindings {
    slots: Vec<Option<RealizedTy<TypeHead>>>,
    /// Only ask whether each union's members could be paired up, without picking
    /// an order or binding variables from it. Picking one can rule out a match
    /// that another order allows, so this never says no to a possible match.
    any_union_order: bool,
}

impl TemplateBindings {
    fn new(arity: usize) -> Self {
        Self {
            slots: vec![None; arity],
            any_union_order: false,
        }
    }
}

/// Whether each pattern can have an unused union member of its own, where
/// `options` lists the members each pattern could match. Asked before each step
/// of a union match, so a dead end does not cost every order of the rest.
fn can_pair_up(options: &[Vec<usize>], used: &[bool]) -> bool {
    /// Gives `pattern` a member, moving the current owner elsewhere if needed.
    fn claim(
        pattern: usize,
        options: &[Vec<usize>],
        tried: &mut [bool],
        owner: &mut [Option<usize>],
    ) -> bool {
        options[pattern].iter().any(|&member| {
            if std::mem::replace(&mut tried[member], true) {
                return false;
            }
            let free = match owner[member] {
                Some(other) => claim(other, options, tried, owner),
                None => true,
            };
            if free {
                owner[member] = Some(pattern);
            }
            free
        })
    }

    let mut owner = vec![None; used.len()];
    (0..options.len()).all(|pattern| claim(pattern, options, &mut used.to_vec(), &mut owner))
}

/// Alias-expanding, nominal-opaque [`TypeContext`] for non-re-entrant structural
/// equivalence inside impl-rule matching.
#[derive(Clone, Copy)]
pub(crate) struct StructuralEquivCtx<'a>(pub(crate) RuntimeTypeContext<'a>);

impl TypeContext<TypeHead> for StructuralEquivCtx<'_> {
    fn well_known(&self, head: WellKnownHead) -> Option<TypeHead> {
        self.0.well_known(head)
    }

    fn alias_def(&self, head: &TypeHead) -> Option<Ty<TypeHead>> {
        self.0.alias_def(head)
    }

    fn implements_interface(
        &self,
        _concrete: &Ty<TypeHead>,
        _interface: &Interface<TypeHead>,
    ) -> bool {
        false
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface<TypeHead>> {
        Vec::new()
    }

    fn interface_requires(&self, _sub: &Interface<TypeHead>, _sup: &Interface<TypeHead>) -> bool {
        false
    }

    fn enum_variants(&self, head: &TypeHead) -> Option<Vec<Name>> {
        self.0.enum_variants(head)
    }

    fn associated_type_bound(
        &self,
        _interface: &Interface<TypeHead>,
        _assoc: Name,
    ) -> Vec<Interface<TypeHead>> {
        Vec::new()
    }

    fn project(
        &self,
        _base: &Ty<TypeHead>,
        _interface: &Interface<TypeHead>,
        _member: &Name,
        _fuel: u32,
    ) -> ProjectionStep<TypeHead> {
        ProjectionStep::Opaque
    }
}

pub(crate) fn concrete_base(ty: &RealizedTy<TypeHead>) -> Cow<'_, RealizedTy<TypeHead>> {
    match ty {
        RealizedTy::Literal(lit, _) => Cow::Owned(match lit {
            Literal::Int(_) => RealizedTy::Int,
            Literal::Bigint(_) => RealizedTy::Bigint,
            Literal::Float(_) => RealizedTy::Float,
            Literal::String(_) => RealizedTy::String,
            Literal::Bool(_) => RealizedTy::Bool,
        }),
        RealizedTy::EnumVariant(head, _) => Cow::Owned(RealizedTy::Enum(*head)),
        other => Cow::Borrowed(other),
    }
}

#[inline]
pub(crate) fn decl_layout(head: TypeHead) -> ObjectLayout {
    unsafe { (*head.declaration().addr().as_ptr().cast::<ObjectHeader>()).layout }
}

#[inline]
pub(crate) fn as_class_ptr(head: TypeHead) -> Option<ThinPtr<ClassObject>> {
    (decl_layout(head) == ObjectLayout::Class)
        .then(|| unsafe { head.declaration().cast::<ClassObject>() })
}

#[inline]
pub(crate) fn as_enum_ptr(head: TypeHead) -> Option<ThinPtr<EnumObject>> {
    (decl_layout(head) == ObjectLayout::Enum)
        .then(|| unsafe { head.declaration().cast::<EnumObject>() })
}

#[inline]
pub(crate) fn as_interface_ptr(head: TypeHead) -> Option<ThinPtr<InterfaceObject>> {
    (decl_layout(head) == ObjectLayout::Interface)
        .then(|| unsafe { head.declaration().cast::<InterfaceObject>() })
}

#[inline]
pub(crate) fn as_type_alias_ref<'a>(head: TypeHead) -> Option<&'a TypeAliasObject> {
    if decl_layout(head) != ObjectLayout::TypeAlias {
        return None;
    }
    let ptr = head.declaration().addr().as_ptr().cast::<TypeAliasObject>();
    Some(unsafe { &*ptr })
}

fn read_dynamic_rules(iface_ptr: ThinPtr<InterfaceObject>) -> Option<Vec<ThinPtr<ImplRuleObject>>> {
    let iface_ref = unsafe { iface_ptr.as_ref() };
    let table_ptr = iface_ref.dynamic_rules().load()?;
    Some(unsafe { table_ptr.as_ref() }.rules().to_vec())
}

fn template_slots_available(ty: &TyTemplate<TypeHead>, present: &[bool]) -> bool {
    let mut ok = true;
    ty.for_each_type_arg_ref(&mut |slot| {
        ok &= present.get(slot as usize).copied().unwrap_or(false);
    });
    ok
}

pub(crate) fn max_slot_in_template(ty: &TyTemplate<TypeHead>) -> usize {
    match ty {
        TyTemplate::TypeArgRef(slot) => (*slot as usize) + 1,
        TyTemplate::Class(_, args) => args.iter().map(max_slot_in_template).max().unwrap_or(0),
        TyTemplate::Interface(_, args, assoc) => args
            .iter()
            .map(max_slot_in_template)
            .chain(assoc.iter().map(|(_, t)| max_slot_in_template(t)))
            .max()
            .unwrap_or(0),
        TyTemplate::List(inner) => max_slot_in_template(inner),
        TyTemplate::Map { key, value } => {
            max_slot_in_template(key).max(max_slot_in_template(value))
        }
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => {
            elems.iter().map(max_slot_in_template).max().unwrap_or(0)
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => params
            .iter()
            .map(|p| max_slot_in_template(&p.ty))
            .max()
            .unwrap_or(0)
            .max(max_slot_in_template(ret))
            .max(max_slot_in_template(throws)),
        TyTemplate::Future(ok, err) => max_slot_in_template(ok).max(max_slot_in_template(err)),
        TyTemplate::AssociatedTypeProjection {
            base, interface, ..
        } => max_slot_in_template(base)
            .max(
                interface
                    .generics
                    .iter()
                    .map(max_slot_in_template)
                    .max()
                    .unwrap_or(0),
            )
            .max(
                interface
                    .associated_types
                    .iter()
                    .map(|(_, t)| max_slot_in_template(t))
                    .max()
                    .unwrap_or(0),
            ),
        _ => 0,
    }
}
