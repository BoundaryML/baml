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
//!      invariant hoisting via [`escape_local`], loop rotation).
//!    - Infallible operand-prefix materialization and RPO block reordering.

pub(crate) mod cleanup;
pub(crate) mod devirtualize;
pub(crate) mod effects;
pub(crate) mod escape_local;
pub(crate) mod inline;
pub(crate) mod loops;
pub(crate) mod redundancy;
pub(crate) mod scalar_replace;
pub(crate) mod values;

use std::{cmp::Ordering, convert::Infallible, ops::ControlFlow};

use baml_base::Name;
use baml_bcu::{
    FuncKey, LocalTypeDecl, LocalTypeDef,
    mir::{
        AggregateKind, BlockId, BlockUse, Local, LocalUse, MirFunction, MirFunctionBody,
        MirFunctionKind, MirVisitor, MirVisitorMut, Operand, OptLevel, Place, PlaceUse,
        RuntimeInterface, RuntimeTy, Rvalue, Statement, StatementKind, Terminator, TyTemplate,
    },
};
use baml_type::RuntimeFunctionParamTy;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::types::{LinkedMirProgram, PackageIdx};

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
    if opt == OptLevel::Zero {
        return;
    }

    // Precompute read-only program metadata and `ImplIndex` once before
    // split-borrowing `program.funcs` mutably across devirt, inlining, and
    // parallel O1/O2 passes.
    let func_metas: Vec<devirtualize::FuncCallMeta> = program
        .funcs
        .iter()
        .map(|(_, lf)| devirtualize::FuncCallMeta {
            layout: lf.body.layout.clone(),
        })
        .collect();
    let escape_meta =
        (opt >= OptLevel::Two).then(|| escape_local::EscapeProgramMeta::extract(program));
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
        ..
    } = program;
    let impl_index = devirtualize::ImplIndex::new(impl_rules, type_defs, func_metas);

    devirtualize::devirtualize_funcs(&impl_index, funcs, None);

    if opt == OptLevel::One {
        funcs.par_iter_mut().for_each(|(_, lf)| {
            if !matches!(lf.key, FuncKey::PackageInit) {
                optimize_function_o1(type_defs, &mut lf.body);
            }
        });
    } else {
        let inlined = inline::inline_funcs(packages, &impl_index, funcs, hotswap);
        // Second devirtualization pass only revisits functions where inlining
        // actually spliced a callee body and could have exposed concrete receivers.
        if inlined.iter().any(|&changed| changed) {
            devirtualize::devirtualize_funcs(&impl_index, funcs, Some(&inlined));
        }

        let type_env = scalar_replace::LinkedTypeEnv {
            type_defs,
            globals,
            impl_index: &impl_index,
            well_known,
        };
        let escape_meta = escape_meta.expect("computed for O2+");
        let escape_env = escape_meta.env(type_defs);

        funcs.par_iter_mut().for_each(|(_, lf)| {
            if !matches!(lf.key, FuncKey::PackageInit) {
                optimize_function_o2(&type_env, &escape_env, &mut lf.body);
            }
        });
    }

    if cfg!(debug_assertions)
        && let Err(err) = program.validate()
    {
        panic!("LinkedMirProgram invariant violated after optimize({opt:?}): {err}");
    }
}

/// Reconcile pre-link conservative `AggregateKind::Class::finalizable` flags
/// against the authoritative linked `LocalClassDecl::cleanup` table so dead
/// non-finalizable cross-package allocations can be discarded accurately.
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
                && cls.cleanup.is_none()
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

fn optimize_function_o1(type_defs: &[(PackageIdx, LocalTypeDef)], func: &mut MirFunction) {
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        refine_finalizable_flags(type_defs, body);
        optimize_body_o1(body, func.arity);
    }
    for lambda in &mut func.lambdas {
        optimize_function_o1(type_defs, lambda);
    }
}

fn optimize_body_o1(body: &mut MirFunctionBody, arity: usize) {
    if body.blocks.is_empty() {
        return;
    }

    for _ in 0..MAX_FIXPOINT_ITERS {
        let before = body_size(body);
        cleanup::strip_nops(body);
        cleanup::eliminate_dead_blocks(body);
        cleanup::merge_passthrough_blocks(body);
        cleanup::merge_linear_blocks(body);
        effects::remove_trivial_drops(body);
        values::eliminate_dead_stores(body, arity, OptLevel::One);
        cleanup::propagate_copies(body, arity);
        cleanup::release_body_cells(body);
        cleanup::eliminate_dead_locals(body, arity);
        cleanup::merge_passthrough_blocks(body);
        if body_size(body) == before {
            break;
        }
    }

    values::materialize_operand_prefixes(body);
    cleanup::eliminate_dead_blocks(body);
    cleanup::reorder_blocks_rpo(body);
}

fn optimize_function_o2(
    type_env: &scalar_replace::LinkedTypeEnv<'_>,
    escape_env: &escape_local::EscapeLocalEnv<'_>,
    func: &mut MirFunction,
) {
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        refine_finalizable_flags(type_env.type_defs, body);
        optimize_body_o2(type_env, escape_env, body, func.arity);
    }
    for lambda in &mut func.lambdas {
        optimize_function_o2(type_env, escape_env, lambda);
    }
}

fn optimize_body_o2(
    type_env: &scalar_replace::LinkedTypeEnv<'_>,
    escape_env: &escape_local::EscapeLocalEnv<'_>,
    body: &mut MirFunctionBody,
    arity: usize,
) {
    if body.blocks.is_empty() {
        return;
    }

    for _ in 0..MAX_FIXPOINT_ITERS {
        let before = body_size(body);
        cleanup::strip_nops(body);
        cleanup::eliminate_dead_blocks(body);
        cleanup::merge_passthrough_blocks(body);
        cleanup::merge_linear_blocks(body);
        let folded = values::fold_constants(body, arity);
        cleanup::eliminate_dead_blocks(body);
        let replaced = scalar_replace::run(type_env, body, arity);
        effects::remove_trivial_drops(body);
        values::eliminate_dead_stores(body, arity, OptLevel::Two);
        cleanup::propagate_copies(body, arity);
        let settled = scalar_replace::settle_type_changes(type_env, body);
        cleanup::release_body_cells(body);
        cleanup::eliminate_dead_locals(body, arity);
        cleanup::merge_passthrough_blocks(body);
        if !folded && !replaced && !settled && body_size(body) == before {
            break;
        }
    }

    redundancy::optimize(body, arity, escape_env);
    scalar_replace::settle_type_changes(type_env, body);
    values::materialize_operand_prefixes(body);
    cleanup::eliminate_dead_blocks(body);
    cleanup::reorder_blocks_rpo(body);
}

// ============================================================================
// Shared pure MIR walkers & rewriters
// ============================================================================

/// Each block's deduplicated predecessors. A block's `unwind` handler is a
/// successor of it.
pub(crate) fn predecessors(body: &MirFunctionBody) -> Vec<Vec<BlockId>> {
    let mut preds: Vec<Vec<BlockId>> = vec![Vec::new(); body.blocks.len()];
    for block in &body.blocks {
        let succs = block
            .terminator
            .iter()
            .flat_map(Terminator::successors)
            .chain(block.unwind);
        for succ in succs {
            if !preds[succ.0].contains(&block.id) {
                preds[succ.0].push(block.id);
            }
        }
    }
    preds
}

/// Whether `kind` writes `local` or a projection rooted in `local`.
pub(crate) fn defines(kind: &StatementKind, local: Local) -> bool {
    match kind {
        StatementKind::Assign { destination, .. } => destination.base_local() == Some(local),
        StatementKind::FreshCell { local: cell, .. } => *cell == local,
        StatementKind::Drop(_)
        | StatementKind::Intrinsic { .. }
        | StatementKind::VirtualFieldStore { .. }
        | StatementKind::StoreGlobal { .. }
        | StatementKind::Nop => false,
    }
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

/// Whether `terminator` writes `local` or a projection rooted in `local`.
pub(crate) fn terminator_defines(terminator: &Terminator, local: Local) -> bool {
    match terminator {
        Terminator::NarrowBind { destination, .. } => *destination == local,
        Terminator::Call { destination, .. }
        | Terminator::CallValue { destination, .. }
        | Terminator::VirtualCall { destination, .. }
        | Terminator::Await { destination, .. }
        | Terminator::HeapCall { destination, .. }
        | Terminator::Spawn {
            future: destination,
            ..
        } => destination.base_local() == Some(local),
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => false,
    }
}

/// Count definition sites for each local across all blocks: assignments
/// (by `base_local`), `FreshCell`, terminator destinations (by `base_local`),
/// and handler landing slots.
pub(crate) fn count_local_defs(body: &MirFunctionBody) -> Vec<usize> {
    let mut defs = vec![0usize; body.locals.len()];
    for (_, landing) in body.handlers() {
        defs[landing.error_local.0] += 1;
        defs[landing.context_local.0] += 1;
    }
    for block in &body.blocks {
        for stmt in &block.statements {
            match &stmt.kind {
                StatementKind::Assign { destination, .. } => {
                    if let Some(local) = destination.base_local() {
                        defs[local.0] += 1;
                    }
                }
                StatementKind::FreshCell { local, .. } => defs[local.0] += 1,
                StatementKind::Drop(_)
                | StatementKind::Intrinsic { .. }
                | StatementKind::VirtualFieldStore { .. }
                | StatementKind::StoreGlobal { .. }
                | StatementKind::Nop => {}
            }
        }
        if let Some(dest) = match &block.terminator {
            Some(Terminator::NarrowBind { destination, .. }) => Some(*destination),
            Some(
                Terminator::Call { destination, .. }
                | Terminator::CallValue { destination, .. }
                | Terminator::VirtualCall { destination, .. }
                | Terminator::Await { destination, .. }
                | Terminator::HeapCall { destination, .. },
            ) => destination.base_local(),
            Some(Terminator::Spawn { future, .. }) => future.base_local(),
            _ => None,
        } {
            defs[dest.0] += 1;
        }
    }
    defs
}

/// Reports every local a statement or terminator reads: every [`LocalUse`]
/// except a bare-local write, a `NarrowBind` binding, and handler landing
/// slots (which [`count_local_uses`] counts separately).
struct ReadLocals<F>(F);

impl<F: FnMut(Local)> MirVisitor<'_> for ReadLocals<F> {
    fn visit_local(&mut self, local: &Local, use_: LocalUse) -> ControlFlow<Infallible> {
        if !matches!(
            use_,
            LocalUse::Whole(PlaceUse::Write) | LocalUse::Bind | LocalUse::Landing
        ) {
            (self.0)(*local);
        }
        ControlFlow::Continue(())
    }
}

/// Visit every read local in a single statement without allocating.
pub(crate) fn for_each_read_local_in_statement(stmt: &Statement, f: &mut impl FnMut(Local)) {
    let ControlFlow::Continue(()) = ReadLocals(f).visit_statement_kind(&stmt.kind);
}

/// Visit every read local in a single terminator without allocating.
pub(crate) fn for_each_read_local_in_terminator(term: &Terminator, f: &mut impl FnMut(Local)) {
    let ControlFlow::Continue(()) = ReadLocals(f).visit_terminator(term);
}

/// Count local read uses in a single statement.
pub(crate) fn count_in_statement(stmt: &Statement, uses: &mut [usize]) {
    for_each_read_local_in_statement(stmt, &mut |local| uses[local.0] += 1);
}

/// Count local read uses in a single terminator.
pub(crate) fn count_in_terminator(term: &Terminator, uses: &mut [usize]) {
    for_each_read_local_in_terminator(term, &mut |local| uses[local.0] += 1);
}

/// Count reads of every local across `body` (a bare `Place::Local` write is not
/// counted, while reads in projections, derefs, operands, `Drop`, `FreshCell`,
/// and handler landing slots are).
pub(crate) fn count_local_uses(body: &MirFunctionBody) -> Vec<usize> {
    let mut uses = vec![0usize; body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.statements {
            count_in_statement(stmt, &mut uses);
        }
        if let Some(term) = &block.terminator {
            count_in_terminator(term, &mut uses);
        }
    }
    for (_, landing) in body.handlers() {
        uses[landing.error_local.0] += 1;
        uses[landing.context_local.0] += 1;
    }
    uses
}

// ============================================================================
// Operand substitution helpers (used by copy propagation and constant folding)
// ============================================================================

fn apply_subst_to_operand(op: &mut Operand, subst: &FxHashMap<Local, Operand>) -> bool {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            if let Some(new_op) = subst.get(l).cloned() {
                *op = new_op;
                true
            } else {
                false
            }
        }
        Operand::Copy(p) | Operand::Move(p) => apply_subst_to_place_locals(p, subst),
        Operand::Constant(_) => false,
    }
}

fn apply_subst_to_place_locals(p: &mut Place, subst: &FxHashMap<Local, Operand>) -> bool {
    match p {
        Place::Local(l) => {
            if let Some(Operand::Copy(Place::Local(new_l)) | Operand::Move(Place::Local(new_l))) =
                subst.get(l)
                && *l != *new_l
            {
                *l = *new_l;
                true
            } else {
                false
            }
        }
        Place::Capture(_) => false,
        Place::Deref(cell) => {
            if let Some(local) = cell.local() {
                debug_assert!(!subst.contains_key(&local), "substituting captured {local}");
            }
            false
        }
        Place::Field { base, .. } => apply_subst_to_place_locals(base, subst),
        Place::Index { base, index, .. } => {
            let mut changed = false;
            if let Some(Operand::Copy(Place::Local(new_l)) | Operand::Move(Place::Local(new_l))) =
                subst.get(index).cloned()
                && *index != new_l
            {
                *index = new_l;
                changed = true;
            }
            changed |= apply_subst_to_place_locals(base, subst);
            changed
        }
    }
}

/// Substitutes read operands and the locals of read places; destinations and
/// dropped places are left alone.
struct ApplySubst<'a> {
    subst: &'a FxHashMap<Local, Operand>,
    changed: bool,
}

impl MirVisitorMut for ApplySubst<'_> {
    fn visit_operand(&mut self, operand: &mut Operand) {
        self.changed |= apply_subst_to_operand(operand, self.subst);
    }

    fn visit_place(&mut self, place: &mut Place, use_: PlaceUse) {
        if matches!(use_, PlaceUse::Read) {
            self.changed |= apply_subst_to_place_locals(place, self.subst);
        }
    }
}

pub(crate) fn apply_subst_to_statement(
    stmt: &mut Statement,
    subst: &FxHashMap<Local, Operand>,
) -> bool {
    let mut visitor = ApplySubst {
        subst,
        changed: false,
    };
    visitor.visit_statement_kind(&mut stmt.kind);
    visitor.changed
}

pub(crate) fn apply_subst_to_terminator(
    term: &mut Terminator,
    subst: &FxHashMap<Local, Operand>,
) -> bool {
    let mut visitor = ApplySubst {
        subst,
        changed: false,
    };
    visitor.visit_terminator(term);
    visitor.changed
}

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

/// Reports every whole place (not the places nested in it).
struct Places<F>(F);

impl<F: FnMut(&mut Place)> MirVisitorMut for Places<F> {
    fn visit_place(&mut self, place: &mut Place, _use: PlaceUse) {
        (self.0)(place);
    }
}

/// Visit every [`Place`] appearing in `stmt` mutably.
pub(crate) fn for_each_place_in_statement(stmt: &mut Statement, f: &mut impl FnMut(&mut Place)) {
    Places(f).visit_statement_kind(&mut stmt.kind);
}

/// Visit every [`Place`] appearing in `term` mutably.
pub(crate) fn for_each_place_in_terminator(term: &mut Terminator, f: &mut impl FnMut(&mut Place)) {
    Places(f).visit_terminator(term);
}

/// Renames locals through a dense `old -> Some(new)` map.
struct RewriteLocals<'a>(&'a [Option<Local>]);

impl MirVisitorMut for RewriteLocals<'_> {
    fn visit_local(&mut self, local: &mut Local, _use: LocalUse) {
        if let Some(new_local) = self.0[local.0] {
            *local = new_local;
        }
    }
}

/// Rewrite all [`Local`] references in `stmt` using `map`.
pub(crate) fn rewrite_locals_in_statement(stmt: &mut Statement, map: &[Option<Local>]) {
    RewriteLocals(map).visit_statement_kind(&mut stmt.kind);
}

/// Rewrite all [`Local`] references in `term` using `map`.
pub(crate) fn rewrite_locals_in_terminator(term: &mut Terminator, map: &[Option<Local>]) {
    RewriteLocals(map).visit_terminator(term);
}

/// Reports every block a terminator can transfer to (successors and unwind).
struct BlockRefs<F>(F);

impl<F: FnMut(&mut BlockId)> MirVisitorMut for BlockRefs<F> {
    fn visit_block_ref(&mut self, block: &mut BlockId, _use: BlockUse) {
        (self.0)(block);
    }
}

/// Rewrite all [`BlockId`] references in `term` using a dense slice map.
pub(crate) fn rewrite_block_ids_in_terminator(term: &mut Terminator, map: &[Option<BlockId>]) {
    BlockRefs(|id: &mut BlockId| {
        *id = map[id.0].expect("successor block must be mapped");
    })
    .visit_terminator(term);
}

/// Rewrite [`BlockId`] references in `term` using a sparse redirect map.
pub(crate) fn rewrite_block_ids_in_terminator_with_map(
    term: &mut Terminator,
    map: &FxHashMap<BlockId, BlockId>,
) {
    BlockRefs(|id: &mut BlockId| {
        if let Some(&new_id) = map.get(id) {
            *id = new_id;
        }
    })
    .visit_terminator(term);
}

/// Walk every frame type-arg slot referenced by `kind`.
pub(crate) fn walk_statement_type_slots(kind: &StatementKind, f: &mut impl FnMut(u32)) {
    for_each_statement_template(kind, &mut |template| template.for_each_type_arg_ref(f));
}

/// Walk every frame type-arg slot referenced by `term`.
pub(crate) fn walk_terminator_type_slots(term: &Terminator, f: &mut impl FnMut(u32)) {
    for_each_terminator_template(term, &mut |template| template.for_each_type_arg_ref(f));
}

/// Reports every outermost [`TyTemplate`] (not the templates nested in it).
struct Templates<F>(F);

impl<'m, F: FnMut(&'m TyTemplate)> MirVisitor<'m> for Templates<F> {
    fn visit_template(&mut self, template: &'m TyTemplate) -> ControlFlow<Infallible> {
        (self.0)(template);
        ControlFlow::Continue(())
    }
}

/// The mutable counterpart of [`Templates`].
struct TemplatesMut<F>(F);

impl<F: FnMut(&mut TyTemplate)> MirVisitorMut for TemplatesMut<F> {
    fn visit_template(&mut self, template: &mut TyTemplate) {
        (self.0)(template);
    }
}

/// Immutably visit every [`TyTemplate`] inside `kind` (zero cloning).
pub(crate) fn for_each_statement_template(kind: &StatementKind, f: &mut impl FnMut(&TyTemplate)) {
    let ControlFlow::Continue(()) = Templates(f).visit_statement_kind(kind);
}

/// Immutably visit every [`TyTemplate`] inside `term` (zero cloning).
pub(crate) fn for_each_terminator_template(term: &Terminator, f: &mut impl FnMut(&TyTemplate)) {
    let ControlFlow::Continue(()) = Templates(f).visit_terminator(term);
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

/// Mutably visit every [`TyTemplate`] inside `kind`.
pub(crate) fn for_each_statement_template_mut(
    kind: &mut StatementKind,
    f: &mut impl FnMut(&mut TyTemplate),
) {
    TemplatesMut(f).visit_statement_kind(kind);
}

/// Mutably visit every [`TyTemplate`] inside `term`.
pub(crate) fn for_each_terminator_template_mut(
    term: &mut Terminator,
    f: &mut impl FnMut(&mut TyTemplate),
) {
    TemplatesMut(f).visit_terminator(term);
}
