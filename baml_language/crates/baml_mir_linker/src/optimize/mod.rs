//! Pure, Salsa-free parallel post-link MIR optimization passes.
//!
//! Operates directly on a [`LinkedMirProgram`] whose every symbol ID
//! (`TypeDefId`, `GlobalId`, `FuncId`, `BcuFileId`) is already global:
//!
//! 1. **Open-world coherence devirtualization** ([`devirtualize`], O1 & O2):
//!    traces interface receivers to fully concrete class literals and rewrites
//!    matching `VirtualCall`s and `VirtualFieldAccess`es using `program.impl_rules`.
//! 2. **Cross-package parallel inlining** ([`inline`], O2):
//!    inlines small direct calls, higher-order calls passed closures,
//!    and direct closure calls in parallel against an immutable pre-inlining
//!    snapshot of `program.funcs`.
//! 3. **Intra-function O1/O2 passes** (parallel via `rayon::par_iter_mut()`):
//!    - Fixpoint cleanup ([`cleanup`]), dead store elimination and scalar constant folding ([`values`]),
//!      scalar replacement of non-escaping local classes ([`scalar_replace`]).
//!    - Redundancy elimination ([`redundancy`]: CSE, negated branch folding,
//!      return threading) and loop optimization ([`loops`]: thread-local
//!      invariant hoisting via [`crate::escape`], loop rotation).
//!    - RPO block reordering.

pub(crate) mod cleanup;
pub(crate) mod devirtualize;
pub(crate) mod inline;
pub(crate) mod scalar_replace;
pub(crate) mod type_tests;

pub(crate) use baml_bcu::mir::passes::{
    count_local_defs, count_local_uses, defines, for_each_place_in_statement,
    for_each_place_in_terminator, for_each_read_local_in_statement, predecessors,
    rewrite_block_ids_in_terminator, rewrite_locals_in_statement, rewrite_locals_in_terminator,
    terminator_defines, values::Liveness,
};
use baml_bcu::{
    FuncId, FuncKey, LocalTypeDecl, LocalTypeDef,
    mir::{
        AggregateKind, BlockId, MirFunction, MirFunctionBody, MirFunctionKind, OptLevel, RuntimeTy,
        Rvalue, StatementKind, Terminator,
        memory::{ClobberModel, IndexTraps},
        passes::{
            cleanup::{
                eliminate_dead_blocks, eliminate_dead_locals, merge_passthrough_blocks,
                propagate_copies, release_body_cells, reorder_blocks_rpo,
            },
            redundancy, values,
        },
    },
};
use baml_type::ParamTy;
use devirtualize::ReducedProjection;
use rayon::prelude::*;

use crate::{
    escape::EscapeFacts,
    types::{LinkedMirProgram, PackageIdx, PackageKind},
};

const MAX_FIXPOINT_ITERS: usize = 32;

/// Optimize `program` in place according to `opt`.
///
/// - `OptLevel::Zero`: no-op.
/// - `OptLevel::One`: parallel open-world devirtualization + per-function O1
///   cleanup fixpoint + RPO reordering.
/// - `OptLevel::Two`: parallel open-world devirtualization + cross-package
///   parallel inlining + second devirtualization pass + per-function O2
///   fixpoint (constant folding, scalar replacement, effects/dead stores,
///   copy propagation, cell release, dead locals) + redundancy/loop passes
///   (CSE, negated branches, return threading, loop invariant hoisting,
///   loop rotation) + type-change settling + RPO reordering.
pub fn optimize(program: &mut LinkedMirProgram, opt: OptLevel) {
    optimize_with_options(program, opt, false);
}

/// Optimize `program` in place according to `opt`.
///
/// When `hotswap` is `true`, non-stdlib (`PackageKind::Ordinary`) callees are
/// never inlined into callers so hot-swap redirects installed on user functions
/// remain observable on every call.
pub fn optimize_with_options(program: &mut LinkedMirProgram, opt: OptLevel, hotswap: bool) {
    optimize_with_active(program, opt, hotswap, None);
}

/// Optimize `program` in place according to `opt`, optionally restricting O1/O2
/// devirtualization, inlining, and intra-function optimization to functions
/// where `active_funcs[fi]` is `true`.
///
/// Callers with known `CompileRoots` can compute reachability first, call
/// [`prune_inactive_function_bodies`] to release dead MIR bodies, and pass
/// `Some(&mask)` here so O2 work scales with reachable code rather than the
/// entire linked workspace.
pub fn optimize_with_active(
    program: &mut LinkedMirProgram,
    opt: OptLevel,
    hotswap: bool,
    active_funcs: Option<&[bool]>,
) {
    if opt == OptLevel::Zero {
        return;
    }

    let func_layouts = program
        .funcs
        .iter()
        .map(|(_, lf)| lf.body.layout.clone())
        .collect();
    let mut escape =
        (opt >= OptLevel::Two).then(|| crate::escape::ProgramEscape::without_summaries(program));
    let well_known = scalar_replace::WellKnownTypes::extract(&program.packages, &program.type_defs);

    let derived_clone = devirtualize::DerivedCloneTargets::extract(
        well_known,
        &program.packages,
        &program.type_defs,
        &program.funcs,
    );

    let LinkedMirProgram {
        packages,
        type_defs,
        globals,
        funcs,
        impl_rules,
        has_stub_packages,
        ..
    } = program;
    let impl_index = devirtualize::ImplIndex::new(
        impl_rules,
        type_defs,
        func_layouts,
        *has_stub_packages,
        well_known,
        derived_clone,
    );

    devirtualize::devirtualize_funcs(&impl_index, funcs, active_funcs);

    let o2 = (opt >= OptLevel::Two).then(|| {
        // Strip dead null-initializations emitted at OptLevel::Zero for drop-flagged
        // locals (e.g. owned closure/function bindings) so `callable_of` sees
        // single-def callables during inlining.
        fn pre_inline_dead_stores(func: &mut MirFunction) {
            if let MirFunctionKind::Bytecode(body) = &mut func.kind
                && !body.blocks.is_empty()
            {
                values::eliminate_dead_stores(body, func.arity, OptLevel::Two);
                cleanup::strip_nops(body);
            }
            for lambda in &mut func.lambdas {
                pre_inline_dead_stores(lambda);
            }
        }
        funcs.par_iter_mut().enumerate().for_each(|(idx, (_, lf))| {
            if active_funcs.is_some_and(|mask| !mask.get(idx).copied().unwrap_or(false)) {
                return;
            }
            if !matches!(lf.key, FuncKey::PackageInit) {
                pre_inline_dead_stores(&mut lf.body);
            }
        });
        let types = scalar_replace::LinkedTypeEnv {
            type_defs,
            globals,
            impl_index: &impl_index,
            well_known,
        };
        let inlined = inline::inline_funcs(packages, &types, funcs, hotswap, active_funcs);
        if inlined.iter().any(|&changed| changed) {
            devirtualize::devirtualize_funcs(&impl_index, funcs, Some(&inlined));
        }
        // Summaries of the inlined bodies stay sound for the bodies the
        // passes below produce: those compute the same values. With hot
        // swapping on, a save can replace any ordinary (user) function while
        // its callers keep running, so those calls stay opaque.
        let escape = escape.as_mut().expect("computed for O2+");
        escape.summarize(type_defs, funcs, |pkg| {
            !hotswap || matches!(packages[pkg.as_usize()].kind, PackageKind::Language(_))
        });
        O2Env {
            types,
            escape,
            type_defs,
        }
    });
    funcs.par_iter_mut().enumerate().for_each(|(idx, (_, lf))| {
        if active_funcs.is_some_and(|mask| !mask.get(idx).copied().unwrap_or(false)) {
            return;
        }
        if !matches!(lf.key, FuncKey::PackageInit) {
            optimize_function(type_defs, o2.as_ref(), &mut lf.body);
        }
    });

    if cfg!(debug_assertions)
        && let Err(err) = program.validate()
    {
        panic!("LinkedMirProgram invariant violated after optimize({opt:?}): {err}");
    }
}

fn func_references_type_def(func: &MirFunction, target: baml_bcu::TypeDefId) -> bool {
    use std::ops::ControlFlow;

    use baml_bcu::mir::MirVisitor;

    struct Finder {
        target: baml_bcu::TypeDefId,
    }

    impl MirVisitor<'_, ()> for Finder {
        fn visit_type_def(&mut self, id: &baml_bcu::TypeDefId) -> ControlFlow<()> {
            if *id == self.target {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        }
    }

    let mut finder = Finder { target };
    finder.visit_function(func).is_break()
}

pub fn prune_inactive_function_bodies(
    program: &mut LinkedMirProgram,
    active_funcs: &[bool],
) -> usize {
    // When `baml.Clone` is referenced by any active function, preserve
    // `baml._clone_copy` and `baml._clone_tuple` so runtime virtual dispatch
    // and post-inline devirtualization for derived enum/tuple `Clone` keep
    // their bodies intact at O2.
    let well_known = scalar_replace::WellKnownTypes::extract(&program.packages, &program.type_defs);
    let keep_derived_clone_fns: [Option<usize>; 2] = devirtualize::DerivedCloneTargets::extract(
        well_known,
        &program.packages,
        &program.type_defs,
        &program.funcs,
    )
    .filter(|targets| {
        program.funcs.iter().enumerate().any(|(fi, (_, lf))| {
            active_funcs.get(fi).copied().unwrap_or(false)
                && func_references_type_def(&lf.body, targets.iface)
        })
    })
    .map_or([None, None], |targets| {
        [
            targets.copy_fn.map(FuncId::as_usize),
            targets.tuple_fn.map(FuncId::as_usize),
        ]
    });

    let mut pruned = 0usize;
    for (fi, (_, lf)) in program.funcs.iter_mut().enumerate() {
        if fi < active_funcs.len()
            && !active_funcs[fi]
            && !keep_derived_clone_fns.contains(&Some(fi))
            && !matches!(lf.key, FuncKey::PackageInit)
            && let MirFunctionKind::Bytecode(body) = &mut lf.body.kind
            && (!body.blocks.is_empty() || !body.locals.is_empty() || !lf.body.lambdas.is_empty())
        {
            body.blocks.clear();
            body.locals.clear();
            body.captures.clear();
            lf.body.inline_scopes.clear();
            lf.body.lambdas.clear();
            pruned += 1;
        }
    }
    pruned
}

/// Reconcile pre-link conservative `AggregateKind::Class::finalizable` flags
/// against the authoritative linked `LocalClassDecl::drop_hook` table so dead
/// non-finalizable allocations can be discarded accurately.
fn refine_finalizable_flags(type_defs: &[(PackageIdx, LocalTypeDef)], body: &mut MirFunctionBody) {
    for block in &mut body.blocks {
        for stmt in &mut block.statements {
            if let StatementKind::Assign {
                value:
                    Rvalue::Aggregate {
                        kind:
                            AggregateKind::Class {
                                class, finalizable, ..
                            },
                        ..
                    },
                ..
            } = &mut stmt.kind
                && *finalizable
                && let Some((_, td)) = type_defs.get(class.as_usize())
                && let LocalTypeDecl::Class(cls) = &td.decl
                && cls.drop_hook.is_none()
            {
                *finalizable = false;
            }
        }
    }
}

fn body_size(body: &MirFunctionBody) -> (usize, usize, usize, usize) {
    let stmt_count: usize = body.blocks.iter().map(|b| b.statements.len()).sum();
    let captured_count = body.locals.iter().filter(|l| l.is_captured).count();
    (
        body.blocks.len(),
        body.locals.len(),
        stmt_count,
        captured_count,
    )
}

struct O2Env<'a> {
    types: scalar_replace::LinkedTypeEnv<'a>,
    escape: &'a crate::escape::ProgramEscape,
    type_defs: &'a [(PackageIdx, LocalTypeDef)],
}

fn optimize_function(
    type_defs: &[(PackageIdx, LocalTypeDef)],
    o2: Option<&O2Env<'_>>,
    func: &mut MirFunction,
) {
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        refine_finalizable_flags(type_defs, body);
        let frame = func
            .signature
            .as_ref()
            .map_or(&[][..], |s| &s.type_param_names[..]);
        type_tests::decide_by_declared_type(body, frame);
        optimize_body(type_defs, o2, body, func.arity);
    }
    for lambda in &mut func.lambdas {
        optimize_function(type_defs, o2, lambda);
    }
}

fn optimize_body(
    type_defs: &[(PackageIdx, LocalTypeDef)],
    o2: Option<&O2Env<'_>>,
    body: &mut MirFunctionBody,
    arity: usize,
) {
    if body.blocks.is_empty() {
        return;
    }
    let opt = if o2.is_some() {
        OptLevel::Two
    } else {
        OptLevel::One
    };

    for _ in 0..MAX_FIXPOINT_ITERS {
        let before = body_size(body);
        cleanup::strip_nops(body);
        eliminate_dead_blocks(body);
        merge_passthrough_blocks(body);
        cleanup::merge_linear_blocks(body);
        let mut changed = false;
        if let Some(o2) = o2 {
            changed |= values::fold_constants(body, arity);
            eliminate_dead_blocks(body);
            changed |= scalar_replace::run(&o2.types, body, arity);
        }
        values::eliminate_dead_stores(body, arity, opt);
        propagate_copies(body, arity);
        refine_finalizable_flags(type_defs, body);
        cleanup::strip_nops(body);
        if let Some(o2) = o2 {
            changed |= scalar_replace::settle_type_changes(&o2.types, body);
        }
        release_body_cells(body);
        eliminate_dead_locals(body, arity);
        merge_passthrough_blocks(body);
        if !changed && body_size(body) == before {
            break;
        }
    }

    if let Some(o2) = o2 {
        let mut facts: Option<EscapeFacts> = None;
        redundancy::optimize(
            body,
            arity,
            clobber_model,
            |body| {
                eliminate_dead_blocks(body);
                eliminate_dead_locals(body, arity);
            },
            &mut |body, place| {
                facts
                    .get_or_insert_with(|| o2.escape.facts(o2.type_defs, body, arity))
                    .object_is_thread_local(place)
            },
        );
        scalar_replace::settle_type_changes(&o2.types, body);
    }
    eliminate_dead_blocks(body);
    reorder_blocks_rpo(body);
}

pub(crate) fn clobber_model(body: &MirFunctionBody) -> ClobberModel {
    ClobberModel::for_body(body).with_index_traps(IndexTraps::AnyOperand)
}

pub(crate) const fn terminator_unwind(term: &Terminator) -> Option<BlockId> {
    match term {
        Terminator::Call { unwind, .. }
        | Terminator::CallValue { unwind, .. }
        | Terminator::CallDynamic { unwind, .. }
        | Terminator::VirtualCall { unwind, .. }
        | Terminator::Await { unwind, .. }
        | Terminator::HeapCall { unwind, .. } => *unwind,
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::NarrowBind { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Spawn { .. }
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => None,
        Terminator::Phase(never) => match *never {},
    }
}

pub(crate) fn normalize_runtime_union(members: Vec<RuntimeTy>) -> RuntimeTy {
    fn push_flat(ty: RuntimeTy, out: &mut Vec<RuntimeTy>, has_unknown: &mut bool) {
        match ty {
            RuntimeTy::Union(inner) => {
                for m in inner {
                    push_flat(m, out, has_unknown);
                }
            }
            RuntimeTy::Never => {}
            RuntimeTy::Unknown => *has_unknown = true,
            other => out.push(other),
        }
    }

    let mut flat = Vec::with_capacity(members.len());
    let mut has_unknown = false;
    for m in members {
        push_flat(m, &mut flat, &mut has_unknown);
    }
    if has_unknown {
        return RuntimeTy::Unknown;
    }
    flat.sort();
    flat.dedup();
    match flat.len() {
        0 => RuntimeTy::Never,
        1 => flat.into_iter().next().expect("single member"),
        _ => RuntimeTy::Union(flat.into_boxed_slice()),
    }
}

pub(crate) fn canonicalize_runtime_ty(ty: &RuntimeTy) -> RuntimeTy {
    match ty.map_children(&mut canonicalize_runtime_ty) {
        RuntimeTy::Union(members) => normalize_runtime_union(members.into_vec()),
        other => other,
    }
}

/// Rebuild `ty` with each type variable replaced by what `bind` gives for it
/// (`None` keeps the variable), every union normalized, and every ground
/// associated-type projection reduced through `impl_index`.
///
/// `None` if a ground projection does not reduce, so that one never leaks into
/// a local's declaration.
pub(crate) fn substitute_and_reduce(
    impl_index: &devirtualize::ImplIndex<'_>,
    ty: &RuntimeTy,
    bind: &mut dyn FnMut(&ParamTy) -> Option<RuntimeTy>,
) -> Option<RuntimeTy> {
    if let RuntimeTy::TypeVar(param) = ty {
        return Some(bind(param).unwrap_or_else(|| ty.clone()));
    }
    let mut stuck = false;
    let mapped = ty.map_children(&mut |child| {
        substitute_and_reduce(impl_index, child, bind).unwrap_or_else(|| {
            stuck = true;
            child.clone()
        })
    });
    if stuck {
        return None;
    }
    match mapped {
        RuntimeTy::Union(members) => Some(normalize_runtime_union(members.into_vec())),
        RuntimeTy::AssociatedTypeProjection {
            ref base,
            ref interface,
            ref member,
        } => match impl_index.reduce_projection(base, interface, member) {
            ReducedProjection::To(reduced) => Some(RuntimeTy::from(reduced)),
            ReducedProjection::Symbolic => Some(mapped),
            ReducedProjection::Stuck => None,
        },
        other => Some(other),
    }
}
