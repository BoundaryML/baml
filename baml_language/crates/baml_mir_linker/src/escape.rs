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

use baml_bcu::{
    FuncId, LocalFunc, LocalTypeDecl, LocalTypeDef, TypeDefId,
    mir::{
        AggregateKind, BasicBlock, BlockId, BuiltinKind, CallEscapeEffect, CellId, Constant,
        HeapEscapeEffect, HeapEscapeReturn, IndexKind, IntrinsicOp, Local, MirFunction,
        MirFunctionBody, MirFunctionKind, MirVisitor, NATIVE_ESCAPE_EFFECTS, Operand, Place,
        PlaceUse, RuntimeTy, Rvalue, StatementKind, Terminator, passes::count_local_defs,
    },
};
use baml_type::Literal;

use crate::{
    optimize::{Liveness, for_each_read_local_in_statement, predecessors},
    types::{LinkedMirProgram, PackageIdx},
};

/// How far an object can travel from the invocation that names it. Ordered:
/// each state allows everything the ones before it allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum EscapeState {
    #[default]
    Frame,
    Thread,
    /// May be reachable from another thread, or was not allocated by this
    /// invocation.
    Global,
}

/// Parameters past this many are treated as escaping: a node records the
/// parameters it holds as a bit mask.
pub const MASKED_PARAMS: usize = 64;

/// How much of a value may become reachable from another thread. Ordered:
/// each covers the ones before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Shared {
    #[default]
    Nothing,
    /// Something the value holds.
    Contents,
    /// The value, and all it holds with it.
    Whole,
}

/// What a function does with one argument and everything reachable from it.
///
/// A flow says that the argument meets its target, not at what depth: the
/// result may be the argument, an element of it, or hold it. A caller applying
/// a flow therefore merges every level of both sides before joining them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ParamFlow {
    /// What of the argument may become reachable from another thread.
    pub leaks: Shared,
    pub to_return: bool,
    /// One object may sit at several depths of the argument: the caller must
    /// not tell its levels apart.
    pub levels_merged: bool,
    /// Bit `j`: the argument may share an object with the contents of another
    /// argument `j`.
    pub into_params: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FnEscapeSummary {
    pub params: Box<[ParamFlow]>,
    /// What of the result may be an object that is not fresh: one from a
    /// global, an unknown call, or another thread. An argument flowing to the
    /// result is [`ParamFlow::to_return`] instead.
    pub returns_shared: Shared,
    pub result_levels_merged: bool,
}

impl FnEscapeSummary {
    fn bottom(arity: usize) -> Self {
        Self {
            params: vec![ParamFlow::default(); arity].into_boxed_slice(),
            returns_shared: Shared::Nothing,
            result_levels_merged: false,
        }
    }

    fn join(&self, other: &Self) -> Self {
        Self {
            params: self
                .params
                .iter()
                .zip(other.params.iter())
                .map(|(a, b)| ParamFlow {
                    leaks: a.leaks.max(b.leaks),
                    to_return: a.to_return | b.to_return,
                    levels_merged: a.levels_merged | b.levels_merged,
                    into_params: a.into_params | b.into_params,
                })
                .collect(),
            returns_shared: self.returns_shared.max(other.returns_shared),
            result_levels_merged: self.result_levels_merged | other.result_levels_merged,
        }
    }
}

/// Program-level facts the per-body analysis reads: what a call of each
/// function does with its arguments.
pub struct ProgramEscape {
    /// The effect of each function that is one operation: a function written
    /// in Rust, and one whose body only runs a heap op on its parameters. More
    /// precise than a summary, which says nothing about types, depths, or the
    /// caller's key types.
    effects: Vec<Option<CallEscapeEffect>>,
    summaries: Vec<Option<FnEscapeSummary>>,
    drain_pending_drops_fn: Option<FuncId>,
}

impl ProgramEscape {
    pub fn analyze(program: &LinkedMirProgram) -> Self {
        let mut escape = Self::without_summaries(program);
        escape.summarize(&program.type_defs, &program.funcs, |_| true);
        escape
    }

    /// The effects of the functions `program` has from Rust, and no summaries:
    /// every call to a source function is opaque until [`Self::summarize`]
    /// runs.
    pub(crate) fn without_summaries(program: &LinkedMirProgram) -> Self {
        let mut drain_pending_drops_fn = None;
        let effects = program
            .funcs
            .iter()
            .enumerate()
            .map(|(index, (pkg, lf))| {
                let is_baml_pkg = matches!(
                    program.packages[pkg.as_usize()].kind,
                    crate::PackageKind::Language(baml_base::LangPackage::Baml)
                );
                if is_baml_pkg
                    && let baml_bcu::FuncKey::Free(name) = &lf.key
                    && name.namespace().is_empty()
                {
                    match name.name().as_str() {
                        // Deterministic drop runs synchronously on the current
                        // thread; any finalizable/closure/handle values already
                        // marked their drop-reachable state as shared at
                        // construction.
                        "_drop_dynamic" if lf.body.arity == 1 => {
                            return Some(CallEscapeEffect {
                                arity: 1,
                                effect: HeapEscapeEffect::READS,
                            });
                        }
                        "_drain_pending_drops" if lf.body.arity == 0 => {
                            drain_pending_drops_fn =
                                Some(FuncId::new(u32::try_from(index).unwrap()));
                        }
                        _ => {}
                    }
                }
                match &lf.body.kind {
                    MirFunctionKind::Builtin {
                        kind: BuiltinKind::Vm,
                        native_key__vm_only: Some(key),
                        ..
                    } => NATIVE_ESCAPE_EFFECTS
                        .iter()
                        .find(|(name, _)| name == key)
                        .map(|&(_, effect)| effect),
                    _ => None,
                }
            })
            .collect();
        Self {
            effects,
            summaries: Vec::new(),
            drain_pending_drops_fn,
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
            // A function that never calls itself reads only settled summaries.
            let recursive = match component[..] {
                [only] => graph.edges[only].contains(&only),
                _ => true,
            };
            component.retain(|&fid| {
                let (pkg, func) = &funcs[fid];
                is_final(*pkg)
                    && matches!(&func.body.kind, MirFunctionKind::Bytecode(body) if !body.blocks.is_empty())
            });
            for &fid in &component {
                if self.effects[fid].is_none()
                    && let Some(effect) =
                        single_op_effect(&funcs[fid].1.body, self.drain_pending_drops_fn)
                {
                    self.effects[fid] = Some(effect);
                }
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
                if !changed || !recursive {
                    break;
                }
            }
        }
    }

    pub fn summary(&self, fid: FuncId) -> Option<&FnEscapeSummary> {
        self.summaries.get(fid.as_usize())?.as_ref()
    }

    pub fn facts(
        &self,
        type_defs: &[(PackageIdx, LocalTypeDef)],
        body: &MirFunctionBody,
        arity: usize,
    ) -> EscapeFacts {
        let types = LocalTypes {
            type_defs,
            body,
            arity,
        };
        let mut graph = Graph::new(body.locals.len(), &types);

        graph.mark(0, EscapeState::Thread);
        for param in 1..=arity.min(body.locals.len().saturating_sub(1)) {
            if param <= MASKED_PARAMS {
                graph.params[param] |= 1 << (param - 1);
            } else {
                graph.mark(param, EscapeState::Global);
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
                if let Some(CallEscapeEffect { effect, .. }) = fid
                    .filter(|_| positional)
                    .and_then(|fid| self.effects.get(fid.as_usize()).copied().flatten())
                    .filter(|call| effect_applies(types, call.effect, call.arity, values))
                {
                    let result = graph.apply_effect(effect, values);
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
            Terminator::CallDynamic {
                callee,
                kind,
                destination,
                ..
            } => {
                graph.leak(callee);
                match kind {
                    baml_bcu::mir::DynamicCallKind::Named {
                        args_map,
                        allow_coercion,
                        ret_ty,
                    } => {
                        graph.leak(args_map);
                        graph.leak(allow_coercion);
                        if let Some(rt) = ret_ty {
                            graph.leak(rt);
                        }
                    }
                    baml_bcu::mir::DynamicCallKind::Positional {
                        args_array,
                        marks_array,
                    } => {
                        graph.leak(args_array);
                        graph.leak(marks_array);
                    }
                }
                graph.write_shared(destination);
            }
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
                    && effect_applies(types, effect, op.value_arity(), args)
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
            Terminator::Phase(never) => match *never {},
        }
    }
}

/// The effect of a function whose whole body runs one heap op on its
/// parameters, in order, and returns the result: calling it is running the op.
fn single_op_effect(func: &MirFunction, drain_fn: Option<FuncId>) -> Option<CallEscapeEffect> {
    let MirFunctionKind::Bytecode(body) = &func.kind else {
        return None;
    };
    let is_borrow_tag_op = |op: baml_bcu::mir::InlineHeapOp| {
        matches!(
            op,
            baml_bcu::mir::InlineHeapOp::Pure(
                baml_bcu::mir::PureHeapOp::MarkBorrowed | baml_bcu::mir::PureHeapOp::ClearBorrowed
            )
        )
    };
    let is_identity_on_return_slice = |stmts: &[baml_bcu::mir::Statement]| match stmts {
        [] => true,
        [stmt] => matches!(
            &stmt.kind,
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Heap { op, args },
            } if is_borrow_tag_op(*op)
                && matches!(
                    args.as_slice(),
                    [Operand::Copy(Place::Local(Local(0))) | Operand::Move(Place::Local(Local(0)))]
                )
        ),
        [first, second] => matches!(
            (&first.kind, &second.kind),
            (
                StatementKind::Assign {
                    destination: Place::Local(tmp),
                    value: Rvalue::Heap { op, args },
                },
                StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(
                        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                    ),
                },
            ) if is_borrow_tag_op(*op)
                && src == tmp
                && matches!(
                    args.as_slice(),
                    [Operand::Copy(Place::Local(Local(0))) | Operand::Move(Place::Local(Local(0)))]
                )
        ),
        _ => false,
    };
    let is_return_block = |block_id: BlockId| {
        body.blocks.get(block_id.0).is_some_and(|block| {
            is_identity_on_return_slice(&block.statements)
                && matches!(block.terminator, Some(Terminator::Return))
        })
    };
    let is_rethrow_block = |block_id: BlockId| {
        body.blocks.get(block_id.0).is_some_and(|block| {
            block.statements.is_empty()
                && matches!(block.terminator, Some(Terminator::Rethrow { .. }))
        })
    };
    let is_drain_trampoline = |block_id: BlockId, ends_with: &dyn Fn(BlockId) -> bool| -> bool {
        if ends_with(block_id) {
            return true;
        }
        let Some(drain_fn) = drain_fn else {
            return false;
        };
        let Some(block) = body.blocks.get(block_id.0) else {
            return false;
        };
        let [stmt] = block.statements.as_slice() else {
            return false;
        };
        let StatementKind::Assign {
            destination: Place::Local(flag),
            value:
                Rvalue::Heap {
                    op:
                        baml_bcu::mir::InlineHeapOp::InPlaceMut(
                            baml_bcu::mir::InPlaceMutHeapOp::HasPendingDrops,
                        ),
                    args,
                },
        } = &stmt.kind
        else {
            return false;
        };
        if !args.is_empty() {
            return false;
        }
        let Some(Terminator::Branch {
            condition: Operand::Copy(Place::Local(cond)) | Operand::Move(Place::Local(cond)),
            then_block,
            else_block,
        }) = &block.terminator
        else {
            return false;
        };
        if cond != flag || !ends_with(*else_block) {
            return false;
        }
        let Some(drain_bb) = body.blocks.get(then_block.0) else {
            return false;
        };
        drain_bb.statements.is_empty()
            && matches!(
                &drain_bb.terminator,
                Some(Terminator::Call {
                    callee: Operand::Constant(Constant::Function(fid)),
                    args,
                    target,
                    ..
                }) if *fid == drain_fn && args.is_empty() && ends_with(*target)
            )
    };
    let returns = |block_id: BlockId| is_drain_trampoline(block_id, &is_return_block);
    let benign_unwind =
        |unwind: Option<BlockId>| unwind.is_none_or(|u| is_drain_trampoline(u, &is_rethrow_block));

    let BasicBlock {
        statements,
        terminator,
        unwind,
        ..
    } = body.blocks.get(body.entry.0)?;
    if !benign_unwind(*unwind) {
        return None;
    }
    let (effect, destination, args) = match (&statements[..], terminator.as_ref()?) {
        (
            [],
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind,
                ..
            },
        ) if type_args.is_empty() && returns(*target) && benign_unwind(*unwind) => {
            (op.escape_effect()?, destination, args)
        }
        ([statement, rest @ ..], end) if is_identity_on_return_slice(rest) => {
            let StatementKind::Assign {
                destination,
                value: Rvalue::Heap { op, args },
            } = &statement.kind
            else {
                return None;
            };
            let ends = match end {
                Terminator::Return => true,
                Terminator::Goto { target } => returns(*target),
                _ => false,
            };
            ends.then_some((op.escape_effect()?, destination, args))?
        }
        _ => return None,
    };
    let on_parameters = args.len() == func.arity
        && args.iter().enumerate().all(|(index, arg)| {
            let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = arg
            else {
                return false;
            };
            local.0 == index + 1 && !body.locals[local.0].is_captured
        });
    (on_parameters && *destination == Place::Local(Local(0))).then_some(CallEscapeEffect {
        arity: func.arity,
        effect,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    Array(Local),
    /// The arrays in the fields of the object the local holds.
    FieldsOf(Local),
}

impl Release {
    pub fn local(self) -> Local {
        match self {
            Self::Array(local) | Self::FieldsOf(local) => local,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EscapeFacts {
    local_node: Vec<usize>,
    /// Per node: the node every field and element of its objects belongs to.
    contents: Vec<Option<usize>>,
    /// Per node: the farthest its objects may travel, ignoring where they
    /// came from.
    sink: Vec<EscapeState>,
    /// Per node: the parameters its objects may come from, as a mask (bit
    /// `i` for parameter `_{i+1}`).
    params: Vec<u64>,
}

impl EscapeFacts {
    /// How far the object `place` evaluates to can travel. An object from a
    /// parameter is [`EscapeState::Global`]: the caller decides.
    fn place_state(&self, place: &Place) -> EscapeState {
        self.object_node(place)
            .map_or(EscapeState::Global, |node| self.node_state(node))
    }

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
        let blocks = body.blocks.len();
        let mut releases = vec![Vec::new(); blocks];
        let is_array = |local: usize| matches!(body.locals[local].ty, RuntimeTy::List(_));
        let array_nodes: Vec<usize> = (0..body.locals.len())
            .filter(|&local| is_array(local))
            .map(|local| self.local_node[local])
            .collect();
        let candidates: Vec<(Release, usize)> = (1..body.locals.len())
            .filter(|&local| {
                !body.locals[local].is_captured && self.local_is_frame_local(Local(local))
            })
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
            return releases;
        }

        let mut holders: Vec<Vec<usize>> = vec![Vec::new(); self.contents.len()];
        for (local, &node) in self.local_node.iter().enumerate() {
            for reached in self.chain(node) {
                holders[reached].push(local);
            }
        }
        let live = Liveness::of(body);
        let predecessors = predecessors(body);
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
                for (release, _) in &candidates {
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
            Place::Local(local) | Place::Deref(CellId::Local(local)) => {
                self.local_node.get(local.0).copied()
            }
            Place::Field { base, .. } | Place::Index { base, .. } => {
                self.contents[self.object_node(base)?]
            }
            Place::Capture(_) | Place::Deref(CellId::Capture(_)) => None,
        }
    }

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

    fn summary(&self, arity: usize) -> FnEscapeSummary {
        let returned = self.local_node.first().copied();
        let returned_params = returned.map_or(0, |node| {
            self.chain(node)
                .fold(0, |mask, node| mask | self.params[node])
        });
        // A node passes what it shares down to its contents.
        let shared = |node: usize| {
            let is_shared = |node: usize| self.sink[node] == EscapeState::Global;
            if is_shared(node) {
                Shared::Whole
            } else if self.chain(node).any(is_shared) {
                Shared::Contents
            } else {
                Shared::Nothing
            }
        };
        let param_nodes: Vec<Option<usize>> = (1..=arity)
            .map(|param| self.local_node.get(param).copied())
            .collect();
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
                        leaks: Shared::Whole,
                        to_return: true,
                        levels_merged: true,
                        into_params: 0,
                    };
                }
                let bit = 1u64 << index;
                ParamFlow {
                    leaks: shared(node),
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
            returns_shared: returned.map_or(Shared::Nothing, shared),
            result_levels_merged: returned.is_some_and(|node| self.levels_merged(node)),
        }
    }
}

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

    fn components(&self) -> Vec<Vec<usize>> {
        const UNVISITED: usize = usize::MAX;
        let n = self.edges.len();
        let mut index = vec![UNVISITED; n];
        let mut low = vec![0; n];
        let mut on_stack = vec![false; n];
        let mut stack = Vec::new();
        let mut components = Vec::new();
        let mut next_index = 0;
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

/// Whether `effect` says all an operation does with `args`: one that compares
/// keys or arguments may run user code, unless their types rule that out.
fn effect_applies(
    types: &LocalTypes<'_>,
    effect: HeapEscapeEffect,
    arity: usize,
    args: &[Operand],
) -> bool {
    if args.len() != arity {
        return false;
    }
    let Some(receiver) = args.first() else {
        return false;
    };
    let compares_plain_keys = || match receiver {
        Operand::Copy(receiver) | Operand::Move(receiver) => types.primitive_map_keys(receiver),
        Operand::Constant(_) => false,
    };
    (!effect.compares_keys || compares_plain_keys())
        && (!effect.compares_args || args.iter().any(|arg| types.immutable_operand(arg)))
}

struct LocalTypes<'a> {
    type_defs: &'a [(PackageIdx, LocalTypeDef)],
    body: &'a MirFunctionBody,
    arity: usize,
}

impl<'a> LocalTypes<'a> {
    fn may_finalize(&self, class: TypeDefId) -> bool {
        match self.type_defs.get(class.as_usize()) {
            Some((_, td)) => match &td.decl {
                LocalTypeDecl::Class(cls) => cls.drop_hook.is_some(),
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
            Place::Deref(CellId::Local(local)) => Some(&self.body.locals[local.0].ty),
            _ => None,
        }
    }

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

    /// Whether `operand` is a value that cannot change, by its type or by
    /// that of the value its local was widened from.
    fn immutable_operand(&self, operand: &Operand) -> bool {
        let mut operand = operand;
        // Each step follows a local's only definition: more steps than locals
        // would be a loop of copies.
        for _ in 0..=self.body.locals.len() {
            let place = match operand {
                Operand::Constant(constant) => {
                    return !matches!(constant, Constant::GlobalItem(_));
                }
                Operand::Copy(place) | Operand::Move(place) => place,
            };
            if self.immutable(place) {
                return true;
            }
            let Place::Local(local) = place else {
                return false;
            };
            let Some(source) = self.only_source(*local) else {
                return false;
            };
            operand = source;
        }
        false
    }

    /// The value `local` always holds, when it is a copy of one: `local` has
    /// one definition, a plain copy or a change of type.
    fn only_source(&self, local: Local) -> Option<&'a Operand> {
        if local.0 <= self.arity
            || self.body.locals[local.0].is_captured
            || count_local_defs(self.body)[local.0] != 1
        {
            return None;
        }
        self.body
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| match &statement.kind {
                StatementKind::Assign {
                    destination: Place::Local(assigned),
                    value: Rvalue::Use(source) | Rvalue::Widen(source) | Rvalue::Narrow(source),
                } if *assigned == local => Some(source),
                _ => None,
            })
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

struct MapKeys<'g, 'a>(&'g mut Graph<'a>);

impl<'m> MirVisitor<'m> for MapKeys<'_, '_> {
    fn visit_place(&mut self, place: &'m Place, _use: PlaceUse) -> ControlFlow<Infallible> {
        self.0.map_keys(place);
        ControlFlow::Continue(())
    }
}

struct Graph<'a> {
    types: &'a LocalTypes<'a>,
    parent: Vec<usize>,
    contents: Vec<Option<usize>>,
    sink: Vec<EscapeState>,
    params: Vec<u64>,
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
            locals,
        }
    }

    fn fresh(&mut self) -> usize {
        let node = self.parent.len();
        self.parent.push(node);
        self.contents.push(None);
        self.sink.push(EscapeState::Frame);
        self.params.push(0);
        node
    }

    fn shared(&mut self) -> usize {
        let node = self.fresh();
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

    fn share(&mut self, node: usize, shared: Shared) {
        let node = match shared {
            Shared::Nothing => return,
            Shared::Contents => self.contents_of(Some(node)),
            Shared::Whole => node,
        };
        self.mark(node, EscapeState::Global);
    }

    fn contents_of(&mut self, node: Option<usize>) -> usize {
        let Some(node) = node else {
            return self.shared();
        };
        let root = self.find(node);
        if let Some(contents) = self.contents[root] {
            return self.find(contents);
        }
        let contents = self.fresh();
        self.contents[root] = Some(contents);
        contents
    }

    fn operand(&mut self, operand: &Operand) -> Option<usize> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                (!self.types.immutable(place)).then(|| self.read(place))
            }
            Operand::Constant(constant) => match constant {
                Constant::Int(_)
                | Constant::Float(_)
                | Constant::Bool(_)
                | Constant::Null
                | Constant::OmittedArg
                | Constant::Bigint(_)
                | Constant::String(_)
                | Constant::Function(_)
                | Constant::GenericFunction { .. }
                | Constant::GlobalInitializer(_)
                | Constant::EnumVariant { .. } => None,
                Constant::GlobalItem(_) => Some(self.shared()),
            },
        }
    }

    fn read(&mut self, place: &Place) -> usize {
        match place {
            Place::Local(local) | Place::Deref(CellId::Local(local)) => local.0,
            Place::Field { base, .. } | Place::Index { base, .. } => {
                let inner = self.read(base);
                self.contents_of(Some(inner))
            }
            Place::Capture(_) | Place::Deref(CellId::Capture(_)) => self.shared(),
        }
    }

    fn map_keys(&mut self, place: &Place) {
        let (Place::Field { base, .. } | Place::Index { base, .. }) = place else {
            return;
        };
        if let Place::Index {
            index,
            kind: IndexKind::Map,
            ..
        } = place
            && let Some(key) = self.operand(&Operand::Copy(Place::Local(*index)))
        {
            let map = self.read(base);
            let contents = self.contents_of(Some(map));
            self.map_key(contents, Some(key));
        }
        self.map_keys(base);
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
        if !self.types.immutable(place) {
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
        let result = self.fresh();
        self.share(result, summary.returns_shared);
        if summary.result_levels_merged {
            self.collapse(result);
        }
        for (flow, &node) in summary.params.iter().zip(&nodes) {
            let Some(node) = node else {
                continue;
            };
            self.share(node, flow.leaks);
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
            StatementKind::Nop | StatementKind::FreshCell { .. } => {}
            StatementKind::Intrinsic { op, args } => match op {
                IntrinsicOp::ApplyTraceHook => {
                    for arg in args {
                        self.leak(arg);
                    }
                }
                IntrinsicOp::BindType { .. } | IntrinsicOp::BuiltinTraceHook(_) => {}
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
            StatementKind::Phase(never) => match *never {},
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
                    let key = self.operand(key);
                    let value = self.operand(value);
                    self.map_key(contents, key);
                    self.flow(Some(contents), value);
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
                // `drop`: only `finalizable` tells there.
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
            Rvalue::MakeClosure { captures, .. } => {
                for capture in captures {
                    self.leak(capture);
                }
                Some(self.shared())
            }
            Rvalue::MakeVirtualFunction { .. }
            | Rvalue::MakeGenericFunction { .. }
            | Rvalue::LoadType { .. }
            | Rvalue::Site(_)
            | Rvalue::PackageConst(_)
            | Rvalue::TraceHookSettings { .. } => Some(self.shared()),
            Rvalue::Heap { op, args } => {
                if let Some(effect) = op.escape_effect()
                    && effect_applies(self.types, effect, op.value_arity(), args)
                {
                    self.apply_effect(effect, args)
                } else {
                    for arg in args {
                        self.leak(arg);
                    }
                    Some(self.shared())
                }
            }
            Rvalue::BinaryOp { .. }
            | Rvalue::UnaryOp { .. }
            | Rvalue::Convert { .. }
            | Rvalue::Discriminant(_)
            | Rvalue::TypeTag(_)
            | Rvalue::Len(_)
            | Rvalue::IsType { .. }
            | Rvalue::IsTypeTag { .. }
            | Rvalue::IsOmitted(_)
            | Rvalue::ConcatStrings(_)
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
            HeapEscapeReturn::Receiver => receiver,
            HeapEscapeReturn::Element => contents,
            HeapEscapeReturn::BoxReceiver => {
                let boxed = self.fresh();
                let boxed_contents = Some(self.contents_of(Some(boxed)));
                self.flow(boxed_contents, receiver);
                Some(boxed)
            }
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
        for node in 0..nodes {
            let root = roots[node];
            if let Some(inner) = self.contents[node] {
                contents[root] = Some(roots[inner]);
            }
            sink[root] = sink[root].max(self.sink[node]);
            params[root] |= self.params[node];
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
        }
    }
}

#[cfg(test)]
mod tests {
    use baml_bcu::{
        FuncId, GlobalId, TypeDefId,
        mir::{
            BasicBlock, BinOp, InPlaceMutAllocHeapOp, InlineHeapOp, Local, LocalDecl, Operand,
            Place, RuntimeTy, Rvalue, StatementKind, Terminator, TyTemplate,
        },
    };

    use super::{EscapeState, ProgramEscape, Release, Shared};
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

    fn program(callers: Vec<baml_bcu::LocalFunc>) -> LinkedMirProgram {
        let one_list = || vec![tmp(RuntimeTy::Null), named("xs", list())];
        let mut funcs = vec![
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
            func(
                free("id"),
                bytecode(
                    1,
                    returns(vec![tmp(list()), named("xs", list())], Rvalue::Use(copy(1))),
                ),
            ),
            func(
                free("make"),
                bytecode(0, returns(vec![tmp(list())], new_array())),
            ),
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
        assert_eq!(
            escape.summary(PING).expect("summarized").params[0].leaks,
            Shared::Whole
        );
        assert_eq!(
            escape.summary(PONG).expect("summarized").params[0].leaks,
            Shared::Whole
        );
        assert_eq!(
            escape.summary(KEEP).expect("summarized").params[0].leaks,
            Shared::Nothing
        );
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
        assert_eq!(summary.params[0].leaks, Shared::Whole);
    }

    #[test]
    fn a_parameter_is_never_local_to_its_callee() {
        let program = program(Vec::new());
        assert_eq!(
            states(&program, KEEP.as_usize(), &[1]),
            vec![(EscapeState::Global, false)]
        );
    }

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

    /// `f(xs) { GLOBAL = xs[0] }` shares what its argument holds, and `f(xs) {
    /// GLOBAL = xs }` the argument too.
    #[test]
    fn a_leaked_element_does_not_share_its_array() {
        let leaks = |leaked: Operand| {
            let leaker = func(
                free("leaker"),
                bytecode(
                    1,
                    body(
                        vec![
                            tmp(RuntimeTy::Null),
                            named("xs", nested()),
                            named("i", RuntimeTy::Int),
                        ],
                        vec![block(
                            0,
                            vec![
                                assign(2, Rvalue::Use(int(0))),
                                stmt(StatementKind::StoreGlobal {
                                    global: GlobalId::new(0),
                                    value: leaked,
                                }),
                            ],
                            Terminator::Return,
                        )],
                    ),
                ),
            );
            // main() { inner = []; outer = [inner]; leaker(outer) }
            let main = func(
                free("main"),
                bytecode(
                    0,
                    body(
                        vec![
                            tmp(RuntimeTy::Null),
                            named("inner", list()),
                            named("outer", nested()),
                        ],
                        vec![
                            block(
                                0,
                                vec![
                                    assign(1, new_array()),
                                    assign(2, Rvalue::Array(TyTemplate::Int, vec![copy(1)])),
                                ],
                                call(FuncId::new(1), vec![copy(2)], 0, 1),
                            ),
                            ret(1),
                        ],
                    ),
                ),
            );
            let program = linked_program("escape_test", Vec::new(), Vec::new(), vec![main, leaker]);
            thread_local(&program, 0, &[1, 2])
        };
        assert_eq!(
            leaks(Operand::Copy(index(Place::Local(Local(1)), 2))),
            vec![false, true]
        );
        assert_eq!(leaks(copy(1)), vec![false, false]);
    }

    #[test]
    fn a_pruned_callee_stays_opaque() {
        let mut program = program(Vec::new());
        let mut active = vec![true; program.funcs.len()];
        active[LEAK.as_usize()] = false;
        crate::prune_inactive_function_bodies(&mut program, &active);
        let escape = ProgramEscape::analyze(&program);
        assert!(escape.summary(LEAK).is_none());
        assert_eq!(
            escape.summary(PONG).expect("summarized").params[0].leaks,
            Shared::Whole
        );
    }

    #[test]
    fn a_field_of_a_finalizable_instance_is_shared() {
        for finalizable in [false, true] {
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
                assert_eq!(
                    escape.summary(fid).expect("summarized").params[0].leaks,
                    Shared::Whole
                );
            }
        }
    }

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

    fn releases(locals: Vec<LocalDecl>, blocks: Vec<BasicBlock>) -> Vec<Vec<Release>> {
        let body = body(locals, blocks);
        let main = func(free("main"), bytecode(0, body.clone()));
        let program = program(vec![main]);
        ProgramEscape::analyze(&program)
            .facts(&program.type_defs, &body, 0)
            .releases(&body)
    }

    fn push_to_1() -> baml_bcu::mir::Statement {
        assign(4, push(copy(1), copy(4)))
    }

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
        for second in [Rvalue::Use(copy(1)), array_of(vec![copy(1)])] {
            let read_other = assign(4, push(copy(2), int(0)));
            let dead = loop_then(second, vec![read_other]);
            assert!(dead.iter().all(Vec::is_empty), "{dead:?}");
        }
    }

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
        let dead = held_through_loop(call(MAKE, Vec::new(), 5, 2));
        assert_eq!(dead[4], vec![Release::Array(Local(2))]);
    }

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
}
