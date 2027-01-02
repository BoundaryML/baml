//! Stage 2 bridge: MIR-level [`BorrowCheckCtx`] implementation and Salsa-tracked
//! [`check_body_borrows`] query.
//!
//! Operates strictly over `MirBody<PreMir>` + HIR/TIR type facts (`Local -> Tir2Ty`),
//! passing ZERO `&ExprBody` to `baml_compiler2_borrowck`.

use baml_base::Name;
use baml_bcu::mir::{ClosureKind, Constant, Local, MirBody, Place};
use baml_compiler2_borrowck::{
    BorrowCheckCtx, BorrowCheckSummary, BorrowDiagnostic, CallSigInfo, CheckedPreMir, ElemMeta,
    FieldMeta, LendsClauseInfo, LendsPlaceInfo, PreMir, PreOperand, check_and_close_borrows,
};
use baml_compiler2_hir::{body::BodyOwnerId, loc::DeclRef};
use baml_compiler2_hir_ty::{
    callable::{callable_display_name, callable_signature},
    extern_loc::FunctionRef,
    facts::Facts,
    layout,
};
use baml_type::{DeclName, Ty as Tir2Ty, normalize::TypeContext};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{BcuSpan, DeclRuntimeTy, FuncId, InlineCallee, ModuleInterner, RuntimeSignature};

/// Pure MIR-level metadata for one nested closure (`PreStmt::ClosureBody`),
/// indexed only by `lambda_idx` and `Local` (zero `&ExprBody`).
pub(crate) struct PreLambdaMeta {
    pub callee: InlineCallee,
    pub arity: usize,
    pub span: Option<BcuSpan>,
    pub signature: Option<RuntimeSignature>,
    pub scoped_type_params: Vec<u32>,
    pub type_arg_templates: Vec<baml_bcu::mir::TyTemplate>,
    /// Ordered capture places in the parent body matching `closure_body.captures`.
    pub capture_places: Vec<Place>,
    /// Which captures are `|own ...|` droppable captures (parent place, capture index, runtime ty).
    pub owned_droppable_captures: Vec<(Place, usize, DeclRuntimeTy)>,
    pub is_once_or_spawn: bool,
    pub meta: PreMirMeta,
}

/// Pure MIR-level metadata produced alongside `MirBody<PreMir>` in Stage 1,
/// consumed by Stage 2 (`MirBorrowCheckCtx`) and Stage 3 (`elaborate_drops`).
///
/// Strictly indexed by `Local`, `FuncId`, and `lambda_idx` — contains ZERO
/// `&ExprBody` and ZERO `ExprId`/`StmtId`/`PatId` side-tables.
pub(crate) struct PreMirMeta {
    pub fn_name: String,
    pub arity: usize,
    pub fn_lends: Option<LendsClauseInfo>,
    pub fn_ret_is_copy: bool,
    pub is_inline_mir: bool,
    pub suppress_owned_drops: bool,
    /// Per-local semantic TIR type (aligned with `body.locals`).
    pub local_tir_tys: Vec<Option<Tir2Ty>>,
    /// Locals backed by a `SlotRefObject`, mapped to the underlying value's `DeclRuntimeTy`.
    pub slot_ref_locals: FxHashMap<Local, DeclRuntimeTy>,
    /// Zero-indirection intra-function `borrow mut` place aliases (`alias_local -> target_place`).
    /// Checked as first-class `LocalKind::BorrowMut` locals in Stage 2, then rewritten directly
    /// to `target_place` in Stage 3 with zero runtime indirection.
    pub place_alias_locals: FxHashMap<Local, Place>,
    /// Inside a closure body, shadow local corresponding to `Capture(cap_idx)`.
    pub capture_locals: Vec<Option<Local>>,
    /// Known call signatures by callee `FuncId` / `Local` / virtual `(method, self_arg)`.
    pub func_call_sigs: FxHashMap<FuncId, CallSigInfo>,
    pub local_call_sigs: FxHashMap<Local, CallSigInfo>,
    pub virtual_call_sigs: FxHashMap<(String, usize), CallSigInfo>,
    /// Nested closures lowered inside this body, indexed by `PreStmt::ClosureBody.lambda_idx`.
    pub lambdas: Vec<PreLambdaMeta>,
    /// Compiler-synthesized trivial wrapper thunks (e.g. first-class `spawn` value) that
    /// directly reference `Rvalue::MakeClosure { lambda_idx }` at indices `0..prebuilt_lambdas.len()`.
    pub prebuilt_lambdas: Vec<crate::MirFunction>,
    pub body_span: Option<BcuSpan>,
}

impl PreMirMeta {
    pub(crate) fn new(fn_name: String) -> Self {
        Self {
            fn_name,
            arity: 0,
            fn_lends: None,
            fn_ret_is_copy: true,
            is_inline_mir: false,
            suppress_owned_drops: false,
            local_tir_tys: Vec::new(),
            slot_ref_locals: FxHashMap::default(),
            place_alias_locals: FxHashMap::default(),
            capture_locals: Vec::new(),
            func_call_sigs: FxHashMap::default(),
            local_call_sigs: FxHashMap::default(),
            virtual_call_sigs: FxHashMap::default(),
            lambdas: Vec::new(),
            prebuilt_lambdas: Vec::new(),
            body_span: None,
        }
    }

    pub(crate) fn lends_ret_mut(&self) -> Option<bool> {
        self.fn_lends.as_ref().map(|l| l.ret_mut)
    }

    pub(crate) fn set_local_tir_ty(&mut self, local: Local, ty: Option<Tir2Ty>) {
        if self.local_tir_tys.len() <= local.0 {
            self.local_tir_tys.resize(local.0 + 1, None);
        }
        self.local_tir_tys[local.0] = ty;
    }
}

/// Pure MIR-level [`BorrowCheckCtx`] backed by HIR/TIR type facts and [`PreMirMeta`].
pub(crate) struct MirBorrowCheckCtx<'a, 'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &'a Facts<'db>,
    meta: &'a PreMirMeta,
    child_ctxs: Vec<MirBorrowCheckCtx<'a, 'db>>,
}

impl<'a, 'db> MirBorrowCheckCtx<'a, 'db> {
    pub(crate) fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        facts: &'a Facts<'db>,
        meta: &'a PreMirMeta,
    ) -> Self {
        let child_ctxs = meta
            .lambdas
            .iter()
            .map(|lm| Self::new(db, facts, &lm.meta))
            .collect();
        Self {
            db,
            facts,
            meta,
            child_ctxs,
        }
    }

    fn local_tir_ty(&self, local: Local) -> Option<&Tir2Ty> {
        self.meta
            .local_tir_tys
            .get(local.0)
            .and_then(Option::as_ref)
    }

    fn place_tir_ty(&self, place: &Place) -> Option<Tir2Ty> {
        match place {
            Place::Local(l) => self.local_tir_ty(*l).cloned(),
            Place::Deref(baml_bcu::mir::CellId::Local(l)) => self.local_tir_ty(*l).cloned(),
            Place::Deref(baml_bcu::mir::CellId::Capture(idx)) | Place::Capture(idx) => {
                let shadow = self.capture_local(*idx)?;
                self.local_tir_ty(shadow).cloned()
            }
            Place::Field { base, field } => {
                let base_ty = self.place_tir_ty(base)?;
                let (_, _, fty) = resolve_field_step(self.db, &base_ty, *field)?;
                Some(fty)
            }
            Place::Index { base, .. } => {
                let base_ty = self.place_tir_ty(base)?;
                resolve_index_elem_ty(self.db, &base_ty)
            }
        }
    }
}

impl BorrowCheckCtx for MirBorrowCheckCtx<'_, '_> {
    fn fn_lends(&self) -> Option<&LendsClauseInfo> {
        self.meta.fn_lends.as_ref()
    }

    fn is_inline_mir(&self) -> bool {
        self.meta.is_inline_mir
    }

    fn field_meta(&self, place: &Place) -> FieldMeta {
        let fallback = |idx: usize| FieldMeta {
            name: Name::new(format!("_{idx}")),
            is_mut: false,
            is_copy: false,
            may_drop: true,
            is_drop_class: false,
        };
        let Place::Field { base, field } = place else {
            return fallback(0);
        };
        let Some(base_ty) = self.place_tir_ty(base) else {
            return fallback(*field);
        };
        let Some((name, is_mut, next_ty)) = resolve_field_step(self.db, &base_ty, *field) else {
            return fallback(*field);
        };
        FieldMeta {
            name,
            is_mut,
            is_copy: is_copy_tir_type(self.db, &next_ty),
            may_drop: tir_type_may_drop(self.db, &next_ty),
            is_drop_class: tir_type_is_drop_class(self.db, &next_ty),
        }
    }

    fn elem_meta(&self, place: &Place) -> ElemMeta {
        let base = match place {
            Place::Index { base, .. } => base.as_ref(),
            other => other,
        };
        let Some(base_ty) = self.place_tir_ty(base) else {
            return ElemMeta {
                is_copy: false,
                may_drop: true,
            };
        };
        if let Some(elem_ty) = resolve_index_elem_ty(self.db, &base_ty) {
            ElemMeta {
                is_copy: is_copy_tir_type(self.db, &elem_ty),
                may_drop: tir_type_may_drop(self.db, &elem_ty),
            }
        } else {
            ElemMeta {
                is_copy: false,
                may_drop: true,
            }
        }
    }

    fn local_is_drop_class(&self, local: Local) -> bool {
        self.local_tir_ty(local)
            .is_some_and(|ty| tir_type_is_drop_class(self.db, ty))
    }

    fn place_exact_type_matches_local(&self, target: Local, place: &Place) -> bool {
        let (Some(t_ty), Some(p_ty)) = (self.local_tir_ty(target), self.place_tir_ty(place)) else {
            return true;
        };
        if baml_type::contains_error(t_ty) || baml_type::contains_error(&p_ty) {
            return true;
        }
        self.facts.is_subtype(t_ty, &p_ty)
    }

    fn call_sig(&self, callee: &PreOperand) -> Option<CallSigInfo> {
        match callee {
            PreOperand::Constant(Constant::Function(fid)) => {
                self.meta.func_call_sigs.get(fid).cloned()
            }
            PreOperand::Place {
                place: Place::Local(l),
                ..
            } => self.meta.local_call_sigs.get(l).cloned().or_else(|| {
                let ty = self.local_tir_ty(*l)?;
                call_sig_from_tir_fn(self.db, ty, &format!("_{}", l.0))
            }),
            PreOperand::Place { place, .. } => {
                let ty = self.place_tir_ty(place)?;
                call_sig_from_tir_fn(self.db, &ty, "closure")
            }
            PreOperand::Constant(_) => None,
        }
    }

    fn virtual_call_sig(&self, method: &str, self_arg: usize) -> Option<CallSigInfo> {
        self.meta
            .virtual_call_sigs
            .get(&(method.to_string(), self_arg))
            .cloned()
    }

    fn fn_ret_is_copy(&self) -> bool {
        self.meta.fn_ret_is_copy
    }

    fn fn_name(&self) -> &str {
        &self.meta.fn_name
    }

    fn child_closure_ctx(&self, lambda_idx: usize) -> Option<&dyn BorrowCheckCtx> {
        self.child_ctxs
            .get(lambda_idx)
            .map(|c| c as &dyn BorrowCheckCtx)
    }

    fn capture_local(&self, cap_idx: usize) -> Option<Local> {
        self.meta.capture_locals.get(cap_idx).copied().flatten()
    }
}

/// True if values of `ty` are always `Copy` and NEVER marked `BORROWED = 1` at
/// runtime (matching `bex2_runtime::ops::mark_borrowed_value`, which leaves
/// immediates, `String`, `BigInt`, `EnumVariant`, and `Type` unmarked, while
/// `Tuple` and `Class` objects — even Copy ones — may carry `BORROWED = 1`).
pub(crate) fn runtime_ty_is_always_copy(ty: &DeclRuntimeTy) -> bool {
    match ty {
        DeclRuntimeTy::Int
        | DeclRuntimeTy::Float
        | DeclRuntimeTy::Bool
        | DeclRuntimeTy::Null
        | DeclRuntimeTy::String
        | DeclRuntimeTy::Bigint
        | DeclRuntimeTy::Enum(_)
        | DeclRuntimeTy::EnumVariant(_, _)
        | DeclRuntimeTy::Type
        | DeclRuntimeTy::Never
        | DeclRuntimeTy::Literal(_, _) => true,
        DeclRuntimeTy::Union(members) => members.iter().all(runtime_ty_is_always_copy),
        _ => false,
    }
}

pub(crate) fn unfold_alias_head_tir(db: &dyn baml_compiler2_hir::Db, ty: &Tir2Ty) -> Tir2Ty {
    let mut cur = ty.clone();
    let mut seen = Vec::new();
    while let Tir2Ty::TypeAlias(decl) = &cur {
        if seen.contains(decl) {
            break;
        }
        seen.push(decl.clone());
        let Some(alias_ref) = layout::alias_ref_of(db, decl) else {
            break;
        };
        cur = layout::alias_value(db, alias_ref);
    }
    cur
}

pub(crate) fn is_copy_tir_type(db: &dyn baml_compiler2_hir::Db, ty: &Tir2Ty) -> bool {
    fn rec(
        db: &dyn baml_compiler2_hir::Db,
        ty: &Tir2Ty,
        visited: &mut FxHashSet<DeclName>,
        memo: &mut FxHashMap<DeclName, bool>,
    ) -> bool {
        if let Tir2Ty::TypeAlias(decl) = ty {
            if let Some(&cached) = memo.get(decl) {
                return cached;
            }
            if !visited.insert(decl.clone()) {
                return true;
            }
            let res = match layout::alias_ref_of(db, decl) {
                Some(alias_ref) => {
                    let val = layout::alias_value(db, alias_ref);
                    rec(db, &val, visited, memo)
                }
                None => false,
            };
            visited.remove(decl);
            memo.insert(decl.clone(), res);
            return res;
        }
        match ty {
            Tir2Ty::Int
            | Tir2Ty::Bigint
            | Tir2Ty::Float
            | Tir2Ty::String
            | Tir2Ty::Bool
            | Tir2Ty::Null
            | Tir2Ty::Never
            | Tir2Ty::Literal(..)
            | Tir2Ty::Enum(_)
            | Tir2Ty::EnumVariant(..)
            | Tir2Ty::Type => true,
            Tir2Ty::Class(decl, _) => {
                use baml_type::normalize::{WellKnownHead, well_known_decl};
                let lang = baml_compiler2_hir::package::lang_roots(db);
                well_known_decl(lang, WellKnownHead::BindingLifetime).as_ref() == Some(decl)
            }
            Tir2Ty::Tuple(elems) => elems.iter().all(|e| rec(db, e, visited, memo)),
            Tir2Ty::Union(members) => members.iter().all(|m| rec(db, m, visited, memo)),
            _ => false,
        }
    }
    rec(db, ty, &mut FxHashSet::default(), &mut FxHashMap::default())
}

pub(crate) fn tir_type_is_drop_class(db: &dyn baml_compiler2_hir::Db, ty: &Tir2Ty) -> bool {
    let unfolded = unfold_alias_head_tir(db, ty);
    match &unfolded {
        Tir2Ty::Class(decl, _) => class_head_is_drop_class(db, decl),
        _ => false,
    }
}

pub(crate) fn class_head_is_drop_class(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> bool {
    let Some(class_ref) = layout::class_ref_of(db, head) else {
        return false;
    };
    match class_ref {
        DeclRef::Source(cls) => layout::class_has_drop_impl(db, cls),
        DeclRef::External(_) => {
            let generics = layout::class_generic_params(db, class_ref);
            let dummy_args: Box<[Tir2Ty]> = generics
                .iter()
                .map(|p| Tir2Ty::TypeVar(p.clone()))
                .collect();
            let class_ty = Tir2Ty::Class(head.clone(), dummy_args);
            baml_compiler2_hir_ty::impls::impls_for_type(db, head.root(), &class_ty)
                .into_iter()
                .any(|ri| layout::impl_is_drop(db, ri.block))
        }
    }
}

pub(crate) fn tir_type_may_drop(db: &dyn baml_compiler2_hir::Db, ty: &Tir2Ty) -> bool {
    fn rec(
        db: &dyn baml_compiler2_hir::Db,
        ty: &Tir2Ty,
        visited_tys: &mut FxHashSet<Tir2Ty>,
        head_depth: &mut FxHashMap<DeclName, u8>,
    ) -> bool {
        if let Tir2Ty::TypeAlias(decl) = ty {
            if !visited_tys.insert(ty.clone()) {
                return false;
            }
            return match layout::alias_ref_of(db, decl) {
                Some(alias_ref) => {
                    let val = layout::alias_value(db, alias_ref);
                    rec(db, &val, visited_tys, head_depth)
                }
                None => false,
            };
        }
        match ty {
            Tir2Ty::Int
            | Tir2Ty::Bigint
            | Tir2Ty::Float
            | Tir2Ty::String
            | Tir2Ty::Bool
            | Tir2Ty::Null
            | Tir2Ty::Never
            | Tir2Ty::Literal(..)
            | Tir2Ty::Enum(_)
            | Tir2Ty::EnumVariant(..)
            | Tir2Ty::Type
            | Tir2Ty::Uint8Array
            | Tir2Ty::Error => false,
            Tir2Ty::Class(head, args) => {
                if !visited_tys.insert(ty.clone()) {
                    return false;
                }
                // Guard against polymorphic recursion (e.g. `Box<Box<...>>`).
                let depth = head_depth.entry(head.clone()).or_insert(0);
                if *depth >= 4 {
                    return args.iter().any(|a| rec(db, a, visited_tys, head_depth));
                }
                *depth += 1;
                let res = if class_head_is_drop_class(db, head) {
                    true
                } else if let Some(class_ref) = layout::class_ref_of(db, head) {
                    let lang = baml_compiler2_hir::package::lang_roots(db);
                    let is_sync_handle = baml_type::normalize::well_known_decl(
                        lang,
                        baml_type::normalize::WellKnownHead::Mutex,
                    )
                    .as_ref()
                        == Some(head)
                        || baml_type::normalize::well_known_decl(
                            lang,
                            baml_type::normalize::WellKnownHead::Channel,
                        )
                        .as_ref()
                            == Some(head);
                    if is_sync_handle {
                        args.iter().any(|a| rec(db, a, visited_tys, head_depth))
                    } else {
                        let generics = layout::class_generic_params(db, class_ref);
                        let bindings = if generics.len() == args.len() {
                            Some(baml_type::unify::bind_type_vars(&generics, args))
                        } else {
                            None
                        };
                        layout::class_fields(db, class_ref).iter().any(|(_, fty)| {
                            let inst = match &bindings {
                                Some(b) => baml_type::unify::substitute_ty(fty, b),
                                None => fty.clone(),
                            };
                            rec(db, &inst, visited_tys, head_depth)
                        })
                    }
                } else {
                    false
                };
                if let Some(d) = head_depth.get_mut(head) {
                    *d = d.saturating_sub(1);
                }
                res
            }
            Tir2Ty::List(elem) => rec(db, elem, visited_tys, head_depth),
            Tir2Ty::Map { key, value } => {
                rec(db, key, visited_tys, head_depth) || rec(db, value, visited_tys, head_depth)
            }
            Tir2Ty::Tuple(elems) | Tir2Ty::Union(elems) => {
                elems.iter().any(|e| rec(db, e, visited_tys, head_depth))
            }
            Tir2Ty::Future(ret, throws) => {
                rec(db, ret, visited_tys, head_depth) || rec(db, throws, visited_tys, head_depth)
            }
            Tir2Ty::Function { .. }
            | Tir2Ty::TypeVar(_)
            | Tir2Ty::Unknown
            | Tir2Ty::Interface(..)
            | Tir2Ty::TypeAlias(_)
            | Tir2Ty::AssociatedTypeProjection { .. }
            | Tir2Ty::Resource
            | Tir2Ty::PromptAst => true,
        }
    }
    rec(db, ty, &mut FxHashSet::default(), &mut FxHashMap::default())
}

pub(crate) fn resolve_field_step(
    db: &dyn baml_compiler2_hir::Db,
    base_ty: &Tir2Ty,
    field_idx: usize,
) -> Option<(Name, bool, Tir2Ty)> {
    let unfolded = unfold_alias_head_tir(db, base_ty);
    let non_null = match &unfolded {
        Tir2Ty::Union(members) => {
            let non_nulls: Vec<&Tir2Ty> = members
                .iter()
                .filter(|m| !matches!(m, Tir2Ty::Null))
                .collect();
            if non_nulls.len() == 1 {
                unfold_alias_head_tir(db, non_nulls[0])
            } else {
                unfolded
            }
        }
        _ => unfolded,
    };
    match &non_null {
        Tir2Ty::Class(head, args) => {
            let class_ref = layout::class_ref_of(db, head)?;
            let fields = layout::class_fields_with_mutability(db, class_ref);
            let (name, is_mut, fty) = fields.into_iter().nth(field_idx)?;
            let generics = layout::class_generic_params(db, class_ref);
            let inst_ty = if generics.len() == args.len() {
                let bindings = baml_type::unify::bind_type_vars(&generics, args);
                baml_type::unify::substitute_ty(&fty, &bindings)
            } else {
                fty
            };
            Some((name, is_mut, inst_ty))
        }
        Tir2Ty::Interface(head, args, _) => {
            let iface_ref = layout::interface_ref_of(db, head)?;
            let fields = layout::interface_fields_with_mutability(db, iface_ref);
            let (name, is_mut, fty) = fields.into_iter().nth(field_idx)?;
            let generics = layout::interface_generic_params(db, iface_ref);
            let inst_ty = if generics.len() == args.len() {
                let bindings = baml_type::unify::bind_type_vars(&generics, args);
                baml_type::unify::substitute_ty(&fty, &bindings)
            } else {
                fty
            };
            Some((name, is_mut, inst_ty))
        }
        Tir2Ty::Tuple(elems) => {
            let elem = elems.get(field_idx)?.clone();
            Some((Name::new(format!("{field_idx}")), true, elem))
        }
        _ => None,
    }
}

pub(crate) fn resolve_index_elem_ty(
    db: &dyn baml_compiler2_hir::Db,
    base_ty: &Tir2Ty,
) -> Option<Tir2Ty> {
    let unfolded = unfold_alias_head_tir(db, base_ty);
    match unfolded {
        Tir2Ty::List(elem) => Some(*elem),
        Tir2Ty::Map { value, .. } => Some(*value),
        Tir2Ty::Uint8Array => Some(Tir2Ty::Int),
        Tir2Ty::Union(members) => {
            let mut elem_tys = Vec::new();
            for m in members {
                if matches!(m, Tir2Ty::Unknown) {
                    return None;
                }
                if let Some(elem) = resolve_index_elem_ty(db, &m) {
                    elem_tys.push(elem);
                }
            }
            if elem_tys.len() == 1 {
                elem_tys.pop()
            } else if elem_tys.is_empty() {
                None
            } else {
                Some(Tir2Ty::Union(elem_tys.into()))
            }
        }
        _ => None,
    }
}

/// Convert a HIR/TIR `LendsClauseTy` + parameter list into `LendsClauseInfo` with resolved
/// `Local(param_idx + 1)` + field index chains.
pub(crate) fn lends_clause_info_from_tir(
    db: &dyn baml_compiler2_hir::Db,
    lends: &baml_type::LendsClauseTy,
    params: &[baml_type::FunctionParamTy<DeclName>],
) -> LendsClauseInfo {
    let mut places = Vec::with_capacity(lends.places.len());
    for lp in &lends.places {
        let Some((pidx, param)) = params
            .iter()
            .enumerate()
            .find(|(_, p)| p.name.as_ref() == Some(&lp.param))
        else {
            continue;
        };
        let param_local = Local(pidx + 1);
        let mut cur_ty = param.ty.clone();
        let mut fields = Vec::with_capacity(lp.fields.len());
        for fname in &lp.fields {
            let unfolded = unfold_alias_head_tir(db, &cur_ty);
            let mut found = None;
            if let Tir2Ty::Class(head, args) = &unfolded
                && let Some(class_ref) = layout::class_ref_of(db, head)
            {
                let class_fields = layout::class_fields(db, class_ref);
                if let Some((fidx, (_, fty))) = class_fields
                    .into_iter()
                    .enumerate()
                    .find(|(_, (n, _))| n == fname)
                {
                    let generics = layout::class_generic_params(db, class_ref);
                    let inst = if generics.len() == args.len() {
                        let bindings = baml_type::unify::bind_type_vars(&generics, args);
                        baml_type::unify::substitute_ty(&fty, &bindings)
                    } else {
                        fty
                    };
                    found = Some((fidx, inst));
                }
            }
            if let Some((fidx, next_ty)) = found {
                fields.push(fidx);
                cur_ty = next_ty;
            } else {
                break;
            }
        }
        places.push(LendsPlaceInfo {
            param_local,
            fields,
            is_mut: lp.is_mut,
        });
    }
    LendsClauseInfo {
        ret_mut: lends.ret_mut,
        places,
    }
}

pub(crate) fn call_sig_from_tir_fn(
    db: &dyn baml_compiler2_hir::Db,
    ty: &Tir2Ty,
    callee_name: &str,
) -> Option<CallSigInfo> {
    let unfolded = unfold_alias_head_tir(db, ty);
    match &unfolded {
        Tir2Ty::Function {
            kind,
            params,
            ret,
            lends,
            ..
        } => {
            let is_non_escaping_once_param = params
                .iter()
                .map(|p| {
                    matches!(
                        unfold_alias_head_tir(db, &p.ty),
                        Tir2Ty::Function {
                            kind: ClosureKind::Once,
                            ..
                        }
                    ) && p.ownership == baml_type::ParamOwnership::Look
                })
                .collect();
            Some(CallSigInfo {
                callee_name: callee_name.to_string(),
                param_ownership: params.iter().map(|p| p.ownership).collect(),
                closure_kind: Some(*kind),
                lends: lends
                    .as_ref()
                    .map(|l| lends_clause_info_from_tir(db, l, params)),
                is_non_escaping_once_param,
                is_any_function: false,
                ret_is_copy: is_copy_tir_type(db, ret),
            })
        }
        Tir2Ty::Interface(decl, _, _) => {
            use baml_type::normalize::{WellKnownHead, well_known_decl};
            let lang = baml_compiler2_hir::package::lang_roots(db);
            let is_any_fn =
                well_known_decl(lang, WellKnownHead::AnyFunction).as_ref() == Some(decl);
            is_any_fn.then(|| CallSigInfo {
                callee_name: callee_name.to_string(),
                param_ownership: Vec::new(),
                closure_kind: None,
                lends: None,
                is_non_escaping_once_param: Vec::new(),
                is_any_function: true,
                ret_is_copy: false,
            })
        }
        _ => None,
    }
}

pub(crate) fn call_sig_from_func_ref<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionRef<'db>,
) -> CallSigInfo {
    let sig = callable_signature(db, func);
    let callee_name = callable_display_name(db, func).to_string();
    let is_non_escaping_once_param = sig
        .params
        .iter()
        .map(|p| {
            matches!(
                unfold_alias_head_tir(db, &p.ty),
                Tir2Ty::Function {
                    kind: ClosureKind::Once,
                    ..
                }
            ) && p.ownership == baml_type::ParamOwnership::Look
        })
        .collect();
    CallSigInfo {
        callee_name,
        param_ownership: sig.params.iter().map(|p| p.ownership).collect(),
        closure_kind: None,
        lends: sig
            .lends
            .as_ref()
            .map(|l| lends_clause_info_from_tir(db, l, &sig.params)),
        is_non_escaping_once_param,
        is_any_function: false,
        ret_is_copy: is_copy_tir_type(db, &sig.return_type),
    }
}

/// Run Stage 1 (`build_pre_mir_for_owner`) + Stage 2 (`check_and_close_borrows`)
/// for a single body owner, returning `Some((CheckedPreMir, Vec<BorrowDiagnostic>))`
/// or `None` if the owner has no lowerable body (e.g. `FunctionBody::Builtin`/`Missing`).
pub fn check_body_pre_mir<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> Option<(CheckedPreMir, Vec<BorrowDiagnostic>)> {
    let file = owner.file(db);
    let root = file.source_root(db);
    let mut interner = ModuleInterner::for_borrow_check(db, root);
    let (pre_body, meta) = crate::lower::build_pre_mir_for_owner(db, &mut interner, owner)?;
    let facts = Facts::new(db, root);
    let ctx = MirBorrowCheckCtx::new(db, &facts, &meta);
    Some(check_and_close_borrows(pre_body, &ctx))
}

/// Salsa-tracked per-body ownership and borrow check query.
///
/// Runs Stage 1 (`build_pre_mir_for_owner` with a lightweight body-local
/// `ModuleInterner`, tolerating TIR errors cleanly without panicking) followed
/// by Stage 2 (`baml_compiler2_borrowck::check_and_close_borrows`), returning a
/// span-free `PartialEq + Eq` [`BorrowCheckSummary`] for Salsa early cutoff.
pub fn check_body_borrows<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db BorrowCheckSummary {
    check_body_borrows_tracked(db, owner, ())
}

#[salsa::tracked(returns(ref))]
fn check_body_borrows_tracked<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    _unit: (),
) -> BorrowCheckSummary {
    match check_body_pre_mir(db, owner) {
        Some((checked, diags)) => BorrowCheckSummary::from_checked(&checked, diags),
        None => BorrowCheckSummary::empty(),
    }
}

/// Helper to run Stage 2 on an already-built `(MirBody<PreMir>, PreMirMeta)` pair
/// (used by Stage 1 -> Stage 2 -> Stage 3 compilation in `lower.rs`).
pub(crate) fn run_borrow_check_on_pre_mir(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    body: MirBody<PreMir>,
    meta: &PreMirMeta,
) -> (CheckedPreMir, Vec<BorrowDiagnostic>) {
    let facts = Facts::new(db, root);
    let ctx = MirBorrowCheckCtx::new(db, &facts, meta);
    check_and_close_borrows(body, &ctx)
}
