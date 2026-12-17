//! Whole-program purity check over BEP-91 [`super::Effects`].
//!
//! Resolves [`super::Hole::InterfaceMethod`] and [`super::Hole::Dispatch`]
//! against matching visible implementations and verifies that a callable (and
//! its parameter default expressions) performs zero IO/Suspend effects and no
//! unresolved opaque or indirect calls.

use std::collections::HashSet;

use baml_base::Name;
use baml_compiler2_ast::ast::Expr;
use baml_compiler2_hir::{file_package::file_package, loc::DeclRef};
use baml_type::{DeclName, Ty};
use rustc_hash::FxHashMap;

use crate::{
    extern_loc::{FunctionRef, extern_function_row},
    facts::Facts,
};

/// Returns `true` iff `func` (and its parameter default expressions) is proven
/// free of IO/Suspend effects, opaque calls (`Hole::Top`), and unresolved
/// indirect calls (`Hole::Indirect`).
pub(crate) fn callable_is_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    func: FunctionRef<'db>,
) -> bool {
    let mut ctx = TagPurityCtx::default();
    tag_callable_is_pure(db, root, func, &mut ctx)
}

#[derive(Default)]
struct TagPurityCtx<'db> {
    funcs: HashSet<baml_compiler2_hir::loc::FunctionLoc<'db>>,
    ifaces: HashSet<(crate::extern_loc::InterfaceRef<'db>, Name)>,
    dispatches: HashSet<(Name, Option<Ty>, Option<Ty>)>,
}

/// Returns `true` iff `func` is proven free of IO/Suspend effects, opaque calls
/// (`Hole::Top`), and unresolved indirect calls (`Hole::Indirect`). Virtual
/// interface calls (`Hole::InterfaceMethod`) and implicit construct dispatches
/// (`Hole::Dispatch`) are resolved against matching visible implementations.
fn tag_callable_is_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    func: FunctionRef<'db>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    match func {
        DeclRef::Source(func_loc) => {
            if !ctx.funcs.insert(func_loc) {
                return true;
            }
            let analysis = crate::effects::function_analysis(db, func_loc);
            // Check non-dispatch effects on the body summary first (which
            // already includes `defaults.all_code` from `effects.rs`).
            if !tag_non_dispatch_effects_are_pure(db, root, &analysis.effects, ctx) {
                return false;
            }
            if analysis
                .effects
                .holes
                .iter()
                .any(|h| matches!(h, crate::effects::Hole::Dispatch(_)))
                && !source_body_dispatches_are_pure(
                    db,
                    root,
                    baml_compiler2_hir::body::BodyOwnerId::Function(func_loc),
                    &analysis.call_effects,
                    &analysis.effects,
                    ctx,
                )
            {
                return false;
            }
            // Parameter defaults execute whenever a caller omits the argument
            // (and `effects.rs` joins `defaults.all_code` into `analysis.effects`
            // for every call), so always validate parameter-default dispatches
            // for both `build_tag` itself and any recursive helper it calls.
            for eff in analysis.defaults.values() {
                if !tag_non_dispatch_effects_are_pure(db, root, eff, ctx) {
                    return false;
                }
            }
            for eff in analysis.default_call_effects.values() {
                if !tag_non_dispatch_effects_are_pure(db, root, eff, ctx) {
                    return false;
                }
            }
            let defaults_have_dispatch = analysis.defaults.values().any(|eff| {
                eff.holes
                    .iter()
                    .any(|h| matches!(h, crate::effects::Hole::Dispatch(_)))
            }) || analysis.default_call_effects.values().any(|eff| {
                eff.holes
                    .iter()
                    .any(|h| matches!(h, crate::effects::Hole::Dispatch(_)))
            });
            !defaults_have_dispatch
                || source_body_dispatches_are_pure(
                    db,
                    root,
                    baml_compiler2_hir::body::BodyOwnerId::ParameterDefaults(func_loc),
                    &analysis.default_call_effects,
                    &analysis.effects,
                    ctx,
                )
        }
        DeclRef::External(ext_loc) => {
            let effs = &extern_function_row(db, ext_loc).effects;
            let exported_is_pure = |s: &crate::package_interface::ExportedEffectSet| {
                // Exported effects merge `Hole::InterfaceMethod` (custom
                // interfaces without interface identity) and `Hole::Dispatch`
                // into `dispatched_methods`, so reject any non-empty
                // `dispatched_methods` conservatively rather than misclassifying
                // a custom interface call as builtin dispatch.
                s.tags_bits == 0 && !s.opaque && !s.indirect && s.dispatched_methods.is_empty()
            };
            exported_is_pure(&effs.call) && effs.defaults.iter().all(|(_, s)| exported_is_pure(s))
        }
    }
}

fn tag_non_dispatch_effects_are_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    eff: &crate::effects::Effects<'db>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    if !eff.tags.is_empty() {
        return false;
    }
    for hole in &eff.holes {
        match hole {
            crate::effects::Hole::Top | crate::effects::Hole::Indirect => return false,
            crate::effects::Hole::Param(_) | crate::effects::Hole::Dispatch(_) => {}
            crate::effects::Hole::InterfaceMethod { interface, method } => {
                if !resolve_interface_method_is_pure(db, root, *interface, method, ctx) {
                    return false;
                }
            }
        }
    }
    true
}

fn tag_effects_are_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    eff: &crate::effects::Effects<'db>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    if !tag_non_dispatch_effects_are_pure(db, root, eff, ctx) {
        return false;
    }
    for hole in &eff.holes {
        if let crate::effects::Hole::Dispatch(method) = hole
            && !resolve_dispatch_method_is_pure(db, root, method, None, None, ctx)
        {
            return false;
        }
    }
    true
}

/// Resolve `Hole::Dispatch` sites in a source body with the exact expression
/// and receiver types at each call or construct site (avoiding false positives
/// from unrelated types or unrelated interfaces that happen to share a method
/// name like `add`).
fn source_body_dispatches_are_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    owner: baml_compiler2_hir::body::BodyOwnerId<'db>,
    call_effects: &std::collections::HashMap<
        baml_compiler2_ast::ExprId,
        crate::effects::Effects<'db>,
    >,
    fallback_effects: &crate::effects::Effects<'db>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    let body = baml_compiler2_hir::body::body(db, owner);
    let Some(expr_body) = body.expr_body() else {
        // Builtin/native leaf with `//baml:dispatches`: no local expression body.
        return tag_effects_are_pure(db, root, fallback_effects, ctx);
    };
    let inference = crate::infer::infer_body(db, owner);
    let facts = Facts::judging(db, FxHashMap::default());
    let for_collections: HashSet<baml_compiler2_ast::ExprId> = expr_body
        .stmts
        .values()
        .filter_map(|stmt| match stmt {
            baml_compiler2_ast::Stmt::For { collection, .. } => Some(*collection),
            _ => None,
        })
        .collect();
    for (&expr_id, eff) in call_effects {
        let dispatched: Vec<&Name> = eff
            .holes
            .iter()
            .filter_map(|h| match h {
                crate::effects::Hole::Dispatch(m) => Some(m),
                _ => None,
            })
            .collect();
        if dispatched.is_empty() {
            continue;
        }
        let is_for_coll = for_collections.contains(&expr_id);
        let non_for_dispatch =
            |method: &Name| -> bool { !is_for_coll || !matches!(method.as_str(), "iter" | "next") };

        // 1. Check the expression's own operator / index / map / call dispatch.
        match &expr_body.exprs[expr_id] {
            Expr::Call { callee, .. } | Expr::OptionalCall { callee, .. } => {
                match inference.callee_resolution(*callee) {
                    Some(
                        crate::infer::MemberResolution::Free { func }
                        | crate::infer::MemberResolution::Method {
                            callee:
                                crate::infer::MethodCallee::Inherent(func)
                                | crate::infer::MethodCallee::Concrete { func, .. },
                            ..
                        },
                    ) => {
                        if !tag_callable_is_pure(db, root, *func, ctx) {
                            return false;
                        }
                    }
                    _ => {
                        for &method in &dispatched {
                            if !resolve_dispatch_method_is_pure(db, root, method, None, None, ctx) {
                                return false;
                            }
                        }
                    }
                }
            }
            Expr::Binary { lhs, rhs, .. } => {
                let lhs_ty = inference.type_of_expr.get(lhs);
                let rhs_ty = inference.type_of_expr.get(rhs);
                let lhs_recv = lhs_ty.and_then(|ty| concrete_receiver_ty(&facts, ty));
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if matches!(method.as_str(), "eq" | "neq" | "hash") {
                        // Structural equality/hashing walks nested fields and
                        // container elements at runtime, invoking each nested
                        // type's `Equals` hook.
                        for operand_ty in [lhs_ty, rhs_ty] {
                            if !check_structural_dispatch_is_pure(
                                db, root, &facts, method, operand_ty, ctx,
                            ) {
                                return false;
                            }
                        }
                    } else if !resolve_dispatch_method_is_pure(
                        db,
                        root,
                        method,
                        lhs_recv.as_ref(),
                        rhs_ty,
                        ctx,
                    ) {
                        return false;
                    }
                }
            }
            Expr::Unary { expr, .. } => {
                let recv = inference
                    .type_of_expr
                    .get(expr)
                    .and_then(|ty| concrete_receiver_ty(&facts, ty));
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if !resolve_dispatch_method_is_pure(db, root, method, recv.as_ref(), None, ctx)
                    {
                        return false;
                    }
                }
            }
            Expr::Index { base, index, .. } | Expr::OptionalIndex { base, index, .. } => {
                let index_ty = inference.type_of_expr.get(index);
                let key_ty = inference.type_of_expr.get(base).map(|ty| {
                    match facts.unfold_alias(ty.clone()) {
                        Ty::Map { key, .. } => (*key).clone(),
                        other => other,
                    }
                });
                let key_recv = key_ty
                    .as_ref()
                    .and_then(|ty| concrete_receiver_ty(&facts, ty));
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if matches!(method.as_str(), "eq" | "neq" | "hash") {
                        if !check_structural_dispatch_is_pure(
                            db,
                            root,
                            &facts,
                            method,
                            key_ty.as_ref(),
                            ctx,
                        ) {
                            return false;
                        }
                    } else if !resolve_dispatch_method_is_pure(
                        db,
                        root,
                        method,
                        key_recv.as_ref(),
                        index_ty,
                        ctx,
                    ) {
                        return false;
                    }
                }
            }
            Expr::Map { .. } => {
                let key_ty = inference.type_of_expr.get(&expr_id).and_then(|ty| {
                    match facts.unfold_alias(ty.clone()) {
                        Ty::Map { key, .. } => Some((*key).clone()),
                        _ => None,
                    }
                });
                let key_recv = key_ty
                    .as_ref()
                    .and_then(|ty| concrete_receiver_ty(&facts, ty));
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if matches!(method.as_str(), "eq" | "neq" | "hash") {
                        if !check_structural_dispatch_is_pure(
                            db,
                            root,
                            &facts,
                            method,
                            key_ty.as_ref(),
                            ctx,
                        ) {
                            return false;
                        }
                    } else if !resolve_dispatch_method_is_pure(
                        db,
                        root,
                        method,
                        key_recv.as_ref(),
                        None,
                        ctx,
                    ) {
                        return false;
                    }
                }
            }
            _ => {
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if !resolve_dispatch_method_is_pure(db, root, method, None, None, ctx) {
                        return false;
                    }
                }
            }
        }

        // 2. Orthogonally validate `for (let x in expr)` iteration dispatches
        // (`iter` and `next`), which `effects.rs` attributes to `expr_id`
        // regardless of whether `expr` is a path, call, binary operator, etc.
        if is_for_coll {
            let coll_ty = inference
                .type_of_expr
                .get(&expr_id)
                .map(|ty| facts.unfold_alias(ty.clone()));
            // Built-in list, map, and string iterators live in stdlib and are pure.
            if matches!(coll_ty, Some(Ty::List(_) | Ty::Map { .. } | Ty::String)) {
                continue;
            }
            let coll_recv = coll_ty
                .as_ref()
                .and_then(|ty| concrete_receiver_ty(&facts, ty));
            for &method in &dispatched {
                match method.as_str() {
                    "iter" => {
                        if !resolve_dispatch_method_is_pure(
                            db,
                            root,
                            method,
                            coll_recv.as_ref(),
                            None,
                            ctx,
                        ) {
                            return false;
                        }
                    }
                    "next" => {
                        if let Some(ref coll_recv_ty) = coll_recv
                            && let Some(iter_tys) =
                                resolve_for_iterator_tys(db, root, &facts, coll_recv_ty)
                        {
                            for iter_ty in &iter_tys {
                                if !resolve_dispatch_method_is_pure(
                                    db,
                                    root,
                                    method,
                                    Some(iter_ty),
                                    None,
                                    ctx,
                                ) {
                                    return false;
                                }
                            }
                        } else if !resolve_dispatch_method_is_pure(
                            db, root, method, None, None, ctx,
                        ) {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    true
}

/// Check a structural-walk dispatch (`eq`, `neq`, `hash`) against every nominal
/// class/enum type reachable through `operand_ty` (including nested class fields
/// and container elements). Falls back to an unnarrowed check (`None`) when any
/// reachable position is dynamic/opaque (e.g. an interface, type variable, or
/// unknown type).
fn check_structural_dispatch_is_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    facts: &Facts<'_>,
    method: &Name,
    operand_ty: Option<&Ty>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    let Some(ty) = operand_ty else {
        return resolve_dispatch_method_is_pure(db, root, method, None, None, ctx);
    };
    let Some(reachable) = collect_structural_receiver_tys(db, facts, ty) else {
        return resolve_dispatch_method_is_pure(db, root, method, None, None, ctx);
    };
    reachable
        .iter()
        .all(|recv_ty| resolve_dispatch_method_is_pure(db, root, method, Some(recv_ty), None, ctx))
}

/// Returns `true` iff normal implementation resolution (including generic
/// bindings and trait bounds) proves that `cls_ty` has an explicit
/// `baml.ops.Equals` implementation replacing structural field traversal.
fn has_custom_equals_impl(db: &dyn baml_compiler2_hir::Db, cls_ty: &Ty) -> bool {
    let Some(equals_iface) = dispatch_lang_interface(db, "eq") else {
        return false;
    };
    let target = baml_type::InferInterface::new(equals_iface, Box::default(), Box::default());
    let interned = baml_type::interned::Ty::from_plain(cls_ty);
    crate::impls::resolve_impl(db, &interned, &target).is_some()
}

fn collect_structural_receiver_tys(
    db: &dyn baml_compiler2_hir::Db,
    facts: &Facts<'_>,
    ty: &Ty,
) -> Option<Vec<Ty>> {
    fn walk(
        db: &dyn baml_compiler2_hir::Db,
        facts: &Facts<'_>,
        ty: &Ty,
        visited: &mut HashSet<Ty>,
        out: &mut Vec<Ty>,
        depth: usize,
    ) -> bool {
        if depth == 0 {
            return false;
        }
        match facts.unfold_alias(ty.clone()) {
            Ty::Int
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Never
            | Ty::Literal(_, _) => true,
            Ty::List(elem) => walk(db, facts, &elem, visited, out, depth - 1),
            Ty::Map { key, value } => {
                walk(db, facts, &key, visited, out, depth - 1)
                    && walk(db, facts, &value, visited, out, depth - 1)
            }
            Ty::Tuple(elems) | Ty::Union(elems) => elems
                .iter()
                .all(|e| walk(db, facts, e, visited, out, depth - 1)),
            Ty::Enum(qtn) | Ty::EnumVariant(qtn, _) => {
                let enum_ty = Ty::Enum(qtn);
                if visited.insert(enum_ty.clone()) {
                    out.push(enum_ty);
                }
                true
            }
            Ty::Class(qtn, args) => {
                let cls_ty = Ty::Class(qtn.clone(), args.clone());
                if !visited.insert(cls_ty.clone()) {
                    return true;
                }
                out.push(cls_ty.clone());
                // Stop structural field traversal only when normal impl
                // resolution proves an explicit `baml.ops.Equals` hook applies
                // to `cls_ty` (its own body is still validated via `out`).
                if has_custom_equals_impl(db, &cls_ty) {
                    return true;
                }
                let Some(class_ref) = crate::layout::class_ref_of(db, &qtn) else {
                    return false;
                };
                let params = crate::layout::class_generic_params(db, class_ref);
                let bindings: baml_type::unify::TypeBindings =
                    params.into_iter().zip(args.iter().cloned()).collect();
                for (_, field_ty) in crate::layout::class_fields(db, class_ref) {
                    let concrete_field_ty = if bindings.is_empty() {
                        field_ty
                    } else {
                        baml_type::unify::substitute_ty(&field_ty, &bindings)
                    };
                    if !walk(db, facts, &concrete_field_ty, visited, out, depth - 1) {
                        return false;
                    }
                }
                true
            }
            _ => false,
        }
    }

    let mut visited = HashSet::new();
    let mut out = Vec::new();
    walk(db, facts, ty, &mut visited, &mut out, 32).then_some(out)
}

/// Resolve the concrete nominal iterator type(s) returned by `coll_ty`'s
/// `baml.iter.Iterable.iter` implementation(s), substituting concrete
/// collection type arguments into generic iterator return types when normal
/// implementation resolution succeeds. Returns `None` if the iterator type
/// cannot be narrowed statically, in which case the caller falls back to
/// checking all visible `Iterator.next` impls.
fn resolve_for_iterator_tys(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    type_facts: &Facts<'_>,
    coll_ty: &Ty,
) -> Option<Vec<Ty>> {
    let iterable_iface = dispatch_lang_interface(db, "iter")?;
    let iter_name = Name::new("iter");

    // Fast & exact path: use normal impl resolution so generic bindings
    // (e.g. `T = int` for `Box<int>`) are substituted into `BoxIter<T>`.
    let target =
        baml_type::InferInterface::new(iterable_iface.clone(), Box::default(), Box::default());
    let interned_coll = baml_type::interned::Ty::from_plain(coll_ty);
    if let Some(resolved) = crate::impls::resolve_impl(db, &interned_coll, &target) {
        let plain_bindings: baml_type::unify::TypeBindings = resolved
            .bindings
            .iter()
            .filter_map(|(k, v)| {
                baml_type::interned::ClosedTy::try_from(v.clone())
                    .ok()
                    .map(|closed| (k.clone(), closed.to_plain()))
            })
            .collect();
        let provided = resolved.provided_method(db, &iter_name)?;
        return match provided {
            DeclRef::Source(func_loc) => {
                extract_source_iter_tys(db, type_facts, func_loc, &plain_bindings)
            }
            DeclRef::External(ext_loc) => {
                let raw_ret = &extern_function_row(db, ext_loc).return_type;
                let substituted = if plain_bindings.is_empty() {
                    raw_ret.clone()
                } else {
                    baml_type::unify::substitute_ty(raw_ret, &plain_bindings)
                };
                concrete_receiver_ty(type_facts, &substituted).map(|ty| vec![ty])
            }
        };
    }

    // Fallback scan when `resolve_impl` could not narrow (e.g. recursive alias
    // exhaustion): match conservatively against visible impls.
    let empty_bindings = baml_type::unify::TypeBindings::default();
    let mut iter_tys = Vec::new();
    for &package in baml_compiler2_hir::package::visible_packages(db, root) {
        for impl_facts in crate::impls::package_resolved_impls(db, package) {
            if impl_facts.interface.name != iterable_iface {
                continue;
            }
            let for_plain = impl_facts.for_ty_pattern.to_plain();
            if matches!(
                type_facts.unfold_alias(for_plain.clone()),
                Ty::TypeVar(_) | Ty::Unknown | Ty::Error
            ) {
                // Blanket impl could match `coll_ty`; fall back conservatively.
                return None;
            }
            if !impl_pattern_may_match(type_facts, &for_plain, coll_ty) {
                continue;
            }
            let provided = impl_facts.provided_method(db, &iter_name)?;
            let matched = match provided {
                DeclRef::Source(func_loc) => {
                    extract_source_iter_tys(db, type_facts, func_loc, &empty_bindings)?
                }
                DeclRef::External(ext_loc) => {
                    let raw_ret = &extern_function_row(db, ext_loc).return_type;
                    vec![concrete_receiver_ty(type_facts, raw_ret)?]
                }
            };
            for ty in matched {
                if !iter_tys.contains(&ty) {
                    iter_tys.push(ty);
                }
            }
        }
    }
    (!iter_tys.is_empty()).then_some(iter_tys)
}

fn extract_source_iter_tys(
    db: &dyn baml_compiler2_hir::Db,
    type_facts: &Facts<'_>,
    provided: baml_compiler2_hir::loc::FunctionLoc<'_>,
    bindings: &baml_type::unify::TypeBindings,
) -> Option<Vec<Ty>> {
    let apply_bindings = |ty: &Ty| -> Ty {
        if bindings.is_empty() {
            ty.clone()
        } else {
            baml_type::unify::substitute_ty(ty, bindings)
        }
    };
    let sig = crate::lower::function_signature(db, provided);
    let ret = apply_bindings(&sig.ret);
    if let Some(ty) = concrete_receiver_ty(type_facts, &ret) {
        return Some(vec![ty]);
    }
    // `baml.iter.Iterable.iter` often declares the interface return type
    // `Iterator<Item = ..., Error = ...>` while returning `self` or a concrete
    // iterator struct; inspect the body's returned expressions when unambiguous.
    let body = baml_compiler2_hir::body::body(
        db,
        baml_compiler2_hir::body::BodyOwnerId::Function(provided),
    );
    let expr_body = body.expr_body()?;
    if expr_body
        .exprs
        .values()
        .any(|e| matches!(e, Expr::Lambda(_)))
    {
        return None;
    }
    let inf = crate::infer::infer_body(
        db,
        baml_compiler2_hir::body::BodyOwnerId::Function(provided),
    );
    let mut iter_tys = Vec::new();
    let mut found_ret = false;
    for stmt in expr_body.stmts.values() {
        match stmt {
            baml_compiler2_ast::Stmt::Return(Some(ret_expr)) => {
                let ret_ty = apply_bindings(inf.type_of_expr.get(ret_expr)?);
                let ty = concrete_receiver_ty(type_facts, &ret_ty)?;
                if !iter_tys.contains(&ty) {
                    iter_tys.push(ty);
                }
                found_ret = true;
            }
            baml_compiler2_ast::Stmt::Return(None) => return None,
            _ => {}
        }
    }
    let tail_expr = expr_body
        .root_expr
        .and_then(|root_expr| match &expr_body.exprs[root_expr] {
            Expr::Block { tail_expr, .. } => *tail_expr,
            _ => Some(root_expr),
        });
    if let Some(tail) = tail_expr {
        let tail_ty = apply_bindings(inf.type_of_expr.get(&tail)?);
        if !matches!(type_facts.unfold_alias(tail_ty.clone()), Ty::Never) {
            let ty = concrete_receiver_ty(type_facts, &tail_ty)?;
            if !iter_tys.contains(&ty) {
                iter_tys.push(ty);
            }
            found_ret = true;
        }
    }
    (found_ret && !iter_tys.is_empty()).then_some(iter_tys)
}

fn concrete_receiver_ty(facts: &Facts<'_>, ty: &Ty) -> Option<Ty> {
    match facts.unfold_alias(ty.clone()) {
        Ty::Class(qtn, args) => Some(Ty::Class(qtn, args)),
        Ty::Enum(qtn) | Ty::EnumVariant(qtn, _) => Some(Ty::Enum(qtn)),
        _ => None,
    }
}

/// Conservative type-level match between an impl's `for_ty_pattern` (which may
/// contain `Ty::TypeVar` for the impl's generic params) and a concrete receiver
/// `Ty`. Returns `true` if `concrete` could possibly match `pattern`, bounding
/// recursive alias expansion with both a shared depth budget and a visited-pair
/// set (conservatively returning `true` on cycle/exhaustion).
fn impl_pattern_may_match(facts: &Facts<'_>, pattern: &Ty, concrete: &Ty) -> bool {
    fn go(
        facts: &Facts<'_>,
        pattern: &Ty,
        concrete: &Ty,
        visited: &mut HashSet<(Ty, Ty)>,
        depth: usize,
    ) -> bool {
        if depth == 0 {
            return true;
        }
        if !visited.insert((pattern.clone(), concrete.clone())) {
            return true;
        }
        let p = facts.unfold_alias(pattern.clone());
        let c = facts.unfold_alias(concrete.clone());
        match (&p, &c) {
            (Ty::TypeVar(_) | Ty::Unknown | Ty::Error, _)
            | (_, Ty::TypeVar(_) | Ty::Unknown | Ty::Error) => true,
            (Ty::Class(pn, pargs), Ty::Class(cn, cargs)) => {
                pn == cn
                    && pargs.len() == cargs.len()
                    && pargs
                        .iter()
                        .zip(cargs)
                        .all(|(pa, ca)| go(facts, pa, ca, visited, depth - 1))
            }
            (Ty::Enum(pn), Ty::Enum(cn) | Ty::EnumVariant(cn, _)) => pn == cn,
            (Ty::List(pe), Ty::List(ce)) => go(facts, pe, ce, visited, depth - 1),
            (Ty::Map { key: pk, value: pv }, Ty::Map { key: ck, value: cv }) => {
                go(facts, pk, ck, visited, depth - 1) && go(facts, pv, cv, visited, depth - 1)
            }
            (Ty::Tuple(ps), Ty::Tuple(cs)) => {
                ps.len() == cs.len()
                    && ps
                        .iter()
                        .zip(cs)
                        .all(|(pa, ca)| go(facts, pa, ca, visited, depth - 1))
            }
            (Ty::Int, Ty::Int | Ty::Literal(baml_type::Literal::Int(_), _))
            | (Ty::Float, Ty::Float | Ty::Literal(baml_type::Literal::Float(_), _))
            | (Ty::String, Ty::String | Ty::Literal(baml_type::Literal::String(_), _))
            | (Ty::Bool, Ty::Bool | Ty::Literal(baml_type::Literal::Bool(_), _))
            | (Ty::Null, Ty::Null) => true,
            (Ty::Union(_), _) | (_, Ty::Union(_)) => true,
            _ => p == c,
        }
    }

    let mut visited = HashSet::new();
    go(facts, pattern, concrete, &mut visited, 32)
}

/// The `baml` stdlib interface that owns an implicit `Hole::Dispatch` method.
fn dispatch_lang_interface(db: &dyn baml_compiler2_hir::Db, method: &str) -> Option<DeclName> {
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let baml = lang.get(baml_base::LangPackage::Baml)?;
    let (ns, iface): (&[&str], &str) = match method {
        "add" => (&["ops"], "Add"),
        "sub" => (&["ops"], "Subtract"),
        "mul" => (&["ops"], "Multiply"),
        "div" => (&["ops"], "Divide"),
        "rem" => (&["ops"], "Remainder"),
        "bit_and" => (&["ops"], "BitAnd"),
        "bit_or" => (&["ops"], "BitOr"),
        "bit_xor" => (&["ops"], "BitXor"),
        "shl" => (&["ops"], "ShiftLeft"),
        "shr" => (&["ops"], "ShiftRight"),
        "lt" | "le" | "gt" | "ge" | "cmp" => (&["ops"], "Compare"),
        "eq" | "neq" | "hash" => (&["ops"], "Equals"),
        "neg" => (&["ops"], "Negate"),
        "index" => (&["ops"], "Index"),
        "iter" => (&["iter"], "Iterable"),
        "next" => (&["iter"], "Iterator"),
        "to_string" => (&[], "ToString"),
        _ => return None,
    };
    Some(DeclName::in_root(
        baml,
        ns.iter().map(|s| Name::new(*s)).collect(),
        Name::new(iface),
    ))
}

fn dispatch_iface_takes_arg(method: &str) -> bool {
    matches!(
        method,
        "add"
            | "sub"
            | "mul"
            | "div"
            | "rem"
            | "bit_and"
            | "bit_or"
            | "bit_xor"
            | "shl"
            | "shr"
            | "index"
    )
}

fn dispatch_default_delegate_method(method: &str) -> Option<&'static str> {
    match method {
        "neq" => Some("eq"),
        "lt" | "le" | "gt" | "ge" => Some("cmp"),
        _ => None,
    }
}

/// Check visible `implements` blocks matching the `baml` dispatch interface for
/// `method` (narrowed via normal bound-aware `resolve_impl_checked` when
/// `receiver_ty` is known).
///
/// When `receiver_ty` is `None` (unnarrowed wildcard), `SourceRootKind::Stdlib`
/// is skipped because stdlib resource types (e.g. `baml.http.SseStream`) cannot
/// be constructed inside a pure `build_tag`. When `receiver_ty` is `Some(_)`,
/// stdlib impls ARE checked so delegating stdlib adapters like
/// `baml.iter.Enumerate` propagate their delegated `Iterator.next` effects.
fn resolve_dispatch_method_is_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    method: &Name,
    receiver_ty: Option<&Ty>,
    iface_arg_ty: Option<&Ty>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    if !ctx
        .dispatches
        .insert((method.clone(), receiver_ty.cloned(), iface_arg_ty.cloned()))
    {
        return true;
    }
    let target_iface = dispatch_lang_interface(db, method.as_str());
    let type_facts = Facts::judging(db, FxHashMap::default());

    // Exact bound-aware resolution when we know the receiver and concrete interface args.
    if let (Some(recv), Some(expected_iface)) = (receiver_ty, target_iface.as_ref()) {
        let unfolded_arg = iface_arg_ty.map(|arg| type_facts.unfold_alias(arg.clone()));
        let iface_generics: Option<Box<[baml_type::interned::Ty]>> =
            if !dispatch_iface_takes_arg(method.as_str()) {
                Some(Box::default())
            } else {
                match unfolded_arg.as_ref() {
                    Some(arg) if !matches!(arg, Ty::TypeVar(_) | Ty::Unknown | Ty::Error) => {
                        Some(Box::new([baml_type::interned::Ty::from_plain(arg)]) as Box<[_]>)
                    }
                    _ => None,
                }
            };
        if let Some(generics) = iface_generics {
            let target =
                baml_type::InferInterface::new(expected_iface.clone(), generics, Box::default());
            let interned_recv = baml_type::interned::Ty::from_plain(recv);
            match crate::impls::resolve_impl_checked(
                db,
                crate::impls::RigidBounds::Assume,
                &interned_recv,
                &target,
            ) {
                crate::impls::ImplResolution::Resolved(resolved) => {
                    let provided = resolved.provided_method(db, method).or_else(|| {
                        dispatch_default_delegate_method(method.as_str())
                            .and_then(|fb| resolved.provided_method(db, &Name::new(fb)))
                    });
                    return provided
                        .is_none_or(|fn_ref| tag_callable_is_pure(db, root, fn_ref, ctx));
                }
                crate::impls::ImplResolution::NotFound => {
                    // When the RHS/index operand is a union (e.g. `int | string`)
                    // and no impl matches the union directly, ordinary operator
                    // dispatch checks each member individually — validate every
                    // member's impl before concluding none apply.
                    if dispatch_iface_takes_arg(method.as_str())
                        && let Some(Ty::Union(members)) = unfolded_arg.as_ref()
                    {
                        return members.iter().all(|member| {
                            resolve_dispatch_method_is_pure(
                                db,
                                root,
                                method,
                                receiver_ty,
                                Some(member),
                                ctx,
                            )
                        });
                    }
                    // No explicit impl applies to `(recv, target)` after
                    // checking generic bindings and bounds.
                    return true;
                }
                crate::impls::ImplResolution::Exhausted => {
                    // Fall through to bounded pattern-based scan conservatively.
                }
            }
        }
    }

    for &package in baml_compiler2_hir::package::visible_packages(db, root) {
        if receiver_ty.is_none() && package.kind(db) == baml_base::SourceRootKind::Stdlib {
            continue;
        }
        for impl_facts in crate::impls::package_resolved_impls(db, package) {
            if let Some(ref expected_iface) = target_iface
                && impl_facts.interface.name != *expected_iface
            {
                continue;
            }
            if let Some(recv) = receiver_ty {
                let for_plain = impl_facts.for_ty_pattern.to_plain();
                if !impl_pattern_may_match(&type_facts, &for_plain, recv) {
                    continue;
                }
            }
            let provided = impl_facts.provided_method(db, method).or_else(|| {
                dispatch_default_delegate_method(method.as_str())
                    .and_then(|fb| impl_facts.provided_method(db, &Name::new(fb)))
            });
            if let Some(provided) = provided
                && !tag_callable_is_pure(db, root, provided, ctx)
            {
                return false;
            }
        }
    }
    true
}

fn resolve_interface_method_is_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    interface: crate::extern_loc::InterfaceRef<'db>,
    method: &Name,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    if !ctx.ifaces.insert((interface, method.clone())) {
        return true;
    }
    match interface {
        DeclRef::Source(iface_loc) => {
            // Check the interface's default method body, if any.
            let iface_data = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
            if let Some(&default_fn) = iface_data.methods.iter().find(|&&m| {
                baml_compiler2_hir::item_data::function_data(db, m).name == *method
                    && !matches!(
                        baml_compiler2_hir::body::function_body(db, m).as_ref(),
                        baml_compiler2_hir::body::FunctionBody::Missing
                    )
            }) && !tag_callable_is_pure(db, root, DeclRef::Source(default_fn), ctx)
            {
                return false;
            }
            // Check every visible source implementation of this interface.
            // For `baml.ToString` (string interpolation) and `baml.iter.Iterable` /
            // `baml.iter.Iterator` (delegated from stdlib iterator adapters), skip
            // stdlib resource types (whose constructors already carry IO effects
            // and cannot be created inside a pure `build_tag`) while checking
            // every visible user/dependency implementation. (For stdlib adapters
            // like `baml.iter.Enumerate` holding a dynamic `Iterator` interface
            // field, this intentionally stays conservative across visible user
            // `Iterator.next` impls rather than doing interprocedural field-source
            // dataflow.)
            let is_baml_pkg = baml_compiler2_hir::package::lang_roots(db).is(
                baml_base::LangPackage::Baml,
                file_package(db, iface_loc.file(db)).root,
            );
            let skip_stdlib_impls = is_baml_pkg
                && matches!(
                    (iface_data.name.as_str(), method.as_str()),
                    ("ToString", "to_string") | ("Iterator", "next") | ("Iterable", "iter")
                );
            for &impl_loc in crate::impls::impls_naming_interface(db, root, iface_loc) {
                if skip_stdlib_impls
                    && file_package(db, impl_loc.file(db)).root.kind(db)
                        == baml_base::SourceRootKind::Stdlib
                {
                    continue;
                }
                let Some(facts) = crate::impls::impl_facts(db, impl_loc).resolved() else {
                    continue;
                };
                if let Some(&provided) = facts
                    .methods
                    .iter()
                    .find(|&&m| baml_compiler2_hir::item_data::function_data(db, m).name == *method)
                    && !tag_callable_is_pure(db, root, DeclRef::Source(provided), ctx)
                {
                    return false;
                }
            }
            true
        }
        DeclRef::External(_) => {
            // Mounted/precompiled interface implementations cannot be inspected
            // exhaustively here; reject conservatively unless proven pure.
            false
        }
    }
}
