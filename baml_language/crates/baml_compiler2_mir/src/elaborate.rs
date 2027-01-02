//! Stage 3: Pure MIR-to-MIR drop, borrow-marking, defer, scope, and closure
//! elaboration (`CheckedPreMir` -> `MirBody<RuntimeMir>`).
//!
//! **STRICT ARCHITECTURAL CONTRACT**:
//! - Takes ZERO `&ExprBody` parameter.
//! - Takes ZERO `ExprId`/`StmtId`/`PatId` side-tables (reads `binding_lifetimes`
//!   exclusively from `CheckedPreMir::into_parts()` and spans exclusively from
//!   `Option<&AstSourceMap>` for `BorrowLocation -> BcuSpan` translation).
//! - Returns `MirBody<RuntimeMir>` (`Infallible` `PhaseStmt` and `PhaseTerm`,
//!   `LocalMeta = ()`) ready for optimization, BCU emission, and codegen.

use baml_base::{Name, Span};
use baml_bcu::mir::{
    AccessMode, AggregateKind, AllocHeapOp, BasicBlock, BinOp, BlockId, CallHeapOp, CellId,
    Constant, DynamicCallKind, FallibleHeapOp, InPlaceMutAllocHeapOp, InPlaceMutHeapOp, IndexKind,
    InlineHeapOp, Landing, Local, LocalDecl, LocalKind, MirBody, MirPhase, Operand, OperandKind,
    Place, PureHeapOp, RuntimeMir, RuntimeTy as BcuRuntimeTy, Rvalue, Statement, StatementKind,
    Terminator, TyTemplate, cfg,
};
use baml_compiler2_ast::{AstSourceMap, CaptureMode};
use baml_compiler2_borrowck::{
    BindingLevel, BindingLifetimeInfo, BorrowLocation, CheckedPreMir, ConstructKind, LendKind,
    PreLocalMeta, PreMir, PreOperand, PreStmt, PreTerm,
};
use baml_compiler2_hir::{
    body::BodyOwnerId,
    loc::{DeclRef, FunctionLoc},
};
use baml_compiler2_hir_ty::{
    callable::lang_function,
    extern_loc::{ClassRef, FunctionRef},
    facts::Facts,
    layout,
};
use baml_type::{DeclName, ParamTy, Ty as Tir2Ty};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    BcuSpan, DeclRuntimeTy, InlineCallee, MirFunction, MirInternalError, ModuleInterner,
    RuntimeLowering, SyntheticKind,
    borrow_ctx::PreMirMeta,
    builder::MirBuilder,
    lower::{frame_type_param_names, tir2_to_template, type_test_of},
    optimize,
};

/// Context supplied to Stage 3 [`elaborate_drops`].
///
/// Strictly free of `&ExprBody` and AST node side-tables.
pub(crate) struct ElaborateCtx<'a, 'db> {
    pub db: &'db dyn crate::Db,
    pub interner: &'a mut ModuleInterner<'db>,
    pub file: baml_base::SourceFile,
    pub owner: BodyOwnerId<'db>,
    pub source_map: Option<&'db AstSourceMap>,
    pub enclosing_function: Option<FunctionLoc<'db>>,
    pub enclosing_generic_params: Vec<ParamTy>,
    pub opt: crate::OptLevel,
    pub meta: PreMirMeta,
    pub lambdas_out: Vec<MirFunction>,
    pub callee: InlineCallee,
    /// When elaborating a `Once` / `spawn` closure that owns `|own ...|` droppable captures,
    /// maps `(val_cap_idx -> (flag_cap_idx, ty))`.
    pub owned_capture_flags: FxHashMap<usize, (usize, DeclRuntimeTy)>,
}

/// Pure MIR-to-MIR Stage 3 elaboration: transforms a borrow-checked, borrow-closed
/// [`CheckedPreMir`] into finalized [`MirBody<RuntimeMir>`].
pub(crate) fn elaborate_drops(
    checked: CheckedPreMir,
    ctx: &mut ElaborateCtx<'_, '_>,
) -> Result<MirBody<RuntimeMir>, MirInternalError> {
    let (pre_body, binding_lifetimes) = checked.into_parts();
    elaborate_drops_body(pre_body, binding_lifetimes, ctx)
}

fn elaborate_drops_body(
    pre_body: MirBody<PreMir>,
    binding_lifetimes: FxHashMap<baml_compiler2_ast::ExprId, BindingLifetimeInfo>,
    ctx: &mut ElaborateCtx<'_, '_>,
) -> Result<MirBody<RuntimeMir>, MirInternalError> {
    ctx.lambdas_out
        .extend(std::mem::take(&mut ctx.meta.prebuilt_lambdas));
    let root = ctx.file.source_root(ctx.db);
    let facts = Facts::new(ctx.db, root);
    let mut elab = Elaborator::new(ctx, facts, pre_body, binding_lifetimes);
    let mut body = elab.run()?;
    optimize::insert_pending_drop_drains(elab.ctx.interner, elab.ctx.enclosing_function, &mut body);
    Ok(body)
}

#[derive(Clone)]
struct ActiveCleanupEntry {
    kind: CleanupKind,
    defining_unwind: Option<BlockId>,
}

#[derive(Clone)]
enum CleanupKind {
    Defer(u32),
    Scope { scope_id: u32, tasks_local: Local },
}

#[derive(Clone)]
enum DynamicCallCleanup {
    Named {
        args_map: Local,
        args_map_ty: DeclRuntimeTy,
        once_callee: Option<Place>,
    },
    Positional {
        args_array: Local,
        marks_array: Local,
        once_callee: Option<Place>,
    },
}

impl DynamicCallCleanup {
    fn once_callee(&self) -> Option<&Place> {
        match self {
            Self::Named { once_callee, .. } | Self::Positional { once_callee, .. } => {
                once_callee.as_ref()
            }
        }
    }
}

type UnwindPadKey = (Option<BlockId>, Vec<u32>, Vec<u32>, Vec<Local>, bool);

struct Elaborator<'a, 'b, 'db> {
    ctx: &'a mut ElaborateCtx<'b, 'db>,
    facts: Facts<'db>,
    pre_body: MirBody<PreMir>,
    pre_metas: Vec<PreLocalMeta>,
    binding_lifetimes: FxHashMap<baml_compiler2_ast::ExprId, BindingLifetimeInfo>,

    /// Output `RuntimeMir` blocks (indices `0..pre_body.blocks.len()` correspond 1-to-1
    /// to original `PreMir` block IDs; indices `>= pre_body.blocks.len()` are split/pad blocks).
    blocks: Vec<BasicBlock<RuntimeMir>>,
    locals: Vec<LocalDecl<RuntimeMir>>,
    captures: Vec<Option<BcuRuntimeTy>>,
    cur_block: BlockId,
    cur_unwind: Option<BlockId>,
    cur_handling: Option<BlockId>,
    shield_depth: u32,
    cur_span: Option<BcuSpan>,

    /// Per-local drop flags (`local -> flag_local`).
    drop_flags: FxHashMap<Local, Local>,
    /// Per-local defining `unwind` (the `try` handler in scope where `local` was declared/init).
    local_defining_unwind: FxHashMap<Local, Option<BlockId>>,
    /// Ordered droppable locals (in `decl_seq` order) for deterministic LIFO unwind drops.
    droppable_locals: Vec<Local>,
    /// Registered `defer` sub-bodies keyed by `defer_id`.
    registered_defers: FxHashMap<u32, MirBody<PreMir>>,
    /// Per-`PreMir`-block active cleanup stack (for normal exit replay and unwind pad synthesis).
    block_cleanups: Vec<Vec<ActiveCleanupEntry>>,
    /// Synthesized unwind cleanup pads cached by `(orig_unwind, defer_ids, scope_ids, drop_locals, include_cap_drops)`.
    unwind_pad_cache: FxHashMap<UnwindPadKey, BlockId>,
    /// For each original `PreMir` block `bi` and statement index `si`, the set of locals
    /// statically definitely assigned immediately BEFORE statement `si`.
    pre_assigned_before_stmt: Vec<Vec<Vec<bool>>>,
    /// For each original `PreMir` block `bi`, the set of locals statically definitely
    /// assigned immediately BEFORE block `bi`'s terminator.
    pre_assigned_before_term: Vec<Vec<bool>>,
    /// Next synthetic lambda ordinal for drop thunks.
    next_synth_ordinal: usize,
    /// Dynamic call blocks requiring post-call & unwind argument cleanup (`args_map` / `marks_array`).
    dynamic_call_cleanups: Vec<(BlockId, DynamicCallCleanup)>,
    /// Blocks belonging to synthesized unwind cleanup pads (must not themselves be re-wrapped
    /// by `wire_unwind_cleanup_pads`).
    unwind_pad_blocks: FxHashSet<BlockId>,
    /// True while emitting statements/blocks inside an unwind cleanup pad.
    in_unwind_pad: bool,
}

impl<'a, 'b, 'db> Elaborator<'a, 'b, 'db> {
    fn new(
        ctx: &'a mut ElaborateCtx<'b, 'db>,
        facts: Facts<'db>,
        pre_body: MirBody<PreMir>,
        binding_lifetimes: FxHashMap<baml_compiler2_ast::ExprId, BindingLifetimeInfo>,
    ) -> Self {
        let pre_metas: Vec<PreLocalMeta> = pre_body.locals.iter().map(|d| d.meta.clone()).collect();
        let locals: Vec<LocalDecl<RuntimeMir>> = pre_body
            .locals
            .iter()
            .map(|d| LocalDecl {
                name: d.name.clone(),
                ty: d.ty.clone(),
                is_captured: d.is_captured,
                maybe_omitted: d.maybe_omitted,
                checked_unknown: d.checked_unknown,
                meta: (),
            })
            .collect();
        let captures = pre_body.captures.clone();
        let n_blocks = pre_body.blocks.len();
        let mut blocks = Vec::with_capacity(n_blocks);
        for bb in &pre_body.blocks {
            let mut out_bb = BasicBlock::new(bb.id);
            out_bb.unwind = bb.unwind;
            out_bb.handling = bb.handling;
            out_bb.landing = bb.landing;
            out_bb.shielded = bb.shielded;
            out_bb.inline = bb.inline;
            blocks.push(out_bb);
        }
        let next_synth_ordinal = ctx.meta.lambdas.len() + 1000;
        Self {
            ctx,
            facts,
            pre_body,
            pre_metas,
            binding_lifetimes,
            blocks,
            locals,
            captures,
            cur_block: BlockId(0),
            cur_unwind: None,
            cur_handling: None,
            shield_depth: 0,
            cur_span: None,
            drop_flags: FxHashMap::default(),
            local_defining_unwind: FxHashMap::default(),
            droppable_locals: Vec::new(),
            registered_defers: FxHashMap::default(),
            block_cleanups: vec![Vec::new(); n_blocks],
            unwind_pad_cache: FxHashMap::default(),
            pre_assigned_before_stmt: Vec::new(),
            pre_assigned_before_term: Vec::new(),
            next_synth_ordinal,
            dynamic_call_cleanups: Vec::new(),
            unwind_pad_blocks: FxHashSet::default(),
            in_unwind_pad: false,
        }
    }

    fn run(&mut self) -> Result<MirBody<RuntimeMir>, MirInternalError> {
        if self.pre_body.blocks.is_empty() {
            return Ok(MirBody {
                blocks: Vec::new(),
                entry: BlockId(0),
                locals: std::mem::take(&mut self.locals),
                captures: std::mem::take(&mut self.captures),
            });
        }

        // 1. Allocate per-local drop flags for every droppable local that may be dropped.
        self.allocate_drop_flags();

        // 2. Collect registered defer bodies and compute active defer/scope stacks per block in RPO.
        let succs = cfg::successors(&self.pre_body);
        let rpo = cfg::reverse_postorder(self.pre_body.entry.0, &succs);
        self.precompute_block_cleanups(&succs, &rpo);
        let (before_stmt, before_term) = self.compute_pre_assigned_before_stmt();
        self.pre_assigned_before_stmt = before_stmt;
        self.pre_assigned_before_term = before_term;

        // 3. Emit drop flag initializations at entry of `bb0`.
        self.cur_block = self.pre_body.entry;
        self.cur_unwind = self.blocks[self.cur_block.0].unwind;
        self.cur_handling = self.blocks[self.cur_block.0].handling;
        self.shield_depth = u32::from(self.blocks[self.cur_block.0].shielded);
        self.cur_span = None;
        self.emit_entry_drop_flag_inits();

        // 4. Elaborate every original basic block in RPO (plus any unreachable blocks so
        //    all blocks remain densely valid and terminated).
        let mut visited = vec![false; self.pre_body.blocks.len()];
        let mut order: Vec<usize> = rpo;
        for bi in 0..self.pre_body.blocks.len() {
            if !order.contains(&bi) {
                order.push(bi);
            }
        }
        for bi in order {
            if visited[bi] {
                continue;
            }
            visited[bi] = true;
            self.elaborate_block(bi)?;
        }

        // 5. Wire synthesized unwind cleanup pads onto throwing terminators whose active
        //    region has defers, scopes, or armed drop flags.
        self.wire_unwind_cleanup_pads()?;

        // 6. Splice post-call & unwind argument cleanups onto `CallDynamic` sites
        //    (runs BEFORE any outer unwind pad so dynamic args drop in LIFO order).
        self.wire_dynamic_call_cleanups()?;

        Ok(MirBody {
            blocks: std::mem::take(&mut self.blocks),
            entry: self.pre_body.entry,
            locals: std::mem::take(&mut self.locals),
            captures: std::mem::take(&mut self.captures),
        })
    }

    fn non_escaping_once_sig_for_term(
        &self,
        term: &Terminator<PreMir>,
    ) -> Option<(Vec<bool>, usize)> {
        match term {
            Terminator::Call {
                callee, ntypeargs, ..
            } => {
                let sig = match callee {
                    PreOperand::Constant(Constant::Function(fid)) => {
                        self.ctx.meta.func_call_sigs.get(fid)?
                    }
                    PreOperand::Place {
                        place: Place::Local(l),
                        ..
                    } => self.ctx.meta.local_call_sigs.get(l)?,
                    _ => return None,
                };
                Some((sig.is_non_escaping_once_param.clone(), *ntypeargs))
            }
            Terminator::CallValue { callee, .. } => {
                let PreOperand::Place {
                    place: Place::Local(l),
                    ..
                } = callee
                else {
                    return None;
                };
                let sig = self.ctx.meta.local_call_sigs.get(l)?;
                Some((sig.is_non_escaping_once_param.clone(), 0))
            }
            Terminator::VirtualCall {
                method,
                ntypeargs,
                self_arg,
                ..
            } => {
                let sig = self
                    .ctx
                    .meta
                    .virtual_call_sigs
                    .get(&(method.clone(), *self_arg))?;
                Some((sig.is_non_escaping_once_param.clone(), *ntypeargs))
            }
            _ => None,
        }
    }

    fn allocate_drop_flags(&mut self) {
        if self.ctx.meta.suppress_owned_drops || self.ctx.meta.is_inline_mir {
            return;
        }
        let mut mentioned_in_drop = FxHashSet::default();
        for bb in &self.pre_body.blocks {
            for stmt in &bb.statements {
                if let StatementKind::Phase(
                    PreStmt::DropLocal { local } | PreStmt::DropIfOwned { local },
                ) = &stmt.kind
                {
                    mentioned_in_drop.insert(*local);
                }
            }
            if let Some(term) = &bb.terminator
                && let Some((flags, ntypeargs)) = self.non_escaping_once_sig_for_term(term)
            {
                let args: &[PreOperand] = match term {
                    Terminator::Call { args, .. }
                    | Terminator::CallValue { args, .. }
                    | Terminator::VirtualCall { args, .. } => args,
                    _ => &[],
                };
                for (i, arg) in args.iter().enumerate() {
                    if i.checked_sub(ntypeargs)
                        .and_then(|vi| flags.get(vi))
                        .copied()
                        .unwrap_or(false)
                        && let Some(place) = arg.place()
                    {
                        let resolved = self.resolve_alias_place(place);
                        if let Place::Local(l) | Place::Deref(CellId::Local(l)) = resolved {
                            mentioned_in_drop.insert(l);
                        }
                    }
                }
            }
        }

        let n_orig = self.pre_metas.len();
        for idx in 1..n_orig {
            let local = Local(idx);
            let meta = &self.pre_metas[idx];
            if meta.is_global || self.ctx.meta.place_alias_locals.contains_key(&local) {
                continue;
            }
            let decl_ty = self.local_decl_ty(local);
            let inner_ty = self.ctx.meta.slot_ref_locals.get(&local).cloned();
            let eff_ty = inner_ty.as_ref().unwrap_or(&decl_ty);
            let needs_drop = self.type_needs_deterministic_drop(eff_ty);
            let is_owning_local = meta.may_drop
                && !meta.is_last_self
                && (meta.owns_fresh
                    || meta.is_lends_temp
                    || (!meta.is_synthetic_temp
                        && matches!(meta.kind, LocalKind::Own | LocalKind::Exclusive)));
            let eligible = needs_drop && (mentioned_in_drop.contains(&local) || is_owning_local);
            if !eligible {
                continue;
            }
            let flag = self.temp(DeclRuntimeTy::Bool);
            self.drop_flags.insert(local, flag);
            self.droppable_locals.push(local);
        }

        // Sort droppable locals in ascending `decl_seq` so reverse iteration drops LIFO.
        self.droppable_locals.sort_by(|a, b| {
            let sa = self.pre_metas[a.0].decl_seq;
            let sb = self.pre_metas[b.0].decl_seq;
            sa.cmp(&sb).then_with(|| a.0.cmp(&b.0))
        });
    }

    fn emit_entry_drop_flag_inits(&mut self) {
        let droppables = self.droppable_locals.clone();
        for local in droppables {
            let Some(&flag) = self.drop_flags.get(&local) else {
                continue;
            };
            let meta = &self.pre_metas[local.0];
            let is_param = meta.is_param || (local.0 >= 1 && local.0 <= self.ctx.meta.arity);
            let initially_live = is_param
                && !meta.is_last_self
                && !self.locals[local.0].maybe_omitted
                && meta.kind == LocalKind::Own;
            self.assign_constant(Place::Local(flag), Constant::Bool(initially_live));
            if initially_live {
                self.local_defining_unwind.insert(local, None);
            } else if !is_param {
                // Initialize non-param droppable locals to `Null` at function entry so
                // maybe-assigned locals (assigned on only some CFG branches) satisfy MIR
                // definite-assignment verification while runtime drops remain gated by `flag`.
                if self.locals[local.0].is_captured {
                    self.push_stmt(StatementKind::FreshCell {
                        local,
                        carry_value: false,
                    });
                    self.assign_constant(Place::Deref(CellId::Local(local)), Constant::Null);
                } else {
                    self.assign_constant(Place::Local(local), Constant::Null);
                }
            }
        }
    }

    fn precompute_block_cleanups(&mut self, succs: &[Vec<usize>], rpo: &[usize]) {
        // First collect all DeferRegister sub-bodies and record defining unwinds for locals.
        for bb in &self.pre_body.blocks {
            for stmt in &bb.statements {
                match &stmt.kind {
                    StatementKind::Phase(PreStmt::DeferRegister { defer_id, body, .. }) => {
                        self.registered_defers.insert(*defer_id, (**body).clone());
                    }
                    StatementKind::Phase(
                        PreStmt::InitLocal { local }
                        | PreStmt::BeginBorrow { dest: local, .. }
                        | PreStmt::LendsCheck { dest: local, .. },
                    ) => {
                        self.local_defining_unwind
                            .entry(*local)
                            .or_insert(bb.unwind);
                    }
                    StatementKind::Phase(PreStmt::Construct {
                        dest: Place::Local(local),
                        ..
                    })
                    | StatementKind::Assign {
                        destination: Place::Local(local),
                        ..
                    } => {
                        self.local_defining_unwind
                            .entry(*local)
                            .or_insert(bb.unwind);
                    }
                    StatementKind::Phase(PreStmt::Destructure { bindings, .. }) => {
                        for &b in bindings {
                            self.local_defining_unwind.entry(b).or_insert(bb.unwind);
                        }
                    }
                    _ => {}
                }
            }
            if let Some(
                Terminator::Call {
                    destination: Place::Local(local) | Place::Deref(CellId::Local(local)),
                    ..
                }
                | Terminator::CallValue {
                    destination: Place::Local(local) | Place::Deref(CellId::Local(local)),
                    ..
                }
                | Terminator::VirtualCall {
                    destination: Place::Local(local) | Place::Deref(CellId::Local(local)),
                    ..
                }
                | Terminator::CallDynamic {
                    destination: Place::Local(local) | Place::Deref(CellId::Local(local)),
                    ..
                }
                | Terminator::HeapCall {
                    destination: Place::Local(local) | Place::Deref(CellId::Local(local)),
                    ..
                }
                | Terminator::Await {
                    destination: Place::Local(local) | Place::Deref(CellId::Local(local)),
                    ..
                }
                | Terminator::Spawn {
                    future: Place::Local(local) | Place::Deref(CellId::Local(local)),
                    ..
                }
                | Terminator::NarrowBind {
                    destination: local, ..
                },
            ) = &bb.terminator
            {
                self.local_defining_unwind
                    .entry(*local)
                    .or_insert(bb.unwind);
            }
        }

        // Propagate active defer/scope stacks forward in RPO.
        let mut seeded = vec![false; self.pre_body.blocks.len()];
        seeded[self.pre_body.entry.0] = true;
        for &bi in rpo {
            let mut stack = self.block_cleanups[bi].clone();
            let bb = &self.pre_body.blocks[bi];
            for stmt in &bb.statements {
                match &stmt.kind {
                    StatementKind::Phase(PreStmt::DeferRegister { defer_id, .. }) => {
                        if !stack
                            .iter()
                            .any(|e| matches!(e.kind, CleanupKind::Defer(id) if id == *defer_id))
                        {
                            stack.push(ActiveCleanupEntry {
                                kind: CleanupKind::Defer(*defer_id),
                                defining_unwind: bb.unwind,
                            });
                        }
                    }
                    StatementKind::Phase(PreStmt::DeferExit { defer_id }) => {
                        stack.retain(
                            |e| !matches!(e.kind, CleanupKind::Defer(id) if id == *defer_id),
                        );
                    }
                    StatementKind::Phase(PreStmt::ScopeEnter {
                        scope_id,
                        tasks_local,
                    }) => {
                        if !stack
                            .iter()
                            .any(|e| matches!(e.kind, CleanupKind::Scope { scope_id: id, .. } if id == *scope_id))
                        {
                            stack.push(ActiveCleanupEntry {
                                kind: CleanupKind::Scope {
                                    scope_id: *scope_id,
                                    tasks_local: *tasks_local,
                                },
                                defining_unwind: bb.unwind,
                            });
                        }
                    }
                    StatementKind::Phase(PreStmt::ScopeExit { scope_id }) => {
                        stack.retain(|e| {
                            !matches!(e.kind, CleanupKind::Scope { scope_id: id, .. } if id == *scope_id)
                        });
                    }
                    _ => {}
                }
            }
            for &si in &succs[bi] {
                if Some(si) == bb.unwind.map(|u| u.0) {
                    // On unwind edge into a catch handler, only outer cleanups survive.
                    if !seeded[si] {
                        self.block_cleanups[si] = stack
                            .iter()
                            .filter(|e| e.defining_unwind != bb.unwind)
                            .cloned()
                            .collect();
                        seeded[si] = true;
                    }
                } else if !seeded[si] {
                    self.block_cleanups[si].clone_from(&stack);
                    seeded[si] = true;
                }
            }
        }
    }

    fn resolve_loc(&mut self, loc: Option<BorrowLocation>) -> Option<BcuSpan> {
        let loc = loc?;
        let range = match loc {
            BorrowLocation::Expr(id) => self.ctx.source_map?.expr_span(id),
            BorrowLocation::Stmt(id) => self.ctx.source_map?.stmt_span(id),
            BorrowLocation::Pat(id) => self.ctx.source_map?.pattern_span(id),
            BorrowLocation::LambdaCapture(expr, idx) => {
                self.ctx.source_map?.lambda_capture_span(expr, idx)
            }
            BorrowLocation::FunctionHeader => return self.ctx.meta.body_span,
        };
        let span = Span::new(self.ctx.file.file_id(self.ctx.db), range);
        self.ctx.interner.intern_span(span)
    }

    fn create_block(&mut self) -> BlockId {
        let id = BlockId(self.blocks.len());
        let mut bb = BasicBlock::new(id);
        bb.unwind = self.cur_unwind;
        bb.handling = self.cur_handling;
        bb.shielded = self.shield_depth > 0;
        self.blocks.push(bb);
        if self.in_unwind_pad {
            self.unwind_pad_blocks.insert(id);
        }
        id
    }

    fn set_block(&mut self, id: BlockId) {
        self.cur_block = id;
    }

    fn is_terminated(&self) -> bool {
        self.blocks[self.cur_block.0].terminator.is_some()
    }

    fn push_stmt(&mut self, kind: StatementKind<RuntimeMir>) {
        if self.is_terminated() {
            return;
        }
        let span = self.cur_span;
        self.blocks[self.cur_block.0]
            .statements
            .push(Statement { kind, span });
    }

    fn set_term(&mut self, term: Terminator<RuntimeMir>) {
        if self.is_terminated() {
            return;
        }
        let bb = &mut self.blocks[self.cur_block.0];
        bb.terminator = Some(term);
        bb.terminator_span = self.cur_span;
    }

    fn shielded<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.shield_depth;
        self.shield_depth += 1;
        if !self.is_terminated() && !self.blocks[self.cur_block.0].shielded {
            if self.blocks[self.cur_block.0].statements.is_empty() {
                self.blocks[self.cur_block.0].shielded = true;
            } else {
                let fresh = self.create_block();
                self.set_term(Terminator::Goto { target: fresh });
                self.cur_block = fresh;
            }
        }
        let res = f(self);
        self.shield_depth = prev;
        if prev == 0 && !self.is_terminated() && self.blocks[self.cur_block.0].shielded {
            let fresh = self.create_block();
            self.set_term(Terminator::Goto { target: fresh });
            self.cur_block = fresh;
        }
        res
    }

    #[allow(clippy::needless_pass_by_value)]
    fn temp(&mut self, ty: DeclRuntimeTy) -> Local {
        let checked_unknown = matches!(ty, DeclRuntimeTy::Unknown);
        let bcu_ty = self.ctx.interner.intern_runtime_ty(&ty);
        let id = Local(self.locals.len());
        self.locals.push(LocalDecl {
            name: None,
            ty: bcu_ty,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown,
            meta: (),
        });
        id
    }

    #[allow(clippy::needless_pass_by_value)]
    fn declare_captured_temp(&mut self, ty: DeclRuntimeTy) -> Local {
        let checked_unknown = matches!(ty, DeclRuntimeTy::Unknown);
        let bcu_ty = self.ctx.interner.intern_runtime_ty(&ty);
        let id = Local(self.locals.len());
        self.locals.push(LocalDecl {
            name: None,
            ty: bcu_ty,
            is_captured: true,
            maybe_omitted: false,
            checked_unknown,
            meta: (),
        });
        self.push_stmt(StatementKind::FreshCell {
            local: id,
            carry_value: false,
        });
        id
    }

    fn local_decl_ty(&self, local: Local) -> DeclRuntimeTy {
        self.ctx
            .interner
            .resolve_runtime_ty_hir(&self.locals[local.0].ty)
    }

    fn value_place(&self, local: Local) -> Place {
        if self.locals[local.0].is_captured {
            Place::Deref(CellId::Local(local))
        } else {
            Place::Local(local)
        }
    }

    fn assign_constant(&mut self, dest: Place, c: Constant) {
        self.push_stmt(StatementKind::Assign {
            destination: dest,
            value: Rvalue::Use(Operand::Constant(c)),
        });
    }

    fn clear_drop_flag_for_place(&mut self, place: &Place) {
        match place {
            Place::Local(l) | Place::Deref(CellId::Local(l)) => {
                if let Some(&flag) = self.drop_flags.get(l) {
                    self.assign_constant(Place::Local(flag), Constant::Bool(false));
                }
            }
            Place::Deref(CellId::Capture(cap_idx)) | Place::Capture(cap_idx) => {
                if let Some(&(flag_cap, _)) = self.ctx.owned_capture_flags.get(cap_idx) {
                    self.assign_constant(
                        Place::Deref(CellId::Capture(flag_cap)),
                        Constant::Bool(false),
                    );
                }
            }
            Place::Field { .. } | Place::Index { .. } => {}
        }
    }

    fn arm_drop_flag_for_local(&mut self, local: Local) {
        if let Some(&flag) = self.drop_flags.get(&local) {
            self.assign_constant(Place::Local(flag), Constant::Bool(true));
        }
    }

    fn resolve_alias_place(&self, place: &Place) -> Place {
        match place {
            Place::Local(l) => {
                if let Some(aliased) = self.ctx.meta.place_alias_locals.get(l) {
                    self.resolve_alias_place(aliased)
                } else {
                    Place::Local(*l)
                }
            }
            Place::Field { base, field } => Place::Field {
                base: Box::new(self.resolve_alias_place(base)),
                field: *field,
            },
            Place::Index { base, index, kind } => Place::Index {
                base: Box::new(self.resolve_alias_place(base)),
                index: *index,
                kind: *kind,
            },
            Place::Deref(_) | Place::Capture(_) => place.clone(),
        }
    }

    fn lower_operand(&mut self, op: &PreOperand) -> Operand {
        match op {
            PreOperand::Constant(c) => Operand::Constant(c.clone()),
            PreOperand::Place { mode, place } => {
                let place = self.resolve_alias_place(place);
                match mode {
                    AccessMode::Own | AccessMode::Exclusive => {
                        self.clear_drop_flag_for_place(&place);
                        Operand::Move(place)
                    }
                    AccessMode::Copy | AccessMode::Borrow | AccessMode::BorrowMut => {
                        Operand::Copy(place)
                    }
                }
            }
        }
    }

    fn lower_operand_for_view_elem(&mut self, op: &PreOperand) -> Operand {
        match op {
            PreOperand::Constant(c) => Operand::Constant(c.clone()),
            PreOperand::Place { mode, place } => {
                let place = self.resolve_alias_place(place);
                match mode {
                    AccessMode::Own | AccessMode::Exclusive => {
                        self.clear_drop_flag_for_place(&place);
                        Operand::Move(place)
                    }
                    AccessMode::Copy => Operand::Copy(place),
                    AccessMode::Borrow | AccessMode::BorrowMut => {
                        let ty = self.place_decl_ty(&place).unwrap_or(DeclRuntimeTy::Unknown);
                        self.emit_mark_borrowed(Operand::Copy(place), &ty)
                    }
                }
            }
        }
    }

    fn place_decl_ty(&self, place: &Place) -> Option<DeclRuntimeTy> {
        let declared = crate::Declared {
            locals: &self.locals,
            captures: &self.captures,
        };
        crate::dispatch::place_ty_hir(
            self.ctx.db,
            self.ctx.file.source_root(self.ctx.db),
            &|ty| self.ctx.interner.resolve_runtime_ty_hir(ty),
            declared,
            place,
        )
    }

    fn lower_rvalue(&mut self, rv: &Rvalue<PreMir>, mark_view_borrows: bool) -> Rvalue<RuntimeMir> {
        let lower_op = |this: &mut Self, op: &PreOperand| {
            if mark_view_borrows {
                this.lower_operand_for_view_elem(op)
            } else {
                this.lower_operand(op)
            }
        };
        match rv {
            Rvalue::Use(op) => Rvalue::Use(lower_op(self, op)),
            Rvalue::Narrow(op) => Rvalue::Narrow(lower_op(self, op)),
            Rvalue::Widen(op) => Rvalue::Widen(lower_op(self, op)),
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => Rvalue::BinaryOp {
                op: *op,
                kind: *kind,
                left: self.lower_operand(left),
                right: self.lower_operand(right),
            },
            Rvalue::UnaryOp { op, operand } => Rvalue::UnaryOp {
                op: *op,
                operand: self.lower_operand(operand),
            },
            Rvalue::Convert { from, to, operand } => Rvalue::Convert {
                from: *from,
                to: *to,
                operand: self.lower_operand(operand),
            },
            Rvalue::ConcatStrings(ops) => {
                Rvalue::ConcatStrings(ops.iter().map(|o| self.lower_operand(o)).collect())
            }
            Rvalue::Array(tmpl, ops) => Rvalue::Array(
                tmpl.clone(),
                ops.iter().map(|o| lower_op(self, o)).collect(),
            ),
            Rvalue::Uint8Array(bytes) => Rvalue::Uint8Array(bytes.clone()),
            Rvalue::Map(k, v, entries) => Rvalue::Map(
                k.clone(),
                v.clone(),
                entries
                    .iter()
                    .map(|(ek, ev)| (lower_op(self, ek), lower_op(self, ev)))
                    .collect(),
            ),
            Rvalue::Aggregate { kind, fields } => Rvalue::Aggregate {
                kind: kind.clone(),
                fields: fields.iter().map(|o| lower_op(self, o)).collect(),
            },
            Rvalue::Discriminant(p) => Rvalue::Discriminant(self.resolve_alias_place(p)),
            Rvalue::TypeTag(p) => Rvalue::TypeTag(self.resolve_alias_place(p)),
            Rvalue::Len(p) => Rvalue::Len(self.resolve_alias_place(p)),
            Rvalue::IsType { operand, test } => Rvalue::IsType {
                operand: self.lower_operand(operand),
                test: test.clone(),
            },
            Rvalue::IsTypeTag { operand, tag } => Rvalue::IsTypeTag {
                operand: self.lower_operand(operand),
                tag: *tag,
            },
            Rvalue::SatisfiesBound { ty, bound } => Rvalue::SatisfiesBound {
                ty: self.lower_operand(ty),
                bound: bound.clone(),
            },
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => Rvalue::MakeClosure {
                lambda_idx: *lambda_idx,
                captures: captures.iter().map(|o| self.lower_operand(o)).collect(),
                type_arg_templates: type_arg_templates.clone(),
            },
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => Rvalue::MakeBoundMethod {
                func: *func,
                receiver: self.lower_operand(receiver),
                frame: frame.clone(),
            },
            Rvalue::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => Rvalue::MakeVirtualBoundMethod {
                iface: iface.clone(),
                method: method.clone(),
                receiver: self.lower_operand(receiver),
                type_args: type_args.clone(),
            },
            Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                field,
            } => Rvalue::VirtualFieldAccess {
                iface: iface.clone(),
                receiver: self.lower_operand(receiver),
                field_index: *field_index,
                field: field.clone(),
            },
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => Rvalue::MakeGenericFunction {
                func: *func,
                type_arg_templates: type_arg_templates.clone(),
            },
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => Rvalue::MakeGenericFunctionFromValue {
                value: self.lower_operand(value),
                type_arg_templates: type_arg_templates.clone(),
            },
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => Rvalue::MakeVirtualFunction {
                self_ty: self_ty.clone(),
                iface: iface.clone(),
                method: method.clone(),
                type_args: type_args.iter().map(|o| self.lower_operand(o)).collect(),
            },
            Rvalue::LoadType {
                template,
                scoped_ty,
            } => Rvalue::LoadType {
                template: template.clone(),
                scoped_ty: scoped_ty.clone(),
            },
            Rvalue::IsOmitted(p) => Rvalue::IsOmitted(self.resolve_alias_place(p)),
            Rvalue::Take(p) => Rvalue::Take(self.resolve_alias_place(p)),
            Rvalue::Site(s) => Rvalue::Site(*s),
            Rvalue::PackageConst(slot) => Rvalue::PackageConst(*slot),
            Rvalue::TraceHookSettings { with_settings } => Rvalue::TraceHookSettings {
                with_settings: *with_settings,
            },
            Rvalue::Heap { op, args } => Rvalue::Heap {
                op: *op,
                args: args.iter().map(|o| self.lower_operand(o)).collect(),
            },
        }
    }

    fn elaborate_block(&mut self, bi: usize) -> Result<(), MirInternalError> {
        let orig_bb = self.pre_body.blocks[bi].clone();
        self.cur_block = orig_bb.id;
        self.cur_unwind = orig_bb.unwind;
        self.cur_handling = orig_bb.handling;
        self.shield_depth = u32::from(orig_bb.shielded);
        let mut active_cleanups = self.block_cleanups[bi].clone();

        let statements = orig_bb.statements.clone();
        if matches!(orig_bb.terminator, Some(Terminator::Unreachable))
            && statements.iter().all(|s| {
                matches!(
                    s.kind,
                    StatementKind::Phase(
                        PreStmt::DropLocal { .. }
                            | PreStmt::DropIfOwned { .. }
                            | PreStmt::EndBorrow { .. }
                            | PreStmt::StorageDead { .. }
                    )
                )
            })
        {
            self.set_term(Terminator::Unreachable);
            return Ok(());
        }
        for (stmt_idx, stmt) in statements.iter().enumerate() {
            if self.is_terminated() {
                break;
            }
            self.record_block_cleanups(self.cur_block, &active_cleanups);
            self.cur_span = self.resolve_loc(stmt.span);
            self.elaborate_stmt(stmt, Some((bi, stmt_idx)), &mut active_cleanups)?;
        }

        if !self.is_terminated() {
            self.record_block_cleanups(self.cur_block, &active_cleanups);
            self.cur_span = self.resolve_loc(orig_bb.terminator_span);
            if let Some(term) = &orig_bb.terminator {
                self.elaborate_terminator(term, Some(bi), &active_cleanups)?;
            } else {
                self.set_term(Terminator::Unreachable);
            }
        }
        Ok(())
    }

    fn record_block_cleanups(&mut self, block: BlockId, cleanups: &[ActiveCleanupEntry]) {
        if self.block_cleanups.len() <= block.0 {
            self.block_cleanups.resize(block.0 + 1, Vec::new());
        }
        self.block_cleanups[block.0].clear();
        self.block_cleanups[block.0].extend(cleanups.iter().cloned());
    }

    fn record_cleanups_on_new_blocks(&mut self, start_bb: usize, cleanups: &[ActiveCleanupEntry]) {
        if self.in_unwind_pad {
            return;
        }
        for bi in start_bb..self.blocks.len() {
            if !self.unwind_pad_blocks.contains(&BlockId(bi)) {
                self.record_block_cleanups(BlockId(bi), cleanups);
            }
        }
    }

    fn emit_map_place_store(
        &mut self,
        base: Place,
        index: Local,
        val_op: Operand,
        val_ty: &DeclRuntimeTy,
        active_cleanups: &[ActiveCleanupEntry],
    ) -> Result<(), MirInternalError> {
        let prev_ty = match val_ty {
            DeclRuntimeTy::Unknown => DeclRuntimeTy::Unknown,
            DeclRuntimeTy::Union(members) => {
                if members.contains(&DeclRuntimeTy::Null) {
                    val_ty.clone()
                } else {
                    let mut v = members.to_vec();
                    v.push(DeclRuntimeTy::Null);
                    DeclRuntimeTy::Union(v.into())
                }
            }
            other => DeclRuntimeTy::Union(vec![other.clone(), DeclRuntimeTy::Null].into()),
        };
        let map_op = if matches!(base, Place::Local(_)) {
            Operand::Copy(base)
        } else {
            let base_ty = self.place_decl_ty(&base).unwrap_or(DeclRuntimeTy::Unknown);
            let tmp = self.temp(base_ty);
            self.push_stmt(StatementKind::Assign {
                destination: Place::Local(tmp),
                value: Rvalue::Use(Operand::Copy(base)),
            });
            Operand::Copy(Place::Local(tmp))
        };
        let prev_tmp = self.temp(prev_ty.clone());
        let next = self.create_block();
        if !self.in_unwind_pad {
            self.record_block_cleanups(next, active_cleanups);
        }
        self.set_term(Terminator::HeapCall {
            op: CallHeapOp::Fallible(FallibleHeapOp::MapSet),
            type_args: Vec::new(),
            args: vec![map_op, Operand::Copy(Place::Local(index)), val_op],
            destination: Place::Local(prev_tmp),
            target: next,
            unwind: self.cur_unwind,
        });
        self.set_block(next);
        if !self.ctx.meta.suppress_owned_drops
            && !self.ctx.meta.is_inline_mir
            && self.type_needs_deterministic_drop(val_ty)
        {
            let start_bb = self.blocks.len();
            self.shielded(|this| {
                this.emit_drop_value(Operand::Copy(Place::Local(prev_tmp)), &prev_ty)
            })?;
            self.record_cleanups_on_new_blocks(start_bb, active_cleanups);
        }
        Ok(())
    }

    fn elaborate_assign_like(
        &mut self,
        destination: &Place,
        value: &Rvalue<PreMir>,
        mark_borrowed: bool,
        stmt_pos: Option<(usize, usize)>,
        active_cleanups: &[ActiveCleanupEntry],
    ) -> Result<(), MirInternalError> {
        let is_alias_write = matches!(
            destination,
            Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
        );
        let resolved_dest = self.resolve_alias_place(destination);

        // 1. Route ALL `Place::Index { kind: IndexKind::Map }` assignments (including
        //    `MutPlaceAlias` map-slot writes) through `MapSet` so previous entries are
        //    returned/dropped and `pending_drops` drains run.
        if !self.ctx.meta.is_inline_mir
            && let Place::Index {
                base,
                index,
                kind: IndexKind::Map,
            } = resolved_dest
        {
            let val_ty = self
                .place_decl_ty(&Place::Index {
                    base: base.clone(),
                    index,
                    kind: IndexKind::Map,
                })
                .unwrap_or(DeclRuntimeTy::Unknown);
            let rv = self.lower_rvalue(value, mark_borrowed);
            let new_val = self.temp(val_ty.clone());
            self.push_stmt(StatementKind::Assign {
                destination: Place::Local(new_val),
                value: rv,
            });
            return self.emit_map_place_store(
                *base,
                index,
                Operand::Move(Place::Local(new_val)),
                &val_ty,
                active_cleanups,
            );
        }

        // 2. Overwrite drop on a local tracked by `drop_flags` (either a user binding
        //    that may already be initialized, a `MutPlaceAlias` write, or any write inside
        //    a `defer` body where `stmt_pos` is `None`).
        let overwrite_local = match &resolved_dest {
            Place::Local(l) | Place::Deref(CellId::Local(l))
                if self.drop_flags.contains_key(l)
                    && (is_alias_write
                        || (!self.pre_metas[l.0].is_synthetic_temp
                            && stmt_pos
                                .map(|(bi, si)| {
                                    self.pre_assigned_before_stmt
                                        .get(bi)
                                        .and_then(|v| v.get(si))
                                        .and_then(|v| v.get(l.0))
                                        .copied()
                                        .unwrap_or(false)
                                })
                                .unwrap_or(true))) =>
            {
                Some(*l)
            }
            _ => None,
        };
        if let Some(dest_local) = overwrite_local {
            let flag = self.drop_flags[&dest_local];
            let old_ty = self.local_decl_ty(dest_local);
            // Evaluate RHS first so e.g. `x = Wrap(own x)` clears `flag[x]` before we
            // snapshot `old_flag` (preventing double-drop of moved `x`).
            let rv = self.lower_rvalue(value, mark_borrowed);
            let new_val = self.temp(old_ty.clone());
            self.push_stmt(StatementKind::Assign {
                destination: Place::Local(new_val),
                value: rv,
            });
            let old_val = self.temp(old_ty.clone());
            let old_flag = self.temp(DeclRuntimeTy::Bool);
            let val_place = self.value_place(dest_local);
            self.push_stmt(StatementKind::Assign {
                destination: Place::Local(old_val),
                value: Rvalue::Use(Operand::Copy(val_place)),
            });
            self.push_stmt(StatementKind::Assign {
                destination: Place::Local(old_flag),
                value: Rvalue::Use(Operand::Copy(Place::Local(flag))),
            });
            self.push_stmt(StatementKind::Assign {
                destination: resolved_dest,
                value: Rvalue::Use(Operand::Move(Place::Local(new_val))),
            });
            self.arm_drop_flag_for_local(dest_local);
            let sr_inner = self.ctx.meta.slot_ref_locals.get(&dest_local).cloned();
            let start_bb = self.blocks.len();
            self.emit_guarded_drop_places(
                Place::Local(old_val),
                Place::Local(old_flag),
                &old_ty,
                sr_inner.as_ref(),
            )?;
            self.record_cleanups_on_new_blocks(start_bb, active_cleanups);
            return Ok(());
        }

        // 3. Overwrite drop on `Place::Field`, `Place::Index { kind: Array }`, or any
        //    remaining `MutPlaceAlias` destination (e.g. captured cell deref).
        let is_projected_or_alias = is_alias_write
            || matches!(
                resolved_dest,
                Place::Field { .. }
                    | Place::Index {
                        kind: IndexKind::Array,
                        ..
                    }
            );
        if is_projected_or_alias
            && !self.ctx.meta.suppress_owned_drops
            && !self.ctx.meta.is_inline_mir
        {
            let dest_ty = self
                .place_decl_ty(&resolved_dest)
                .unwrap_or(DeclRuntimeTy::Unknown);
            if self.type_needs_deterministic_drop(&dest_ty) {
                let rv = self.lower_rvalue(value, mark_borrowed);
                let new_val = self.temp(dest_ty.clone());
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(new_val),
                    value: rv,
                });
                let old_val = self.temp(dest_ty.clone());
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(old_val),
                    value: Rvalue::Use(Operand::Copy(resolved_dest.clone())),
                });
                self.push_stmt(StatementKind::Assign {
                    destination: resolved_dest,
                    value: Rvalue::Use(Operand::Move(Place::Local(new_val))),
                });
                let start_bb = self.blocks.len();
                self.shielded(|this| {
                    this.emit_drop_value(Operand::Copy(Place::Local(old_val)), &dest_ty)
                })?;
                self.record_cleanups_on_new_blocks(start_bb, active_cleanups);
                return Ok(());
            }
        }

        let rv = self.lower_rvalue(value, mark_borrowed);
        self.push_stmt(StatementKind::Assign {
            destination: resolved_dest.clone(),
            value: rv,
        });
        if let Place::Local(l) | Place::Deref(CellId::Local(l)) = &resolved_dest {
            self.arm_drop_flag_for_local(*l);
        }
        Ok(())
    }

    fn elaborate_stmt(
        &mut self,
        stmt: &Statement<PreMir>,
        stmt_pos: Option<(usize, usize)>,
        active_cleanups: &mut Vec<ActiveCleanupEntry>,
    ) -> Result<(), MirInternalError> {
        match &stmt.kind {
            StatementKind::Assign { destination, value } => {
                // If writing a borrowed non-Copy operand into a `LocalKind::Exclusive` destination
                // (e.g. borrowed branch of a branching view), stamp `BORROWED = 1`!
                let resolved_dest = self.resolve_alias_place(destination);
                let mark_exclusive_branch_borrow = matches!(
                    (&resolved_dest, value),
                    (
                        Place::Local(l) | Place::Deref(CellId::Local(l)),
                        Rvalue::Use(op) | Rvalue::Widen(op) | Rvalue::Narrow(op),
                    ) if self.pre_metas.get(l.0).is_some_and(|m| m.kind == LocalKind::Exclusive)
                        && matches!(op.mode(), Some(AccessMode::Borrow | AccessMode::BorrowMut))
                );
                self.elaborate_assign_like(
                    destination,
                    value,
                    mark_exclusive_branch_borrow,
                    stmt_pos,
                    active_cleanups,
                )?;
            }
            StatementKind::FreshCell { local, carry_value } => {
                self.push_stmt(StatementKind::FreshCell {
                    local: *local,
                    carry_value: *carry_value,
                });
                if !*carry_value && self.drop_flags.contains_key(local) {
                    self.assign_constant(Place::Deref(CellId::Local(*local)), Constant::Null);
                }
            }
            StatementKind::Intrinsic { op, args } => {
                let ops = args.iter().map(|a| self.lower_operand(a)).collect();
                self.push_stmt(StatementKind::Intrinsic { op: *op, args: ops });
            }
            StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                field,
                value,
            } => {
                let r = self.lower_operand(receiver);
                let v = self.lower_operand(value);
                self.push_stmt(StatementKind::VirtualFieldStore {
                    iface: iface.clone(),
                    receiver: r,
                    field_index: *field_index,
                    field: field.clone(),
                    value: v,
                });
            }
            StatementKind::StoreGlobal { global, value } => {
                let v = self.lower_operand(value);
                self.push_stmt(StatementKind::StoreGlobal {
                    global: *global,
                    value: v,
                });
            }
            StatementKind::Nop => {
                self.push_stmt(StatementKind::Nop);
            }
            StatementKind::Phase(pre) => match pre {
                PreStmt::Construct {
                    dest, kind, rvalue, ..
                } => {
                    self.elaborate_assign_like(
                        dest,
                        rvalue,
                        *kind == ConstructKind::Exclusive,
                        stmt_pos,
                        active_cleanups,
                    )?;
                }
                PreStmt::Destructure {
                    scrutinee,
                    bindings,
                    discarded_places,
                } => {
                    if scrutinee.mode() == Some(AccessMode::Own) {
                        if let Some(p) = scrutinee.place() {
                            self.clear_drop_flag_for_place(p);
                        }
                        if !self.ctx.meta.suppress_owned_drops {
                            for dp in discarded_places {
                                if let Some(dp_ty) = self.place_decl_ty(dp)
                                    && self.type_needs_deterministic_drop(&dp_ty)
                                {
                                    let start_bb = self.blocks.len();
                                    self.shielded(|this| {
                                        this.emit_drop_value(Operand::Copy(dp.clone()), &dp_ty)
                                    })?;
                                    self.record_cleanups_on_new_blocks(start_bb, active_cleanups);
                                }
                            }
                        }
                    }
                    for &b in bindings {
                        if self.drop_flags.contains_key(&b) {
                            self.arm_drop_flag_for_local(b);
                        }
                    }
                }
                PreStmt::BeginBorrow {
                    dest,
                    is_lends_result,
                    ..
                } => {
                    if self.ctx.meta.place_alias_locals.contains_key(dest) {
                        return Ok(());
                    }
                    let meta = &self.pre_metas[dest.0];
                    let is_exclusive_or_fresh = meta.kind == LocalKind::Exclusive
                        || meta.is_lends_temp
                        || meta.owns_fresh
                        || *is_lends_result;
                    if !is_exclusive_or_fresh {
                        // Borrow of an existing place: stamp BORROWED = 1 on non-Copy values
                        // (or on the raw SlotRef for SlotRef-backed borrows).
                        let place = self.value_place(*dest);
                        let mark_ty = if self.ctx.meta.slot_ref_locals.contains_key(dest) {
                            DeclRuntimeTy::Unknown
                        } else {
                            self.local_decl_ty(*dest)
                        };
                        if !crate::borrow_ctx::runtime_ty_is_always_copy(&mark_ty) {
                            let marked =
                                self.emit_mark_borrowed(Operand::Copy(place.clone()), &mark_ty);
                            self.push_stmt(StatementKind::Assign {
                                destination: place,
                                value: Rvalue::Use(marked),
                            });
                        }
                    } else {
                        self.arm_drop_flag_for_local(*dest);
                    }
                }
                PreStmt::LendsCheck { dest, .. } => {
                    self.arm_drop_flag_for_local(*dest);
                }
                PreStmt::InitLocal { local } => {
                    if let Some(&flag) = self.drop_flags.get(local) {
                        self.assign_constant(Place::Local(flag), Constant::Bool(false));
                    }
                }
                PreStmt::DropLocal { local } => {
                    let is_assigned = stmt_pos
                        .and_then(|(bi, si)| {
                            self.pre_assigned_before_stmt
                                .get(bi)?
                                .get(si)?
                                .get(local.0)
                                .copied()
                        })
                        .unwrap_or(true);
                    if is_assigned && let Some(&flag) = self.drop_flags.get(local) {
                        let ty = self.local_decl_ty(*local);
                        let sr_inner = self.ctx.meta.slot_ref_locals.get(local).cloned();
                        let val_place = self.value_place(*local);
                        let start_bb = self.blocks.len();
                        self.emit_guarded_drop_places(
                            val_place,
                            Place::Local(flag),
                            &ty,
                            sr_inner.as_ref(),
                        )?;
                        self.record_cleanups_on_new_blocks(start_bb, active_cleanups);
                    }
                }
                PreStmt::DropIfOwned { local } => {
                    let is_assigned = stmt_pos
                        .and_then(|(bi, si)| {
                            self.pre_assigned_before_stmt
                                .get(bi)?
                                .get(si)?
                                .get(local.0)
                                .copied()
                        })
                        .unwrap_or(true);
                    if !is_assigned {
                        // `local` is never assigned on any path reaching this point.
                    } else if let Some(handling) = self.cur_handling
                        && self.local_defining_unwind.get(local).copied().flatten()
                            == Some(handling)
                    {
                        // `local` was defined inside this catch handler's `try` region;
                        // `wire_unwind_cleanup_pads` already drops it on every throwing
                        // edge before jumping here.
                    } else if let Some(&flag) = self.drop_flags.get(local) {
                        let ty = self.local_decl_ty(*local);
                        let sr_inner = self.ctx.meta.slot_ref_locals.get(local).cloned();
                        let val_place = self.value_place(*local);
                        // `emit_guarded_drop_places` checks `flag` AND `heap.is_owned`
                        // (both for regular values via `emit_drop_value` and for `SlotRef`!).
                        let start_bb = self.blocks.len();
                        self.emit_guarded_drop_places(
                            val_place,
                            Place::Local(flag),
                            &ty,
                            sr_inner.as_ref(),
                        )?;
                        self.record_cleanups_on_new_blocks(start_bb, active_cleanups);
                    }
                }
                PreStmt::EndBorrow { .. }
                | PreStmt::StorageDead { .. }
                | PreStmt::SurfaceError { .. } => {}
                PreStmt::BindingLifetime { dest, expr, .. } => {
                    let resolved_dest = self.resolve_alias_place(dest);
                    self.elaborate_binding_lifetime(*expr, &resolved_dest)?;
                }
                PreStmt::MarkDynamicArg { dest, src } => {
                    let resolved_dest = self.resolve_alias_place(dest);
                    let mark = match src.mode() {
                        Some(AccessMode::Borrow) => 0i64,
                        Some(AccessMode::BorrowMut) => 1i64,
                        Some(AccessMode::Own | AccessMode::Exclusive | AccessMode::Copy) | None => {
                            2i64
                        }
                    };
                    self.assign_constant(resolved_dest, Constant::Int(mark));
                }
                PreStmt::DeferRegister { defer_id, body, .. } => {
                    self.registered_defers.insert(*defer_id, (**body).clone());
                    active_cleanups.push(ActiveCleanupEntry {
                        kind: CleanupKind::Defer(*defer_id),
                        defining_unwind: self.cur_unwind,
                    });
                }
                PreStmt::DeferExit { defer_id } => {
                    active_cleanups
                        .retain(|e| !matches!(e.kind, CleanupKind::Defer(id) if id == *defer_id));
                    if let Some(defer_body) = self.registered_defers.get(defer_id).cloned() {
                        let outer = active_cleanups.clone();
                        self.inline_defer_body_shielded(&defer_body, &outer)?;
                    }
                }
                PreStmt::ScopeEnter {
                    scope_id,
                    tasks_local,
                } => {
                    let future_ty = DeclRuntimeTy::Future(
                        Box::new(DeclRuntimeTy::Unknown),
                        Box::new(DeclRuntimeTy::Unknown),
                    );
                    let runtime =
                        RuntimeLowering::of(self.ctx.db, self.ctx.file.source_root(self.ctx.db));
                    let tmpl = tir2_to_template(&Tir2Ty::from(&future_ty), &runtime, &[]);
                    let tmpl = self.ctx.interner.intern_template(&tmpl);
                    self.push_stmt(StatementKind::Assign {
                        destination: Place::Local(*tasks_local),
                        value: Rvalue::Array(tmpl, Vec::new()),
                    });
                    active_cleanups.push(ActiveCleanupEntry {
                        kind: CleanupKind::Scope {
                            scope_id: *scope_id,
                            tasks_local: *tasks_local,
                        },
                        defining_unwind: self.cur_unwind,
                    });
                }
                PreStmt::ScopeExit { scope_id } => {
                    let tasks_local = active_cleanups.iter().rev().find_map(|e| match e.kind {
                        CleanupKind::Scope {
                            scope_id: id,
                            tasks_local,
                        } if id == *scope_id => Some(tasks_local),
                        _ => None,
                    });
                    if let Some(tasks) = tasks_local {
                        // Keep the Scope cleanup active across `_scope_join` so if
                        // `_scope_join` throws (task failure or cancellation), its unwind
                        // pad calls `_scope_abandon(tasks)` to cancel remaining tasks.
                        self.record_block_cleanups(self.cur_block, active_cleanups);
                        self.call_scope_function("_scope_join", tasks);
                    }
                    active_cleanups.retain(
                        |e| !matches!(e.kind, CleanupKind::Scope { scope_id: id, .. } if id == *scope_id),
                    );
                    self.record_block_cleanups(self.cur_block, active_cleanups);
                }
                PreStmt::ClosureBody {
                    lambda_idx,
                    dest,
                    captures,
                    body: closure_body,
                    ..
                } => {
                    let resolved_dest = self.resolve_alias_place(dest);
                    self.elaborate_closure(*lambda_idx, &resolved_dest, captures, closure_body)?;
                }
            },
        }
        Ok(())
    }

    fn lower_call_args_preserving_non_escaping_once(
        &mut self,
        args: &[PreOperand],
        non_escaping_flags: Option<&(Vec<bool>, usize)>,
    ) -> (Vec<Operand>, Vec<(Place, DeclRuntimeTy)>) {
        let mut lowered = Vec::with_capacity(args.len());
        let mut post_call_drops = Vec::new();
        for (i, o) in args.iter().enumerate() {
            let is_non_esc_once = non_escaping_flags
                .and_then(|(flags, ntypeargs)| {
                    i.checked_sub(*ntypeargs)
                        .and_then(|vi| flags.get(vi))
                        .copied()
                })
                .unwrap_or(false);
            if is_non_esc_once && let PreOperand::Place { place, .. } = o {
                let resolved = self.resolve_alias_place(place);
                // Do NOT clear `drop_flag[resolved]` before the call: the callee holds
                // a `Look` reference and will not drop `resolved` if it returns/throws
                // without calling it. Instead we drop `resolved` right after the call
                // (or on unwind if the call throws); if the callee DID call it, its
                // capture flags are already cleared so the drop thunk is a safe no-op!
                if !self.ctx.meta.suppress_owned_drops {
                    let ty = self
                        .place_decl_ty(&resolved)
                        .unwrap_or(DeclRuntimeTy::Unknown);
                    if self.type_needs_deterministic_drop(&ty) {
                        post_call_drops.push((resolved.clone(), ty));
                    }
                }
                lowered.push(Operand::Copy(resolved));
            } else {
                lowered.push(self.lower_operand(o));
            }
        }
        (lowered, post_call_drops)
    }

    fn splice_post_call_once_drops(
        &mut self,
        target: BlockId,
        drops: Vec<(Place, DeclRuntimeTy)>,
        active_cleanups: &[ActiveCleanupEntry],
    ) -> Result<BlockId, MirInternalError> {
        if drops.is_empty() {
            return Ok(target);
        }
        let split = self.create_block();
        if !self.in_unwind_pad {
            self.record_block_cleanups(split, active_cleanups);
        }
        let saved = self.cur_block;
        self.cur_block = split;
        let start_bb = self.blocks.len();
        for (place, ty) in drops {
            match place {
                Place::Local(l) | Place::Deref(CellId::Local(l))
                    if self.drop_flags.contains_key(&l) =>
                {
                    let flag = self.drop_flags[&l];
                    let val_place = self.value_place(l);
                    let l_ty = self.local_decl_ty(l);
                    let sr_inner = self.ctx.meta.slot_ref_locals.get(&l).cloned();
                    self.emit_guarded_drop_places(
                        val_place,
                        Place::Local(flag),
                        &l_ty,
                        sr_inner.as_ref(),
                    )?;
                }
                Place::Deref(CellId::Capture(cap_idx)) | Place::Capture(cap_idx)
                    if self.ctx.owned_capture_flags.contains_key(&cap_idx) =>
                {
                    let (flag_cap, cap_ty) = self.ctx.owned_capture_flags[&cap_idx].clone();
                    let val_place = Place::Deref(CellId::Capture(cap_idx));
                    let flag_place = Place::Deref(CellId::Capture(flag_cap));
                    self.emit_guarded_drop_places(val_place, flag_place, &cap_ty, None)?;
                }
                other => {
                    self.shielded(|this| this.emit_drop_value(Operand::Copy(other), &ty))?;
                }
            }
        }
        self.record_cleanups_on_new_blocks(start_bb, active_cleanups);
        self.set_term(Terminator::Goto { target });
        self.cur_block = saved;
        Ok(split)
    }

    fn lower_dynamic_call_callee(&mut self, callee: &PreOperand) -> (Operand, Option<Place>) {
        if let PreOperand::Place {
            mode: AccessMode::Own,
            place,
        } = callee
        {
            let resolved = self.resolve_alias_place(place);
            // Do NOT clear `drop_flag[resolved]` before `CallDynamic`: if argument
            // validation fails (`InvalidArgumentError`) before the `once` closure runs,
            // `wire_dynamic_call_cleanups` drops `resolved` on unwind (and clears its
            // drop flag on normal return).
            (Operand::Copy(resolved.clone()), Some(resolved))
        } else {
            (self.lower_operand(callee), None)
        }
    }

    fn elaborate_terminator(
        &mut self,
        term: &Terminator<PreMir>,
        orig_bi: Option<usize>,
        active_cleanups: &[ActiveCleanupEntry],
    ) -> Result<(), MirInternalError> {
        match term {
            Terminator::Goto { target } => {
                self.set_term(Terminator::Goto { target: *target });
            }
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                let c = self.lower_operand(condition);
                self.set_term(Terminator::Branch {
                    condition: c,
                    then_block: *then_block,
                    else_block: *else_block,
                });
            }
            Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => {
                let s = self.lower_operand(source);
                let target_then = self.maybe_arm_on_edge(*destination, *then_block);
                self.set_term(Terminator::NarrowBind {
                    source: s,
                    test: test.clone(),
                    destination: *destination,
                    then_block: target_then,
                    else_block: *else_block,
                });
            }
            Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                exhaustive,
                arm_names,
            } => {
                let d = self.lower_operand(discriminant);
                self.set_term(Terminator::Switch {
                    discriminant: d,
                    arms: arms.clone(),
                    otherwise: *otherwise,
                    exhaustive: *exhaustive,
                    arm_names: arm_names.clone(),
                });
            }
            Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
            } => {
                let non_esc = self.non_escaping_once_sig_for_term(term);
                let c = self.lower_operand(callee);
                let (a, post_once_drops) =
                    self.lower_call_args_preserving_non_escaping_once(args, non_esc.as_ref());
                let is_alias_write = matches!(
                    destination,
                    Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                );
                let resolved_dest = self.resolve_alias_place(destination);
                let (call_dest, real_target) = self.prepare_call_destination(
                    resolved_dest,
                    is_alias_write,
                    *target,
                    orig_bi,
                    active_cleanups,
                )?;
                let real_target = self.splice_post_call_once_drops(
                    real_target,
                    post_once_drops,
                    active_cleanups,
                )?;
                self.set_term(Terminator::Call {
                    has_trace: *has_trace,
                    callee: c,
                    args: a,
                    ntypeargs: *ntypeargs,
                    destination: call_dest,
                    target: real_target,
                    unwind: *unwind,
                });
            }
            Terminator::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind,
            } => {
                let non_esc = self.non_escaping_once_sig_for_term(term);
                let c = self.lower_operand(callee);
                let (a, post_once_drops) =
                    self.lower_call_args_preserving_non_escaping_once(args, non_esc.as_ref());
                let is_alias_write = matches!(
                    destination,
                    Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                );
                let resolved_dest = self.resolve_alias_place(destination);
                let (call_dest, real_target) = self.prepare_call_destination(
                    resolved_dest,
                    is_alias_write,
                    *target,
                    orig_bi,
                    active_cleanups,
                )?;
                let real_target = self.splice_post_call_once_drops(
                    real_target,
                    post_once_drops,
                    active_cleanups,
                )?;
                self.set_term(Terminator::CallValue {
                    has_trace: *has_trace,
                    layout: layout.clone(),
                    callee: c,
                    args: a,
                    destination: call_dest,
                    target: real_target,
                    unwind: *unwind,
                });
            }
            Terminator::VirtualCall {
                has_trace,
                layout,
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                unwind,
            } => {
                let non_esc = self.non_escaping_once_sig_for_term(term);
                let (a, post_once_drops) =
                    self.lower_call_args_preserving_non_escaping_once(args, non_esc.as_ref());
                let is_alias_write = matches!(
                    destination,
                    Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                );
                let resolved_dest = self.resolve_alias_place(destination);
                let (call_dest, real_target) = self.prepare_call_destination(
                    resolved_dest,
                    is_alias_write,
                    *target,
                    orig_bi,
                    active_cleanups,
                )?;
                let real_target = self.splice_post_call_once_drops(
                    real_target,
                    post_once_drops,
                    active_cleanups,
                )?;
                self.set_term(Terminator::VirtualCall {
                    has_trace: *has_trace,
                    layout: layout.clone(),
                    iface: iface.clone(),
                    method: method.clone(),
                    args: a,
                    ntypeargs: *ntypeargs,
                    self_arg: *self_arg,
                    destination: call_dest,
                    target: real_target,
                    unwind: *unwind,
                });
            }
            Terminator::CallDynamic {
                callee,
                kind,
                destination,
                target,
                unwind,
            } => {
                let (c, once_callee) = self.lower_dynamic_call_callee(callee);
                let (rt_kind, cleanup) = match kind {
                    DynamicCallKind::Named {
                        args_map,
                        allow_coercion,
                        ret_ty,
                    } => {
                        let map_ty = DeclRuntimeTy::Map {
                            key: Box::new(DeclRuntimeTy::String),
                            value: Box::new(DeclRuntimeTy::Unknown),
                        };
                        let lowered_map = self.lower_operand(args_map);
                        let map_local = self.operand_to_local(lowered_map, map_ty.clone());
                        (
                            DynamicCallKind::Named {
                                args_map: Operand::Copy(Place::Local(map_local)),
                                allow_coercion: self.lower_operand(allow_coercion),
                                ret_ty: ret_ty.as_ref().map(|o| self.lower_operand(o)),
                            },
                            DynamicCallCleanup::Named {
                                args_map: map_local,
                                args_map_ty: map_ty,
                                once_callee,
                            },
                        )
                    }
                    DynamicCallKind::Positional {
                        args_array,
                        marks_array,
                    } => {
                        let args_ty = DeclRuntimeTy::List(Box::new(DeclRuntimeTy::Unknown));
                        let marks_ty = DeclRuntimeTy::List(Box::new(DeclRuntimeTy::Int));
                        let lowered_args = self.lower_operand(args_array);
                        let lowered_marks = self.lower_operand(marks_array);
                        let args_local = self.operand_to_local(lowered_args, args_ty);
                        let marks_local = self.operand_to_local(lowered_marks, marks_ty);
                        (
                            DynamicCallKind::Positional {
                                args_array: Operand::Copy(Place::Local(args_local)),
                                marks_array: Operand::Copy(Place::Local(marks_local)),
                            },
                            DynamicCallCleanup::Positional {
                                args_array: args_local,
                                marks_array: marks_local,
                                once_callee,
                            },
                        )
                    }
                };
                if !self.ctx.meta.suppress_owned_drops {
                    self.dynamic_call_cleanups.push((self.cur_block, cleanup));
                }
                let is_alias_write = matches!(
                    destination,
                    Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                );
                let resolved_dest = self.resolve_alias_place(destination);
                let (call_dest, real_target) = self.prepare_call_destination(
                    resolved_dest,
                    is_alias_write,
                    *target,
                    orig_bi,
                    active_cleanups,
                )?;
                self.set_term(Terminator::CallDynamic {
                    callee: c,
                    kind: rt_kind,
                    destination: call_dest,
                    target: real_target,
                    unwind: *unwind,
                });
            }
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind,
            } => {
                let tas = type_args.iter().map(|o| self.lower_operand(o)).collect();
                let a = args.iter().map(|o| self.lower_operand(o)).collect();
                let is_alias_write = matches!(
                    destination,
                    Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                );
                let resolved_dest = self.resolve_alias_place(destination);
                let (call_dest, real_target) = self.prepare_call_destination(
                    resolved_dest,
                    is_alias_write,
                    *target,
                    orig_bi,
                    active_cleanups,
                )?;
                self.set_term(Terminator::HeapCall {
                    op: *op,
                    type_args: tas,
                    args: a,
                    destination: call_dest,
                    target: real_target,
                    unwind: *unwind,
                });
            }
            Terminator::Spawn {
                plan,
                future,
                resume,
                is_global,
            } => {
                let p = self.lower_operand(plan);
                let is_alias_write = matches!(
                    future,
                    Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                );
                let resolved_future = self.resolve_alias_place(future);
                let (call_future, real_resume) = self.prepare_call_destination(
                    resolved_future,
                    is_alias_write,
                    *resume,
                    orig_bi,
                    active_cleanups,
                )?;
                self.set_term(Terminator::Spawn {
                    plan: p,
                    future: call_future,
                    resume: real_resume,
                    is_global: *is_global,
                });
            }
            Terminator::Await {
                future,
                destination,
                target,
                unwind,
            } => {
                let resolved_future = self.resolve_alias_place(future);
                self.clear_drop_flag_for_place(&resolved_future);
                let await_future = if matches!(resolved_future, Place::Local(_)) {
                    resolved_future
                } else {
                    let fut_ty = self
                        .place_decl_ty(&resolved_future)
                        .unwrap_or(DeclRuntimeTy::Unknown);
                    let tmp = self.temp(fut_ty);
                    self.push_stmt(StatementKind::Assign {
                        destination: Place::Local(tmp),
                        value: Rvalue::Use(Operand::Copy(resolved_future)),
                    });
                    Place::Local(tmp)
                };
                let is_alias_write = matches!(
                    destination,
                    Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                );
                let resolved_dest = self.resolve_alias_place(destination);
                let (call_dest, real_target) = self.prepare_call_destination(
                    resolved_dest,
                    is_alias_write,
                    *target,
                    orig_bi,
                    active_cleanups,
                )?;
                self.set_term(Terminator::Await {
                    future: await_future,
                    destination: call_dest,
                    target: real_target,
                    unwind: *unwind,
                });
            }
            Terminator::Throw { value } => {
                let v = self.lower_operand(value);
                // Do NOT replay defers/scopes before `Throw`: `wire_unwind_cleanup_pads`
                // wires an unwind pad onto `Throw` so defers run under `handling = Some(pad)`
                // (preserving the thrown error as `ctx.cause` if a defer throws!).
                self.set_term(Terminator::Throw { value: v });
            }
            Terminator::Rethrow { value, context } => {
                let v = self.lower_operand(value);
                let c = self.lower_operand(context);
                self.set_term(Terminator::Rethrow {
                    value: v,
                    context: c,
                });
            }
            Terminator::Return => {
                self.replay_active_cleanups_lifo(active_cleanups)?;
                self.emit_owned_capture_exit_drops()?;
                if !self.is_terminated() {
                    self.set_term(Terminator::Return);
                }
            }
            Terminator::Unreachable => {
                self.set_term(Terminator::Unreachable);
            }
            Terminator::Phase(PreTerm::Lend { kind, value }) => {
                if self.ctx.meta.is_inline_mir {
                    let raw = self.lower_operand(value);
                    let is_ret_local = matches!(
                        &raw,
                        Operand::Copy(Place::Local(Local(0)))
                            | Operand::Move(Place::Local(Local(0)))
                    );
                    if !is_ret_local {
                        self.push_stmt(StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::Use(raw),
                        });
                    }
                    if !self.is_terminated() {
                        self.set_term(Terminator::Return);
                    }
                    return Ok(());
                }
                let val_op = match kind {
                    LendKind::MoveExclusive(local) => {
                        if let Some(&flag) = self.drop_flags.get(local) {
                            self.assign_constant(Place::Local(flag), Constant::Bool(false));
                        }
                        let raw = self.lower_operand(value);
                        if self.ctx.meta.lends_ret_mut() == Some(true)
                            && !self.ctx.meta.slot_ref_locals.contains_key(local)
                        {
                            // Fresh `Exclusive` value lent from a `lends mut` function: box into
                            // an owned `SlotRef` (`BORROWED = 0`) so callers can `SlotRefLoad`/
                            // `SlotRefStore` and drop it if owned at NLL close!
                            let val_ty = self.local_decl_ty(*local);
                            let cell = self.declare_captured_temp(val_ty);
                            self.push_stmt(StatementKind::Assign {
                                destination: Place::Deref(CellId::Local(cell)),
                                value: Rvalue::Use(raw),
                            });
                            let sr = self.temp(DeclRuntimeTy::Unknown);
                            self.push_stmt(StatementKind::Assign {
                                destination: Place::Local(sr),
                                value: Rvalue::Heap {
                                    op: InlineHeapOp::Alloc(AllocHeapOp::SlotRefNewCell),
                                    args: vec![Operand::Copy(Place::Local(cell))],
                                },
                            });
                            Operand::Copy(Place::Local(sr))
                        } else {
                            raw
                        }
                    }
                    LendKind::Borrow(_) => {
                        let raw = self.lower_operand(value);
                        let ret_ty = if self.ctx.meta.lends_ret_mut() == Some(true) {
                            DeclRuntimeTy::Unknown
                        } else {
                            self.local_decl_ty(Local(0))
                        };
                        if !crate::borrow_ctx::runtime_ty_is_always_copy(&ret_ty) {
                            self.emit_mark_borrowed(raw, &ret_ty)
                        } else {
                            raw
                        }
                    }
                };
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(val_op),
                });
                self.replay_active_cleanups_lifo(active_cleanups)?;
                self.emit_owned_capture_exit_drops()?;
                if !self.is_terminated() {
                    self.set_term(Terminator::Return);
                }
            }
        }
        Ok(())
    }

    fn prepare_call_destination(
        &mut self,
        resolved_dest: Place,
        is_alias_write: bool,
        target: BlockId,
        orig_bi: Option<usize>,
        active_cleanups: &[ActiveCleanupEntry],
    ) -> Result<(Place, BlockId), MirInternalError> {
        // 1. Route ALL `Place::Index { kind: IndexKind::Map }` call destinations through `MapSet`.
        if !self.ctx.meta.is_inline_mir
            && let Place::Index {
                base,
                index,
                kind: IndexKind::Map,
            } = resolved_dest
        {
            let val_ty = self
                .place_decl_ty(&Place::Index {
                    base: base.clone(),
                    index,
                    kind: IndexKind::Map,
                })
                .unwrap_or(DeclRuntimeTy::Unknown);
            let new_val = self.temp(val_ty.clone());
            let split = self.create_block();
            if !self.in_unwind_pad {
                self.record_block_cleanups(split, active_cleanups);
            }
            let saved = self.cur_block;
            self.cur_block = split;
            self.emit_map_place_store(
                *base,
                index,
                Operand::Move(Place::Local(new_val)),
                &val_ty,
                active_cleanups,
            )?;
            self.set_term(Terminator::Goto { target });
            self.cur_block = saved;
            return Ok((Place::Local(new_val), split));
        }

        // 2. Overwrite drop on a `drop_flags`-tracked local (user binding, `MutPlaceAlias`,
        //    or any call destination inside a `defer` body where `orig_bi` is `None`).
        let overwrite_local = match &resolved_dest {
            Place::Local(l) | Place::Deref(CellId::Local(l))
                if self.drop_flags.contains_key(l)
                    && (is_alias_write
                        || (!self.pre_metas[l.0].is_synthetic_temp
                            && orig_bi
                                .map(|bi| {
                                    self.pre_assigned_before_term
                                        .get(bi)
                                        .and_then(|v| v.get(l.0))
                                        .copied()
                                        .unwrap_or(false)
                                })
                                .unwrap_or(true))) =>
            {
                Some(*l)
            }
            _ => None,
        };
        if let Some(dest_local) = overwrite_local
            && let Some(&flag) = self.drop_flags.get(&dest_local)
        {
            let dest_ty = self.local_decl_ty(dest_local);
            let sr_inner = self.ctx.meta.slot_ref_locals.get(&dest_local).cloned();
            let new_val = self.temp(dest_ty.clone());
            let split = self.create_block();
            if !self.in_unwind_pad {
                self.record_block_cleanups(split, active_cleanups);
            }
            let saved = self.cur_block;
            self.cur_block = split;
            let old_flag = self.temp(DeclRuntimeTy::Bool);
            self.push_stmt(StatementKind::Assign {
                destination: Place::Local(old_flag),
                value: Rvalue::Use(Operand::Copy(Place::Local(flag))),
            });
            let old_val = self.temp(dest_ty.clone());
            self.push_stmt(StatementKind::Assign {
                destination: Place::Local(old_val),
                value: Rvalue::Use(Operand::Copy(resolved_dest.clone())),
            });
            self.push_stmt(StatementKind::Assign {
                destination: resolved_dest,
                value: Rvalue::Use(Operand::Move(Place::Local(new_val))),
            });
            self.assign_constant(Place::Local(flag), Constant::Bool(true));
            let start_bb = self.blocks.len();
            self.emit_guarded_drop_places(
                Place::Local(old_val),
                Place::Local(old_flag),
                &dest_ty,
                sr_inner.as_ref(),
            )?;
            self.record_cleanups_on_new_blocks(start_bb, active_cleanups);
            self.set_term(Terminator::Goto { target });
            self.cur_block = saved;
            return Ok((Place::Local(new_val), split));
        }

        // 3. Overwrite drop on `Place::Field`, `Place::Index { kind: Array }`, or any
        //    remaining `MutPlaceAlias` destination.
        let is_projected_or_alias = is_alias_write
            || matches!(
                resolved_dest,
                Place::Field { .. }
                    | Place::Index {
                        kind: IndexKind::Array,
                        ..
                    }
            );
        if is_projected_or_alias
            && !self.ctx.meta.suppress_owned_drops
            && !self.ctx.meta.is_inline_mir
        {
            let dest_ty = self
                .place_decl_ty(&resolved_dest)
                .unwrap_or(DeclRuntimeTy::Unknown);
            if self.type_needs_deterministic_drop(&dest_ty) {
                let new_val = self.temp(dest_ty.clone());
                let split = self.create_block();
                if !self.in_unwind_pad {
                    self.record_block_cleanups(split, active_cleanups);
                }
                let saved = self.cur_block;
                self.cur_block = split;
                let old_val = self.temp(dest_ty.clone());
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(old_val),
                    value: Rvalue::Use(Operand::Copy(resolved_dest.clone())),
                });
                self.push_stmt(StatementKind::Assign {
                    destination: resolved_dest,
                    value: Rvalue::Use(Operand::Move(Place::Local(new_val))),
                });
                let start_bb = self.blocks.len();
                self.shielded(|this| {
                    this.emit_drop_value(Operand::Copy(Place::Local(old_val)), &dest_ty)
                })?;
                self.record_cleanups_on_new_blocks(start_bb, active_cleanups);
                self.set_term(Terminator::Goto { target });
                self.cur_block = saved;
                return Ok((Place::Local(new_val), split));
            }
        }

        let real_target = self.maybe_arm_place_on_edge(&resolved_dest, target);
        Ok((resolved_dest, real_target))
    }

    fn maybe_arm_place_on_edge(&mut self, dest: &Place, target: BlockId) -> BlockId {
        match dest {
            Place::Local(l) | Place::Deref(CellId::Local(l)) => self.maybe_arm_on_edge(*l, target),
            _ => target,
        }
    }

    fn maybe_arm_on_edge(&mut self, local: Local, target: BlockId) -> BlockId {
        let Some(&flag) = self.drop_flags.get(&local) else {
            return target;
        };
        let split = self.create_block();
        let saved = self.cur_block;
        self.cur_block = split;
        self.assign_constant(Place::Local(flag), Constant::Bool(true));
        self.set_term(Terminator::Goto { target });
        self.cur_block = saved;
        split
    }

    fn replay_active_cleanups_lifo(
        &mut self,
        cleanups: &[ActiveCleanupEntry],
    ) -> Result<(), MirInternalError> {
        for (rev_idx, entry) in cleanups.iter().rev().enumerate() {
            if self.is_terminated() {
                break;
            }
            let remaining_len = cleanups.len() - 1 - rev_idx;
            let remaining_cleanups = &cleanups[..remaining_len];
            match entry.kind {
                CleanupKind::Defer(defer_id) => {
                    if let Some(defer_body) = self.registered_defers.get(&defer_id).cloned() {
                        self.inline_defer_body_shielded(&defer_body, remaining_cleanups)?;
                    }
                }
                CleanupKind::Scope { tasks_local, .. } => {
                    if !self.in_unwind_pad {
                        self.record_block_cleanups(self.cur_block, &cleanups[..=remaining_len]);
                    }
                    self.call_scope_function("_scope_join", tasks_local);
                    if !self.in_unwind_pad {
                        self.record_block_cleanups(self.cur_block, remaining_cleanups);
                    }
                }
            }
        }
        Ok(())
    }

    fn emit_owned_capture_exit_drops(&mut self) -> Result<(), MirInternalError> {
        if self.ctx.owned_capture_flags.is_empty() || self.ctx.meta.suppress_owned_drops {
            return Ok(());
        }
        let mut caps: Vec<(usize, usize, DeclRuntimeTy)> = self
            .ctx
            .owned_capture_flags
            .iter()
            .map(|(&val_cap, (flag_cap, ty))| (val_cap, *flag_cap, ty.clone()))
            .collect();
        caps.sort_by_key(|c| std::cmp::Reverse(c.0));
        for (val_cap, flag_cap, ty) in caps {
            if self.is_terminated() {
                break;
            }
            let start_bb = self.blocks.len();
            self.emit_guarded_drop_places(
                Place::Deref(CellId::Capture(val_cap)),
                Place::Deref(CellId::Capture(flag_cap)),
                &ty,
                None,
            )?;
            self.record_cleanups_on_new_blocks(start_bb, &[]);
        }
        Ok(())
    }

    fn inline_defer_body_shielded(
        &mut self,
        defer_body: &MirBody<PreMir>,
        outer_cleanups: &[ActiveCleanupEntry],
    ) -> Result<(), MirInternalError> {
        if defer_body.blocks.is_empty() {
            return Ok(());
        }
        let base_block_offset = self.blocks.len();
        let exit_bb = BlockId(base_block_offset + defer_body.blocks.len());
        let saved_shield = self.shield_depth;
        self.shield_depth += 1;

        for (i, dbb) in defer_body.blocks.iter().enumerate() {
            let id = BlockId(base_block_offset + i);
            let mut out_bb = BasicBlock::new(id);
            out_bb.unwind = dbb
                .unwind
                .map(|u| BlockId(base_block_offset + u.0))
                .or(self.cur_unwind);
            out_bb.handling = dbb
                .handling
                .map(|h| BlockId(base_block_offset + h.0))
                .or(self.cur_handling);
            out_bb.landing = dbb.landing;
            out_bb.shielded = true;
            self.blocks.push(out_bb);
            if self.in_unwind_pad {
                self.unwind_pad_blocks.insert(id);
            }
        }
        let mut out_exit = BasicBlock::new(exit_bb);
        out_exit.unwind = self.cur_unwind;
        out_exit.handling = self.cur_handling;
        out_exit.shielded = saved_shield > 0;
        self.blocks.push(out_exit);
        if self.in_unwind_pad {
            self.unwind_pad_blocks.insert(exit_bb);
        } else {
            self.record_block_cleanups(exit_bb, outer_cleanups);
        }

        let entry_bb = BlockId(base_block_offset + defer_body.entry.0);
        self.set_term(Terminator::Goto { target: entry_bb });

        // `register_defer_stmt` reserves every defer-local slot in the parent
        // `MirBody<PreMir>` at identical `Local` indices.
        debug_assert!(
            defer_body.locals.len() <= self.pre_metas.len(),
            "defer_body locals ({}) must be reserved in parent pre_metas ({})",
            defer_body.locals.len(),
            self.pre_metas.len(),
        );

        let remap = |b: BlockId| BlockId(base_block_offset + b.0);
        let n_defer = defer_body.blocks.len();
        let mut defer_entry_cleanups: Vec<Option<Vec<ActiveCleanupEntry>>> = vec![None; n_defer];
        defer_entry_cleanups[defer_body.entry.0] = Some(Vec::new());
        let mut work = std::collections::VecDeque::new();
        work.push_back(defer_body.entry.0);
        while let Some(bi) = work.pop_front() {
            let mut cur = defer_entry_cleanups[bi].clone().unwrap_or_default();
            let dbb = &defer_body.blocks[bi];
            for stmt in &dbb.statements {
                match &stmt.kind {
                    StatementKind::Phase(PreStmt::DeferRegister { defer_id, .. }) => {
                        cur.push(ActiveCleanupEntry {
                            kind: CleanupKind::Defer(*defer_id),
                            defining_unwind: dbb.unwind.map(remap).or(self.cur_unwind),
                        });
                    }
                    StatementKind::Phase(PreStmt::DeferExit { defer_id }) => {
                        cur.retain(
                            |e| !matches!(e.kind, CleanupKind::Defer(id) if id == *defer_id),
                        );
                    }
                    StatementKind::Phase(PreStmt::ScopeEnter {
                        scope_id,
                        tasks_local,
                    }) => {
                        cur.push(ActiveCleanupEntry {
                            kind: CleanupKind::Scope {
                                scope_id: *scope_id,
                                tasks_local: *tasks_local,
                            },
                            defining_unwind: dbb.unwind.map(remap).or(self.cur_unwind),
                        });
                    }
                    StatementKind::Phase(PreStmt::ScopeExit { scope_id }) => {
                        cur.retain(
                            |e| !matches!(e.kind, CleanupKind::Scope { scope_id: id, .. } if id == *scope_id),
                        );
                    }
                    _ => {}
                }
            }
            if let Some(term) = &dbb.terminator {
                for succ in term.successors() {
                    if succ.0 < n_defer && defer_entry_cleanups[succ.0].is_none() {
                        defer_entry_cleanups[succ.0] = Some(cur.clone());
                        work.push_back(succ.0);
                    }
                }
            }
        }

        for (i, dbb) in defer_body.blocks.iter().enumerate() {
            self.cur_block = BlockId(base_block_offset + i);
            let mut combined_cleanups = outer_cleanups.to_vec();
            let nested_start = combined_cleanups.len();
            combined_cleanups.extend(defer_entry_cleanups[i].iter().flatten().cloned());
            for stmt in &dbb.statements {
                if self.is_terminated() {
                    break;
                }
                if !self.in_unwind_pad {
                    self.record_block_cleanups(self.cur_block, &combined_cleanups);
                }
                self.cur_span = self.resolve_loc(stmt.span);
                self.elaborate_stmt(stmt, None, &mut combined_cleanups)?;
            }
            if !self.is_terminated() {
                if !self.in_unwind_pad {
                    self.record_block_cleanups(self.cur_block, &combined_cleanups);
                }
                self.cur_span = self.resolve_loc(dbb.terminator_span);
                match &dbb.terminator {
                    Some(Terminator::Return) | None => {
                        let nested_only = if nested_start <= combined_cleanups.len() {
                            combined_cleanups[nested_start..].to_vec()
                        } else {
                            Vec::new()
                        };
                        self.replay_active_cleanups_lifo(&nested_only)?;
                        if !self.is_terminated() {
                            self.set_term(Terminator::Goto { target: exit_bb });
                        }
                    }
                    Some(Terminator::Goto { target }) => {
                        self.set_term(Terminator::Goto {
                            target: remap(*target),
                        });
                    }
                    Some(Terminator::Branch {
                        condition,
                        then_block,
                        else_block,
                    }) => {
                        let c = self.lower_operand(condition);
                        self.set_term(Terminator::Branch {
                            condition: c,
                            then_block: remap(*then_block),
                            else_block: remap(*else_block),
                        });
                    }
                    Some(Terminator::Switch {
                        discriminant,
                        arms,
                        otherwise,
                        exhaustive,
                        arm_names,
                    }) => {
                        let d = self.lower_operand(discriminant);
                        let remapped_arms = arms.iter().map(|(k, b)| (*k, remap(*b))).collect();
                        self.set_term(Terminator::Switch {
                            discriminant: d,
                            arms: remapped_arms,
                            otherwise: remap(*otherwise),
                            exhaustive: *exhaustive,
                            arm_names: arm_names.clone(),
                        });
                    }
                    Some(Terminator::NarrowBind {
                        source,
                        test,
                        destination,
                        then_block,
                        else_block,
                    }) => {
                        let s = self.lower_operand(source);
                        let then_remapped = remap(*then_block);
                        let real_then = self.maybe_arm_on_edge(*destination, then_remapped);
                        self.set_term(Terminator::NarrowBind {
                            source: s,
                            test: test.clone(),
                            destination: *destination,
                            then_block: real_then,
                            else_block: remap(*else_block),
                        });
                    }
                    Some(
                        term @ Terminator::Call {
                            has_trace,
                            callee,
                            args,
                            ntypeargs,
                            destination,
                            target,
                            unwind,
                        },
                    ) => {
                        let non_esc = self.non_escaping_once_sig_for_term(term);
                        let c = self.lower_operand(callee);
                        let (a, post_once_drops) = self
                            .lower_call_args_preserving_non_escaping_once(args, non_esc.as_ref());
                        let is_alias_write = matches!(
                            destination,
                            Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                        );
                        let resolved_dest = self.resolve_alias_place(destination);
                        let (call_dest, real_target) = self.prepare_call_destination(
                            resolved_dest,
                            is_alias_write,
                            remap(*target),
                            None,
                            &combined_cleanups,
                        )?;
                        let real_target = self.splice_post_call_once_drops(
                            real_target,
                            post_once_drops,
                            &combined_cleanups,
                        )?;
                        self.set_term(Terminator::Call {
                            has_trace: *has_trace,
                            callee: c,
                            args: a,
                            ntypeargs: *ntypeargs,
                            destination: call_dest,
                            target: real_target,
                            unwind: unwind.map(remap).or(self.cur_unwind),
                        });
                    }
                    Some(
                        term @ Terminator::CallValue {
                            has_trace,
                            layout,
                            callee,
                            args,
                            destination,
                            target,
                            unwind,
                        },
                    ) => {
                        let non_esc = self.non_escaping_once_sig_for_term(term);
                        let c = self.lower_operand(callee);
                        let (a, post_once_drops) = self
                            .lower_call_args_preserving_non_escaping_once(args, non_esc.as_ref());
                        let is_alias_write = matches!(
                            destination,
                            Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                        );
                        let resolved_dest = self.resolve_alias_place(destination);
                        let (call_dest, real_target) = self.prepare_call_destination(
                            resolved_dest,
                            is_alias_write,
                            remap(*target),
                            None,
                            &combined_cleanups,
                        )?;
                        let real_target = self.splice_post_call_once_drops(
                            real_target,
                            post_once_drops,
                            &combined_cleanups,
                        )?;
                        self.set_term(Terminator::CallValue {
                            has_trace: *has_trace,
                            layout: layout.clone(),
                            callee: c,
                            args: a,
                            destination: call_dest,
                            target: real_target,
                            unwind: unwind.map(remap).or(self.cur_unwind),
                        });
                    }
                    Some(
                        term @ Terminator::VirtualCall {
                            has_trace,
                            layout,
                            iface,
                            method,
                            args,
                            ntypeargs,
                            self_arg,
                            destination,
                            target,
                            unwind,
                        },
                    ) => {
                        let non_esc = self.non_escaping_once_sig_for_term(term);
                        let (a, post_once_drops) = self
                            .lower_call_args_preserving_non_escaping_once(args, non_esc.as_ref());
                        let is_alias_write = matches!(
                            destination,
                            Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                        );
                        let resolved_dest = self.resolve_alias_place(destination);
                        let (call_dest, real_target) = self.prepare_call_destination(
                            resolved_dest,
                            is_alias_write,
                            remap(*target),
                            None,
                            &combined_cleanups,
                        )?;
                        let real_target = self.splice_post_call_once_drops(
                            real_target,
                            post_once_drops,
                            &combined_cleanups,
                        )?;
                        self.set_term(Terminator::VirtualCall {
                            has_trace: *has_trace,
                            layout: layout.clone(),
                            iface: iface.clone(),
                            method: method.clone(),
                            args: a,
                            ntypeargs: *ntypeargs,
                            self_arg: *self_arg,
                            destination: call_dest,
                            target: real_target,
                            unwind: unwind.map(remap).or(self.cur_unwind),
                        });
                    }
                    Some(Terminator::CallDynamic {
                        callee,
                        kind,
                        destination,
                        target,
                        unwind,
                    }) => {
                        let (c, once_callee) = self.lower_dynamic_call_callee(callee);
                        let (rt_kind, cleanup) = match kind {
                            DynamicCallKind::Named {
                                args_map,
                                allow_coercion,
                                ret_ty,
                            } => {
                                let map_ty = DeclRuntimeTy::Map {
                                    key: Box::new(DeclRuntimeTy::String),
                                    value: Box::new(DeclRuntimeTy::Unknown),
                                };
                                let lowered_map = self.lower_operand(args_map);
                                let map_local = self.operand_to_local(lowered_map, map_ty.clone());
                                (
                                    DynamicCallKind::Named {
                                        args_map: Operand::Copy(Place::Local(map_local)),
                                        allow_coercion: self.lower_operand(allow_coercion),
                                        ret_ty: ret_ty.as_ref().map(|o| self.lower_operand(o)),
                                    },
                                    DynamicCallCleanup::Named {
                                        args_map: map_local,
                                        args_map_ty: map_ty,
                                        once_callee,
                                    },
                                )
                            }
                            DynamicCallKind::Positional {
                                args_array,
                                marks_array,
                            } => {
                                let args_ty = DeclRuntimeTy::List(Box::new(DeclRuntimeTy::Unknown));
                                let marks_ty = DeclRuntimeTy::List(Box::new(DeclRuntimeTy::Int));
                                let lowered_args = self.lower_operand(args_array);
                                let lowered_marks = self.lower_operand(marks_array);
                                let args_local = self.operand_to_local(lowered_args, args_ty);
                                let marks_local = self.operand_to_local(lowered_marks, marks_ty);
                                (
                                    DynamicCallKind::Positional {
                                        args_array: Operand::Copy(Place::Local(args_local)),
                                        marks_array: Operand::Copy(Place::Local(marks_local)),
                                    },
                                    DynamicCallCleanup::Positional {
                                        args_array: args_local,
                                        marks_array: marks_local,
                                        once_callee,
                                    },
                                )
                            }
                        };
                        if !self.ctx.meta.suppress_owned_drops {
                            self.dynamic_call_cleanups.push((self.cur_block, cleanup));
                        }
                        let is_alias_write = matches!(
                            destination,
                            Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                        );
                        let resolved_dest = self.resolve_alias_place(destination);
                        let (call_dest, real_target) = self.prepare_call_destination(
                            resolved_dest,
                            is_alias_write,
                            remap(*target),
                            None,
                            &combined_cleanups,
                        )?;
                        self.set_term(Terminator::CallDynamic {
                            callee: c,
                            kind: rt_kind,
                            destination: call_dest,
                            target: real_target,
                            unwind: unwind.map(remap).or(self.cur_unwind),
                        });
                    }
                    Some(Terminator::HeapCall {
                        op,
                        type_args,
                        args,
                        destination,
                        target,
                        unwind,
                    }) => {
                        let tas = type_args.iter().map(|o| self.lower_operand(o)).collect();
                        let a = args.iter().map(|o| self.lower_operand(o)).collect();
                        let is_alias_write = matches!(
                            destination,
                            Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                        );
                        let resolved_dest = self.resolve_alias_place(destination);
                        let (call_dest, real_target) = self.prepare_call_destination(
                            resolved_dest,
                            is_alias_write,
                            remap(*target),
                            None,
                            &combined_cleanups,
                        )?;
                        self.set_term(Terminator::HeapCall {
                            op: *op,
                            type_args: tas,
                            args: a,
                            destination: call_dest,
                            target: real_target,
                            unwind: unwind.map(remap).or(self.cur_unwind),
                        });
                    }
                    Some(Terminator::Spawn {
                        plan,
                        future,
                        resume,
                        is_global,
                    }) => {
                        let p = self.lower_operand(plan);
                        let is_alias_write = matches!(
                            future,
                            Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                        );
                        let resolved_future = self.resolve_alias_place(future);
                        let (call_future, real_resume) = self.prepare_call_destination(
                            resolved_future,
                            is_alias_write,
                            remap(*resume),
                            None,
                            &combined_cleanups,
                        )?;
                        self.set_term(Terminator::Spawn {
                            plan: p,
                            future: call_future,
                            resume: real_resume,
                            is_global: *is_global,
                        });
                    }
                    Some(Terminator::Await {
                        future,
                        destination,
                        target,
                        unwind,
                    }) => {
                        let resolved_future = self.resolve_alias_place(future);
                        self.clear_drop_flag_for_place(&resolved_future);
                        let await_future = if matches!(resolved_future, Place::Local(_)) {
                            resolved_future
                        } else {
                            let fut_ty = self
                                .place_decl_ty(&resolved_future)
                                .unwrap_or(DeclRuntimeTy::Unknown);
                            let tmp = self.temp(fut_ty);
                            self.push_stmt(StatementKind::Assign {
                                destination: Place::Local(tmp),
                                value: Rvalue::Use(Operand::Copy(resolved_future)),
                            });
                            Place::Local(tmp)
                        };
                        let is_alias_write = matches!(
                            destination,
                            Place::Local(l) if self.ctx.meta.place_alias_locals.contains_key(l)
                        );
                        let resolved_dest = self.resolve_alias_place(destination);
                        let (call_dest, real_target) = self.prepare_call_destination(
                            resolved_dest,
                            is_alias_write,
                            remap(*target),
                            None,
                            &combined_cleanups,
                        )?;
                        self.set_term(Terminator::Await {
                            future: await_future,
                            destination: call_dest,
                            target: real_target,
                            unwind: unwind.map(remap).or(self.cur_unwind),
                        });
                    }
                    Some(other) => {
                        self.elaborate_terminator(other, None, &combined_cleanups)?;
                    }
                }
            }
        }

        self.shield_depth = saved_shield;
        self.cur_block = exit_bb;
        Ok(())
    }

    /// Compute static definite assignment immediately before every statement and
    /// before the terminator of `self.pre_body` (matching `optimize.rs`'s validator lattice).
    fn compute_pre_assigned_before_stmt(&self) -> (Vec<Vec<Vec<bool>>>, Vec<Vec<bool>>) {
        let n_blocks = self.pre_body.blocks.len();
        let n_locals = self.pre_body.locals.len();
        let stmt_def = |stmt: &Statement<PreMir>| match &stmt.kind {
            StatementKind::Assign {
                destination: Place::Local(l) | Place::Deref(CellId::Local(l)),
                ..
            }
            | StatementKind::Phase(
                PreStmt::Construct {
                    dest: Place::Local(l) | Place::Deref(CellId::Local(l)),
                    ..
                }
                | PreStmt::ClosureBody {
                    dest: Place::Local(l) | Place::Deref(CellId::Local(l)),
                    ..
                }
                | PreStmt::BindingLifetime {
                    dest: Place::Local(l) | Place::Deref(CellId::Local(l)),
                    ..
                }
                | PreStmt::MarkDynamicArg {
                    dest: Place::Local(l) | Place::Deref(CellId::Local(l)),
                    ..
                },
            ) => Some(*l),
            _ => None,
        };
        let state_in = compute_assigned_state_in(
            &self.pre_body.blocks,
            self.pre_body.entry,
            n_locals,
            self.ctx.meta.arity,
            stmt_def,
        );

        let mut per_block_stmt = Vec::with_capacity(n_blocks);
        let mut per_block_term = Vec::with_capacity(n_blocks);
        for bi in 0..n_blocks {
            let bb = &self.pre_body.blocks[bi];
            let mut cur = state_in[bi]
                .clone()
                .unwrap_or_else(|| vec![false; n_locals]);
            if let Some(landing) = bb.landing {
                if landing.error_local.0 < n_locals {
                    cur[landing.error_local.0] = true;
                }
                if landing.context_local.0 < n_locals {
                    cur[landing.context_local.0] = true;
                }
            }
            let mut per_stmt = Vec::with_capacity(bb.statements.len());
            for stmt in &bb.statements {
                per_stmt.push(cur.clone());
                if let Some(l) = stmt_def(stmt)
                    && l.0 < n_locals
                {
                    cur[l.0] = true;
                }
            }
            per_block_stmt.push(per_stmt);
            per_block_term.push(cur);
        }
        (per_block_stmt, per_block_term)
    }

    /// Compute, for every block `bi`, `(assigned_at_entry[bi], assigned_before_term[bi])`
    /// (matching `optimize.rs`'s validator).
    fn compute_definitely_assigned(&self) -> (Vec<Vec<bool>>, Vec<Vec<bool>>) {
        let n_blocks = self.blocks.len();
        let n_locals = self.locals.len();
        let stmt_def = |stmt: &Statement<RuntimeMir>| match &stmt.kind {
            StatementKind::Assign {
                destination: Place::Local(l) | Place::Deref(CellId::Local(l)),
                ..
            } => Some(*l),
            _ => None,
        };
        let state_in = compute_assigned_state_in(
            &self.blocks,
            BlockId(0),
            n_locals,
            self.ctx.meta.arity,
            stmt_def,
        );

        let mut at_entry = Vec::with_capacity(n_blocks);
        let mut before_term = Vec::with_capacity(n_blocks);
        for bi in 0..n_blocks {
            let entry = state_in[bi]
                .clone()
                .unwrap_or_else(|| vec![false; n_locals]);
            let mut out = if state_in[bi].is_some() {
                let mut cur = entry.clone();
                let bb = &self.blocks[bi];
                if let Some(landing) = bb.landing {
                    if landing.error_local.0 < n_locals {
                        cur[landing.error_local.0] = true;
                    }
                    if landing.context_local.0 < n_locals {
                        cur[landing.context_local.0] = true;
                    }
                }
                for stmt in &bb.statements {
                    if let Some(l) = stmt_def(stmt)
                        && l.0 < n_locals
                    {
                        cur[l.0] = true;
                    }
                }
                cur
            } else {
                vec![false; n_locals]
            };
            let _ = &mut out;
            at_entry.push(entry);
            before_term.push(out);
        }
        (at_entry, before_term)
    }

    fn place_can_panic(place: &Place) -> bool {
        match place {
            Place::Index { .. } => true,
            Place::Field { base, .. } => Self::place_can_panic(base),
            Place::Local(_) | Place::Deref(_) | Place::Capture(_) => false,
        }
    }

    fn operand_can_panic(op: &Operand) -> bool {
        match op {
            Operand::Copy(p) | Operand::Move(p) => Self::place_can_panic(p),
            Operand::Constant(_) => false,
        }
    }

    fn block_stmts_can_panic(stmts: &[Statement<RuntimeMir>]) -> bool {
        stmts.iter().any(|s| match &s.kind {
            StatementKind::Assign { destination, value } => {
                Self::place_can_panic(destination)
                    || match value {
                        Rvalue::Use(op) | Rvalue::Widen(op) | Rvalue::Narrow(op) => {
                            Self::operand_can_panic(op)
                        }
                        Rvalue::BinaryOp {
                            op, left, right, ..
                        } => {
                            matches!(op, BinOp::Div | BinOp::Mod)
                                || Self::operand_can_panic(left)
                                || Self::operand_can_panic(right)
                        }
                        Rvalue::UnaryOp { operand, .. } => Self::operand_can_panic(operand),
                        Rvalue::Array(_, ops) | Rvalue::Aggregate { fields: ops, .. } => {
                            ops.iter().any(Self::operand_can_panic)
                        }
                        Rvalue::Map { .. } => true,
                        Rvalue::MakeClosure { captures, .. } => {
                            captures.iter().any(Self::operand_can_panic)
                        }
                        Rvalue::Heap { op, .. } => !matches!(
                            op,
                            InlineHeapOp::Pure(
                                PureHeapOp::MarkBorrowed
                                    | PureHeapOp::ClearBorrowed
                                    | PureHeapOp::IsOwned
                                    | PureHeapOp::FieldIsOwned
                            )
                        ),
                        Rvalue::Convert { .. }
                        | Rvalue::VirtualFieldAccess { .. }
                        | Rvalue::MakeVirtualBoundMethod { .. } => true,
                        _ => false,
                    }
            }
            StatementKind::VirtualFieldStore { .. } | StatementKind::Intrinsic { .. } => true,
            _ => false,
        })
    }

    fn get_or_synthesize_unwind_pad(
        &mut self,
        outer_unwind: Option<BlockId>,
        cleanups: &[ActiveCleanupEntry],
        drops: &[Local],
        include_cap_drops: bool,
    ) -> Result<BlockId, MirInternalError> {
        let defer_ids: Vec<u32> = cleanups
            .iter()
            .filter_map(|e| match e.kind {
                CleanupKind::Defer(id) => Some(id),
                CleanupKind::Scope { .. } => None,
            })
            .collect();
        let scope_ids: Vec<u32> = cleanups
            .iter()
            .filter_map(|e| match e.kind {
                CleanupKind::Scope { scope_id, .. } => Some(scope_id),
                CleanupKind::Defer(_) => None,
            })
            .collect();
        let key = (
            outer_unwind,
            defer_ids,
            scope_ids,
            drops.to_vec(),
            include_cap_drops,
        );
        if let Some(&existing) = self.unwind_pad_cache.get(&key) {
            return Ok(existing);
        }
        let p = self.synthesize_unwind_pad(outer_unwind, cleanups, drops, include_cap_drops)?;
        self.unwind_pad_cache.insert(key, p);
        Ok(p)
    }

    fn wire_unwind_cleanup_pads(&mut self) -> Result<(), MirInternalError> {
        let has_any_drops =
            !self.droppable_locals.is_empty() || !self.ctx.owned_capture_flags.is_empty();
        if !has_any_drops
            && self.registered_defers.is_empty()
            && self.block_cleanups.iter().all(Vec::is_empty)
        {
            return Ok(());
        }

        let (assigned_at_entry, assigned_before_term) = self.compute_definitely_assigned();
        let n_total = self.blocks.len();
        for bi in 0..n_total {
            if self.blocks[bi].landing.is_some() || self.unwind_pad_blocks.contains(&BlockId(bi)) {
                continue;
            }
            let has_throwing_term = matches!(
                self.blocks[bi].terminator,
                Some(
                    Terminator::Call { .. }
                        | Terminator::CallValue { .. }
                        | Terminator::VirtualCall { .. }
                        | Terminator::CallDynamic { .. }
                        | Terminator::HeapCall { .. }
                        | Terminator::Await { .. }
                        | Terminator::Throw { .. }
                        | Terminator::Rethrow { .. }
                )
            );
            let has_panicking_stmt = Self::block_stmts_can_panic(&self.blocks[bi].statements);
            if !has_throwing_term && !has_panicking_stmt {
                continue;
            }
            let orig_unwind = self.blocks[bi].unwind;
            let cleanups = self.block_cleanups.get(bi).cloned().unwrap_or_default();
            let relevant_cleanups: Vec<ActiveCleanupEntry> = cleanups
                .into_iter()
                .filter(|e| e.defining_unwind == orig_unwind)
                .collect();
            let relevant_drops: Vec<Local> = self
                .droppable_locals
                .iter()
                .copied()
                .filter(|l| {
                    self.local_defining_unwind.get(l).copied().flatten() == orig_unwind
                        && assigned_before_term[bi].get(l.0).copied().unwrap_or(false)
                })
                .collect();
            let entry_drops: Vec<Local> = self
                .droppable_locals
                .iter()
                .copied()
                .filter(|l| {
                    self.local_defining_unwind.get(l).copied().flatten() == orig_unwind
                        && assigned_at_entry[bi].get(l.0).copied().unwrap_or(false)
                })
                .collect();
            let include_cap_drops =
                orig_unwind.is_none() && !self.ctx.owned_capture_flags.is_empty();
            if relevant_cleanups.is_empty() && relevant_drops.is_empty() && !include_cap_drops {
                continue;
            }

            // If any dropped local in `relevant_drops` is initialized inside `blocks[bi].statements`
            // (not definitely assigned at `bi` entry), split the throwing terminator into a fresh
            // continuation block so later passes splitting `blocks[bi].statements` (e.g.
            // `MakeVirtualBoundMethod` union dispatch) do not inherit `pad` before assignment!
            let assigns_drop_in_stmts = !self.blocks[bi].statements.is_empty()
                && relevant_drops
                    .iter()
                    .any(|l| !assigned_at_entry[bi].get(l.0).copied().unwrap_or(false));

            if assigns_drop_in_stmts {
                if has_panicking_stmt
                    && (!relevant_cleanups.is_empty()
                        || !entry_drops.is_empty()
                        || include_cap_drops)
                {
                    let entry_pad = self.get_or_synthesize_unwind_pad(
                        orig_unwind,
                        &relevant_cleanups,
                        &entry_drops,
                        include_cap_drops,
                    )?;
                    self.blocks[bi].unwind = Some(entry_pad);
                }
                if has_throwing_term {
                    let pad = self.get_or_synthesize_unwind_pad(
                        orig_unwind,
                        &relevant_cleanups,
                        &relevant_drops,
                        include_cap_drops,
                    )?;
                    let term = self.blocks[bi].terminator.take();
                    let terminator_span = self.blocks[bi].terminator_span.take();
                    let inline = self.blocks[bi].inline;
                    let handling = self.blocks[bi].handling;
                    let shielded = self.blocks[bi].shielded;
                    let term_bb = BlockId(self.blocks.len());
                    self.blocks.push(BasicBlock {
                        id: term_bb,
                        statements: Vec::new(),
                        terminator: term,
                        terminator_span,
                        unwind: Some(pad),
                        landing: None,
                        handling,
                        shielded,
                        inline,
                    });
                    self.block_cleanups.push(Vec::new());
                    self.blocks[bi].terminator = Some(Terminator::Goto { target: term_bb });
                    for (dyn_bb, _) in &mut self.dynamic_call_cleanups {
                        if *dyn_bb == BlockId(bi) {
                            *dyn_bb = term_bb;
                        }
                    }
                    if let Some(
                        Terminator::Call { unwind, .. }
                        | Terminator::CallValue { unwind, .. }
                        | Terminator::VirtualCall { unwind, .. }
                        | Terminator::CallDynamic { unwind, .. }
                        | Terminator::HeapCall { unwind, .. }
                        | Terminator::Await { unwind, .. },
                    ) = &mut self.blocks[term_bb.0].terminator
                    {
                        *unwind = Some(pad);
                    }
                }
            } else {
                let pad = self.get_or_synthesize_unwind_pad(
                    orig_unwind,
                    &relevant_cleanups,
                    &relevant_drops,
                    include_cap_drops,
                )?;
                self.blocks[bi].unwind = Some(pad);
                if let Some(
                    Terminator::Call { unwind, .. }
                    | Terminator::CallValue { unwind, .. }
                    | Terminator::VirtualCall { unwind, .. }
                    | Terminator::CallDynamic { unwind, .. }
                    | Terminator::HeapCall { unwind, .. }
                    | Terminator::Await { unwind, .. },
                ) = &mut self.blocks[bi].terminator
                {
                    *unwind = Some(pad);
                }
            }
        }
        Ok(())
    }

    fn synthesize_unwind_pad(
        &mut self,
        outer_unwind: Option<BlockId>,
        cleanups: &[ActiveCleanupEntry],
        drops: &[Local],
        include_cap_drops: bool,
    ) -> Result<BlockId, MirInternalError> {
        let error_local = self.temp(DeclRuntimeTy::Unknown);
        let ctx_decl = self.baml_decl("errors", "Context");
        let context_local = self.temp(DeclRuntimeTy::Class(ctx_decl, Box::new([])));

        let pad_id = BlockId(self.blocks.len());
        let mut pad_bb = BasicBlock::new(pad_id);
        pad_bb.landing = Some(Landing {
            error_local,
            context_local,
        });
        pad_bb.unwind = outer_unwind;
        pad_bb.handling = Some(pad_id);
        pad_bb.shielded = true;
        self.blocks.push(pad_bb);
        self.unwind_pad_blocks.insert(pad_id);

        let saved_block = self.cur_block;
        let saved_unwind = self.cur_unwind;
        let saved_handling = self.cur_handling;
        let saved_shield = self.shield_depth;
        let saved_span = self.cur_span;
        let saved_in_unwind_pad = self.in_unwind_pad;

        self.cur_block = pad_id;
        self.cur_unwind = outer_unwind;
        self.cur_handling = Some(pad_id);
        self.shield_depth = 1;
        self.cur_span = None;
        self.in_unwind_pad = true;

        for (rev_idx, entry) in cleanups.iter().rev().enumerate() {
            if self.is_terminated() {
                break;
            }
            let remaining_len = cleanups.len() - 1 - rev_idx;
            let remaining_cleanups = &cleanups[..remaining_len];
            let step_unwind = if matches!(entry.kind, CleanupKind::Defer(_))
                && (!remaining_cleanups.is_empty() || !drops.is_empty() || include_cap_drops)
            {
                Some(self.get_or_synthesize_unwind_pad(
                    outer_unwind,
                    remaining_cleanups,
                    drops,
                    include_cap_drops,
                )?)
            } else {
                outer_unwind
            };
            self.cur_unwind = step_unwind;
            match entry.kind {
                CleanupKind::Defer(defer_id) => {
                    if let Some(defer_body) = self.registered_defers.get(&defer_id).cloned() {
                        self.inline_defer_body_shielded(&defer_body, &[])?;
                    }
                }
                CleanupKind::Scope { tasks_local, .. } => {
                    self.call_scope_function("_scope_abandon", tasks_local);
                }
            }
        }
        self.cur_unwind = outer_unwind;

        for &local in drops.iter().rev() {
            if self.is_terminated() {
                break;
            }
            if let Some(&flag) = self.drop_flags.get(&local) {
                let ty = self.local_decl_ty(local);
                let sr_inner = self.ctx.meta.slot_ref_locals.get(&local).cloned();
                let val_place = self.value_place(local);
                self.emit_guarded_drop_places(
                    val_place,
                    Place::Local(flag),
                    &ty,
                    sr_inner.as_ref(),
                )?;
            }
        }

        if include_cap_drops && !self.is_terminated() {
            self.emit_owned_capture_exit_drops()?;
        }

        if !self.is_terminated() {
            self.set_term(Terminator::Rethrow {
                value: Operand::Copy(Place::Local(error_local)),
                context: Operand::Copy(Place::Local(context_local)),
            });
        }

        self.cur_block = saved_block;
        self.cur_unwind = saved_unwind;
        self.cur_handling = saved_handling;
        self.shield_depth = saved_shield;
        self.cur_span = saved_span;
        self.in_unwind_pad = saved_in_unwind_pad;
        Ok(pad_id)
    }

    fn wire_dynamic_call_cleanups(&mut self) -> Result<(), MirInternalError> {
        let entries = std::mem::take(&mut self.dynamic_call_cleanups);
        if entries.is_empty() {
            return Ok(());
        }
        let saved_block = self.cur_block;
        let saved_unwind = self.cur_unwind;
        let saved_handling = self.cur_handling;
        let saved_shield = self.shield_depth;
        let saved_span = self.cur_span;

        for (call_bb, cleanup) in entries {
            let (orig_target, orig_unwind, orig_handling) = {
                let bb = &self.blocks[call_bb.0];
                let Some(Terminator::CallDynamic { target, unwind, .. }) = &bb.terminator else {
                    continue;
                };
                (*target, unwind.or(bb.unwind), bb.handling)
            };

            // 1. Normal-return cleanup block: mark `once` callee consumed & drop remaining
            //    owned args, then goto `orig_target`.
            self.cur_unwind = orig_unwind;
            self.cur_handling = orig_handling;
            self.shield_depth = 1;
            self.cur_span = None;
            let bb_normal = self.create_block();
            self.cur_block = bb_normal;
            if let Some(once_place) = cleanup.once_callee() {
                self.clear_drop_flag_for_place(once_place);
            }
            self.emit_dynamic_call_cleanup(&cleanup)?;
            if !self.is_terminated() {
                self.set_term(Terminator::Goto {
                    target: orig_target,
                });
            }

            // 2. Unwind cleanup pad: drop remaining owned args (and `once` callee if pre-call
            //    validation failed before it ran), then rethrow to `orig_unwind`.
            let error_local = self.temp(DeclRuntimeTy::Unknown);
            let ctx_decl = self.baml_decl("errors", "Context");
            let context_local = self.temp(DeclRuntimeTy::Class(ctx_decl, Box::new([])));
            let bb_unwind = BlockId(self.blocks.len());
            let mut pad_bb = BasicBlock::new(bb_unwind);
            pad_bb.landing = Some(Landing {
                error_local,
                context_local,
            });
            pad_bb.unwind = orig_unwind;
            pad_bb.handling = Some(bb_unwind);
            pad_bb.shielded = true;
            self.blocks.push(pad_bb);
            self.unwind_pad_blocks.insert(bb_unwind);

            let saved_in_unwind_pad = self.in_unwind_pad;
            self.in_unwind_pad = true;
            self.cur_block = bb_unwind;
            self.cur_unwind = orig_unwind;
            self.cur_handling = Some(bb_unwind);
            self.shield_depth = 1;
            self.emit_dynamic_call_cleanup(&cleanup)?;
            if let Some(once_place) = cleanup.once_callee().cloned()
                && !self.is_terminated()
            {
                match once_place {
                    Place::Local(l) | Place::Deref(CellId::Local(l))
                        if self.drop_flags.contains_key(&l) =>
                    {
                        let flag = self.drop_flags[&l];
                        let val_place = self.value_place(l);
                        let l_ty = self.local_decl_ty(l);
                        let sr_inner = self.ctx.meta.slot_ref_locals.get(&l).cloned();
                        self.emit_guarded_drop_places(
                            val_place,
                            Place::Local(flag),
                            &l_ty,
                            sr_inner.as_ref(),
                        )?;
                    }
                    Place::Deref(CellId::Capture(cap_idx)) | Place::Capture(cap_idx)
                        if self.ctx.owned_capture_flags.contains_key(&cap_idx) =>
                    {
                        let (flag_cap, cap_ty) = self.ctx.owned_capture_flags[&cap_idx].clone();
                        self.emit_guarded_drop_places(
                            Place::Deref(CellId::Capture(cap_idx)),
                            Place::Deref(CellId::Capture(flag_cap)),
                            &cap_ty,
                            None,
                        )?;
                    }
                    other => {
                        let ty = self.place_decl_ty(&other).unwrap_or(DeclRuntimeTy::Unknown);
                        if self.type_needs_deterministic_drop(&ty) {
                            self.emit_drop_value(Operand::Copy(other), &ty)?;
                        }
                    }
                }
            }
            if !self.is_terminated() {
                self.set_term(Terminator::Rethrow {
                    value: Operand::Copy(Place::Local(error_local)),
                    context: Operand::Copy(Place::Local(context_local)),
                });
            }
            self.in_unwind_pad = saved_in_unwind_pad;

            self.blocks[call_bb.0].unwind = Some(bb_unwind);
            if let Some(Terminator::CallDynamic { target, unwind, .. }) =
                &mut self.blocks[call_bb.0].terminator
            {
                *target = bb_normal;
                *unwind = Some(bb_unwind);
            }
        }

        self.cur_block = saved_block;
        self.cur_unwind = saved_unwind;
        self.cur_handling = saved_handling;
        self.shield_depth = saved_shield;
        self.cur_span = saved_span;
        Ok(())
    }

    fn emit_dynamic_call_cleanup(
        &mut self,
        cleanup: &DynamicCallCleanup,
    ) -> Result<(), MirInternalError> {
        match cleanup {
            DynamicCallCleanup::Named {
                args_map,
                args_map_ty,
                ..
            } => self.emit_drop_value(Operand::Copy(Place::Local(*args_map)), args_map_ty),
            DynamicCallCleanup::Positional {
                args_array,
                marks_array,
                ..
            } => {
                // `baml_rt_call_dynamic_positional_prepare` writes:
                //   - `-1`: callee took `Own` -> skip
                //   - `-2`: `(Own, Mut)` -> `args_array[i]` holds `SlotRef(Cell)` -> load & drop
                //   - `2`: `(Own, Look)` or validation failed -> drop `args_array[i]`
                let len_local = self.temp(DeclRuntimeTy::Int);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(len_local),
                    value: Rvalue::Len(Place::Local(*marks_array)),
                });
                let idx_local = self.temp(DeclRuntimeTy::Int);
                self.assign_constant(Place::Local(idx_local), Constant::Int(0));

                let bb_cond = self.create_block();
                let bb_body = self.create_block();
                let bb_drop_direct = self.create_block();
                let bb_check_sr = self.create_block();
                let bb_drop_sr = self.create_block();
                let bb_step = self.create_block();
                let bb_done = self.create_block();

                self.set_term(Terminator::Goto { target: bb_cond });

                self.set_block(bb_cond);
                let cmp = self.temp(DeclRuntimeTy::Bool);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(cmp),
                    value: Rvalue::BinaryOp {
                        op: BinOp::Lt,
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(idx_local)),
                        right: Operand::Copy(Place::Local(len_local)),
                    },
                });
                self.set_term(Terminator::Branch {
                    condition: Operand::Copy(Place::Local(cmp)),
                    then_block: bb_body,
                    else_block: bb_done,
                });

                self.set_block(bb_body);
                let mark_local = self.temp(DeclRuntimeTy::Int);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(mark_local),
                    value: Rvalue::Use(Operand::Copy(Place::Index {
                        base: Box::new(Place::Local(*marks_array)),
                        index: idx_local,
                        kind: IndexKind::Array,
                    })),
                });
                let is_own_leftover = self.temp(DeclRuntimeTy::Bool);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(is_own_leftover),
                    value: Rvalue::BinaryOp {
                        op: BinOp::Eq,
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(mark_local)),
                        right: Operand::Constant(Constant::Int(2)),
                    },
                });
                self.set_term(Terminator::Branch {
                    condition: Operand::Copy(Place::Local(is_own_leftover)),
                    then_block: bb_drop_direct,
                    else_block: bb_check_sr,
                });

                self.set_block(bb_drop_direct);
                let arg_val = self.temp(DeclRuntimeTy::Unknown);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(arg_val),
                    value: Rvalue::Use(Operand::Copy(Place::Index {
                        base: Box::new(Place::Local(*args_array)),
                        index: idx_local,
                        kind: IndexKind::Array,
                    })),
                });
                self.emit_drop_value(
                    Operand::Copy(Place::Local(arg_val)),
                    &DeclRuntimeTy::Unknown,
                )?;
                if !self.is_terminated() {
                    self.set_term(Terminator::Goto { target: bb_step });
                }

                self.set_block(bb_check_sr);
                let is_sr = self.temp(DeclRuntimeTy::Bool);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(is_sr),
                    value: Rvalue::BinaryOp {
                        op: BinOp::Eq,
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(mark_local)),
                        right: Operand::Constant(Constant::Int(-2)),
                    },
                });
                self.set_term(Terminator::Branch {
                    condition: Operand::Copy(Place::Local(is_sr)),
                    then_block: bb_drop_sr,
                    else_block: bb_step,
                });

                self.set_block(bb_drop_sr);
                let sr_val = self.temp(DeclRuntimeTy::Unknown);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(sr_val),
                    value: Rvalue::Use(Operand::Copy(Place::Index {
                        base: Box::new(Place::Local(*args_array)),
                        index: idx_local,
                        kind: IndexKind::Array,
                    })),
                });
                let inner = self.emit_slot_ref_load(
                    Operand::Copy(Place::Local(sr_val)),
                    DeclRuntimeTy::Unknown,
                );
                self.emit_drop_value(Operand::Copy(Place::Local(inner)), &DeclRuntimeTy::Unknown)?;
                if !self.is_terminated() {
                    self.set_term(Terminator::Goto { target: bb_step });
                }

                self.set_block(bb_step);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(idx_local),
                    value: Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(idx_local)),
                        right: Operand::Constant(Constant::Int(1)),
                    },
                });
                self.set_term(Terminator::Goto { target: bb_cond });

                self.set_block(bb_done);
                Ok(())
            }
        }
    }

    fn elaborate_closure(
        &mut self,
        lambda_idx: usize,
        dest: &Place,
        captures: &[baml_compiler2_borrowck::PreCapture],
        closure_body: &MirBody<PreMir>,
    ) -> Result<(), MirInternalError> {
        let Some(lm) = self.ctx.meta.lambdas.get(lambda_idx) else {
            return Err(MirInternalError {
                message: format!("missing PreLambdaMeta for lambda_idx {lambda_idx}"),
                span: None,
            });
        };
        let callee = lm.callee.clone();
        let arity = lm.arity;
        let span = lm.span;
        let signature = lm.signature.clone();
        let scoped_type_params = lm.scoped_type_params.clone();
        let type_arg_templates = lm.type_arg_templates.clone();
        let capture_places = lm.capture_places.clone();
        let owned_droppable_captures = lm.owned_droppable_captures.clone();
        let is_once_or_spawn = lm.is_once_or_spawn;

        // Build owned capture drop flags + companion drop thunk if needed.
        let mut owned_cap_flags_for_child: FxHashMap<usize, (usize, DeclRuntimeTy)> =
            FxHashMap::default();
        let mut extra_capture_operands: Vec<Operand> = Vec::new();
        let mut extra_capture_tys: Vec<Option<BcuRuntimeTy>> = Vec::new();
        let mut has_drop_thunk = false;

        if !owned_droppable_captures.is_empty() && !self.ctx.meta.suppress_owned_drops {
            let mut thunk_entries: Vec<(Operand, Local, DeclRuntimeTy)> = Vec::new();
            let base_cap_count = closure_body.captures.len();
            for (parent_place, val_cap, ty) in &owned_droppable_captures {
                let flag_local = self.declare_captured_temp(DeclRuntimeTy::Bool);
                self.assign_constant(self.value_place(flag_local), Constant::Bool(true));
                thunk_entries.push((Operand::Copy(parent_place.clone()), flag_local, ty.clone()));
                if is_once_or_spawn {
                    let flag_cap = base_cap_count + extra_capture_operands.len();
                    extra_capture_operands.push(Operand::Copy(Place::Local(flag_local)));
                    extra_capture_tys.push(Some(BcuRuntimeTy::Bool));
                    owned_cap_flags_for_child.insert(*val_cap, (flag_cap, ty.clone()));
                }
            }
            if !thunk_entries.is_empty() {
                let thunk_op = self.synthesize_closure_drop_thunk(&thunk_entries)?;
                let thunk_cell = self.declare_captured_temp(closure_drop_thunk_opt_decl_ty());
                self.push_stmt(StatementKind::Assign {
                    destination: self.value_place(thunk_cell),
                    value: Rvalue::Use(thunk_op),
                });
                let thunk_bcu_ty = self
                    .ctx
                    .interner
                    .intern_runtime_ty(&closure_drop_thunk_opt_decl_ty());
                extra_capture_operands.push(Operand::Copy(Place::Local(thunk_cell)));
                extra_capture_tys.push(Some(thunk_bcu_ty));
                has_drop_thunk = true;
            }
        }

        // Recursively elaborate the already-borrow-checked and borrow-closed child closure body.
        let mut child_body = closure_body.clone();
        child_body.captures.extend(extra_capture_tys);
        let child_meta = std::mem::replace(
            &mut self.ctx.meta.lambdas[lambda_idx].meta,
            PreMirMeta::new(String::new()),
        );
        let mut child_ctx = ElaborateCtx {
            db: self.ctx.db,
            interner: self.ctx.interner,
            file: self.ctx.file,
            owner: self.ctx.owner,
            source_map: self.ctx.source_map,
            enclosing_function: self.ctx.enclosing_function,
            enclosing_generic_params: self.ctx.enclosing_generic_params.clone(),
            opt: self.ctx.opt,
            meta: child_meta,
            lambdas_out: Vec::new(),
            callee: callee.clone(),
            owned_capture_flags: owned_cap_flags_for_child,
        };
        let rt_body =
            elaborate_drops_body(child_body, self.binding_lifetimes.clone(), &mut child_ctx)?;
        let nested_lambdas = child_ctx.lambdas_out;

        let mut builder = MirBuilder::new(callee.clone(), arity);
        if let Some(s) = span {
            builder.set_span(s);
        }
        let mut lambda_mir =
            builder.build_from_body(baml_type::CallLayout::positional(arity), rt_body);
        lambda_mir.scoped_type_params = scoped_type_params;
        lambda_mir.signature = signature;
        optimize::optimize_function(self.ctx.interner, &callee, &mut lambda_mir, self.ctx.opt);
        lambda_mir.lambdas = nested_lambdas;

        let out_lambda_idx = self.ctx.lambdas_out.len();
        self.ctx.lambdas_out.push(lambda_mir);

        let mut runtime_captures: Vec<Operand> =
            capture_places.into_iter().map(Operand::Copy).collect();
        runtime_captures.extend(extra_capture_operands);

        self.push_stmt(StatementKind::Assign {
            destination: dest.clone(),
            value: Rvalue::MakeClosure {
                lambda_idx: out_lambda_idx,
                captures: runtime_captures,
                type_arg_templates,
            },
        });
        if has_drop_thunk {
            let ignored = self.temp(DeclRuntimeTy::Null);
            self.push_stmt(StatementKind::Assign {
                destination: Place::Local(ignored),
                value: Rvalue::Heap {
                    op: InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::ClosureMarkDropThunk),
                    args: vec![Operand::Copy(dest.clone())],
                },
            });
        }
        for cap in captures {
            if cap.mode == CaptureMode::Own
                && let Some(place) = cap.operand.place()
            {
                self.clear_drop_flag_for_place(place);
            }
        }
        if let Place::Local(l) | Place::Deref(CellId::Local(l)) = dest {
            self.arm_drop_flag_for_local(*l);
        }
        Ok(())
    }

    fn synthesize_closure_drop_thunk(
        &mut self,
        entries: &[(Operand, Local, DeclRuntimeTy)],
    ) -> Result<Operand, MirInternalError> {
        let ordinal = self.next_synth_ordinal;
        self.next_synth_ordinal += 1;
        let drop_callee = InlineCallee::Synthetic {
            parent: Box::new(self.ctx.callee.clone()),
            kind: SyntheticKind::Lambda,
            ordinal: u32::try_from(ordinal).unwrap_or(u32::MAX),
        };
        let mut capture_sources = Vec::with_capacity(entries.len() * 2);
        let mut capture_tys = Vec::with_capacity(entries.len() * 2);
        for (val_op, flag_local, ty) in entries {
            capture_sources.push(val_op.clone());
            capture_tys.push(Some(self.ctx.interner.intern_runtime_ty(ty)));
            capture_sources.push(Operand::Copy(Place::Local(*flag_local)));
            capture_tys.push(Some(BcuRuntimeTy::Bool));
        }

        // Build the thunk directly as a fresh sub-elaborator with 1 entry block.
        let mut thunk_blocks = vec![BasicBlock::new(BlockId(0))];
        thunk_blocks[0].shielded = true;
        let thunk_locals = vec![LocalDecl {
            name: Some(Name::new("_0")),
            ty: BcuRuntimeTy::Null,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
            meta: (),
        }];
        let saved_blocks = std::mem::replace(&mut self.blocks, thunk_blocks);
        let saved_locals = std::mem::replace(&mut self.locals, thunk_locals);
        let saved_captures = std::mem::replace(&mut self.captures, capture_tys);
        let saved_cur_block = self.cur_block;
        let saved_cur_unwind = self.cur_unwind;
        let saved_cur_handling = self.cur_handling;
        let saved_shield = self.shield_depth;

        self.cur_block = BlockId(0);
        self.cur_unwind = None;
        self.cur_handling = None;
        self.shield_depth = 1;

        for (i, (_, _, ty)) in entries.iter().enumerate().rev() {
            if self.is_terminated() {
                break;
            }
            self.emit_guarded_drop_places(
                Place::Deref(CellId::Capture(i * 2)),
                Place::Deref(CellId::Capture(i * 2 + 1)),
                ty,
                None,
            )?;
        }
        if !self.is_terminated() {
            self.assign_constant(Place::Local(Local(0)), Constant::Null);
            self.set_term(Terminator::Return);
        }

        let thunk_body = MirBody {
            blocks: std::mem::replace(&mut self.blocks, saved_blocks),
            entry: BlockId(0),
            locals: std::mem::replace(&mut self.locals, saved_locals),
            captures: std::mem::replace(&mut self.captures, saved_captures),
        };
        self.cur_block = saved_cur_block;
        self.cur_unwind = saved_cur_unwind;
        self.cur_handling = saved_cur_handling;
        self.shield_depth = saved_shield;

        let mut thunk_mir = MirBuilder::new(drop_callee.clone(), 0)
            .build_from_body(baml_type::CallLayout::positional(0), thunk_body);
        thunk_mir.signature = Some(crate::ir::RuntimeSignature {
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: frame_type_param_names(&self.ctx.enclosing_generic_params),
            generic_param_bounds: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type: "void".to_string(),
            param_names: Vec::new(),
            param_has_default: Vec::new(),
            param_ownership: Vec::new(),
            closure_kind: baml_type::ClosureKind::Once,
            has_lends: false,
            param_types: Vec::new(),
            return_type: TyTemplate::Null,
            throws_type: TyTemplate::Never,
        });
        optimize::optimize_function(
            self.ctx.interner,
            &drop_callee,
            &mut thunk_mir,
            self.ctx.opt,
        );

        let lambda_idx = self.ctx.lambdas_out.len();
        self.ctx.lambdas_out.push(thunk_mir);

        let type_arg_templates: Vec<TyTemplate> = (0..self.ctx.enclosing_generic_params.len())
            .map(|i| TyTemplate::TypeArgRef(u32::try_from(i).unwrap_or(0)))
            .collect();
        let thunk_local = self.temp(DeclRuntimeTy::Function {
            kind: baml_type::ClosureKind::Once,
            params: Box::new([]),
            ret: Box::new(DeclRuntimeTy::Null),
            lends: None,
            throws: Box::new(DeclRuntimeTy::Never),
        });
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(thunk_local),
            value: Rvalue::MakeClosure {
                lambda_idx,
                captures: capture_sources,
                type_arg_templates,
            },
        });
        Ok(Operand::Copy(Place::Local(thunk_local)))
    }

    fn elaborate_binding_lifetime(
        &mut self,
        expr_id: baml_compiler2_ast::ExprId,
        dest: &Place,
    ) -> Result<(), MirInternalError> {
        use baml_type::normalize::{WellKnownHead, well_known_decl};

        let info = self
            .binding_lifetimes
            .get(&expr_id)
            .cloned()
            .unwrap_or_else(|| BindingLifetimeInfo {
                level: BindingLevel::DoesNotExist,
                depends_on: Vec::new(),
                reason: None,
            });

        let lang = baml_compiler2_hir::package::lang_roots(self.ctx.db);
        let cls_head = well_known_decl(lang, WellKnownHead::BindingLifetime).ok_or_else(|| {
            MirInternalError {
                message: format!(
                    "well-known class `{}` missing from stdlib",
                    baml_words::BINDING_LIFETIME_CLASS
                ),
                span: None,
            }
        })?;
        let level_head =
            well_known_decl(lang, WellKnownHead::BindingLevel).ok_or_else(|| MirInternalError {
                message: "well-known enum `BindingLevel` missing from stdlib".to_string(),
                span: None,
            })?;

        let cls_ref =
            layout::class_ref_of(self.ctx.db, &cls_head).ok_or_else(|| MirInternalError {
                message: format!(
                    "unresolved well-known class `{}`",
                    baml_words::BINDING_LIFETIME_CLASS
                ),
                span: None,
            })?;
        let enum_ref =
            layout::enum_ref_of(self.ctx.db, &level_head).ok_or_else(|| MirInternalError {
                message: "unresolved well-known enum `BindingLevel`".to_string(),
                span: None,
            })?;

        let variants = layout::enum_variants(self.ctx.db, enum_ref);
        let variant_idx = variants
            .iter()
            .position(|v| v.as_str() == info.level.as_str())
            .ok_or_else(|| MirInternalError {
                message: format!("unknown `BindingLevel` variant `{}`", info.level.as_str()),
                span: None,
            })?;
        let enum_id = self.ctx.interner.intern_enum(enum_ref);
        let level_op = Operand::Constant(Constant::EnumVariant {
            enum_ref: enum_id,
            index: u32::try_from(variant_idx).unwrap_or(0),
        });

        let deps_ops: Vec<Operand> = info
            .depends_on
            .into_iter()
            .map(|s| Operand::Constant(Constant::String(s)))
            .collect();
        let deps_local = self.temp(DeclRuntimeTy::List(Box::new(DeclRuntimeTy::String)));
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(deps_local),
            value: Rvalue::Array(TyTemplate::String, deps_ops),
        });
        let deps_op = Operand::Copy(Place::Local(deps_local));

        let reason_op = match info.reason {
            Some(r) => Operand::Constant(Constant::String(r)),
            None => Operand::Constant(Constant::Null),
        };

        let class_id = self.ctx.interner.intern_class(cls_ref);
        self.push_stmt(StatementKind::Assign {
            destination: dest.clone(),
            value: Rvalue::Aggregate {
                kind: AggregateKind::Class {
                    finalizable: false,
                    class: class_id,
                    type_arg_templates: Vec::new(),
                },
                fields: vec![level_op, deps_op, reason_op],
            },
        });
        Ok(())
    }

    fn call_scope_function(&mut self, name: &str, tasks: Local) {
        let Some(function) =
            lang_function(self.ctx.db, baml_base::LangPackage::Baml, &["spawn"], name)
        else {
            return;
        };
        let ignored = self.temp(DeclRuntimeTy::Null);
        let callee = Operand::Constant(Constant::Function(self.ctx.interner.intern_func(function)));
        let resume = self.create_block();
        self.set_term(Terminator::Call {
            has_trace: false,
            callee,
            args: vec![Operand::Copy(Place::Local(tasks))],
            ntypeargs: 0,
            destination: Place::Local(ignored),
            target: resume,
            unwind: self.cur_unwind,
        });
        self.set_block(resume);
    }

    fn baml_decl(&self, ns: &str, name: &str) -> DeclName {
        let root = baml_compiler2_hir::package::lang_roots(self.ctx.db)
            .get(baml_base::LangPackage::Baml)
            .expect("baml stdlib root");
        DeclName::in_root(root, vec![Name::new(ns)], Name::new(name))
    }

    fn emit_mark_borrowed(&mut self, op: Operand, ty: &DeclRuntimeTy) -> Operand {
        if crate::borrow_ctx::runtime_ty_is_always_copy(ty) {
            return op;
        }
        let tmp = self.temp(ty.clone());
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(tmp),
            value: Rvalue::Heap {
                op: InlineHeapOp::Pure(PureHeapOp::MarkBorrowed),
                args: vec![op],
            },
        });
        Operand::Copy(Place::Local(tmp))
    }

    fn emit_slot_ref_load(&mut self, sr_op: Operand, val_ty: DeclRuntimeTy) -> Local {
        let out = self.temp(val_ty);
        let next = self.create_block();
        self.set_term(Terminator::HeapCall {
            op: CallHeapOp::Fallible(FallibleHeapOp::SlotRefLoad),
            type_args: Vec::new(),
            args: vec![sr_op],
            destination: Place::Local(out),
            target: next,
            unwind: self.cur_unwind,
        });
        self.set_block(next);
        out
    }

    fn emit_guarded_drop_places(
        &mut self,
        val_place: Place,
        flag_place: Place,
        ty: &DeclRuntimeTy,
        slot_ref_inner_ty: Option<&DeclRuntimeTy>,
    ) -> Result<(), MirInternalError> {
        let bb_drop = self.create_block();
        let bb_done = self.create_block();
        self.set_term(Terminator::Branch {
            condition: Operand::Copy(flag_place.clone()),
            then_block: bb_drop,
            else_block: bb_done,
        });

        self.set_block(bb_drop);
        self.assign_constant(flag_place, Constant::Bool(false));
        self.shielded(|this| {
            if let Some(inner_ty) = slot_ref_inner_ty {
                let sr_owned = this.temp(DeclRuntimeTy::Bool);
                this.push_stmt(StatementKind::Assign {
                    destination: Place::Local(sr_owned),
                    value: Rvalue::Heap {
                        op: InlineHeapOp::Pure(PureHeapOp::IsOwned),
                        args: vec![Operand::Copy(val_place.clone())],
                    },
                });
                let bb_sr_drop = this.create_block();
                let bb_sr_done = this.create_block();
                this.set_term(Terminator::Branch {
                    condition: Operand::Copy(Place::Local(sr_owned)),
                    then_block: bb_sr_drop,
                    else_block: bb_sr_done,
                });

                this.set_block(bb_sr_drop);
                let inner = this.emit_slot_ref_load(Operand::Copy(val_place), inner_ty.clone());
                this.emit_drop_value(Operand::Copy(Place::Local(inner)), inner_ty)?;
                if !this.is_terminated() {
                    this.set_term(Terminator::Goto { target: bb_sr_done });
                }

                this.set_block(bb_sr_done);
                Ok(())
            } else {
                this.emit_drop_value(Operand::Copy(val_place), ty)
            }
        })?;
        if !self.is_terminated() {
            self.set_term(Terminator::Goto { target: bb_done });
        }

        self.set_block(bb_done);
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Deterministic Drop Engine (pure MIR, zero AST!)
    // -------------------------------------------------------------------------

    fn class_ref_of(&self, head: &DeclName) -> Option<ClassRef<'db>> {
        layout::class_ref_of(self.ctx.db, head)
    }

    fn class_drop_method(&self, class_ref: ClassRef<'db>) -> Option<FunctionRef<'db>> {
        match class_ref {
            DeclRef::Source(cls) => {
                layout::class_drop_method(self.ctx.db, cls).map(DeclRef::Source)
            }
            DeclRef::External(_) => {
                let head = layout::class_head(self.ctx.db, class_ref);
                let generics = layout::class_generic_params(self.ctx.db, class_ref);
                let dummy_args: Box<[Tir2Ty]> = generics
                    .iter()
                    .map(|p| Tir2Ty::TypeVar(p.clone()))
                    .collect();
                let class_ty = Tir2Ty::Class(head.clone(), dummy_args);
                let impl_block = baml_compiler2_hir_ty::impls::impls_for_type(
                    self.ctx.db,
                    head.root(),
                    &class_ty,
                )
                .into_iter()
                .find(|ri| layout::impl_is_drop(self.ctx.db, ri.block))?
                .block;
                match impl_block {
                    DeclRef::Source(block) => {
                        baml_compiler2_hir::item_data::impl_block_data(self.ctx.db, block)
                            .methods
                            .iter()
                            .copied()
                            .find(|&m| {
                                baml_compiler2_hir::item_data::function_data(self.ctx.db, m)
                                    .name
                                    .as_str()
                                    == baml_words::DROP_METHOD
                            })
                            .map(DeclRef::Source)
                    }
                    DeclRef::External(ext_impl) => {
                        baml_compiler2_hir_ty::extern_loc::extern_impl_method(
                            self.ctx.db,
                            ext_impl,
                            &Name::new(baml_words::DROP_METHOD),
                        )
                        .map(DeclRef::External)
                    }
                }
            }
        }
    }

    fn class_field_slots(
        &self,
        class_ref: ClassRef<'db>,
        args: &[DeclRuntimeTy],
    ) -> Vec<(usize, DeclRuntimeTy)> {
        let fields = layout::class_fields(self.ctx.db, class_ref);
        let generics = layout::class_generic_params(self.ctx.db, class_ref);
        let head = layout::class_head(self.ctx.db, class_ref);
        let aliases = &crate::resolved_aliases_for_package(self.ctx.db, head.root()).0;
        let bindings = (generics.len() == args.len() && !generics.is_empty()).then(|| {
            baml_type::unify::bind_type_vars(
                &generics,
                &args.iter().map(Tir2Ty::from).collect::<Vec<_>>(),
            )
        });
        fields
            .into_iter()
            .enumerate()
            .filter_map(|(index, (_, declared))| {
                let inst = match &bindings {
                    Some(b) => baml_type::unify::substitute_ty(&declared, b),
                    None => declared,
                };
                baml_type::lower_to_runtime(&inst, aliases)
                    .ok()
                    .map(|ty| (index, ty))
            })
            .collect()
    }

    fn is_callable_interface(&self, head: &DeclName) -> bool {
        let lang = baml_compiler2_hir::package::lang_roots(self.ctx.db);
        baml_type::normalize::function_interface_kind_decl(lang, head).is_some()
    }

    fn is_callable_drop_ty(&self, ty: &DeclRuntimeTy) -> bool {
        match ty {
            DeclRuntimeTy::Function { .. } => true,
            DeclRuntimeTy::Interface(head, _, _) => self.is_callable_interface(head),
            _ => false,
        }
    }

    fn type_needs_deterministic_drop(&self, ty: &DeclRuntimeTy) -> bool {
        crate::borrow_ctx::tir_type_may_drop(self.ctx.db, &Tir2Ty::from(ty))
    }

    fn ty_uses_dynamic_drop(&self, ty: &DeclRuntimeTy) -> bool {
        self.ty_uses_dynamic_drop_rec(ty, &mut FxHashSet::default())
    }

    fn ty_uses_dynamic_drop_rec(
        &self,
        ty: &DeclRuntimeTy,
        visited: &mut FxHashSet<DeclRuntimeTy>,
    ) -> bool {
        match ty {
            DeclRuntimeTy::TypeVar(_) | DeclRuntimeTy::Unknown => true,
            DeclRuntimeTy::Interface(h, _, _) => !self.is_callable_interface(h),
            DeclRuntimeTy::List(e) => self.ty_uses_dynamic_drop_rec(e, visited),
            DeclRuntimeTy::Map { key, value } => {
                self.ty_uses_dynamic_drop_rec(key, visited)
                    || self.ty_uses_dynamic_drop_rec(value, visited)
            }
            DeclRuntimeTy::Tuple(es) | DeclRuntimeTy::Union(es) => {
                es.iter().any(|e| self.ty_uses_dynamic_drop_rec(e, visited))
            }
            DeclRuntimeTy::Future(ret_ty, throws_ty) => {
                self.type_needs_deterministic_drop(ret_ty)
                    || self.type_needs_deterministic_drop(throws_ty)
            }
            DeclRuntimeTy::Class(head, args) => {
                if visited.len() > 1024 || !visited.insert(ty.clone()) {
                    return false;
                }
                let Some(class_ref) = self.class_ref_of(head) else {
                    return false;
                };
                let lang = baml_compiler2_hir::package::lang_roots(self.ctx.db);
                if baml_type::normalize::well_known_decl(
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
                        == Some(head)
                {
                    return args.iter().any(|a| self.type_needs_deterministic_drop(a));
                }
                self.class_field_slots(class_ref, args)
                    .into_iter()
                    .any(|(_, fty)| self.ty_uses_dynamic_drop_rec(&fty, visited))
            }
            _ => false,
        }
    }

    fn operand_to_local(&mut self, op: Operand, ty: DeclRuntimeTy) -> Local {
        if let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = op {
            return l;
        }
        let tmp = self.temp(ty);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(tmp),
            value: Rvalue::Use(op),
        });
        tmp
    }

    fn emit_call_drop_dynamic(&mut self, val_op: Operand) {
        let Some(drop_dyn_fn) = lang_function(
            self.ctx.db,
            baml_base::LangPackage::Baml,
            &[],
            "_drop_dynamic",
        ) else {
            return;
        };
        let fn_id = self.ctx.interner.intern_func(drop_dyn_fn);
        let ignored = self.temp(DeclRuntimeTy::Null);
        let next = self.create_block();
        self.set_term(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Function(fn_id)),
            args: vec![val_op],
            ntypeargs: 0,
            destination: Place::Local(ignored),
            target: next,
            unwind: self.cur_unwind,
        });
        self.set_block(next);
    }

    fn emit_drop_closure_thunk(&mut self, val_op: Operand) {
        let thunk_local = self.temp(closure_drop_thunk_opt_decl_ty());
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(thunk_local),
            value: Rvalue::Heap {
                op: InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::ClosureTakeDropThunk),
                args: vec![val_op],
            },
        });
        let thunk_copy = self.temp(closure_drop_thunk_opt_decl_ty());
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(thunk_copy),
            value: Rvalue::Use(Operand::Copy(Place::Local(thunk_local))),
        });

        let bb_null = self.create_block();
        let bb_call = self.create_block();
        let bb_done = self.create_block();
        let is_null = self.temp(DeclRuntimeTy::Bool);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(is_null),
            value: Rvalue::IsType {
                operand: Operand::Copy(Place::Local(thunk_copy)),
                test: crate::TypeTest::Template(crate::TyTemplate::Null),
            },
        });
        self.set_term(Terminator::Branch {
            condition: Operand::Copy(Place::Local(is_null)),
            then_block: bb_null,
            else_block: bb_call,
        });

        self.set_block(bb_null);
        self.set_term(Terminator::Goto { target: bb_done });

        self.set_block(bb_call);
        self.assign_constant(Place::Local(thunk_local), Constant::Null);
        let fn_ty = DeclRuntimeTy::Function {
            kind: baml_type::ClosureKind::Once,
            params: Box::new([]),
            ret: Box::new(DeclRuntimeTy::Null),
            lends: None,
            throws: Box::new(DeclRuntimeTy::Never),
        };
        let narrowed = self.temp(fn_ty);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(narrowed),
            value: Rvalue::Narrow(Operand::Copy(Place::Local(thunk_copy))),
        });
        let ignored = self.temp(DeclRuntimeTy::Null);
        self.set_term(Terminator::CallValue {
            has_trace: false,
            layout: baml_type::CallLayout::positional(0),
            callee: Operand::Copy(Place::Local(narrowed)),
            args: Vec::new(),
            destination: Place::Local(ignored),
            target: bb_done,
            unwind: self.cur_unwind,
        });

        self.set_block(bb_done);
    }

    fn emit_call_class_drop(
        &mut self,
        class_ref: ClassRef<'db>,
        type_args: &[DeclRuntimeTy],
        val_local: Local,
    ) {
        let Some(drop_fn) = self.class_drop_method(class_ref) else {
            return;
        };
        let runtime = RuntimeLowering::of(self.ctx.db, self.ctx.file.source_root(self.ctx.db));
        let mut call_args: Vec<Operand> = type_args
            .iter()
            .map(|arg| {
                let tmpl = tir2_to_template(
                    &Tir2Ty::from(arg),
                    &runtime,
                    &self.ctx.enclosing_generic_params,
                );
                let bcu_tmpl = self.ctx.interner.intern_template(&tmpl);
                let ty_tmp = self.temp(DeclRuntimeTy::Type);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(ty_tmp),
                    value: Rvalue::LoadType {
                        template: bcu_tmpl,
                        scoped_ty: None,
                    },
                });
                Operand::Copy(Place::Local(ty_tmp))
            })
            .collect();
        let ntypeargs = call_args.len();
        call_args.push(Operand::Copy(Place::Local(val_local)));
        let drop_id = self.ctx.interner.intern_func(drop_fn);
        let ignored = self.temp(DeclRuntimeTy::Null);
        let next = self.create_block();
        self.set_term(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Function(drop_id)),
            args: call_args,
            ntypeargs,
            destination: Place::Local(ignored),
            target: next,
            unwind: self.cur_unwind,
        });
        self.set_block(next);
    }

    fn emit_push_worklist(&mut self, stack_local: Local, val_op: Operand) {
        let len = self.temp(DeclRuntimeTy::Int);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(len),
            value: Rvalue::Heap {
                op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
                args: vec![Operand::Copy(Place::Local(stack_local)), val_op],
            },
        });
    }

    fn emit_drop_finish(&mut self, val_local: Local) {
        let ignored = self.temp(DeclRuntimeTy::Null);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(ignored),
            value: Rvalue::Heap {
                op: InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::DropFinish),
                args: vec![Operand::Copy(Place::Local(val_local))],
            },
        });
    }

    fn collect_cyclic_drop_types(
        &self,
        root: &DeclRuntimeTy,
    ) -> Option<(Vec<DeclRuntimeTy>, Vec<DeclRuntimeTy>)> {
        fn dfs(
            this: &Elaborator<'_, '_, '_>,
            ty: &DeclRuntimeTy,
            on_stack: &mut FxHashSet<DeclRuntimeTy>,
            visited: &mut FxHashSet<DeclRuntimeTy>,
            has_cycle: &mut bool,
            classes: &mut Vec<DeclRuntimeTy>,
            closures: &mut Vec<DeclRuntimeTy>,
        ) {
            if !this.type_needs_deterministic_drop(ty) {
                return;
            }
            match ty {
                DeclRuntimeTy::Class(head, args) => {
                    if on_stack.contains(ty) {
                        *has_cycle = true;
                        return;
                    }
                    if visited.len() > 1024 || !visited.insert(ty.clone()) {
                        return;
                    }
                    on_stack.insert(ty.clone());
                    if let Some(class_ref) = this.class_ref_of(head) {
                        for (_, fty) in this.class_field_slots(class_ref, args) {
                            dfs(this, &fty, on_stack, visited, has_cycle, classes, closures);
                        }
                    }
                    on_stack.remove(ty);
                    classes.push(ty.clone());
                }
                _ if this.is_callable_drop_ty(ty) => {
                    if visited.insert(ty.clone()) {
                        closures.push(ty.clone());
                    }
                }
                DeclRuntimeTy::List(elem) => {
                    dfs(this, elem, on_stack, visited, has_cycle, classes, closures);
                }
                DeclRuntimeTy::Map { key, value } => {
                    dfs(this, key, on_stack, visited, has_cycle, classes, closures);
                    dfs(this, value, on_stack, visited, has_cycle, classes, closures);
                }
                DeclRuntimeTy::Tuple(elems) | DeclRuntimeTy::Union(elems) => {
                    for elem in elems {
                        dfs(this, elem, on_stack, visited, has_cycle, classes, closures);
                    }
                }
                _ => {}
            }
        }
        let mut on_stack = FxHashSet::default();
        let mut visited = FxHashSet::default();
        let mut has_cycle = false;
        let mut classes = Vec::new();
        let mut closures = Vec::new();
        dfs(
            self,
            root,
            &mut on_stack,
            &mut visited,
            &mut has_cycle,
            &mut classes,
            &mut closures,
        );
        has_cycle.then_some((classes, closures))
    }

    fn emit_drop_traverse_checked(
        &mut self,
        val_op: Operand,
        ty: &DeclRuntimeTy,
        worklist: Option<Local>,
    ) -> Result<(), MirInternalError> {
        if !self.type_needs_deterministic_drop(ty) {
            return Ok(());
        }
        let val_local = self.operand_to_local(val_op, ty.clone());
        let is_owned = self.temp(DeclRuntimeTy::Bool);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(is_owned),
            value: Rvalue::Heap {
                op: InlineHeapOp::Pure(PureHeapOp::IsOwned),
                args: vec![Operand::Copy(Place::Local(val_local))],
            },
        });
        let bb_drop = self.create_block();
        let bb_done = self.create_block();
        self.set_term(Terminator::Branch {
            condition: Operand::Copy(Place::Local(is_owned)),
            then_block: bb_drop,
            else_block: bb_done,
        });
        self.set_block(bb_drop);
        self.emit_drop_traverse(Operand::Copy(Place::Local(val_local)), ty, worklist)?;
        if !self.is_terminated() {
            self.set_term(Terminator::Goto { target: bb_done });
        }
        self.set_block(bb_done);
        Ok(())
    }

    fn emit_drop_traverse(
        &mut self,
        val_op: Operand,
        ty: &DeclRuntimeTy,
        worklist: Option<Local>,
    ) -> Result<(), MirInternalError> {
        if !self.type_needs_deterministic_drop(ty) {
            return Ok(());
        }
        let reverse = worklist.is_some();
        match ty {
            DeclRuntimeTy::Class(head, type_args) => {
                if let Some(stack_local) = worklist {
                    self.emit_push_worklist(stack_local, val_op);
                    return Ok(());
                }
                let Some(class_ref) = self.class_ref_of(head) else {
                    return Ok(());
                };
                let val_local = self.operand_to_local(val_op, ty.clone());
                let has_drop = self.class_drop_method(class_ref).is_some();
                if has_drop {
                    self.emit_call_class_drop(class_ref, type_args, val_local);
                }
                for (field_idx, fty) in self.class_field_slots(class_ref, type_args) {
                    if !self.type_needs_deterministic_drop(&fty) {
                        continue;
                    }
                    let field_local = self.temp(fty.clone());
                    self.push_stmt(StatementKind::Assign {
                        destination: Place::Local(field_local),
                        value: Rvalue::Use(Operand::Copy(Place::Field {
                            base: Box::new(Place::Local(val_local)),
                            field: field_idx,
                        })),
                    });
                    self.emit_drop_value(Operand::Copy(Place::Local(field_local)), &fty)?;
                }
                if has_drop {
                    self.emit_drop_finish(val_local);
                }
                Ok(())
            }
            _ if self.is_callable_drop_ty(ty) => {
                if let Some(stack_local) = worklist {
                    self.emit_push_worklist(stack_local, val_op);
                } else {
                    self.emit_drop_closure_thunk(val_op);
                }
                Ok(())
            }
            DeclRuntimeTy::Tuple(elems) => {
                let val_local = self.operand_to_local(val_op, ty.clone());
                let indices: Vec<usize> = if reverse {
                    (0..elems.len()).rev().collect()
                } else {
                    (0..elems.len()).collect()
                };
                for idx in indices {
                    let elem_ty = &elems[idx];
                    if !self.type_needs_deterministic_drop(elem_ty) {
                        continue;
                    }
                    let elem_local = self.temp(elem_ty.clone());
                    self.push_stmt(StatementKind::Assign {
                        destination: Place::Local(elem_local),
                        value: Rvalue::Use(Operand::Copy(Place::Field {
                            base: Box::new(Place::Local(val_local)),
                            field: idx,
                        })),
                    });
                    if worklist.is_some() {
                        self.emit_drop_traverse_checked(
                            Operand::Copy(Place::Local(elem_local)),
                            elem_ty,
                            worklist,
                        )?;
                    } else {
                        self.emit_drop_value(Operand::Copy(Place::Local(elem_local)), elem_ty)?;
                    }
                }
                Ok(())
            }
            DeclRuntimeTy::List(elem_ty) => {
                let arr_local = self.operand_to_local(val_op, ty.clone());
                let len_local = self.temp(DeclRuntimeTy::Int);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(len_local),
                    value: Rvalue::Len(Place::Local(arr_local)),
                });
                let idx_local = self.temp(DeclRuntimeTy::Int);
                if reverse {
                    self.push_stmt(StatementKind::Assign {
                        destination: Place::Local(idx_local),
                        value: Rvalue::BinaryOp {
                            op: BinOp::Sub,
                            kind: OperandKind::Int,
                            left: Operand::Copy(Place::Local(len_local)),
                            right: Operand::Constant(Constant::Int(1)),
                        },
                    });
                } else {
                    self.assign_constant(Place::Local(idx_local), Constant::Int(0));
                }

                let bb_cond = self.create_block();
                let bb_body = self.create_block();
                let bb_exit = self.create_block();
                self.set_term(Terminator::Goto { target: bb_cond });

                self.set_block(bb_cond);
                let cmp = self.temp(DeclRuntimeTy::Bool);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(cmp),
                    value: Rvalue::BinaryOp {
                        op: if reverse { BinOp::Ge } else { BinOp::Lt },
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(idx_local)),
                        right: if reverse {
                            Operand::Constant(Constant::Int(0))
                        } else {
                            Operand::Copy(Place::Local(len_local))
                        },
                    },
                });
                self.set_term(Terminator::Branch {
                    condition: Operand::Copy(Place::Local(cmp)),
                    then_block: bb_body,
                    else_block: bb_exit,
                });

                self.set_block(bb_body);
                let elem_local = self.temp((**elem_ty).clone());
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(elem_local),
                    value: Rvalue::Use(Operand::Copy(Place::Index {
                        base: Box::new(Place::Local(arr_local)),
                        index: idx_local,
                        kind: IndexKind::Array,
                    })),
                });
                if worklist.is_some() {
                    self.emit_drop_traverse_checked(
                        Operand::Copy(Place::Local(elem_local)),
                        elem_ty,
                        worklist,
                    )?;
                } else {
                    self.emit_drop_value(Operand::Copy(Place::Local(elem_local)), elem_ty)?;
                }
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(idx_local),
                    value: Rvalue::BinaryOp {
                        op: if reverse { BinOp::Sub } else { BinOp::Add },
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(idx_local)),
                        right: Operand::Constant(Constant::Int(1)),
                    },
                });
                self.set_term(Terminator::Goto { target: bb_cond });

                self.set_block(bb_exit);
                Ok(())
            }
            DeclRuntimeTy::Map { key, value } => {
                let map_local = self.operand_to_local(val_op, ty.clone());
                let keys_ty = DeclRuntimeTy::List(key.clone());
                let vals_ty = DeclRuntimeTy::List(value.clone());
                let entries_ty =
                    DeclRuntimeTy::Tuple(vec![keys_ty.clone(), vals_ty.clone()].into());
                let entries_local = self.temp(entries_ty);
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(entries_local),
                    value: Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::MapEntries),
                        args: vec![Operand::Copy(Place::Local(map_local))],
                    },
                });
                let parts = if reverse {
                    [(1usize, value, &vals_ty), (0usize, key, &keys_ty)]
                } else {
                    [(0usize, key, &keys_ty), (1usize, value, &vals_ty)]
                };
                for (field_idx, elem_ty, list_ty) in parts {
                    if self.type_needs_deterministic_drop(elem_ty) {
                        let list_local = self.temp(list_ty.clone());
                        self.push_stmt(StatementKind::Assign {
                            destination: Place::Local(list_local),
                            value: Rvalue::Use(Operand::Copy(Place::Field {
                                base: Box::new(Place::Local(entries_local)),
                                field: field_idx,
                            })),
                        });
                        self.emit_drop_traverse(
                            Operand::Copy(Place::Local(list_local)),
                            list_ty,
                            worklist,
                        )?;
                    }
                }
                Ok(())
            }
            DeclRuntimeTy::Union(members) => {
                let droppable: Vec<DeclRuntimeTy> = members
                    .iter()
                    .filter(|m| self.type_needs_deterministic_drop(m))
                    .cloned()
                    .collect();
                if let Some(stack_local) = worklist
                    && members.iter().all(|m| {
                        matches!(m, DeclRuntimeTy::Null)
                            || (droppable.contains(m)
                                && (matches!(m, DeclRuntimeTy::Class(..))
                                    || self.is_callable_drop_ty(m)))
                    })
                {
                    self.emit_push_worklist(stack_local, val_op);
                    return Ok(());
                }
                let val_local = self.operand_to_local(val_op, ty.clone());
                let bb_done = self.create_block();
                let runtime =
                    RuntimeLowering::of(self.ctx.db, self.ctx.file.source_root(self.ctx.db));
                for member in droppable {
                    let bb_hit = self.create_block();
                    let bb_miss = self.create_block();
                    let narrowed = self.temp(member.clone());
                    let tmpl = tir2_to_template(
                        &Tir2Ty::from(&member),
                        &runtime,
                        &self.ctx.enclosing_generic_params,
                    );
                    let Some(test) = type_test_of(self.ctx.interner, tmpl) else {
                        self.set_term(Terminator::Goto { target: bb_miss });
                        self.set_block(bb_miss);
                        continue;
                    };
                    self.set_term(Terminator::NarrowBind {
                        source: Operand::Copy(Place::Local(val_local)),
                        test,
                        destination: narrowed,
                        then_block: bb_hit,
                        else_block: bb_miss,
                    });
                    self.set_block(bb_hit);
                    self.emit_drop_traverse(
                        Operand::Copy(Place::Local(narrowed)),
                        &member,
                        worklist,
                    )?;
                    if !self.is_terminated() {
                        self.set_term(Terminator::Goto { target: bb_done });
                    }
                    self.set_block(bb_miss);
                }
                self.set_term(Terminator::Goto { target: bb_done });
                self.set_block(bb_done);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn emit_drop_value_cyclic(
        &mut self,
        val_op: Operand,
        root_ty: &DeclRuntimeTy,
        classes: &[DeclRuntimeTy],
        closures: &[DeclRuntimeTy],
    ) -> Result<(), MirInternalError> {
        let elem_ty = crate::ir::union_of(
            &self.facts,
            classes
                .iter()
                .chain(closures.iter())
                .cloned()
                .chain(std::iter::once(DeclRuntimeTy::Null)),
        );
        let runtime = RuntimeLowering::of(self.ctx.db, self.ctx.file.source_root(self.ctx.db));
        let elem_tmpl = {
            let t = tir2_to_template(
                &Tir2Ty::from(&elem_ty),
                &runtime,
                &self.ctx.enclosing_generic_params,
            );
            self.ctx.interner.intern_template(&t)
        };
        let stack_local = self.temp(DeclRuntimeTy::List(Box::new(elem_ty.clone())));
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(stack_local),
            value: Rvalue::Array(elem_tmpl, Vec::new()),
        });
        self.emit_drop_traverse(val_op, root_ty, Some(stack_local))?;

        let bb_cond = self.create_block();
        let bb_body = self.create_block();
        let bb_exit = self.create_block();
        self.set_term(Terminator::Goto { target: bb_cond });

        self.set_block(bb_cond);
        let len_local = self.temp(DeclRuntimeTy::Int);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(len_local),
            value: Rvalue::Len(Place::Local(stack_local)),
        });
        let has_more = self.temp(DeclRuntimeTy::Bool);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(has_more),
            value: Rvalue::BinaryOp {
                op: BinOp::Gt,
                kind: OperandKind::Int,
                left: Operand::Copy(Place::Local(len_local)),
                right: Operand::Constant(Constant::Int(0)),
            },
        });
        self.set_term(Terminator::Branch {
            condition: Operand::Copy(Place::Local(has_more)),
            then_block: bb_body,
            else_block: bb_exit,
        });

        self.set_block(bb_body);
        let cur_local = self.temp(elem_ty);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(cur_local),
            value: Rvalue::Heap {
                op: InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::ArrayPop),
                args: vec![Operand::Copy(Place::Local(stack_local))],
            },
        });

        for cls_ty in classes {
            let DeclRuntimeTy::Class(head, type_args) = cls_ty else {
                continue;
            };
            let Some(class_ref) = self.class_ref_of(head) else {
                continue;
            };
            let tmpl = tir2_to_template(
                &Tir2Ty::from(cls_ty),
                &runtime,
                &self.ctx.enclosing_generic_params,
            );
            let Some(test) = type_test_of(self.ctx.interner, tmpl) else {
                continue;
            };
            let bb_hit = self.create_block();
            let bb_miss = self.create_block();
            let narrowed = self.temp(cls_ty.clone());
            self.set_term(Terminator::NarrowBind {
                source: Operand::Copy(Place::Local(cur_local)),
                test,
                destination: narrowed,
                then_block: bb_hit,
                else_block: bb_miss,
            });

            self.set_block(bb_hit);
            let has_drop = self.class_drop_method(class_ref).is_some();
            if has_drop {
                self.emit_call_class_drop(class_ref, type_args, narrowed);
            }
            let droppable_slots: Vec<_> = self
                .class_field_slots(class_ref, type_args)
                .into_iter()
                .filter(|(_, fty)| self.type_needs_deterministic_drop(fty))
                .collect();
            for (field_idx, field_ty) in droppable_slots.into_iter().rev() {
                let field_local = self.temp(field_ty.clone());
                self.push_stmt(StatementKind::Assign {
                    destination: Place::Local(field_local),
                    value: Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Local(narrowed)),
                        field: field_idx,
                    })),
                });
                self.emit_drop_traverse_checked(
                    Operand::Copy(Place::Local(field_local)),
                    &field_ty,
                    Some(stack_local),
                )?;
            }
            if has_drop {
                self.emit_drop_finish(narrowed);
            }
            if !self.is_terminated() {
                self.set_term(Terminator::Goto { target: bb_cond });
            }
            self.set_block(bb_miss);
        }

        if !closures.is_empty() {
            let bb_closure = self.create_block();
            let is_null = self.temp(DeclRuntimeTy::Bool);
            self.push_stmt(StatementKind::Assign {
                destination: Place::Local(is_null),
                value: Rvalue::IsType {
                    operand: Operand::Copy(Place::Local(cur_local)),
                    test: crate::TypeTest::Template(crate::TyTemplate::Null),
                },
            });
            self.set_term(Terminator::Branch {
                condition: Operand::Copy(Place::Local(is_null)),
                then_block: bb_cond,
                else_block: bb_closure,
            });
            self.set_block(bb_closure);
            self.emit_drop_closure_thunk(Operand::Copy(Place::Local(cur_local)));
            if !self.is_terminated() {
                self.set_term(Terminator::Goto { target: bb_cond });
            }
        } else {
            self.set_term(Terminator::Goto { target: bb_cond });
        }

        self.set_block(bb_exit);
        Ok(())
    }

    fn emit_drop_value(
        &mut self,
        val_op: Operand,
        ty: &DeclRuntimeTy,
    ) -> Result<(), MirInternalError> {
        if !self.type_needs_deterministic_drop(ty) {
            return Ok(());
        }
        let val_local = self.operand_to_local(val_op, ty.clone());
        let is_owned = self.temp(DeclRuntimeTy::Bool);
        self.push_stmt(StatementKind::Assign {
            destination: Place::Local(is_owned),
            value: Rvalue::Heap {
                op: InlineHeapOp::Pure(PureHeapOp::IsOwned),
                args: vec![Operand::Copy(Place::Local(val_local))],
            },
        });
        let bb_drop = self.create_block();
        let bb_done = self.create_block();
        self.set_term(Terminator::Branch {
            condition: Operand::Copy(Place::Local(is_owned)),
            then_block: bb_drop,
            else_block: bb_done,
        });

        self.set_block(bb_drop);
        if self.ty_uses_dynamic_drop(ty) {
            self.emit_call_drop_dynamic(Operand::Copy(Place::Local(val_local)));
        } else if let Some((classes, closures)) = self.collect_cyclic_drop_types(ty) {
            self.emit_drop_value_cyclic(
                Operand::Copy(Place::Local(val_local)),
                ty,
                &classes,
                &closures,
            )?;
        } else {
            self.emit_drop_traverse(Operand::Copy(Place::Local(val_local)), ty, None)?;
        }
        if !self.is_terminated() {
            self.set_term(Terminator::Goto { target: bb_done });
        }

        self.set_block(bb_done);
        Ok(())
    }
}

fn compute_assigned_state_in<P: MirPhase>(
    blocks: &[BasicBlock<P>],
    entry: BlockId,
    n_locals: usize,
    arity: usize,
    stmt_def: impl Fn(&Statement<P>) -> Option<Local>,
) -> Vec<Option<Vec<bool>>> {
    let n_blocks = blocks.len();
    let mut init = vec![false; n_locals];
    for slot in init.iter_mut().skip(1).take(arity) {
        *slot = true;
    }

    let mut state_in: Vec<Option<Vec<bool>>> = vec![None; n_blocks];
    let mut worklist = std::collections::VecDeque::new();
    if n_blocks > 0 {
        state_in[entry.0] = Some(init);
        worklist.push_back(entry.0);
    }

    let join = |target: usize,
                incoming: &[bool],
                state_in: &mut [Option<Vec<bool>>],
                worklist: &mut std::collections::VecDeque<usize>| {
        if target >= n_blocks {
            return;
        }
        match &mut state_in[target] {
            None => {
                state_in[target] = Some(incoming.to_vec());
                worklist.push_back(target);
            }
            Some(existing) => {
                let mut changed = false;
                for (slot, &inc) in existing.iter_mut().zip(incoming.iter()) {
                    if !*slot && inc {
                        *slot = true;
                        changed = true;
                    }
                }
                if changed {
                    worklist.push_back(target);
                }
            }
        }
    };

    while let Some(bi) = worklist.pop_front() {
        let Some(mut cur) = state_in[bi].clone() else {
            continue;
        };
        let bb = &blocks[bi];
        if let Some(landing) = bb.landing {
            if landing.error_local.0 < n_locals {
                cur[landing.error_local.0] = true;
            }
            if landing.context_local.0 < n_locals {
                cur[landing.context_local.0] = true;
            }
        }
        for stmt in &bb.statements {
            if let Some(l) = stmt_def(stmt)
                && l.0 < n_locals
            {
                cur[l.0] = true;
            }
        }
        if let Some(unwind) = bb.unwind {
            join(unwind.0, &cur, &mut state_in, &mut worklist);
        }
        let Some(term) = &bb.terminator else {
            continue;
        };
        let mut propagate_edge = |target: BlockId, def: Option<Local>| {
            let mut edge = cur.clone();
            if let Some(l) = def
                && l.0 < n_locals
            {
                edge[l.0] = true;
            }
            join(target.0, &edge, &mut state_in, &mut worklist);
        };
        match term {
            Terminator::Goto { target } => propagate_edge(*target, None),
            Terminator::Branch {
                then_block,
                else_block,
                ..
            } => {
                propagate_edge(*then_block, None);
                propagate_edge(*else_block, None);
            }
            Terminator::NarrowBind {
                destination,
                then_block,
                else_block,
                ..
            } => {
                propagate_edge(*then_block, Some(*destination));
                propagate_edge(*else_block, None);
            }
            Terminator::Switch {
                arms, otherwise, ..
            } => {
                for &(_, t) in arms {
                    propagate_edge(t, None);
                }
                propagate_edge(*otherwise, None);
            }
            Terminator::Call {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::CallValue {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::VirtualCall {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::CallDynamic {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::HeapCall {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::Await {
                destination,
                target,
                unwind,
                ..
            } => {
                let def = match destination {
                    Place::Local(l) | Place::Deref(CellId::Local(l)) => Some(*l),
                    _ => None,
                };
                propagate_edge(*target, def);
                if let Some(u) = unwind {
                    propagate_edge(*u, None);
                }
            }
            Terminator::Spawn { future, resume, .. } => {
                let def = match future {
                    Place::Local(l) | Place::Deref(CellId::Local(l)) => Some(*l),
                    _ => None,
                };
                propagate_edge(*resume, def);
            }
            Terminator::Return
            | Terminator::Throw { .. }
            | Terminator::Rethrow { .. }
            | Terminator::Unreachable
            | Terminator::Phase(_) => {}
        }
    }

    state_in
}

fn closure_drop_thunk_opt_decl_ty() -> DeclRuntimeTy {
    DeclRuntimeTy::Union(
        vec![
            DeclRuntimeTy::Function {
                kind: baml_type::ClosureKind::Once,
                params: Box::new([]),
                ret: Box::new(DeclRuntimeTy::Null),
                lends: None,
                throws: Box::new(DeclRuntimeTy::Never),
            },
            DeclRuntimeTy::Null,
        ]
        .into(),
    )
}
