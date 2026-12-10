//! [`baml_type::normalize::TypeContext`] and open-world impl-rule selection over
//! `bex2_heap_types` [`PackageArena`](bex2_heap_types::PackageArena) objects.
//!
//! All canonical type normalization, equivalence (`==` on `reflect.Type`), and
//! subtyping (`Class.instantiate`, `Class.get_field`, `Tuple.instantiate`, etc.)
//! flow directly through `baml_type::normalize::TypeContext` — never through a
//! re-implemented subtype/equivalence fork.

use std::borrow::Cow;

use baml_type::{
    Interface, Literal, Name, ParamTy, RealizedTy, StructuralInterface, Ty, TyTemplate,
    normalize::{ProjectionStep, TypeContext, WellKnownHead},
};
use bex2_heap_types::{
    ClassObject, EnumObject, ImplRuleObject, InterfaceObject, Object, ObjectHeader, ObjectLayout,
    ThinPtr, TypeAliasObject, TypeHead,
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

    fn prove(
        self,
        concrete_ty: &RealizedTy<TypeHead>,
        iface: TypeHead,
        requested_args: &[RealizedTy<TypeHead>],
        requested_assoc: &[(Name, RealizedTy<TypeHead>)],
        stack: &mut Vec<Obligation>,
    ) -> bool {
        // An interface existential does not implement itself or another interface.
        if matches!(concrete_ty, RealizedTy::Interface(..) | RealizedTy::Unknown) {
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

        // Structural default fallback (no generic args, no assoc bindings).
        if requested_args.is_empty()
            && requested_assoc.is_empty()
            && let Some(kind) = *iface_ref.structural_default()
        {
            return match kind {
                StructuralInterface::Compare => {
                    self.tuple_compare_eligible(concrete_ty, iface, stack)
                }
                StructuralInterface::ToString
                | StructuralInterface::Equals
                | StructuralInterface::ToJson
                | StructuralInterface::FromJson => {
                    !matches!(concrete_ty, RealizedTy::Interface(..) | RealizedTy::Unknown)
                }
            };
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
            if let Some(Some(m)) = rule_methods.get(idx) {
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

        if let Some(kind) = *iface_ref.structural_default()
            && self.type_implements(self_ty, iface_head, iface_args, &[])
            && let Some(method_meta) = iface_ref.methods().get(idx)
            && let Some(default_fn) = method_meta.default_fn
        {
            let is_zero_arg_native = kind.native_function_for(&method_meta.name).is_some()
                && kind.native_type_arg_count() == 0;
            let frame = if is_zero_arg_native {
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
            let mut bindings: Vec<Option<RealizedTy<TypeHead>>> = vec![None; arity];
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
        let mut bindings: Vec<Option<RealizedTy<TypeHead>>> = vec![None; arity];

        let base = concrete_base(concrete_ty);
        if !self.match_template(&rule.for_ty_pattern, &base, &mut bindings) {
            return None;
        }
        if rule_iface_args.len() != requested_args.len() {
            return None;
        }
        for (pat, arg) in rule_iface_args.iter().zip(requested_args.iter()) {
            if !self.match_template(pat, arg, &mut bindings) {
                return None;
            }
        }

        let realized: Vec<RealizedTy<TypeHead>> = bindings.into_iter().collect::<Option<_>>()?;

        // Discharge every generic parameter bound recursively.
        for (slot_idx, bounds_list) in param_bounds.iter().enumerate() {
            let arg_ty = realized.get(slot_idx)?;
            let bounds = unsafe { bounds_list.as_slice_unchecked() };
            for bound in bounds {
                let bound_iface_ref = unsafe { bound.interface.as_ref() };
                let bound_head = unsafe {
                    TypeHead::new(
                        *bound_iface_ref.type_tag(),
                        bound.interface.cast::<Object>(),
                    )
                };
                let b_args_tmpls = unsafe { bound.args.as_slice_unchecked() };
                let mut b_args = Vec::with_capacity(b_args_tmpls.len());
                for t in b_args_tmpls {
                    b_args.push(t.substitute(&realized, &self).ok()?);
                }
                let b_assoc_tmpls = unsafe { bound.assoc.as_slice_unchecked() };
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
        bindings: &mut [Option<RealizedTy<TypeHead>>],
    ) -> bool {
        let eq_ctx = StructuralEquivCtx(self);
        match (pat, ty) {
            (TyTemplate::TypeArgRef(slot), concrete) => {
                let idx = *slot as usize;
                let Some(entry) = bindings.get_mut(idx) else {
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
            (TyTemplate::Unknown, _) => true,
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
                params.len() == cparams.len()
                    && params.iter().zip(cparams.iter()).all(|(p, cp)| {
                        p.name == cp.name
                            && p.mode == cp.mode
                            && self.match_template(&p.ty, &cp.ty, bindings)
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
            (TyTemplate::TypeAlias(ph), _) => {
                if let Some(alias) = as_type_alias_ref(*ph) {
                    let realized_pat = TyTemplate::from(&alias.definition);
                    self.match_template(&realized_pat, ty, bindings)
                } else {
                    false
                }
            }
            (TyTemplate::Literal(pl, _), RealizedTy::Literal(cl, _)) => pl == cl,
            _ => {
                // Ground pattern fallback: compare structurally via `StructuralEquivCtx`.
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
        bindings: &mut [Option<RealizedTy<TypeHead>>],
    ) -> bool {
        if patterns.len() != concretes.len() {
            return false;
        }
        let mut used = vec![false; concretes.len()];
        self.match_union_rec(patterns, concretes, &mut used, bindings)
    }

    fn match_union_rec(
        self,
        patterns: &[TyTemplate<TypeHead>],
        concretes: &[RealizedTy<TypeHead>],
        used: &mut [bool],
        bindings: &mut [Option<RealizedTy<TypeHead>>],
    ) -> bool {
        let Some((first, rest)) = patterns.split_first() else {
            return true;
        };
        for (i, concrete) in concretes.iter().enumerate() {
            if used[i] {
                continue;
            }
            let snapshot = bindings.to_vec();
            if self.match_template(first, concrete, bindings) {
                used[i] = true;
                if self.match_union_rec(rest, concretes, used, bindings) {
                    return true;
                }
                used[i] = false;
            }
            bindings.clone_from_slice(&snapshot);
        }
        false
    }

    fn interface_requires_inner(
        self,
        cur: &RealizedInterfaceRef,
        sup: &RealizedInterfaceRef,
        fuel: u32,
        visited: &mut Vec<RealizedInterfaceRef>,
    ) -> bool {
        if fuel == 0 || visited.contains(cur) {
            return false;
        }
        let Some(program) = self.program else {
            return false;
        };
        let Some(cur_iface_ptr) = as_interface_ptr(cur.head) else {
            return false;
        };
        let reqs = program.interface_requires(cur_iface_ptr);
        if reqs.is_empty() {
            return false;
        }
        let iface_type_args = usize::from(unsafe { *cur_iface_ptr.as_ref().type_args() });
        if cur.args.len() < iface_type_args {
            return false;
        }
        let assoc_names = program.interface_assoc_names(cur_iface_ptr);
        let mut present: Vec<bool> = Vec::with_capacity(iface_type_args + assoc_names.len());
        let mut env: Vec<RealizedTy<TypeHead>> =
            Vec::with_capacity(iface_type_args + assoc_names.len());
        for a in cur.args.iter().take(iface_type_args) {
            present.push(true);
            env.push(a.clone());
        }
        for aname in assoc_names {
            if let Some((_, ty)) = cur.assoc.iter().find(|(n, _)| n == aname) {
                present.push(true);
                env.push(ty.clone());
            } else {
                present.push(false);
                env.push(RealizedTy::Unknown);
            }
        }

        visited.push(cur.clone());
        let eq_ctx = StructuralEquivCtx(self);
        let mut holds = false;
        for req in reqs {
            let mut req_args = Vec::with_capacity(req.args.len());
            let mut args_ok = true;
            for tmpl in &req.args {
                if !template_slots_available(tmpl, &present) {
                    args_ok = false;
                    break;
                }
                let Ok(realized) = tmpl.substitute(&env, &self) else {
                    args_ok = false;
                    break;
                };
                req_args.push(realized);
            }
            if !args_ok {
                continue;
            }
            let mut req_assoc = Vec::with_capacity(req.assoc.len());
            for (name, tmpl) in &req.assoc {
                if template_slots_available(tmpl, &present)
                    && let Ok(realized) = tmpl.substitute(&env, &self)
                {
                    req_assoc.push((name.clone(), realized));
                }
            }

            let next = RealizedInterfaceRef {
                head: req.target_head,
                args: req_args,
                assoc: req_assoc,
            };
            let satisfies = next.head == sup.head
                && next.args.len() == sup.args.len()
                && next
                    .args
                    .iter()
                    .zip(sup.args.iter())
                    .all(|(a, b)| eq_ctx.equivalent(a.as_ty(), b.as_ty()))
                && sup.assoc.iter().all(|(sn, st)| {
                    next.assoc
                        .iter()
                        .find(|(rn, _)| rn == sn)
                        .is_some_and(|(_, rt)| eq_ctx.equivalent(rt.as_ty(), st.as_ty()))
                });
            if satisfies || self.interface_requires_inner(&next, sup, fuel - 1, visited) {
                holds = true;
                break;
            }
        }
        visited.pop();
        holds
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
        let Some(sub_ref) = RealizedInterfaceRef::from_interface(sub) else {
            return false;
        };
        let Some(sup_ref) = RealizedInterfaceRef::from_interface(sup) else {
            return false;
        };
        let mut visited = Vec::new();
        self.interface_requires_inner(&sub_ref, &sup_ref, MAX_REQUIRES_DEPTH, &mut visited)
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

/// Alias-expanding, nominal-opaque [`TypeContext`] for non-re-entrant structural
/// equivalence inside impl-rule matching (exact twin of `bex_vm::StructuralEquivCtx`).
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

    fn enum_variants(&self, _head: &TypeHead) -> Option<Vec<Name>> {
        None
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
    let guard = iface_ref.dynamic_rules().read().ok()?;
    let table_ptr = (*guard)?;
    Some(unsafe { table_ptr.as_ref() }.rules().to_vec())
}

#[derive(Clone, PartialEq, Eq)]
struct RealizedInterfaceRef {
    head: TypeHead,
    args: Vec<RealizedTy<TypeHead>>,
    assoc: Vec<(Name, RealizedTy<TypeHead>)>,
}

impl RealizedInterfaceRef {
    fn from_interface(iface: &Interface<TypeHead>) -> Option<Self> {
        let args = iface
            .generics
            .iter()
            .map(RealizedTy::try_from)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let assoc = iface
            .associated_types
            .iter()
            .map(|(n, t)| RealizedTy::try_from(t).map(|ty| (n.clone(), ty)))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        Some(Self {
            head: iface.name,
            args,
            assoc,
        })
    }
}

fn template_slots_available(ty: &TyTemplate<TypeHead>, present: &[bool]) -> bool {
    match ty {
        TyTemplate::TypeArgRef(slot) => present.get(*slot as usize).copied().unwrap_or(false),
        TyTemplate::Class(_, args) => args.iter().all(|a| template_slots_available(a, present)),
        TyTemplate::Interface(_, args, assoc) => {
            args.iter().all(|a| template_slots_available(a, present))
                && assoc
                    .iter()
                    .all(|(_, t)| template_slots_available(t, present))
        }
        TyTemplate::List(inner) => template_slots_available(inner, present),
        TyTemplate::Map { key, value } => {
            template_slots_available(key, present) && template_slots_available(value, present)
        }
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => {
            elems.iter().all(|e| template_slots_available(e, present))
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            params
                .iter()
                .all(|p| template_slots_available(&p.ty, present))
                && template_slots_available(ret, present)
                && template_slots_available(throws, present)
        }
        TyTemplate::Future(ok, err) => {
            template_slots_available(ok, present) && template_slots_available(err, present)
        }
        TyTemplate::AssociatedTypeProjection {
            base, interface, ..
        } => {
            template_slots_available(base, present)
                && interface
                    .generics
                    .iter()
                    .all(|g| template_slots_available(g, present))
                && interface
                    .associated_types
                    .iter()
                    .all(|(_, t)| template_slots_available(t, present))
        }
        _ => true,
    }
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
