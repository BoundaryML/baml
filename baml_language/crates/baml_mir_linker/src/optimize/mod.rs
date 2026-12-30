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
//!    - Fixpoint cleanup ([`cleanup`]), trivial drop removal ([`effects`]),
//!      dead store elimination and scalar constant folding ([`values`]),
//!      scalar replacement of non-escaping local classes ([`scalar_replace`]).
//!    - Redundancy elimination ([`redundancy`]: CSE, negated branch folding,
//!      return threading) and loop optimization ([`loops`]: thread-local
//!      invariant hoisting via [`crate::escape`], loop rotation).
//!    - Infallible operand-prefix materialization and RPO block reordering.

pub(crate) mod cleanup;
pub(crate) mod devirtualize;
pub(crate) mod inline;
pub(crate) mod scalar_replace;
pub(crate) mod type_tests;

use std::cmp::Ordering;

use baml_base::Name;
pub(crate) use baml_bcu::mir::passes::{
    call_destination, count_local_defs, count_local_uses, defines, for_each_place_in_statement,
    for_each_place_in_terminator, for_each_read_local_in_statement, predecessors,
    rewrite_block_ids_in_terminator, rewrite_locals_in_statement, rewrite_locals_in_terminator,
    terminator_defines, values::Liveness,
};
use baml_bcu::{
    FuncKey, LocalTypeDecl, LocalTypeDef,
    mir::{
        AggregateKind, BlockId, MirFunction, MirFunctionBody, MirFunctionKind, OptLevel, Place,
        RuntimeInterface, RuntimeTy, Rvalue, StatementKind, Terminator,
        memory::{ClobberModel, IndexTraps},
        passes::{
            cleanup::{
                eliminate_dead_blocks, eliminate_dead_locals, merge_passthrough_blocks,
                propagate_copies, release_body_cells, reorder_blocks_rpo,
            },
            effects,
            keep_alive::simplify_keep_alives,
            redundancy, values,
        },
    },
};
use baml_type::RuntimeFunctionParamTy;
use rayon::prelude::*;

use crate::{
    escape::EscapeFacts,
    types::{LinkedMirProgram, PackageIdx, PackageKind},
};

/// Safety cap on fixpoint iterations per function body so optimization always
/// terminates cleanly even on adversarial inputs.
const MAX_FIXPOINT_ITERS: usize = 32;

/// Optimize `program` in place according to `opt`.
///
/// - `OptLevel::Zero`: no-op.
/// - `OptLevel::One`: parallel open-world devirtualization + per-function O1
///   cleanup fixpoint + operand-prefix materialization + RPO reordering.
/// - `OptLevel::Two`: parallel open-world devirtualization + cross-package
///   parallel inlining + second devirtualization pass + per-function O2
///   fixpoint (constant folding, scalar replacement, effects/dead stores,
///   copy propagation, cell release, dead locals) + redundancy/loop passes
///   (CSE, negated branches, return threading, loop invariant hoisting,
///   loop rotation) + type-change settling + operand-prefix materialization
///   + RPO reordering.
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

    // Precompute read-only program metadata and `ImplIndex` once before
    // split-borrowing `program.funcs` mutably across devirt, inlining, and
    // parallel O1/O2 passes.
    let func_layouts = program
        .funcs
        .iter()
        .map(|(_, lf)| lf.body.layout.clone())
        .collect();
    let mut escape =
        (opt >= OptLevel::Two).then(|| crate::escape::ProgramEscape::without_summaries(program));
    let well_known = if opt >= OptLevel::Two {
        scalar_replace::WellKnownTypes::extract(program)
    } else {
        scalar_replace::WellKnownTypes::default()
    };

    let LinkedMirProgram {
        packages,
        type_defs,
        globals,
        funcs,
        impl_rules,
        has_stub_packages,
        ..
    } = program;
    let impl_index =
        devirtualize::ImplIndex::new(impl_rules, type_defs, func_layouts, *has_stub_packages);

    devirtualize::devirtualize_funcs(&impl_index, funcs, active_funcs);

    let o2 = (opt >= OptLevel::Two).then(|| {
        let inlined = inline::inline_funcs(packages, &impl_index, funcs, hotswap, active_funcs);
        // Second devirtualization pass only revisits functions where inlining
        // actually spliced a callee body and could have exposed concrete receivers.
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
            types: scalar_replace::LinkedTypeEnv {
                type_defs,
                globals,
                impl_index: &impl_index,
                well_known,
            },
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

/// Release MIR bytecode bodies (`blocks`, `locals`, `captures`, `inline_scopes`,
/// and `lambdas`) of every non-init bytecode function whose index `fi` has
/// `active_funcs[fi] == false`, keeping `FuncId` indices, signatures, and call
/// layouts intact. Returns the number of function bodies pruned.
pub fn prune_inactive_function_bodies(
    program: &mut LinkedMirProgram,
    active_funcs: &[bool],
) -> usize {
    let mut pruned = 0usize;
    for (fi, (_, lf)) in program.funcs.iter_mut().enumerate() {
        if fi < active_funcs.len()
            && !active_funcs[fi]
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

/// Whether a value of linked `RuntimeTy` may be (or transitively hold) an
/// instance of a class with a `baml.Cleanup` finalizer.
fn linked_ty_may_contain_cleanup(
    type_defs: &[(PackageIdx, LocalTypeDef)],
    ty: &baml_bcu::mir::RuntimeTy,
    type_vars_clean: bool,
    visited: &mut rustc_hash::FxHashSet<usize>,
) -> bool {
    use baml_bcu::mir::RuntimeTy;
    match ty {
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Uint8Array
        | RuntimeTy::Literal(..)
        | RuntimeTy::Enum(_)
        | RuntimeTy::EnumVariant(..)
        | RuntimeTy::Type
        | RuntimeTy::Resource
        | RuntimeTy::PromptAst
        | RuntimeTy::Never => false,
        RuntimeTy::Function { .. } => true,
        RuntimeTy::Future(val, err) => {
            linked_ty_may_contain_cleanup(type_defs, val, type_vars_clean, visited)
                || linked_ty_may_contain_cleanup(type_defs, err, type_vars_clean, visited)
        }
        RuntimeTy::Class(id, args) => {
            if args
                .iter()
                .any(|a| linked_ty_may_contain_cleanup(type_defs, a, type_vars_clean, visited))
            {
                return true;
            }
            let Some((_, td)) = type_defs.get(id.as_usize()) else {
                return true;
            };
            let LocalTypeDecl::Class(cls) = &td.decl else {
                return true;
            };
            if args.len() < cls.generic_param_count as usize {
                return true;
            }
            if !visited.insert(id.as_usize()) {
                return false;
            }
            if cls.cleanup.is_some() {
                return true;
            }
            // All type arguments in `args` were checked above and cannot hold
            // `baml.Cleanup`, so any `TypeVar` in `cls.fields` referring to
            // this class's own type parameters is cleanup-free.
            cls.fields
                .iter()
                .any(|f| linked_ty_may_contain_cleanup(type_defs, &f.ty, true, visited))
        }
        RuntimeTy::List(elem) => {
            linked_ty_may_contain_cleanup(type_defs, elem, type_vars_clean, visited)
        }
        RuntimeTy::Map { key, value } => {
            linked_ty_may_contain_cleanup(type_defs, key, type_vars_clean, visited)
                || linked_ty_may_contain_cleanup(type_defs, value, type_vars_clean, visited)
        }
        RuntimeTy::Tuple(elems) | RuntimeTy::Union(elems) => elems
            .iter()
            .any(|e| linked_ty_may_contain_cleanup(type_defs, e, type_vars_clean, visited)),
        RuntimeTy::TypeVar(_) => !type_vars_clean,
        RuntimeTy::Interface(..)
        | RuntimeTy::TypeAlias(_)
        | RuntimeTy::AssociatedTypeProjection { .. }
        | RuntimeTy::Unknown => true,
    }
}

/// Reconcile pre-link conservative `AggregateKind::Class::finalizable` flags
/// and `IntrinsicOp::KeepAlive` barriers against the authoritative linked
/// `LocalClassDecl::cleanup` table so dead non-finalizable allocations and
/// unneeded keep-alives can be discarded accurately.
fn refine_finalizable_flags(type_defs: &[(PackageIdx, LocalTypeDef)], body: &mut MirFunctionBody) {
    let any_cleanup = type_defs
        .iter()
        .any(|(_, td)| matches!(&td.decl, LocalTypeDecl::Class(cls) if cls.cleanup.is_some()));

    for block in &mut body.blocks {
        for stmt in &mut block.statements {
            match &mut stmt.kind {
                StatementKind::Assign {
                    value:
                        Rvalue::Aggregate {
                            kind:
                                AggregateKind::Class {
                                    class, finalizable, ..
                                },
                            ..
                        },
                    ..
                } if *finalizable => {
                    if let Some((_, td)) = type_defs.get(class.as_usize())
                        && let LocalTypeDecl::Class(cls) = &td.decl
                        && cls.cleanup.is_none()
                    {
                        *finalizable = false;
                    }
                }
                StatementKind::Intrinsic {
                    op: baml_bcu::mir::IntrinsicOp::KeepAlive,
                    args,
                } => {
                    let drop_keep_alive = if !any_cleanup {
                        true
                    } else if let [
                        baml_bcu::mir::Operand::Copy(place) | baml_bcu::mir::Operand::Move(place),
                    ] = args.as_slice()
                    {
                        let local = match place {
                            Place::Local(l) => Some(*l),
                            Place::Deref(cell) => cell.local(),
                            _ => None,
                        };
                        if let Some(local) = local {
                            let mut visited = rustc_hash::FxHashSet::default();
                            !linked_ty_may_contain_cleanup(
                                type_defs,
                                &body.locals[local.0].ty,
                                false,
                                &mut visited,
                            )
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if drop_keep_alive {
                        stmt.kind = StatementKind::Nop;
                    }
                }
                _ => {}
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

/// The whole-program facts the O2-only passes read.
struct O2Env<'a> {
    types: scalar_replace::LinkedTypeEnv<'a>,
    escape: &'a crate::escape::ProgramEscape,
    type_defs: &'a [(PackageIdx, LocalTypeDef)],
}

/// Optimize `func` and its lambdas at O1, or at O2 when `o2` is given.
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
        effects::remove_trivial_drops(body, clobber_model(body));
        values::eliminate_dead_stores(body, arity, opt, clobber_model(body));
        propagate_copies(body, arity);
        simplify_keep_alives(body, arity);
        refine_finalizable_flags(type_defs, body);
        cleanup::strip_nops(body);
        if let Some(o2) = o2 {
            changed |= scalar_replace::settle_type_changes(&o2.types, body);
        }
        release_body_cells(body);
        eliminate_dead_locals(body, arity, clobber_model(body));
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
                eliminate_dead_locals(body, arity, clobber_model(body));
            },
            &mut |body, place| {
                facts
                    .get_or_insert_with(|| o2.escape.facts(o2.type_defs, body, arity))
                    .object_is_thread_local(place)
            },
        );
        scalar_replace::settle_type_changes(&o2.types, body);
    }
    values::materialize_operand_prefixes(body);
    eliminate_dead_blocks(body);
    reorder_blocks_rpo(body);
}

// ============================================================================
// Shared pure MIR walkers & rewriters
// ============================================================================

/// The clobber model of `body`: a read through an index projection in any
/// operand can trap.
pub(crate) fn clobber_model(body: &MirFunctionBody) -> ClobberModel {
    ClobberModel::for_body(body).with_index_traps(IndexTraps::AnyOperand)
}

/// Return the explicit unwind target block of `term`, if any.
pub(crate) const fn terminator_unwind(term: &Terminator) -> Option<BlockId> {
    match term {
        Terminator::Call { unwind, .. }
        | Terminator::CallValue { unwind, .. }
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
    }
}

// ============================================================================
// Operand substitution helpers (used by copy propagation and constant folding)
// ============================================================================

/// Normalize a union of `RuntimeTy` members: flatten nested unions, drop
/// `Never`, collapse to `Unknown` if any member is `Unknown`, sort canonically,
/// and deduplicate.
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
    flat.sort_by(cmp_runtime_ty);
    flat.dedup();
    match flat.len() {
        0 => RuntimeTy::Never,
        1 => flat.into_iter().next().expect("single member"),
        _ => RuntimeTy::Union(flat.into_boxed_slice()),
    }
}

/// Recursively canonicalize every union inside `ty`.
pub(crate) fn canonicalize_runtime_ty(ty: RuntimeTy) -> RuntimeTy {
    match ty {
        RuntimeTy::List(inner) => RuntimeTy::List(Box::new(canonicalize_runtime_ty(*inner))),
        RuntimeTy::Map { key, value } => RuntimeTy::Map {
            key: Box::new(canonicalize_runtime_ty(*key)),
            value: Box::new(canonicalize_runtime_ty(*value)),
        },
        RuntimeTy::Union(members) => {
            normalize_runtime_union(members.into_iter().map(canonicalize_runtime_ty).collect())
        }
        RuntimeTy::Tuple(members) => {
            RuntimeTy::Tuple(members.into_iter().map(canonicalize_runtime_ty).collect())
        }
        RuntimeTy::Class(id, args) => {
            RuntimeTy::Class(id, args.into_iter().map(canonicalize_runtime_ty).collect())
        }
        RuntimeTy::Interface(id, args, assoc) => RuntimeTy::Interface(
            id,
            args.into_iter().map(canonicalize_runtime_ty).collect(),
            assoc
                .into_iter()
                .map(|(n, t)| (n, canonicalize_runtime_ty(t)))
                .collect(),
        ),
        RuntimeTy::Function {
            params,
            ret,
            throws,
        } => RuntimeTy::Function {
            params: params
                .into_iter()
                .map(|p| RuntimeFunctionParamTy {
                    name: p.name,
                    ty: canonicalize_runtime_ty(p.ty),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(canonicalize_runtime_ty(*ret)),
            throws: Box::new(canonicalize_runtime_ty(*throws)),
        },
        RuntimeTy::Future(val, err) => RuntimeTy::Future(
            Box::new(canonicalize_runtime_ty(*val)),
            Box::new(canonicalize_runtime_ty(*err)),
        ),
        RuntimeTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => RuntimeTy::AssociatedTypeProjection {
            base: Box::new(canonicalize_runtime_ty(*base)),
            interface: Box::new(RuntimeInterface::new(
                interface.name,
                interface
                    .generics
                    .into_iter()
                    .map(canonicalize_runtime_ty)
                    .collect(),
                interface
                    .associated_types
                    .into_iter()
                    .map(|(n, t)| (n, canonicalize_runtime_ty(t)))
                    .collect(),
            )),
            member,
        },
        other => other,
    }
}

fn runtime_ty_discriminant(t: &RuntimeTy) -> u8 {
    match t {
        RuntimeTy::Int => 0,
        RuntimeTy::Bigint => 1,
        RuntimeTy::Float => 2,
        RuntimeTy::String => 3,
        RuntimeTy::Bool => 4,
        RuntimeTy::Null => 5,
        RuntimeTy::Uint8Array => 6,
        RuntimeTy::Literal(..) => 7,
        RuntimeTy::List(_) => 8,
        RuntimeTy::Map { .. } => 9,
        RuntimeTy::Union(_) => 10,
        RuntimeTy::Tuple(_) => 11,
        RuntimeTy::Class(..) => 12,
        RuntimeTy::Interface(..) => 13,
        RuntimeTy::Enum(_) => 14,
        RuntimeTy::EnumVariant(..) => 15,
        RuntimeTy::Function { .. } => 16,
        RuntimeTy::Future(..) => 17,
        RuntimeTy::Type => 19,
        RuntimeTy::Resource => 20,
        RuntimeTy::PromptAst => 21,
        RuntimeTy::TypeAlias(_) => 22,
        RuntimeTy::TypeVar(_) => 23,
        RuntimeTy::AssociatedTypeProjection { .. } => 24,
        RuntimeTy::Unknown => 25,
        RuntimeTy::Never => 26,
    }
}

fn cmp_runtime_ty_slice(a: &[RuntimeTy], b: &[RuntimeTy]) -> Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        let ord = cmp_runtime_ty(x, y);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn cmp_runtime_assoc_slice(a: &[(Name, RuntimeTy)], b: &[(Name, RuntimeTy)]) -> Ordering {
    for ((na, ta), (nb, tb)) in a.iter().zip(b.iter()) {
        let ord = na.cmp(nb).then_with(|| cmp_runtime_ty(ta, tb));
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn cmp_runtime_interface(a: &RuntimeInterface, b: &RuntimeInterface) -> Ordering {
    a.name
        .cmp(&b.name)
        .then_with(|| cmp_runtime_ty_slice(&a.generics, &b.generics))
        .then_with(|| cmp_runtime_assoc_slice(&a.associated_types, &b.associated_types))
}

/// Deterministic structural total ordering over [`RuntimeTy`] in global
/// `TypeDefId` space.
pub(crate) fn cmp_runtime_ty(a: &RuntimeTy, b: &RuntimeTy) -> Ordering {
    let ord = runtime_ty_discriminant(a).cmp(&runtime_ty_discriminant(b));
    if ord != Ordering::Equal {
        return ord;
    }
    match (a, b) {
        (RuntimeTy::Literal(la, fa), RuntimeTy::Literal(lb, fb)) => la.cmp(lb).then(fa.cmp(fb)),
        (RuntimeTy::List(xa), RuntimeTy::List(xb)) => cmp_runtime_ty(xa, xb),
        (RuntimeTy::Map { key: ka, value: va }, RuntimeTy::Map { key: kb, value: vb }) => {
            cmp_runtime_ty(ka, kb).then_with(|| cmp_runtime_ty(va, vb))
        }
        (RuntimeTy::Union(xa), RuntimeTy::Union(xb))
        | (RuntimeTy::Tuple(xa), RuntimeTy::Tuple(xb)) => cmp_runtime_ty_slice(xa, xb),
        (RuntimeTy::Class(na, xa), RuntimeTy::Class(nb, xb)) => {
            na.cmp(nb).then_with(|| cmp_runtime_ty_slice(xa, xb))
        }
        (RuntimeTy::Interface(na, xa, aa), RuntimeTy::Interface(nb, xb, ab)) => na
            .cmp(nb)
            .then_with(|| cmp_runtime_ty_slice(xa, xb))
            .then_with(|| cmp_runtime_assoc_slice(aa, ab)),
        (RuntimeTy::Enum(na), RuntimeTy::Enum(nb))
        | (RuntimeTy::TypeAlias(na), RuntimeTy::TypeAlias(nb)) => na.cmp(nb),
        (RuntimeTy::EnumVariant(na, va), RuntimeTy::EnumVariant(nb, vb)) => {
            na.cmp(nb).then_with(|| va.cmp(vb))
        }
        (
            RuntimeTy::Function {
                params: pa,
                ret: ra,
                throws: ta,
            },
            RuntimeTy::Function {
                params: pb,
                ret: rb,
                throws: tb,
            },
        ) => {
            for (x, y) in pa.iter().zip(pb.iter()) {
                let ord = x
                    .name
                    .cmp(&y.name)
                    .then_with(|| x.mode.cmp(&y.mode))
                    .then_with(|| cmp_runtime_ty(&x.ty, &y.ty));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            pa.len()
                .cmp(&pb.len())
                .then_with(|| cmp_runtime_ty(ra, rb))
                .then_with(|| cmp_runtime_ty(ta, tb))
        }
        (RuntimeTy::Future(va, ea), RuntimeTy::Future(vb, eb)) => {
            cmp_runtime_ty(va, vb).then_with(|| cmp_runtime_ty(ea, eb))
        }
        (RuntimeTy::TypeVar(pa), RuntimeTy::TypeVar(pb)) => pa
            .index()
            .cmp(&pb.index())
            .then_with(|| pa.name().cmp(pb.name())),
        (
            RuntimeTy::AssociatedTypeProjection {
                base: ba,
                interface: ia,
                member: ma,
            },
            RuntimeTy::AssociatedTypeProjection {
                base: bb,
                interface: ib,
                member: mb,
            },
        ) => cmp_runtime_ty(ba, bb)
            .then_with(|| cmp_runtime_interface(ia, ib))
            .then_with(|| ma.cmp(mb)),
        _ => Ordering::Equal,
    }
}
