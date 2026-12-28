//! Escape analysis over a linked program: how far every object a function
//! body names can travel.
//!
//! Each object gets an [`EscapeState`]:
//!
//! - [`EscapeState::Frame`]: allocated by this invocation, and dead when it
//!   returns. Its memory can be released once no live local leads to it
//!   ([`EscapeFacts::releases`]).
//! - [`EscapeState::Thread`]: allocated by this invocation and may outlive it,
//!   but no other thread can reach it. Its accesses need no synchronization.
//! - [`EscapeState::Global`]: anything else.
//!
//! The model is unification-based points-to (Steensgaard): one abstract node
//! per local, merged by every copy, with one `contents` node standing for
//! every field and element of the objects a node holds. Field- and
//! flow-insensitive: one pass over a body builds its graph. Calls to source
//! functions are seen through with a [`FnEscapeSummary`] per function,
//! computed bottom-up over the call graph's strongly connected components
//! (the parameter tags of Go's escape analysis, the `ArgEscape` of Choi et
//! al.). Everything the analysis cannot name is [`EscapeState::Global`], so a
//! missed case costs performance, never correctness.

use std::{convert::Infallible, ops::ControlFlow};

use baml_base::LangPackage;
use baml_bcu::{
    FuncId, FuncKey, LocalFunc, LocalTypeDecl, LocalTypeDef, TypeDefId,
    mir::{
        AggregateKind, BinOp, BuiltinEscapeEffect, BuiltinKind, CellId, Constant, HeapEscapeEffect,
        HeapEscapeReturn, IndexKind, IntrinsicOp, Local, MirFunctionBody, MirFunctionKind,
        MirVisitor, Operand, OperandKind, Place, PlaceUse, RuntimeTy, Rvalue, StatementKind,
        Terminator, builtin_escape_effect,
    },
};
use baml_type::Literal;

use crate::{
    optimize::{Liveness, for_each_read_local_in_statement, predecessors},
    types::{LinkedMirProgram, LinkedPackage, PackageIdx, PackageKind},
};

/// How far an object can travel from the invocation that names it. Ordered:
/// each state allows everything the ones before it allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum EscapeState {
    /// Allocated by this invocation and unreachable once it returns.
    #[default]
    Frame,
    /// Allocated by this invocation, may outlive it, reachable only from this
    /// thread.
    Thread,
    /// May be reachable from another thread, or was not allocated by this
    /// invocation.
    Global,
}

/// Parameters past this many are treated as escaping: a node records the
/// parameters it holds as a bit mask.
pub const MASKED_PARAMS: usize = 64;

/// The smallest string byte length whose off-heap backing escape analysis
/// releases early (matches `bex2_abi::STRING_RELEASE_MIN_BYTES`).
///
/// String literals shorter than this can never be released at runtime, so
/// tracking them as `Global` would needlessly taint locals initialized to
/// short constants like `""`.
pub const STRING_RELEASE_MIN_BYTES: usize = 8 * 1024;

/// Which values the escape graph tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EscapeMode {
    /// Mutable heap objects (arrays, maps, classes, tuples). Strings are
    /// omitted so string constants and parameters never taint sibling fields.
    Objects,
    /// Strings alongside the containers that may hold them, for early release
    /// of large off-heap string backings.
    Strings,
}

/// What a function does with one argument and everything reachable from it.
///
/// A flow says that the argument meets its target, not at what depth: the
/// result may be the argument, an element of it, or hold it. A caller applying
/// a flow therefore merges every level of both sides before joining them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ParamFlow {
    /// Part of the argument may become reachable from another thread.
    pub leaks: bool,
    /// The result and the argument may share an object.
    pub to_return: bool,
    /// One object may sit at several depths of the argument: the caller must
    /// not tell its levels apart.
    pub levels_merged: bool,
    /// Bit `j`: the argument may share an object with the contents of another
    /// argument `j`.
    pub into_params: u64,
}

/// What a function does with its arguments and its result, as far as escape
/// goes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FnEscapeSummary {
    /// One entry per parameter.
    pub params: Box<[ParamFlow]>,
    /// The result may hold an object that is not fresh: one from a global, an
    /// unknown call, or another thread. An argument flowing to the result is
    /// [`ParamFlow::to_return`] instead.
    pub returns_shared: bool,
    /// [`ParamFlow::levels_merged`], for the result.
    pub result_levels_merged: bool,
}

impl FnEscapeSummary {
    /// The summary of a function that does nothing with its arguments: the
    /// starting point of a fixpoint.
    fn bottom(arity: usize) -> Self {
        Self {
            params: vec![ParamFlow::default(); arity].into_boxed_slice(),
            returns_shared: false,
            result_levels_merged: false,
        }
    }

    /// Least upper bound: a summary covering both.
    fn join(&self, other: &Self) -> Self {
        Self {
            params: self
                .params
                .iter()
                .zip(other.params.iter())
                .map(|(a, b)| ParamFlow {
                    leaks: a.leaks | b.leaks,
                    to_return: a.to_return | b.to_return,
                    levels_merged: a.levels_merged | b.levels_merged,
                    into_params: a.into_params | b.into_params,
                })
                .collect(),
            returns_shared: self.returns_shared | other.returns_shared,
            result_levels_merged: self.result_levels_merged | other.result_levels_merged,
        }
    }
}

/// Program-level facts the per-body analysis reads: builtin effects, and a
/// summary for every source function.
pub struct ProgramEscape {
    mode: EscapeMode,
    equals_driver: Option<FuncId>,
    builtin_effects: Vec<Option<&'static BuiltinEscapeEffect>>,
    summaries: Vec<Option<FnEscapeSummary>>,
}

impl ProgramEscape {
    /// Summarize every function of `program` for mutable heap objects.
    pub fn analyze(program: &LinkedMirProgram) -> Self {
        let mut escape = Self::with_mode(program, EscapeMode::Objects);
        escape.summarize(&program.type_defs, &program.funcs, |_| true);
        escape
    }

    /// Summarize every function of `program` with string values tracked, for
    /// early release of large off-heap string backings.
    pub fn analyze_strings(program: &LinkedMirProgram) -> Self {
        let mut escape = Self::with_mode(program, EscapeMode::Strings);
        escape.summarize(&program.type_defs, &program.funcs, |_| true);
        escape
    }

    /// The builtin effects of `program`, and no summaries: every call to a
    /// source function is opaque until [`Self::summarize`] runs.
    pub(crate) fn without_summaries(program: &LinkedMirProgram) -> Self {
        Self::with_mode(program, EscapeMode::Objects)
    }

    fn with_mode(program: &LinkedMirProgram, mode: EscapeMode) -> Self {
        Self {
            mode,
            equals_driver: equals_driver(&program.packages, &program.funcs),
            builtin_effects: program
                .funcs
                .iter()
                .map(|(_, lf)| match &lf.body.kind {
                    MirFunctionKind::Builtin {
                        kind: BuiltinKind::Vm,
                        native_key__vm_only: Some(key),
                        ..
                    } => builtin_escape_effect(key, &[]),
                    _ => None,
                })
                .collect(),
            summaries: Vec::new(),
        }
    }

    /// Computes a summary for every source function in `funcs`, callees
    /// before callers, iterating each recursive group to its fixpoint. A
    /// function of a package `is_final` rejects may be replaced while its
    /// callers run: it gets no summary, so calls to it stay opaque. Nor does
    /// one whose body was pruned as unreachable
    /// ([`crate::prune_inactive_function_bodies`]).
    pub(crate) fn summarize(
        &mut self,
        type_defs: &[(PackageIdx, LocalTypeDef)],
        funcs: &[(PackageIdx, LocalFunc)],
        is_final: impl Fn(PackageIdx) -> bool,
    ) {
        self.summaries = vec![None; funcs.len()];
        let graph = CallGraph::new(funcs);
        for mut component in graph.components() {
            component.retain(|&fid| {
                let (pkg, func) = &funcs[fid];
                is_final(*pkg)
                    && matches!(&func.body.kind, MirFunctionKind::Bytecode(body) if !body.blocks.is_empty())
            });
            for &fid in &component {
                self.summaries[fid] = Some(FnEscapeSummary::bottom(funcs[fid].1.body.arity));
            }
            // Summaries only grow, and each is bounded by its arity, so this
            // terminates.
            loop {
                let mut changed = false;
                for &fid in &component {
                    let func = &funcs[fid].1.body;
                    let MirFunctionKind::Bytecode(body) = &func.kind else {
                        continue;
                    };
                    let next = self.facts(type_defs, body, func.arity).summary(func.arity);
                    let slot = self.summaries[fid].as_mut().expect("seeded above");
                    let joined = slot.join(&next);
                    if joined != *slot {
                        *slot = joined;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
        }
    }

    /// The summary of source function `fid`, if it has a body.
    pub fn summary(&self, fid: FuncId) -> Option<&FnEscapeSummary> {
        self.summaries.get(fid.as_usize())?.as_ref()
    }

    /// Classify every object `body` names. `arity` is the parameter count;
    /// parameters are `_1..=_arity`.
    pub fn facts(
        &self,
        type_defs: &[(PackageIdx, LocalTypeDef)],
        body: &MirFunctionBody,
        arity: usize,
    ) -> EscapeFacts {
        let types = LocalTypes {
            type_defs,
            body,
            mode: self.mode,
        };
        let mut graph = Graph::new(body.locals.len(), &types);

        // The return place outlives the invocation.
        graph.mark(0, EscapeState::Thread);
        for param in 1..=arity.min(body.locals.len().saturating_sub(1)) {
            if param <= MASKED_PARAMS {
                graph.params[param] |= 1 << (param - 1);
            } else {
                graph.mark(param, EscapeState::Global);
            }
        }
        for (index, decl) in body.locals.iter().enumerate() {
            if decl.is_captured {
                graph.mark(index, EscapeState::Global);
            }
        }
        for (_, landing) in body.handlers() {
            graph.mark(landing.error_local.0, EscapeState::Global);
            graph.mark(landing.context_local.0, EscapeState::Global);
        }

        // A lookup uses its key whatever becomes of the value it finds, so
        // this covers every place the body names, not only those whose value
        // the graph follows.
        let ControlFlow::Continue(()) = MapKeys(&mut graph).visit_body(body);
        for block in &body.blocks {
            for statement in &block.statements {
                graph.statement(&statement.kind);
            }
            if let Some(terminator) = &block.terminator {
                self.terminator(&types, &mut graph, terminator);
            }
        }

        graph.finish()
    }

    fn terminator(&self, types: &LocalTypes<'_>, graph: &mut Graph<'_>, terminator: &Terminator) {
        match terminator {
            Terminator::Goto { .. }
            | Terminator::Branch { .. }
            | Terminator::Switch { .. }
            | Terminator::Return
            | Terminator::Unreachable => {}
            Terminator::NarrowBind {
                source,
                destination,
                ..
            } => {
                let value = graph.operand(source);
                graph.flow(Some(destination.0), value);
            }
            Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                ..
            } => {
                let positional = !has_trace;
                let values = args.get(*ntypeargs..).unwrap_or_default();
                let fid = static_callee_id(callee);
                if positional && self.compares_against_immutable(types, fid, values) {
                    // Reads both operands; the result is a bool.
                } else if let Some(effect) = fid
                    .and_then(|f| self.builtin_effects.get(f.as_usize()).copied().flatten())
                    .filter(|effect| positional && matches_builtin(types, effect, values))
                {
                    let result = graph.apply_effect(effect.effect, values);
                    graph.write(destination, result);
                } else if let Some(summary) = fid
                    .filter(|_| positional)
                    .and_then(|f| self.summary(f))
                    .filter(|summary| summary.params.len() == values.len())
                {
                    for arg in &args[..*ntypeargs] {
                        graph.leak(arg);
                    }
                    graph.apply_summary(summary, values, destination);
                } else {
                    graph.unknown(args, destination, Some(callee));
                }
            }
            Terminator::CallValue {
                callee,
                args,
                destination,
                ..
            } => graph.unknown(args, destination, Some(callee)),
            Terminator::VirtualCall {
                args, destination, ..
            } => graph.unknown(args, destination, None),
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                ..
            } => {
                for arg in type_args {
                    graph.leak(arg);
                }
                if let Some(effect) = op.escape_effect()
                    && matches_heap_effect(types, effect, op.value_arity(), args)
                {
                    let result = graph.apply_effect(effect, args);
                    graph.write(destination, result);
                } else {
                    graph.unknown(args, destination, None);
                }
            }
            Terminator::Spawn { plan, future, .. } => {
                graph.leak(plan);
                graph.write_shared(future);
            }
            Terminator::Await { destination, .. } => graph.write_shared(destination),
            Terminator::Throw { value } => graph.leak(value),
            Terminator::Rethrow { value, context } => {
                graph.leak(value);
                graph.leak(context);
            }
        }
    }

    fn compares_against_immutable(
        &self,
        types: &LocalTypes<'_>,
        fid: Option<FuncId>,
        values: &[Operand],
    ) -> bool {
        fid.is_some()
            && fid == self.equals_driver
            && values.len() == 2
            && values.iter().any(|value| match value {
                Operand::Constant(Constant::GlobalItem(_)) => false,
                Operand::Constant(_) => true,
                Operand::Copy(place) | Operand::Move(place) => types.immutable(place),
            })
    }
}

/// `baml.ops.equals_equals`, whose effect depends on its operands.
fn equals_driver(packages: &[LinkedPackage], funcs: &[(PackageIdx, LocalFunc)]) -> Option<FuncId> {
    let baml_pkg = packages
        .iter()
        .find(|p| p.kind == PackageKind::Language(LangPackage::Baml))?;
    baml_pkg.func_range.clone().find_map(|fid_raw| {
        let (_, lf) = &funcs[fid_raw as usize];
        let FuncKey::Free(wire) = &lf.key else {
            return None;
        };
        let ns = wire.namespace();
        (ns.len() == 1 && ns[0].as_str() == "ops" && wire.name().as_str() == "equals_equals")
            .then(|| FuncId::new(fid_raw))
    })
}

/// Dead memory a function can hand back before it returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    /// The array the local holds.
    Array(Local),
    /// The arrays in the fields of the object the local holds.
    FieldsOf(Local),
    /// The string the local holds.
    String(Local),
    /// The strings in the fields of the object the local holds.
    StringFieldsOf(Local),
}

impl Release {
    /// The local to read the dead memory through.
    pub fn local(self) -> Local {
        match self {
            Self::Array(local)
            | Self::FieldsOf(local)
            | Self::String(local)
            | Self::StringFieldsOf(local) => local,
        }
    }
}

/// Early-release plan for large strings in one function body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringReleasePlan {
    /// Releases to emit at the entry of each basic block (when the last live
    /// holder dies on a CFG edge into the block).
    pub on_block_entry: Vec<Vec<Release>>,
    /// Releases to emit immediately after `body.blocks[bb].statements[stmt]`
    /// (when the last live holder is read by that statement and dies there).
    pub after_statement: Vec<Vec<Vec<Release>>>,
    /// Per block and statement: bitmask of dead operands to release inside
    /// `baml_rt_string_concat_local` (bit 0 = lhs, bit 1 = rhs).
    pub concat_masks: Vec<Vec<u8>>,
}

/// The escape state of every object one function body names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EscapeFacts {
    /// The node each local's value belongs to.
    local_node: Vec<usize>,
    /// Per node: the node every field and element of its objects belongs to.
    contents: Vec<Option<usize>>,
    /// Per node: the farthest its objects may travel, ignoring where they
    /// came from.
    sink: Vec<EscapeState>,
    /// Per node: the parameters its objects may come from, as a mask (bit
    /// `i` for parameter `_{i+1}`).
    params: Vec<u64>,
    /// Per node: whether at least one fresh allocation or non-shared call
    /// result flowed into this equivalence class.
    has_fresh: Vec<bool>,
}

impl EscapeFacts {
    /// How far the object `place` evaluates to can travel. An object from a
    /// parameter is [`EscapeState::Global`]: the caller decides.
    fn place_state(&self, place: &Place) -> EscapeState {
        self.object_node(place)
            .map_or(EscapeState::Global, |node| self.node_state(node))
    }

    /// Whether no other thread can reach the object `place` evaluates to.
    pub fn object_is_thread_local(&self, place: &Place) -> bool {
        self.place_state(place) < EscapeState::Global
    }

    /// Whether every object `local` can hold, and everything reachable from
    /// them, is dead once this invocation returns. Says nothing about
    /// immutable values among them, such as strings: those are not tracked.
    fn local_is_frame_local(&self, local: Local) -> bool {
        let Some(&node) = self.local_node.get(local.0) else {
            return false;
        };
        self.chain(node)
            .all(|node| self.node_state(node) == EscapeState::Frame)
    }

    /// Per block of `body`, what to release at its entry: arrays nothing can
    /// read again, because the last live local leading to them died on an
    /// edge into the block.
    ///
    /// An array is named through a local the code still had in hand on that
    /// edge: read any later, and above all after a call, across which a dead
    /// local is no root, the local would keep its array alive longer than the
    /// program did. So nothing is released where a call returns, and an
    /// array whose own local died long ago is found in the object that held
    /// it last ([`Release::FieldsOf`]).
    pub fn releases(&self, body: &MirFunctionBody) -> Vec<Vec<Release>> {
        let is_array = |local: usize| matches!(body.locals[local].ty, RuntimeTy::List(_));
        let array_nodes: Vec<usize> = (0..body.locals.len())
            .filter(|&local| is_array(local))
            .map(|local| self.local_node[local])
            .collect();
        // Each candidate with the node whose death releases it.
        let candidates: Vec<(Release, usize)> = (1..body.locals.len())
            .filter(|&local| self.local_is_frame_local(Local(local)))
            .filter_map(|local| {
                let node = self.local_node[local];
                if is_array(local) {
                    return Some((Release::Array(Local(local)), node));
                }
                let fields = self.contents[node]?;
                let holds_arrays = !matches!(body.locals[local].ty, RuntimeTy::Map { .. })
                    && !immutable_value(&body.locals[local].ty)
                    && array_nodes.contains(&fields);
                holds_arrays.then_some((Release::FieldsOf(Local(local)), fields))
            })
            .collect();
        if candidates.is_empty() {
            return vec![Vec::new(); body.blocks.len()];
        }
        let mut holders: Vec<Vec<usize>> = vec![Vec::new(); self.contents.len()];
        for (local, &node) in self.local_node.iter().enumerate() {
            for reached in self.chain(node) {
                holders[reached].push(local);
            }
        }
        let live = Liveness::of(body);
        Self::schedule_releases(body, &candidates, &holders, &live)
    }

    /// Early-release plan for large strings in `body`, computed from
    /// [`ProgramEscape::analyze_strings`].
    pub fn string_release_plan(&self, body: &MirFunctionBody) -> StringReleasePlan {
        let is_string = |local: usize| may_hold_string(&body.locals[local].ty);
        let string_nodes: Vec<usize> = (0..body.locals.len())
            .filter(|&local| is_string(local))
            .map(|local| self.local_node[local])
            .collect();
        let candidates: Vec<(Release, usize)> = (1..body.locals.len())
            .filter(|&local| self.local_is_frame_local(Local(local)))
            .filter_map(|local| {
                let node = self.local_node[local];
                if is_string(local) {
                    return self.has_fresh[node].then_some((Release::String(Local(local)), node));
                }
                let fields = self.contents[node]?;
                let holds_strings = self.has_fresh[node]
                    && !matches!(body.locals[local].ty, RuntimeTy::Map { .. })
                    && !immutable_value(&body.locals[local].ty)
                    && string_nodes.contains(&fields);
                holds_strings.then_some((Release::StringFieldsOf(Local(local)), fields))
            })
            .collect();

        let mut holders: Vec<Vec<usize>> = vec![Vec::new(); self.contents.len()];
        for (local, &node) in self.local_node.iter().enumerate() {
            for reached in self.chain(node) {
                holders[reached].push(local);
            }
        }
        let live = Liveness::of(body);
        let on_block_entry = Self::schedule_releases(body, &candidates, &holders, &live);

        let mut concat_masks: Vec<Vec<u8>> = body
            .blocks
            .iter()
            .map(|block| vec![0u8; block.statements.len()])
            .collect();
        let mut after_statement: Vec<Vec<Vec<Release>>> = body
            .blocks
            .iter()
            .map(|block| vec![Vec::new(); block.statements.len()])
            .collect();

        let can_release_concat = |operand: &Operand,
                                  dest_local: Option<usize>,
                                  live_after: &dyn Fn(usize) -> bool|
         -> bool {
            let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = operand
            else {
                return false;
            };
            if !may_hold_string(&body.locals[local.0].ty) {
                return false;
            }
            let Some(&node) = self.local_node.get(local.0) else {
                return false;
            };
            if !self.has_fresh[node]
                || !self
                    .chain(node)
                    .all(|n| self.node_state(n) < EscapeState::Global)
            {
                return false;
            }
            holders[node]
                .iter()
                .all(|&holder| Some(holder) == dest_local || !live_after(holder))
        };

        // Lookup from local index to its frame-local release candidate, for
        // post-statement releases when a local's last read is a statement.
        let mut local_candidate: Vec<Option<(Release, usize)>> = vec![None; body.locals.len()];
        for &(release, node) in &candidates {
            local_candidate[release.local().0] = Some((release, node));
        }

        for (bb_idx, block) in body.blocks.iter().enumerate() {
            live.visit_block_live_after(block, |stmt_idx, stmt, live_after| {
                let dest_local = match &stmt.kind {
                    StatementKind::Assign {
                        destination: Place::Local(l),
                        ..
                    } => Some(l.0),
                    _ => None,
                };
                let mut concat_released_locals: [Option<usize>; 2] = [None, None];
                if let StatementKind::Assign { value, .. } = &stmt.kind {
                    match value {
                        Rvalue::BinaryOp {
                            op: BinOp::Add,
                            kind: OperandKind::String,
                            left,
                            right,
                        } => {
                            let mut mask = 0u8;
                            if can_release_concat(left, dest_local, live_after) {
                                mask |= 1;
                                if let Operand::Copy(Place::Local(l))
                                | Operand::Move(Place::Local(l)) = left
                                {
                                    concat_released_locals[0] = Some(l.0);
                                }
                            }
                            if can_release_concat(right, dest_local, live_after) {
                                mask |= 2;
                                if let Operand::Copy(Place::Local(l))
                                | Operand::Move(Place::Local(l)) = right
                                {
                                    concat_released_locals[1] = Some(l.0);
                                }
                            }
                            concat_masks[bb_idx][stmt_idx] = mask;
                        }
                        Rvalue::ConcatStrings(operands) if operands.len() == 2 => {
                            let mut mask = 0u8;
                            if can_release_concat(&operands[0], dest_local, live_after) {
                                mask |= 1;
                                if let Operand::Copy(Place::Local(l))
                                | Operand::Move(Place::Local(l)) = &operands[0]
                                {
                                    concat_released_locals[0] = Some(l.0);
                                }
                            }
                            if can_release_concat(&operands[1], dest_local, live_after) {
                                mask |= 2;
                                if let Operand::Copy(Place::Local(l))
                                | Operand::Move(Place::Local(l)) = &operands[1]
                                {
                                    concat_released_locals[1] = Some(l.0);
                                }
                            }
                            concat_masks[bb_idx][stmt_idx] = mask;
                        }
                        Rvalue::ConcatStrings(operands) if operands.len() > 2 => {
                            if let Operand::Copy(Place::Local(l0))
                            | Operand::Move(Place::Local(l0)) = &operands[0]
                                && can_release_concat(&operands[0], dest_local, live_after)
                            {
                                let node0 = self.local_node[l0.0];
                                let read_later = operands[2..].iter().any(|op| match op {
                                    Operand::Copy(Place::Local(l))
                                    | Operand::Move(Place::Local(l)) => {
                                        self.local_node.get(l.0).copied() == Some(node0)
                                    }
                                    Operand::Constant(_) => false,
                                    _ => true,
                                });
                                if !read_later {
                                    concat_masks[bb_idx][stmt_idx] = 1;
                                    concat_released_locals[0] = Some(l0.0);
                                }
                            }
                        }
                        _ => {}
                    }
                }

                // If this statement is the last read of a frame-local string
                // (or string-holding instance) and does not overwrite it or
                // already release it inside `string_concat_local`, release it
                // immediately after the statement.
                let mut seen_nodes: Vec<usize> = Vec::new();
                for_each_read_local_in_statement(stmt, &mut |local| {
                    if Some(local.0) == dest_local
                        || concat_released_locals.contains(&Some(local.0))
                    {
                        return;
                    }
                    let Some((release, node)) = local_candidate[local.0] else {
                        return;
                    };
                    if seen_nodes.contains(&node) {
                        return;
                    }
                    if !holders[node].iter().any(|&h| live_after(h)) {
                        seen_nodes.push(node);
                        after_statement[bb_idx][stmt_idx].push(release);
                    }
                });
            });
        }

        StringReleasePlan {
            on_block_entry,
            after_statement,
            concat_masks,
        }
    }

    fn schedule_releases(
        body: &MirFunctionBody,
        candidates: &[(Release, usize)],
        holders: &[Vec<usize>],
        live: &Liveness,
    ) -> Vec<Vec<Release>> {
        let blocks = body.blocks.len();
        let mut releases = vec![Vec::new(); blocks];
        if candidates.is_empty() {
            return releases;
        }

        let predecessors = predecessors(body);
        // Blocks entered where a call returns or unwinds.
        let mut after_call = vec![false; blocks];
        for block in &body.blocks {
            let jumps = matches!(
                block.terminator,
                Some(
                    Terminator::Goto { .. } | Terminator::Branch { .. } | Terminator::Switch { .. }
                )
            );
            let successors = block.terminator.iter().flat_map(Terminator::successors);
            for entered in successors.filter(|_| !jumps).chain(block.unwind) {
                after_call[entered.0] = true;
            }
        }

        // Per block and local: whether the block names the local, so that its
        // value at the block's end is one the block itself had in hand.
        let locals = body.locals.len();
        let mut named: Vec<Vec<bool>> = (0..blocks)
            .map(|block| {
                (0..locals)
                    .map(|local| {
                        live.on_entry(block, local) || live.before_terminator(block, local)
                    })
                    .collect()
            })
            .collect();
        for (block, named) in body.blocks.iter().zip(&mut named) {
            for statement in &block.statements {
                for_each_read_local_in_statement(statement, &mut |local| named[local.0] = true);
                if let StatementKind::Assign {
                    destination: Place::Local(local),
                    ..
                } = &statement.kind
                {
                    named[local.0] = true;
                }
            }
        }
        // Per block and local: whether no call ran since the local was last
        // named, on any path to the block's entry. The greatest fixpoint.
        let mut in_hand: Vec<Vec<bool>> = (0..blocks)
            .map(|block| {
                (0..locals)
                    .map(|local| !after_call[block] || live.on_entry(block, local))
                    .collect()
            })
            .collect();
        loop {
            let mut changed = false;
            for block in (0..blocks).filter(|&block| !after_call[block]) {
                for &(release, _) in candidates {
                    let local = release.local().0;
                    let kept = predecessors[block]
                        .iter()
                        .all(|from| in_hand[from.0][local] || named[from.0][local]);
                    if in_hand[block][local] && !kept {
                        in_hand[block][local] = false;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }

        for (block, releases) in releases.iter_mut().enumerate() {
            if after_call[block] || block == body.entry.0 {
                continue;
            }
            releases.extend(
                candidates
                    .iter()
                    .filter(|&&(release, node)| {
                        in_hand[block][release.local().0]
                            && !holders[node]
                                .iter()
                                .any(|&holder| live.on_entry(block, holder))
                            && predecessors[block].iter().any(|from| {
                                holders[node]
                                    .iter()
                                    .any(|&holder| live.before_terminator(from.0, holder))
                            })
                    })
                    .map(|&(release, _)| release),
            );
        }
        releases
    }

    fn node_state(&self, node: usize) -> EscapeState {
        if self.params[node] == 0 {
            self.sink[node]
        } else {
            EscapeState::Global
        }
    }

    fn object_node(&self, place: &Place) -> Option<usize> {
        match place {
            Place::Local(local) => self.local_node.get(local.0).copied(),
            Place::Field { base, .. } | Place::Index { base, .. } => {
                self.contents[self.object_node(base)?]
            }
            Place::Capture(_) | Place::Deref(_) => None,
        }
    }

    /// `node`, its contents, their contents, and so on, each once.
    fn chain(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        let mut seen: Vec<usize> = Vec::new();
        let mut next = Some(node);
        std::iter::from_fn(move || {
            let node = next?;
            seen.push(node);
            next = self.contents[node].filter(|inner| !seen.contains(inner));
            Some(node)
        })
    }

    /// Whether the levels below `node` loop back instead of ending: some
    /// object was seen at two depths. Without a loop, depth `n` here is depth
    /// `n` for every caller.
    fn levels_merged(&self, node: usize) -> bool {
        self.chain(node)
            .last()
            .is_some_and(|last| self.contents[last].is_some())
    }

    /// What this body does with its arguments and its result.
    fn summary(&self, arity: usize) -> FnEscapeSummary {
        let returned = self.local_node.first().copied();
        let returned_params = returned.map_or(0, |node| {
            self.chain(node)
                .fold(0, |mask, node| mask | self.params[node])
        });
        let returns_shared = returned.is_some_and(|node| {
            self.chain(node)
                .any(|node| self.sink[node] == EscapeState::Global)
        });
        let param_nodes: Vec<Option<usize>> = (1..=arity)
            .map(|param| self.local_node.get(param).copied())
            .collect();
        // Per parameter: the parameters found in its contents, itself always
        // among them.
        let held: Vec<u64> = param_nodes
            .iter()
            .map(|node| {
                node.and_then(|node| self.contents[node])
                    .map_or(0, |inner| {
                        self.chain(inner)
                            .fold(0, |mask, node| mask | self.params[node])
                    })
            })
            .collect();
        let params = param_nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let Some(node) = *node else {
                    return ParamFlow::default();
                };
                if index >= MASKED_PARAMS {
                    return ParamFlow {
                        leaks: true,
                        to_return: true,
                        levels_merged: true,
                        into_params: 0,
                    };
                }
                let bit = 1u64 << index;
                ParamFlow {
                    leaks: self
                        .chain(node)
                        .any(|node| self.sink[node] == EscapeState::Global),
                    to_return: returned_params & bit != 0,
                    levels_merged: self.levels_merged(node),
                    into_params: held
                        .iter()
                        .take(MASKED_PARAMS)
                        .enumerate()
                        .filter(|&(other, mask)| other != index && mask & bit != 0)
                        .fold(0, |acc, (other, _)| acc | (1u64 << other)),
                }
            })
            .collect();
        FnEscapeSummary {
            params,
            returns_shared,
            result_levels_merged: returned.is_some_and(|node| self.levels_merged(node)),
        }
    }
}

/// The static call graph of the source functions in a program.
struct CallGraph {
    edges: Vec<Vec<usize>>,
}

impl CallGraph {
    fn new(funcs: &[(PackageIdx, LocalFunc)]) -> Self {
        let edges = funcs
            .iter()
            .map(|(_, lf)| {
                let MirFunctionKind::Bytecode(body) = &lf.body.kind else {
                    return Vec::new();
                };
                let mut callees: Vec<usize> = body
                    .blocks
                    .iter()
                    .filter_map(|block| match &block.terminator {
                        Some(Terminator::Call { callee, .. }) => static_callee_id(callee),
                        _ => None,
                    })
                    .map(FuncId::as_usize)
                    .filter(|&callee| {
                        funcs.get(callee).is_some_and(|(_, lf)| {
                            matches!(lf.body.kind, MirFunctionKind::Bytecode(_))
                        })
                    })
                    .collect();
                callees.sort_unstable();
                callees.dedup();
                callees
            })
            .collect();
        Self { edges }
    }

    /// The strongly connected components of the graph's source functions,
    /// each after every component it calls into (Tarjan, iterative).
    fn components(&self) -> Vec<Vec<usize>> {
        const UNVISITED: usize = usize::MAX;
        let n = self.edges.len();
        let mut index = vec![UNVISITED; n];
        let mut low = vec![0; n];
        let mut on_stack = vec![false; n];
        let mut stack = Vec::new();
        let mut components = Vec::new();
        let mut next_index = 0;
        // (node, next edge to visit)
        let mut work: Vec<(usize, usize)> = Vec::new();

        for root in 0..n {
            if index[root] != UNVISITED {
                continue;
            }
            work.push((root, 0));
            while let Some(&mut (node, ref mut edge)) = work.last_mut() {
                if *edge == 0 && index[node] == UNVISITED {
                    index[node] = next_index;
                    low[node] = next_index;
                    next_index += 1;
                    stack.push(node);
                    on_stack[node] = true;
                }
                if let Some(&callee) = self.edges[node].get(*edge) {
                    *edge += 1;
                    if index[callee] == UNVISITED {
                        work.push((callee, 0));
                    } else if on_stack[callee] {
                        low[node] = low[node].min(index[callee]);
                    }
                    continue;
                }
                work.pop();
                if let Some(&(caller, _)) = work.last() {
                    low[caller] = low[caller].min(low[node]);
                }
                if low[node] == index[node] {
                    let mut component = Vec::new();
                    loop {
                        let member = stack.pop().expect("node is on the stack");
                        on_stack[member] = false;
                        component.push(member);
                        if member == node {
                            break;
                        }
                    }
                    components.push(component);
                }
            }
        }
        components
    }
}

fn static_callee_id(callee: &Operand) -> Option<FuncId> {
    match callee {
        Operand::Constant(Constant::Function(func) | Constant::GenericFunction { func, .. }) => {
            Some(*func)
        }
        _ => None,
    }
}

fn matches_builtin(types: &LocalTypes<'_>, effect: &BuiltinEscapeEffect, args: &[Operand]) -> bool {
    if args.len() != effect.arity || args.is_empty() {
        return false;
    }
    if effect.effect.compares_keys {
        let Some(Operand::Copy(receiver) | Operand::Move(receiver)) = args.first() else {
            return false;
        };
        if !types.primitive_map_keys(receiver) {
            return false;
        }
    }
    true
}

fn matches_heap_effect(
    types: &LocalTypes<'_>,
    effect: HeapEscapeEffect,
    arity: usize,
    args: &[Operand],
) -> bool {
    if args.len() != arity || args.is_empty() {
        return false;
    }
    if effect.compares_keys {
        let Some(Operand::Copy(receiver) | Operand::Move(receiver)) = args.first() else {
            return false;
        };
        if !types.primitive_map_keys(receiver) {
            return false;
        }
    }
    true
}

struct LocalTypes<'a> {
    type_defs: &'a [(PackageIdx, LocalTypeDef)],
    body: &'a MirFunctionBody,
    mode: EscapeMode,
}

impl<'a> LocalTypes<'a> {
    fn may_finalize(&self, class: TypeDefId) -> bool {
        match self.type_defs.get(class.as_usize()) {
            Some((_, td)) => match &td.decl {
                LocalTypeDecl::Class(cls) => cls.cleanup.is_some(),
                _ => true,
            },
            None => true,
        }
    }

    fn local_ty(&self, place: &Place) -> Option<&'a RuntimeTy> {
        match place {
            Place::Local(local) if !self.body.locals[local.0].is_captured => {
                Some(&self.body.locals[local.0].ty)
            }
            _ => None,
        }
    }

    /// The declared type of field `field` of the class the local `base` holds.
    fn field_ty(&self, base: &Place, field: usize) -> Option<&'a RuntimeTy> {
        let RuntimeTy::Class(class, _) = self.local_ty(base)? else {
            return None;
        };
        match &self.type_defs.get(class.as_usize())?.1.decl {
            LocalTypeDecl::Class(cls) => cls.fields.get(field).map(|f| &f.ty),
            _ => None,
        }
    }

    fn immutable(&self, place: &Place) -> bool {
        match place {
            Place::Local(local) => {
                let decl = &self.body.locals[local.0];
                !decl.is_captured && immutable(&decl.ty)
            }
            Place::Deref(CellId::Local(local)) => immutable(&self.body.locals[local.0].ty),
            Place::Field { base, field } => {
                self.field_ty(base, *field).is_some_and(immutable_value)
            }
            Place::Index { base, .. } => match self.local_ty(base) {
                Some(RuntimeTy::List(element)) => immutable(element),
                Some(RuntimeTy::Map { value, .. }) => immutable(value),
                _ => false,
            },
            Place::Capture(_) | Place::Deref(CellId::Capture(_)) => false,
        }
    }

    fn untracked(&self, place: &Place) -> bool {
        match self.mode {
            EscapeMode::Objects => self.immutable(place),
            EscapeMode::Strings => match place {
                Place::Local(local) => {
                    let decl = &self.body.locals[local.0];
                    !decl.is_captured && untracked_for_strings(&decl.ty)
                }
                Place::Deref(CellId::Local(local)) => {
                    untracked_for_strings(&self.body.locals[local.0].ty)
                }
                Place::Field { base, field } => self
                    .field_ty(base, *field)
                    .is_some_and(untracked_value_for_strings),
                Place::Index { base, .. } => match self.local_ty(base) {
                    Some(RuntimeTy::List(element)) => untracked_for_strings(element),
                    Some(RuntimeTy::Map { value, .. }) => untracked_for_strings(value),
                    _ => false,
                },
                Place::Capture(_) | Place::Deref(CellId::Capture(_)) => false,
            },
        }
    }

    fn primitive_map_keys(&self, place: &Place) -> bool {
        let ty = match place {
            Place::Field { base, field } => self.field_ty(base, *field),
            _ => self.local_ty(place),
        };
        matches!(ty, Some(RuntimeTy::Map { key, .. }) if is_primitive(key))
    }
}

fn immutable(ty: &RuntimeTy) -> bool {
    !matches!(ty, RuntimeTy::Null) && immutable_value(ty)
}

fn immutable_value(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Literal(..)
        | RuntimeTy::Enum(_)
        | RuntimeTy::EnumVariant(..) => true,
        RuntimeTy::Union(members) => members.iter().all(immutable_value),
        _ => false,
    }
}

fn untracked_for_strings(ty: &RuntimeTy) -> bool {
    !matches!(ty, RuntimeTy::Null) && untracked_value_for_strings(ty)
}

fn untracked_value_for_strings(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Enum(_)
        | RuntimeTy::EnumVariant(..) => true,
        RuntimeTy::Literal(literal, _) => !matches!(literal, Literal::String(_)),
        RuntimeTy::Union(members) => members.iter().all(untracked_value_for_strings),
        _ => false,
    }
}

fn may_hold_string(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::String => true,
        RuntimeTy::Literal(Literal::String(_), _) => true,
        RuntimeTy::Union(members) => {
            members.iter().any(may_hold_string) && members.iter().all(immutable_value)
        }
        _ => false,
    }
}

fn is_primitive(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::Int | RuntimeTy::String | RuntimeTy::Bool => true,
        RuntimeTy::Literal(literal, _) => {
            matches!(
                literal,
                Literal::Int(_) | Literal::String(_) | Literal::Bool(_)
            )
        }
        _ => false,
    }
}

/// Marks every object used as a map key.
struct MapKeys<'g, 'a>(&'g mut Graph<'a>);

impl<'m> MirVisitor<'m> for MapKeys<'_, '_> {
    fn visit_place(&mut self, place: &'m Place, place_use: PlaceUse) -> ControlFlow<Infallible> {
        self.0.map_keys(place, place_use == PlaceUse::Write);
        ControlFlow::Continue(())
    }
}

struct Graph<'a> {
    types: &'a LocalTypes<'a>,
    parent: Vec<usize>,
    contents: Vec<Option<usize>>,
    sink: Vec<EscapeState>,
    params: Vec<u64>,
    has_fresh: Vec<bool>,
    locals: usize,
}

impl<'a> Graph<'a> {
    fn new(locals: usize, types: &'a LocalTypes<'a>) -> Self {
        Self {
            types,
            parent: (0..locals).collect(),
            contents: vec![None; locals],
            sink: vec![EscapeState::Frame; locals],
            params: vec![0; locals],
            has_fresh: vec![false; locals],
            locals,
        }
    }

    fn new_node(&mut self, has_fresh: bool) -> usize {
        let node = self.parent.len();
        self.parent.push(node);
        self.contents.push(None);
        self.sink.push(EscapeState::Frame);
        self.params.push(0);
        self.has_fresh.push(has_fresh);
        node
    }

    fn fresh(&mut self) -> usize {
        self.new_node(true)
    }

    fn shared(&mut self) -> usize {
        let node = self.new_node(false);
        self.sink[node] = EscapeState::Global;
        node
    }

    fn find(&mut self, mut node: usize) -> usize {
        while self.parent[node] != node {
            let grandparent = self.parent[self.parent[node]];
            self.parent[node] = grandparent;
            node = grandparent;
        }
        node
    }

    fn mark(&mut self, node: usize, state: EscapeState) {
        let root = self.find(node);
        self.sink[root] = self.sink[root].max(state);
    }

    fn contents_of(&mut self, node: Option<usize>) -> usize {
        let Some(node) = node else {
            return self.shared();
        };
        let root = self.find(node);
        if let Some(contents) = self.contents[root] {
            return self.find(contents);
        }
        let contents = self.new_node(false);
        self.contents[root] = Some(contents);
        contents
    }

    fn operand(&mut self, operand: &Operand) -> Option<usize> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                (!self.types.untracked(place)).then(|| self.read(place))
            }
            Operand::Constant(constant) => match constant {
                Constant::Int(_)
                | Constant::Float(_)
                | Constant::Bool(_)
                | Constant::Null
                | Constant::OmittedArg
                | Constant::Bigint(_)
                | Constant::Function(_)
                | Constant::GenericFunction { .. }
                | Constant::GlobalInitializer(_)
                | Constant::EnumVariant { .. } => None,
                Constant::String(s) => (self.types.mode == EscapeMode::Strings
                    && s.len() >= STRING_RELEASE_MIN_BYTES)
                    .then(|| self.shared()),
                Constant::GlobalItem(_) => Some(self.shared()),
            },
        }
    }

    fn operand_is_immutable(&self, operand: &Operand) -> bool {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => self.types.immutable(place),
            Operand::Constant(Constant::GlobalItem(_)) => false,
            Operand::Constant(_) => true,
        }
    }

    fn read(&mut self, place: &Place) -> usize {
        match place {
            Place::Local(local) => local.0,
            Place::Field { base, .. } | Place::Index { base, .. } => {
                let inner = self.read(base);
                self.contents_of(Some(inner))
            }
            Place::Capture(_) | Place::Deref(_) => self.shared(),
        }
    }

    /// Applies [`Self::map_key`] to every map `place` looks a key up in.
    fn map_keys(&mut self, place: &Place, is_write: bool) {
        let (Place::Field { base, .. } | Place::Index { base, .. }) = place else {
            return;
        };
        if let Place::Index {
            index,
            kind: IndexKind::Map,
            ..
        } = place
        {
            let key_place = Place::Local(*index);
            if let Some(key) = self.operand(&Operand::Copy(key_place.clone())) {
                let map = self.read(base);
                let contents = self.contents_of(Some(map));
                if self.types.immutable(&key_place) {
                    if is_write {
                        self.flow(Some(contents), Some(key));
                    }
                } else {
                    self.map_key(contents, Some(key));
                }
            }
        }
        self.map_keys(base, false);
    }

    /// Uses `key` on a map holding `contents`. A key that is an object runs
    /// its own `hash` and `eq`, with the map's keys as arguments: both may
    /// keep what they are given.
    fn map_key(&mut self, contents: usize, key: Option<usize>) {
        if let Some(key) = key {
            self.union(contents, key);
            self.mark(contents, EscapeState::Global);
        }
    }

    fn write(&mut self, place: &Place, value: Option<usize>) {
        if !self.types.untracked(place) {
            let into = self.read(place);
            self.flow(Some(into), value);
        }
    }

    fn write_shared(&mut self, place: &Place) {
        let shared = self.shared();
        self.write(place, Some(shared));
    }

    fn leak(&mut self, operand: &Operand) {
        if let Some(value) = self.operand(operand) {
            self.mark(value, EscapeState::Global);
        }
    }

    fn unknown(&mut self, args: &[Operand], destination: &Place, callee: Option<&Operand>) {
        for arg in args.iter().chain(callee) {
            self.leak(arg);
        }
        self.write_shared(destination);
    }

    fn apply_summary(
        &mut self,
        summary: &FnEscapeSummary,
        values: &[Operand],
        destination: &Place,
    ) {
        let nodes: Vec<Option<usize>> = values.iter().map(|value| self.operand(value)).collect();
        let result = if summary.returns_shared {
            self.shared()
        } else {
            self.fresh()
        };
        if summary.result_levels_merged {
            self.collapse(result);
        }
        for (flow, &node) in summary.params.iter().zip(&nodes) {
            let Some(node) = node else {
                continue;
            };
            if flow.leaks {
                self.mark(node, EscapeState::Global);
            }
            if flow.levels_merged {
                self.collapse(node);
            }
            if flow.to_return {
                self.collapse(node);
                self.collapse(result);
                self.union(result, node);
            }
            let mut targets = flow.into_params;
            while targets != 0 {
                let target = targets.trailing_zeros() as usize;
                targets &= targets - 1;
                self.collapse(node);
                match nodes.get(target).copied().flatten() {
                    Some(target) => {
                        self.collapse(target);
                        self.union(target, node);
                    }
                    None => self.mark(node, EscapeState::Global),
                }
            }
        }
        self.write(destination, Some(result));
    }

    fn statement(&mut self, kind: &StatementKind) {
        match kind {
            StatementKind::Assign { destination, value } => {
                let value = self.rvalue(value);
                self.write(destination, value);
            }
            StatementKind::Drop(_) | StatementKind::Nop => {}
            StatementKind::FreshCell { local, .. } => {
                self.mark(local.0, EscapeState::Global);
            }
            StatementKind::Intrinsic { op, args } => match op {
                IntrinsicOp::Log(_) | IntrinsicOp::ApplyTraceHook => {
                    for arg in args {
                        self.leak(arg);
                    }
                }
                IntrinsicOp::BindType { .. }
                | IntrinsicOp::BuiltinTraceHook(_)
                | IntrinsicOp::KeepAlive => {}
            },
            StatementKind::VirtualFieldStore {
                receiver, value, ..
            } => {
                let receiver = self.operand(receiver);
                let value = self.operand(value);
                let contents = Some(self.contents_of(receiver));
                self.flow(contents, value);
            }
            StatementKind::StoreGlobal { value, .. } => self.leak(value),
        }
    }

    fn rvalue(&mut self, rvalue: &Rvalue) -> Option<usize> {
        match rvalue {
            Rvalue::Use(operand) | Rvalue::Narrow(operand) | Rvalue::Widen(operand) => {
                self.operand(operand)
            }
            Rvalue::Take(place) => self.operand(&Operand::Copy(place.clone())),
            Rvalue::Array(_, elements) => {
                let array = self.fresh();
                let contents = Some(self.contents_of(Some(array)));
                for element in elements {
                    let element = self.operand(element);
                    self.flow(contents, element);
                }
                Some(array)
            }
            Rvalue::Map(_, _, entries) => {
                let map = self.fresh();
                let contents = self.contents_of(Some(map));
                for (key, value) in entries {
                    let key_node = self.operand(key);
                    let value_node = self.operand(value);
                    if self.operand_is_immutable(key) {
                        self.flow(Some(contents), key_node);
                    } else {
                        self.map_key(contents, key_node);
                    }
                    self.flow(Some(contents), value_node);
                }
                Some(map)
            }
            Rvalue::Aggregate { kind, fields } => {
                let object = self.fresh();
                let contents = self.contents_of(Some(object));
                for field in fields {
                    let field = self.operand(field);
                    self.flow(Some(contents), field);
                }
                // A finalizer may run on another thread.
                // The class of a mounted package is a stub without its
                // `cleanup`: only `finalizable` tells there.
                if let AggregateKind::Class {
                    class, finalizable, ..
                } = kind
                    && (*finalizable || self.types.may_finalize(*class))
                {
                    self.mark(contents, EscapeState::Global);
                }
                Some(object)
            }
            Rvalue::Uint8Array(_) => Some(self.fresh()),
            Rvalue::VirtualFieldAccess { receiver, .. } => {
                let receiver = self.operand(receiver);
                Some(self.contents_of(receiver))
            }
            Rvalue::MakeBoundMethod { receiver, .. }
            | Rvalue::MakeVirtualBoundMethod { receiver, .. }
            | Rvalue::MakeGenericFunctionFromValue {
                value: receiver, ..
            } => {
                self.leak(receiver);
                Some(self.shared())
            }
            Rvalue::MakeClosure { .. }
            | Rvalue::MakeVirtualFunction { .. }
            | Rvalue::MakeGenericFunction { .. }
            | Rvalue::LoadType { .. }
            | Rvalue::CurrentPackage
            | Rvalue::TraceHookSettings { .. } => Some(self.shared()),
            Rvalue::Heap { op, args } => {
                if let Some(effect) = op.escape_effect()
                    && matches_heap_effect(self.types, effect, op.value_arity(), args)
                {
                    self.apply_effect(effect, args)
                } else {
                    for arg in args {
                        self.leak(arg);
                    }
                    Some(self.shared())
                }
            }
            Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: OperandKind::String,
                ..
            } if self.types.mode == EscapeMode::Strings => Some(self.fresh()),
            Rvalue::ConcatStrings(operands) => match self.types.mode {
                EscapeMode::Objects => None,
                EscapeMode::Strings => match operands.as_slice() {
                    [single] => self.operand(single),
                    _ => Some(self.fresh()),
                },
            },
            Rvalue::BinaryOp { .. }
            | Rvalue::UnaryOp { .. }
            | Rvalue::Convert { .. }
            | Rvalue::Discriminant(_)
            | Rvalue::TypeTag(_)
            | Rvalue::Len(_)
            | Rvalue::IsType { .. }
            | Rvalue::IsTypeTag { .. }
            | Rvalue::IsOmitted(_)
            | Rvalue::SatisfiesBound { .. } => None,
        }
    }

    fn apply_effect(&mut self, effect: HeapEscapeEffect, args: &[Operand]) -> Option<usize> {
        let receiver = self.operand(&args[0]);
        let contents = receiver.map(|receiver| self.contents_of(Some(receiver)));
        if effect.leaks_contents
            && let Some(contents) = contents
        {
            self.mark(contents, EscapeState::Global);
        }
        for &kept in effect.keeps {
            if contents.is_some() {
                let value = self.operand(&args[kept]);
                self.flow(contents, value);
            } else {
                self.leak(&args[kept]);
            }
        }
        match effect.returns {
            HeapEscapeReturn::Nothing => None,
            HeapEscapeReturn::Element => contents,
            HeapEscapeReturn::FreshLeaf => Some(self.fresh()),
            HeapEscapeReturn::Fresh(sources) => {
                let copy = self.fresh();
                let copy_contents = Some(self.contents_of(Some(copy)));
                self.flow(copy_contents, contents);
                for &source in sources {
                    let source = self.operand(&args[source]);
                    let source_contents = Some(self.contents_of(source));
                    self.flow(copy_contents, source_contents);
                }
                Some(copy)
            }
        }
    }

    /// Merges `node` with everything reachable from it, for a flow whose depth
    /// is unknown: whatever reaches one level then reaches them all.
    fn collapse(&mut self, node: usize) {
        let contents = self.contents_of(Some(node));
        self.union(node, contents);
    }

    fn flow(&mut self, into: Option<usize>, value: Option<usize>) {
        if let (Some(into), Some(value)) = (into, value) {
            self.union(into, value);
        }
    }

    fn union(&mut self, a: usize, b: usize) {
        let mut pending = vec![(a, b)];
        while let Some((a, b)) = pending.pop() {
            let (a, b) = (self.find(a), self.find(b));
            if a == b {
                continue;
            }
            self.parent[b] = a;
            self.sink[a] = self.sink[a].max(self.sink[b]);
            self.params[a] |= self.params[b];
            self.has_fresh[a] |= self.has_fresh[b];
            match (self.contents[a], self.contents[b]) {
                (Some(x), Some(y)) => pending.push((x, y)),
                (None, Some(y)) => self.contents[a] = Some(y),
                (_, None) => {}
            }
        }
    }

    /// Resolve every node to its root, and push each root's sink and
    /// parameters down to its contents: what holds an object passes on how
    /// far it travels and where it came from.
    fn finish(mut self) -> EscapeFacts {
        let nodes = self.parent.len();
        let roots: Vec<usize> = (0..nodes).map(|node| self.find(node)).collect();
        let mut contents: Vec<Option<usize>> = vec![None; nodes];
        let mut sink = vec![EscapeState::Frame; nodes];
        let mut params = vec![0u64; nodes];
        let mut has_fresh = vec![false; nodes];
        for node in 0..nodes {
            let root = roots[node];
            if let Some(inner) = self.contents[node] {
                contents[root] = Some(roots[inner]);
            }
            sink[root] = sink[root].max(self.sink[node]);
            params[root] |= self.params[node];
            has_fresh[root] |= self.has_fresh[node];
        }
        let mut pending: Vec<usize> = (0..nodes).filter(|&node| roots[node] == node).collect();
        while let Some(node) = pending.pop() {
            let Some(inner) = contents[node] else {
                continue;
            };
            let next_sink = sink[inner].max(sink[node]);
            let next_params = params[inner] | params[node];
            if next_sink != sink[inner] || next_params != params[inner] {
                sink[inner] = next_sink;
                params[inner] = next_params;
                pending.push(inner);
            }
        }

        EscapeFacts {
            local_node: roots[..self.locals].to_vec(),
            contents,
            sink,
            params,
            has_fresh,
        }
    }
}

// Rust tests: escape facts are a compiler-internal property no BAML program
// can observe directly.
#[cfg(test)]
mod tests {
    use baml_bcu::{
        FuncId, GlobalId, TypeDefId,
        mir::{
            BasicBlock, BinOp, InPlaceMutAllocHeapOp, InlineHeapOp, Local, LocalDecl, Operand,
            Place, RuntimeTy, Rvalue, StatementKind, Terminator, TyTemplate,
        },
    };

    use super::{EscapeState, ProgramEscape, Release};
    use crate::{
        LinkedMirProgram,
        testing::{
            assign, block, body, boolean, branch, bytecode, call, class, class_agg, class_rt, copy,
            free, func, goto, index, int, linked_program, local, named, ret, returns, stmt, tmp,
            type_def,
        },
    };

    fn list() -> RuntimeTy {
        RuntimeTy::List(Box::new(RuntimeTy::Int))
    }

    fn new_array() -> Rvalue {
        Rvalue::Array(TyTemplate::Int, Vec::new())
    }

    const KEEP: FuncId = FuncId::new(0);
    const LEAK: FuncId = FuncId::new(1);
    const ID: FuncId = FuncId::new(2);
    const MAKE: FuncId = FuncId::new(3);
    const PING: FuncId = FuncId::new(4);
    const PONG: FuncId = FuncId::new(5);

    /// Callees shared by every test, at the ids above, followed by `callers`.
    fn program(callers: Vec<baml_bcu::LocalFunc>) -> LinkedMirProgram {
        let one_list = || vec![tmp(RuntimeTy::Null), named("xs", list())];
        let mut funcs = vec![
            // keep(xs) {}
            func(
                free("keep"),
                bytecode(
                    1,
                    returns(
                        one_list(),
                        Rvalue::Use(Operand::Constant(baml_bcu::mir::Constant::Null)),
                    ),
                ),
            ),
            // leak(xs) { GLOBAL = xs }
            func(
                free("leak"),
                bytecode(
                    1,
                    body(
                        one_list(),
                        vec![block(
                            0,
                            vec![stmt(StatementKind::StoreGlobal {
                                global: GlobalId::new(0),
                                value: copy(1),
                            })],
                            Terminator::Return,
                        )],
                    ),
                ),
            ),
            // id(xs) -> xs
            func(
                free("id"),
                bytecode(
                    1,
                    returns(vec![tmp(list()), named("xs", list())], Rvalue::Use(copy(1))),
                ),
            ),
            // make() -> []
            func(
                free("make"),
                bytecode(0, returns(vec![tmp(list())], new_array())),
            ),
            // ping(xs) { pong(xs) }
            func(
                free("ping"),
                bytecode(
                    1,
                    body(
                        one_list(),
                        vec![
                            block(0, Vec::new(), call(PONG, vec![copy(1)], 0, 1)),
                            ret(1),
                        ],
                    ),
                ),
            ),
            // pong(xs) { leak(xs); ping(xs) }
            func(
                free("pong"),
                bytecode(
                    1,
                    body(
                        one_list(),
                        vec![
                            block(0, Vec::new(), call(LEAK, vec![copy(1)], 0, 1)),
                            block(1, Vec::new(), call(PING, vec![copy(1)], 0, 2)),
                            ret(2),
                        ],
                    ),
                ),
            ),
        ];
        funcs.extend(callers);
        linked_program("escape_test", Vec::new(), Vec::new(), funcs)
    }

    /// The state of each of `locals` in function `fid`, and whether each is
    /// frame-local.
    fn states(
        program: &LinkedMirProgram,
        fid: usize,
        locals: &[usize],
    ) -> Vec<(EscapeState, bool)> {
        let escape = ProgramEscape::analyze(program);
        let func = &program.funcs[fid].1.body;
        let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &func.kind else {
            panic!("source function");
        };
        let facts = escape.facts(&program.type_defs, body, func.arity);
        locals
            .iter()
            .map(|&l| {
                (
                    facts.place_state(&local(l)),
                    facts.local_is_frame_local(Local(l)),
                )
            })
            .collect()
    }

    #[test]
    fn callee_summaries_see_through_calls() {
        // caller() -> int {
        //   let a = []; keep(a);       // dies here
        //   let b = []; leak(b);       // reaches a global
        //   let r = make();            // fresh from the callee, dies here
        //   0
        // }
        let caller = func(
            free("caller"),
            bytecode(
                0,
                body(
                    vec![
                        tmp(RuntimeTy::Int),
                        named("a", list()),
                        named("b", list()),
                        named("r", list()),
                        tmp(RuntimeTy::Null),
                    ],
                    vec![
                        block(
                            0,
                            vec![assign(1, new_array())],
                            call(KEEP, vec![copy(1)], 4, 1),
                        ),
                        block(
                            1,
                            vec![assign(2, new_array())],
                            call(LEAK, vec![copy(2)], 4, 2),
                        ),
                        block(2, Vec::new(), call(MAKE, Vec::new(), 3, 3)),
                        ret(3),
                    ],
                ),
            ),
        );
        let program = program(vec![caller]);
        assert_eq!(
            states(&program, 6, &[1, 2, 3]),
            vec![
                (EscapeState::Frame, true),
                (EscapeState::Global, false),
                (EscapeState::Frame, true),
            ]
        );
    }

    #[test]
    fn an_argument_returned_by_the_callee_outlives_the_caller() {
        // caller() -> int[] { let a = []; id(a) }
        let caller = func(
            free("caller"),
            bytecode(
                0,
                body(
                    vec![tmp(list()), named("a", list())],
                    vec![
                        block(
                            0,
                            vec![assign(1, new_array())],
                            call(ID, vec![copy(1)], 0, 1),
                        ),
                        ret(1),
                    ],
                ),
            ),
        );
        let program = program(vec![caller]);
        assert_eq!(
            states(&program, 6, &[1]),
            vec![(EscapeState::Thread, false)]
        );
    }

    #[test]
    fn recursion_reaches_a_fixpoint_that_keeps_the_leak() {
        // caller() -> int { let a = []; ping(a); 0 }
        let caller = func(
            free("caller"),
            bytecode(
                0,
                body(
                    vec![
                        tmp(RuntimeTy::Int),
                        named("a", list()),
                        tmp(RuntimeTy::Null),
                    ],
                    vec![
                        block(
                            0,
                            vec![assign(1, new_array())],
                            call(PING, vec![copy(1)], 2, 1),
                        ),
                        ret(1),
                    ],
                ),
            ),
        );
        let program = program(vec![caller]);
        let escape = ProgramEscape::analyze(&program);
        assert!(escape.summary(PING).expect("summarized").params[0].leaks);
        assert!(escape.summary(PONG).expect("summarized").params[0].leaks);
        assert!(!escape.summary(KEEP).expect("summarized").params[0].leaks);
        assert_eq!(
            states(&program, 6, &[1]),
            vec![(EscapeState::Global, false)]
        );
    }

    fn nested() -> RuntimeTy {
        RuntimeTy::List(Box::new(list()))
    }

    fn array_of(elements: Vec<Operand>) -> Rvalue {
        Rvalue::Array(TyTemplate::Int, elements)
    }

    fn push(array: Operand, item: Operand) -> Rvalue {
        Rvalue::Heap {
            op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
            args: vec![array, item],
        }
    }

    fn store_global(place: Place) -> baml_bcu::mir::Statement {
        stmt(StatementKind::StoreGlobal {
            global: GlobalId::new(0),
            value: Operand::Copy(place),
        })
    }

    /// Whether each of `locals` in function `fid` is thread-local.
    fn thread_local(program: &LinkedMirProgram, fid: usize, locals: &[usize]) -> Vec<bool> {
        let escape = ProgramEscape::analyze(program);
        let func = &program.funcs[fid].1.body;
        let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &func.kind else {
            panic!("source function");
        };
        let facts = escape.facts(&program.type_defs, body, func.arity);
        locals
            .iter()
            .map(|&l| facts.object_is_thread_local(&local(l)))
            .collect()
    }

    /// `main() { let inner = []; let xs = [inner]; let r = callee(xs); GLOBAL = <leaked> }`
    /// with `callee` at id 0, returning whether `r` and `xs` are thread-local.
    fn after_call(callee: baml_bcu::LocalFunc, leaked: Place, result: RuntimeTy) -> Vec<bool> {
        let main = func(
            free("main"),
            bytecode(
                0,
                body(
                    vec![
                        tmp(RuntimeTy::Null),
                        named("xs", nested()),
                        named("r", result),
                        named("inner", list()),
                        named("i", RuntimeTy::Int),
                    ],
                    vec![
                        block(
                            0,
                            vec![
                                assign(4, Rvalue::Use(int(0))),
                                assign(3, new_array()),
                                assign(1, array_of(vec![copy(3)])),
                            ],
                            call(FuncId::new(0), vec![copy(1)], 2, 1),
                        ),
                        block(1, vec![store_global(leaked)], Terminator::Return),
                    ],
                ),
            ),
        );
        let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![callee, main]);
        thread_local(&program, 1, &[2, 1])
    }

    #[test]
    fn a_returned_element_shares_the_fate_of_its_container() {
        // first(xs) -> xs[0]; the caller publishes xs[0], which is r.
        let first = func(
            free("first"),
            bytecode(
                1,
                body(
                    vec![tmp(list()), named("xs", nested()), tmp(RuntimeTy::Int)],
                    vec![block(
                        0,
                        vec![
                            assign(2, Rvalue::Use(int(0))),
                            assign(0, Rvalue::Use(Operand::Copy(index(local(1), 2)))),
                        ],
                        Terminator::Return,
                    )],
                ),
            ),
        );
        let [r, _] = after_call(first, index(local(1), 4), list())[..] else {
            unreachable!()
        };
        assert!(!r);
    }

    #[test]
    fn an_argument_wrapped_in_the_result_shares_its_fate() {
        // wrap(x) -> [x]; the caller publishes r[0], which is xs.
        let wrap = func(
            free("wrap"),
            bytecode(
                1,
                returns(
                    vec![
                        tmp(RuntimeTy::List(Box::new(nested()))),
                        named("x", nested()),
                    ],
                    array_of(vec![copy(1)]),
                ),
            ),
        );
        let [_, xs] = after_call(
            wrap,
            index(local(2), 4),
            RuntimeTy::List(Box::new(nested())),
        )[..] else {
            unreachable!()
        };
        assert!(!xs);
    }

    #[test]
    fn a_result_stored_into_an_argument_shares_its_fate() {
        // stash(y) { let t = []; y.push(t); t }; the caller publishes xs[1],
        // which is r.
        let stash = func(
            free("stash"),
            bytecode(
                1,
                body(
                    vec![tmp(list()), named("y", nested()), tmp(RuntimeTy::Int)],
                    vec![block(
                        0,
                        vec![assign(0, new_array()), assign(2, push(copy(1), copy(0)))],
                        Terminator::Return,
                    )],
                ),
            ),
        );
        let [r, _] = after_call(stash, index(local(1), 4), list())[..] else {
            unreachable!()
        };
        assert!(!r);
    }

    #[test]
    fn an_argument_stored_inside_itself_shares_its_fate() {
        // selfstore(a) { a.push([a]) }; the caller publishes a[0][0], which is a.
        let selfstore = func(
            free("selfstore"),
            bytecode(
                1,
                body(
                    vec![tmp(RuntimeTy::Int), named("a", deep()), tmp(nested())],
                    vec![block(
                        0,
                        vec![
                            assign(2, array_of(vec![copy(1)])),
                            assign(0, push(copy(1), copy(2))),
                        ],
                        Terminator::Return,
                    )],
                ),
            ),
        );
        let main = func(
            free("main"),
            bytecode(
                0,
                body(
                    vec![
                        tmp(RuntimeTy::Null),
                        named("a", deep()),
                        tmp(RuntimeTy::Int),
                        named("i", RuntimeTy::Int),
                    ],
                    vec![
                        block(
                            0,
                            vec![assign(3, Rvalue::Use(int(0))), assign(1, new_array())],
                            call(FuncId::new(0), vec![copy(1)], 2, 1),
                        ),
                        block(
                            1,
                            vec![store_global(index(index(local(1), 3), 3))],
                            Terminator::Return,
                        ),
                    ],
                ),
            ),
        );
        let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![selfstore, main]);
        assert_eq!(thread_local(&program, 1, &[1]), vec![false]);
    }

    fn deep() -> RuntimeTy {
        RuntimeTy::List(Box::new(nested()))
    }

    /// `main() { let x = []; let r = callee(x); let a = v[i]; let b = v[i][i]; GLOBAL = b }`
    /// with `v` the local `viewed`, returning whether `a` is thread-local.
    fn shallow_after_publishing_deep(callee: baml_bcu::LocalFunc, viewed: usize) -> bool {
        let main = func(
            free("main"),
            bytecode(
                0,
                body(
                    vec![
                        tmp(RuntimeTy::Null),
                        named("x", deep()),
                        named("r", deep()),
                        named("i", RuntimeTy::Int),
                        named("a", nested()),
                        named("b", list()),
                    ],
                    vec![
                        block(
                            0,
                            vec![assign(3, Rvalue::Use(int(0))), assign(1, new_array())],
                            call(FuncId::new(0), vec![copy(1)], 2, 1),
                        ),
                        block(
                            1,
                            vec![
                                assign(4, Rvalue::Use(Operand::Copy(index(local(viewed), 3)))),
                                assign(
                                    5,
                                    Rvalue::Use(Operand::Copy(index(index(local(viewed), 3), 3))),
                                ),
                                store_global(local(5)),
                            ],
                            Terminator::Return,
                        ),
                    ],
                ),
            ),
        );
        let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![callee, main]);
        thread_local(&program, 1, &[4])[0]
    }

    #[test]
    fn a_fresh_result_holding_one_object_at_two_depths_merges_them() {
        // make(_) { let t = []; [t, [t]] }
        let make = func(
            free("make"),
            bytecode(
                1,
                body(
                    vec![
                        tmp(deep()),
                        named("x", deep()),
                        named("t", list()),
                        tmp(nested()),
                    ],
                    vec![block(
                        0,
                        vec![
                            assign(2, new_array()),
                            assign(3, array_of(vec![copy(2)])),
                            assign(0, array_of(vec![copy(2), copy(3)])),
                        ],
                        Terminator::Return,
                    )],
                ),
            ),
        );
        assert!(!shallow_after_publishing_deep(make, 2));
    }

    #[test]
    fn a_fresh_object_stored_at_two_depths_of_an_argument_merges_them() {
        // fill(x) { let t = []; x.push(t); x.push([t]) }
        let fill = func(
            free("fill"),
            bytecode(
                1,
                body(
                    vec![
                        tmp(RuntimeTy::Int),
                        named("x", deep()),
                        named("t", list()),
                        tmp(nested()),
                    ],
                    vec![block(
                        0,
                        vec![
                            assign(2, new_array()),
                            assign(3, array_of(vec![copy(2)])),
                            assign(0, push(copy(1), copy(2))),
                            assign(0, push(copy(1), copy(3))),
                        ],
                        Terminator::Return,
                    )],
                ),
            ),
        );
        assert!(!shallow_after_publishing_deep(fill, 1));
    }

    #[test]
    fn a_store_into_a_parameter_past_the_mask_is_a_leak() {
        // wide(p1, ..., p65) { p65.push(p1) }
        let mut locals = vec![tmp(RuntimeTy::Int)];
        locals.extend((0..65).map(|_| tmp(nested())));
        let wide = func(
            free("wide"),
            bytecode(
                65,
                body(
                    locals,
                    vec![block(
                        0,
                        vec![assign(0, push(copy(65), copy(1)))],
                        Terminator::Return,
                    )],
                ),
            ),
        );
        let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![wide]);
        let escape = ProgramEscape::analyze(&program);
        let summary = escape.summary(FuncId::new(0)).expect("summarized");
        assert!(summary.params[0].leaks);
    }

    #[test]
    fn a_parameter_is_never_local_to_its_callee() {
        let program = program(Vec::new());
        assert_eq!(
            states(&program, KEEP.as_usize(), &[1]),
            vec![(EscapeState::Global, false)]
        );
    }

    /// `summarize` sees through a callee only when its package is final.
    #[test]
    fn a_replaceable_callee_stays_opaque() {
        let program = program(Vec::new());
        let summarized = |is_final: bool| {
            let mut escape = ProgramEscape::without_summaries(&program);
            escape.summarize(&program.type_defs, &program.funcs, |_| is_final);
            escape.summary(KEEP).is_some()
        };
        assert!(summarized(true));
        assert!(!summarized(false));
    }

    /// A pruned body is empty, which says nothing about what the function does.
    #[test]
    fn a_pruned_callee_stays_opaque() {
        let mut program = program(Vec::new());
        let mut active = vec![true; program.funcs.len()];
        active[LEAK.as_usize()] = false;
        crate::prune_inactive_function_bodies(&mut program, &active);
        let escape = ProgramEscape::analyze(&program);
        assert!(escape.summary(LEAK).is_none());
        // `pong` calls it.
        assert!(escape.summary(PONG).expect("summarized").params[0].leaks);
    }

    /// The class of a mounted package is a stub that does not say it has a
    /// `cleanup`, but an allocation of it does.
    #[test]
    fn a_field_of_a_finalizable_instance_is_shared() {
        for finalizable in [false, true] {
            // main() { let xs = []; let holder = Holder { xs }; }
            let holder = TypeDefId::new(0);
            let main = func(
                free("main"),
                bytecode(
                    0,
                    body(
                        vec![
                            tmp(RuntimeTy::Null),
                            named("xs", list()),
                            named("holder", class_rt(holder)),
                        ],
                        vec![block(
                            0,
                            vec![
                                assign(1, new_array()),
                                assign(
                                    2,
                                    class_agg(holder, Vec::new(), finalizable, vec![copy(1)]),
                                ),
                            ],
                            Terminator::Return,
                        )],
                    ),
                ),
            );
            let stub = type_def(
                "Holder",
                class(&[("xs", list(), TyTemplate::List(Box::new(TyTemplate::Int)))]),
            );
            let program = linked_program("escape_test", vec![stub], Vec::new(), vec![main]);
            assert_eq!(thread_local(&program, 0, &[1]), vec![!finalizable]);
        }
    }

    /// Two functions that call each other, where only one leaks: whichever is
    /// visited first, the other's leak must come back around.
    #[test]
    fn a_leak_travels_both_ways_around_a_cycle() {
        let (first, second) = (FuncId::new(0), FuncId::new(1));
        let one_list = || vec![tmp(RuntimeTy::Null), named("xs", list())];
        let passes_on = |name: &str, callee| {
            func(
                free(name),
                bytecode(
                    1,
                    body(
                        one_list(),
                        vec![
                            block(0, Vec::new(), call(callee, vec![copy(1)], 0, 1)),
                            ret(1),
                        ],
                    ),
                ),
            )
        };
        let leaks = |name: &str, callee| {
            func(
                free(name),
                bytecode(
                    1,
                    body(
                        one_list(),
                        vec![
                            block(
                                0,
                                vec![store_global(local(1))],
                                call(callee, vec![copy(1)], 0, 1),
                            ),
                            ret(1),
                        ],
                    ),
                ),
            )
        };
        for funcs in [
            vec![leaks("a", second), passes_on("b", first)],
            vec![passes_on("a", second), leaks("b", first)],
        ] {
            let program = linked_program("escape_test", Vec::new(), Vec::new(), funcs);
            let escape = ProgramEscape::analyze(&program);
            for fid in [first, second] {
                assert!(escape.summary(fid).expect("summarized").params[0].leaks);
            }
        }
    }

    /// An object key runs its own `hash` and `eq` on the map's keys, so the
    /// key and everything in the map is shared, whatever the map's values are.
    /// A string key runs nothing.
    #[test]
    fn an_object_used_as_a_map_key_is_shared() {
        let assigned = Rvalue::Use as fn(Operand) -> Rvalue;
        let added = |found| crate::testing::bin(BinOp::Add, found, int(1));
        for (key_ty, value_ty, lookup, is_local) in [
            (list(), list(), assigned, false),
            (list(), RuntimeTy::Int, assigned, false),
            (list(), RuntimeTy::Int, added, false),
            (RuntimeTy::String, list(), assigned, true),
            (RuntimeTy::String, RuntimeTy::Int, assigned, true),
        ] {
            // main() { let m = map; let k = key; let v = lookup(m[k]); }
            let value = Place::Index {
                base: Box::new(local(1)),
                index: Local(2),
                kind: baml_bcu::mir::IndexKind::Map,
            };
            let key = if key_ty == RuntimeTy::String {
                Rvalue::Use(crate::testing::string("k"))
            } else {
                new_array()
            };
            let main = func(
                free("main"),
                bytecode(
                    0,
                    body(
                        vec![
                            tmp(RuntimeTy::Null),
                            named(
                                "m",
                                RuntimeTy::Map {
                                    key: Box::new(key_ty.clone()),
                                    value: Box::new(value_ty.clone()),
                                },
                            ),
                            named("k", key_ty.clone()),
                            named("v", value_ty.clone()),
                        ],
                        vec![block(
                            0,
                            vec![
                                assign(
                                    1,
                                    Rvalue::Map(TyTemplate::Int, TyTemplate::Int, Vec::new()),
                                ),
                                assign(2, key),
                                assign(3, lookup(Operand::Copy(value))),
                            ],
                            Terminator::Return,
                        )],
                    ),
                ),
            );
            let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![main]);
            assert_eq!(
                thread_local(&program, 0, &[2]),
                vec![is_local],
                "key {key_ty:?}, value {value_ty:?}"
            );
        }
    }

    /// The releases of a function of no parameters, per block.
    fn releases(locals: Vec<LocalDecl>, blocks: Vec<BasicBlock>) -> Vec<Vec<Release>> {
        let body = body(locals, blocks);
        let main = func(free("main"), bytecode(0, body.clone()));
        let program = program(vec![main]);
        ProgramEscape::analyze(&program)
            .facts(&program.type_defs, &body, 0)
            .releases(&body)
    }

    /// `_4 = _1.push(_4)`, the only use of array `_1` in a loop.
    fn push_to_1() -> baml_bcu::mir::Statement {
        assign(4, push(copy(1), copy(4)))
    }

    /// `_1` is an array pushed to in the loop at block 1, `_2` holds whatever
    /// `second` gives, `_3` is the loop condition. Block 3, after the loop,
    /// runs `after`.
    fn loop_then(second: Rvalue, after: Vec<baml_bcu::mir::Statement>) -> Vec<Vec<Release>> {
        releases(
            vec![
                tmp(nested()),
                named("xs", list()),
                named("other", nested()),
                tmp(RuntimeTy::Bool),
                tmp(RuntimeTy::Int),
            ],
            vec![
                block(
                    0,
                    vec![
                        assign(4, Rvalue::Use(int(0))),
                        assign(3, Rvalue::Use(boolean(true))),
                        assign(1, new_array()),
                        assign(2, second),
                    ],
                    goto(1),
                ),
                block(1, Vec::new(), branch(3, 2, 3)),
                block(2, vec![push_to_1()], goto(1)),
                block(3, after, Terminator::Return),
            ],
        )
    }

    #[test]
    fn an_array_dies_where_its_loop_ends() {
        let dead = loop_then(new_array(), Vec::new());
        assert_eq!(
            dead,
            vec![vec![], vec![], vec![], vec![Release::Array(Local(1))]]
        );
    }

    #[test]
    fn an_array_a_live_local_still_leads_to_is_not_dead() {
        // `other` is the array itself, or holds it, and is read after the loop.
        for second in [Rvalue::Use(copy(1)), array_of(vec![copy(1)])] {
            let read_other = assign(4, push(copy(2), int(0)));
            let dead = loop_then(second, vec![read_other]);
            assert!(dead.iter().all(Vec::is_empty), "{dead:?}");
        }
    }

    /// `xs` (`_1`) is last named before block 1, and the object in `_2` holds
    /// it until the loop at blocks 2 and 3 ends. Block 1 runs `between`.
    fn held_through_loop(between: Terminator) -> Vec<Vec<Release>> {
        releases(
            vec![
                tmp(RuntimeTy::Int),
                named("xs", list()),
                named("holder", nested()),
                tmp(RuntimeTy::Bool),
                tmp(RuntimeTy::Int),
                tmp(list()),
            ],
            vec![
                block(
                    0,
                    vec![
                        assign(4, Rvalue::Use(int(0))),
                        assign(3, Rvalue::Use(boolean(true))),
                        assign(1, new_array()),
                        assign(2, array_of(vec![copy(1)])),
                    ],
                    goto(1),
                ),
                block(1, Vec::new(), between),
                block(2, Vec::new(), branch(3, 3, 4)),
                block(3, vec![assign(4, push(copy(2), int(0)))], goto(2)),
                ret(4),
            ],
        )
    }

    #[test]
    fn an_array_dies_with_the_last_object_holding_it() {
        let dead = held_through_loop(goto(2));
        assert_eq!(
            dead[4],
            vec![Release::Array(Local(1)), Release::Array(Local(2))]
        );
        assert!(dead[..4].iter().all(Vec::is_empty), "{dead:?}");
    }

    #[test]
    fn an_array_unnamed_since_a_call_is_left_to_the_collector() {
        // Across `make()`, `xs` is no root: only `holder` can be read after it.
        let dead = held_through_loop(call(MAKE, Vec::new(), 5, 2));
        assert_eq!(dead[4], vec![Release::Array(Local(2))]);
    }

    /// An iterator over `xs`: `xs` (`_1`) is last named before the calls of
    /// the loop at blocks 1 and 2, and only the object in `_2` still holds it.
    #[test]
    fn an_array_unnamed_since_a_call_is_released_through_its_holder() {
        let holder = RuntimeTy::Tuple(Box::new([list()]));
        let dead = releases(
            vec![
                tmp(RuntimeTy::Int),
                named("xs", list()),
                named("iterator", holder),
                tmp(RuntimeTy::Bool),
                tmp(list()),
            ],
            vec![
                block(
                    0,
                    vec![
                        assign(3, Rvalue::Use(boolean(true))),
                        assign(1, new_array()),
                        assign(
                            2,
                            Rvalue::Aggregate {
                                kind: baml_bcu::mir::AggregateKind::Tuple {
                                    element_templates: vec![TyTemplate::Int],
                                },
                                fields: vec![copy(1)],
                            },
                        ),
                    ],
                    goto(1),
                ),
                block(1, Vec::new(), call(KEEP, vec![copy(2)], 4, 2)),
                block(2, Vec::new(), branch(3, 1, 3)),
                ret(3),
            ],
        );
        assert_eq!(dead[3], vec![Release::FieldsOf(Local(2))]);
        assert!(dead[..3].iter().all(Vec::is_empty), "{dead:?}");
    }

    #[test]
    fn an_array_returned_to_the_caller_is_never_released() {
        let dead = loop_then(new_array(), vec![assign(0, array_of(vec![copy(1)]))]);
        assert!(dead.iter().all(Vec::is_empty), "{dead:?}");
        let dead = loop_then(new_array(), vec![assign(0, Rvalue::Use(copy(2)))]);
        assert_eq!(
            dead[3],
            vec![Release::Array(Local(1))],
            "only `other` is returned"
        );
    }

    #[test]
    fn an_array_is_not_kept_alive_across_a_call_to_release_it() {
        // let xs = []; make(); 0: dead before the call or after it, never
        // listed at the block the call returns to.
        let locals = vec![tmp(RuntimeTy::Int), named("xs", list()), tmp(list())];
        let blocks = vec![
            block(
                0,
                vec![assign(1, new_array())],
                call(FuncId::new(0), vec![copy(1)], 2, 1),
            ),
            ret(1),
        ];
        let body = body(locals, blocks);
        let callee = func(
            free("keep"),
            bytecode(
                1,
                returns(vec![tmp(list()), named("xs", list())], new_array()),
            ),
        );
        let main = func(free("main"), bytecode(0, body.clone()));
        let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![callee, main]);
        let facts = ProgramEscape::analyze(&program).facts(&program.type_defs, &body, 0);
        assert!(facts.local_is_frame_local(Local(1)));
        assert_eq!(facts.releases(&body), vec![Vec::new(), Vec::new()]);
    }

    fn str_add(left: Operand, right: Operand) -> Rvalue {
        Rvalue::BinaryOp {
            op: BinOp::Add,
            kind: baml_bcu::mir::OperandKind::String,
            left,
            right,
        }
    }

    fn string_facts(
        program: &LinkedMirProgram,
        fid: usize,
    ) -> (super::EscapeFacts, baml_bcu::mir::MirFunctionBody) {
        let escape = ProgramEscape::analyze_strings(program);
        let func = &program.funcs[fid].1.body;
        let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &func.kind else {
            panic!("source function");
        };
        let facts = escape.facts(&program.type_defs, body, func.arity);
        (facts, body.clone())
    }

    #[test]
    fn string_loop_releases_on_concat_and_after_loop() {
        // let s = "";
        // while (cond) { s = s + "chunk"; }
        // s.length()
        let locals = vec![
            tmp(RuntimeTy::Int),
            named("s", RuntimeTy::String),
            tmp(RuntimeTy::Bool),
        ];
        let blocks = vec![
            block(
                0,
                vec![
                    assign(2, Rvalue::Use(boolean(true))),
                    assign(1, Rvalue::Use(crate::testing::string(""))),
                ],
                goto(1),
            ),
            block(1, Vec::new(), branch(2, 2, 3)),
            block(
                2,
                vec![assign(1, str_add(copy(1), crate::testing::string("chunk")))],
                goto(1),
            ),
            block(
                3,
                vec![assign(
                    0,
                    Rvalue::Heap {
                        op: InlineHeapOp::Pure(baml_bcu::mir::PureHeapOp::StringLen),
                        args: vec![copy(1)],
                    },
                )],
                goto(4),
            ),
            ret(4),
        ];
        let main = func(free("main"), bytecode(0, body(locals, blocks)));
        let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![main]);
        let (facts, body) = string_facts(&program, 0);
        assert_eq!(facts.place_state(&local(1)), EscapeState::Frame);
        let plan = facts.string_release_plan(&body);
        assert_eq!(
            plan.concat_masks,
            vec![vec![0, 0], vec![], vec![1], vec![0], vec![]]
        );
        assert!(plan.on_block_entry.iter().all(Vec::is_empty));
        assert_eq!(
            plan.after_statement,
            vec![
                vec![vec![], vec![]],
                vec![],
                vec![vec![]],
                vec![vec![Release::String(Local(1))]],
                vec![],
            ]
        );
    }

    #[test]
    fn returned_string_loop_releases_overwritten_values_but_not_final() {
        // let s = "";
        // while (cond) { let t = s + "chunk"; s = t; }
        // return s
        let locals = vec![
            tmp(RuntimeTy::String),
            named("s", RuntimeTy::String),
            tmp(RuntimeTy::String),
            tmp(RuntimeTy::Bool),
        ];
        let blocks = vec![
            block(
                0,
                vec![
                    assign(3, Rvalue::Use(boolean(true))),
                    assign(1, Rvalue::Use(crate::testing::string(""))),
                ],
                goto(1),
            ),
            block(1, Vec::new(), branch(3, 2, 3)),
            block(
                2,
                vec![
                    assign(2, str_add(copy(1), crate::testing::string("chunk"))),
                    assign(1, Rvalue::Use(copy(2))),
                ],
                goto(1),
            ),
            block(3, vec![assign(0, Rvalue::Use(copy(1)))], Terminator::Return),
        ];
        let main = func(free("main"), bytecode(0, body(locals, blocks)));
        let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![main]);
        let (facts, body) = string_facts(&program, 0);
        assert_eq!(facts.place_state(&local(1)), EscapeState::Thread);
        let plan = facts.string_release_plan(&body);
        assert_eq!(
            plan.concat_masks,
            vec![vec![0, 0], vec![], vec![1, 0], vec![0]]
        );
        assert!(plan.on_block_entry.iter().all(Vec::is_empty));
        assert!(plan.after_statement.iter().flatten().all(Vec::is_empty));
    }

    #[test]
    fn short_and_large_string_literals_and_single_concat() {
        // Short literals emit no release; >= 8 KiB literals are Global;
        // 1-arg ConcatStrings aliases its operand instead of returning fresh.
        let big = "a".repeat(super::STRING_RELEASE_MIN_BYTES);
        let locals = vec![
            tmp(RuntimeTy::Int),
            named("param", RuntimeTy::String),
            named("short_only", RuntimeTy::String),
            named("huge_lit", RuntimeTy::String),
            named("one_arg", RuntimeTy::String),
            named("two_arg", RuntimeTy::String),
        ];
        let str_len = |local_idx: usize| Rvalue::Heap {
            op: InlineHeapOp::Pure(baml_bcu::mir::PureHeapOp::StringLen),
            args: vec![copy(local_idx)],
        };
        let blocks = vec![block(
            0,
            vec![
                assign(2, Rvalue::Use(crate::testing::string("hi"))),
                assign(3, Rvalue::Use(crate::testing::string(&big))),
                assign(4, Rvalue::ConcatStrings(vec![copy(1)])),
                assign(
                    5,
                    Rvalue::ConcatStrings(vec![copy(1), crate::testing::string("!")]),
                ),
                assign(0, str_len(2)),
                assign(0, str_len(3)),
                assign(0, str_len(4)),
                assign(0, str_len(5)),
            ],
            Terminator::Return,
        )];
        let main = func(free("main"), bytecode(1, body(locals, blocks)));
        let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![main]);
        let (facts, body) = string_facts(&program, 0);
        assert_eq!(facts.place_state(&local(3)), EscapeState::Global);
        assert_eq!(facts.place_state(&local(4)), EscapeState::Global);
        assert_eq!(facts.place_state(&local(5)), EscapeState::Frame);
        // Only `two_arg` (_5) is a fresh frame-local string; `short_only` (_2)
        // never receives a fresh allocation and is skipped.
        let plan = facts.string_release_plan(&body);
        assert_eq!(plan.after_statement[0][7], vec![Release::String(Local(5))]);
        assert!(plan.after_statement[0][..7].iter().all(Vec::is_empty));
    }

    #[test]
    fn aliased_string_is_not_released_on_concat() {
        // let a = "x" + "y"; let b = a; a = a + "z"; return b
        let locals = vec![
            tmp(RuntimeTy::String),
            named("a", RuntimeTy::String),
            named("b", RuntimeTy::String),
        ];
        let blocks = vec![block(
            0,
            vec![
                assign(
                    1,
                    str_add(crate::testing::string("x"), crate::testing::string("y")),
                ),
                assign(2, Rvalue::Use(copy(1))),
                assign(1, str_add(copy(1), crate::testing::string("z"))),
                assign(0, Rvalue::Use(copy(2))),
            ],
            Terminator::Return,
        )];
        let main = func(free("main"), bytecode(0, body(locals, blocks)));
        let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![main]);
        let (facts, body) = string_facts(&program, 0);
        let plan = facts.string_release_plan(&body);
        assert_eq!(plan.concat_masks, vec![vec![0, 0, 0, 0]]);
        assert!(plan.on_block_entry.iter().all(Vec::is_empty));
        assert!(plan.after_statement.iter().flatten().all(Vec::is_empty));
    }

    #[test]
    fn string_param_in_struct_does_not_taint_sibling_array_in_objects_mode() {
        // class NamedArray { label: string, items: int[] }
        // fn f(label: string) { let h = NamedArray { label, items: [] }; }
        let cid = TypeDefId::new(0);
        let types = vec![type_def(
            "NamedArray",
            class(&[
                ("label", RuntimeTy::String, TyTemplate::String),
                ("items", list(), TyTemplate::List(Box::new(TyTemplate::Int))),
            ]),
        )];
        let locals = vec![
            tmp(RuntimeTy::Int),
            named("label", RuntimeTy::String),
            named("xs", list()),
            named("h", class_rt(cid)),
        ];
        let blocks = vec![
            block(
                0,
                vec![
                    assign(2, new_array()),
                    assign(3, class_agg(cid, Vec::new(), false, vec![copy(1), copy(2)])),
                ],
                goto(1),
            ),
            ret(1),
        ];
        let main = func(free("f"), bytecode(1, body(locals, blocks)));
        let program = linked_program("escape_test", types, Vec::new(), vec![main]);
        let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &program.funcs[0].1.body.kind else {
            unreachable!();
        };
        // Objects mode keeps `xs` frame-local (no regression from `label`).
        let obj_facts = ProgramEscape::analyze(&program).facts(&program.type_defs, body, 1);
        assert_eq!(obj_facts.place_state(&local(2)), EscapeState::Frame);
        assert!(obj_facts.local_is_frame_local(Local(3)));
        // Strings mode sees `label` came from a parameter, so `h` must NOT
        // release its string fields.
        let str_facts = ProgramEscape::analyze_strings(&program).facts(&program.type_defs, body, 1);
        let plan = str_facts.string_release_plan(body);
        assert!(plan.on_block_entry.iter().all(Vec::is_empty));
        assert!(plan.after_statement.iter().flatten().all(Vec::is_empty));
    }

    #[test]
    fn map_string_key_write_escapes_with_map_while_read_stays_frame_local() {
        let map_ty = RuntimeTy::Map {
            key: Box::new(RuntimeTy::String),
            value: Box::new(RuntimeTy::Int),
        };
        // Write: let k = "a" + "b"; let m = {}; m[k] = 1; return m
        let write_fn = func(
            free("writes"),
            bytecode(
                0,
                body(
                    vec![
                        tmp(map_ty.clone()),
                        named("k", RuntimeTy::String),
                        named("m", map_ty.clone()),
                    ],
                    vec![block(
                        0,
                        vec![
                            assign(
                                1,
                                str_add(crate::testing::string("a"), crate::testing::string("b")),
                            ),
                            assign(
                                2,
                                Rvalue::Map(TyTemplate::String, TyTemplate::Int, Vec::new()),
                            ),
                            baml_bcu::mir::Statement {
                                kind: StatementKind::Assign {
                                    destination: Place::Index {
                                        base: Box::new(local(2)),
                                        index: Local(1),
                                        kind: baml_bcu::mir::IndexKind::Map,
                                    },
                                    value: Rvalue::Use(int(1)),
                                },
                                span: None,
                            },
                            assign(0, Rvalue::Use(copy(2))),
                        ],
                        Terminator::Return,
                    )],
                ),
            ),
        );
        // Read: let k = "a" + "b"; let m = {}; let v = m[k]; return m
        let read_fn = func(
            free("reads"),
            bytecode(
                0,
                body(
                    vec![
                        tmp(map_ty.clone()),
                        named("k", RuntimeTy::String),
                        named("m", map_ty),
                        tmp(RuntimeTy::Int),
                    ],
                    vec![block(
                        0,
                        vec![
                            assign(
                                1,
                                str_add(crate::testing::string("a"), crate::testing::string("b")),
                            ),
                            assign(
                                2,
                                Rvalue::Map(TyTemplate::String, TyTemplate::Int, Vec::new()),
                            ),
                            assign(
                                3,
                                Rvalue::Use(Operand::Copy(Place::Index {
                                    base: Box::new(local(2)),
                                    index: Local(1),
                                    kind: baml_bcu::mir::IndexKind::Map,
                                })),
                            ),
                            assign(0, Rvalue::Use(copy(2))),
                        ],
                        Terminator::Return,
                    )],
                ),
            ),
        );
        let program = linked_program(
            "escape_test",
            Vec::new(),
            Vec::new(),
            vec![write_fn, read_fn],
        );
        let (write_facts, _) = string_facts(&program, 0);
        assert_eq!(write_facts.place_state(&local(1)), EscapeState::Thread);
        let (read_facts, _) = string_facts(&program, 1);
        assert_eq!(read_facts.place_state(&local(1)), EscapeState::Frame);
    }
}
