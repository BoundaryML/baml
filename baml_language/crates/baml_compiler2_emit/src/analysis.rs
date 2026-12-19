use std::collections::{HashMap, HashSet};

pub use baml_compiler2_mir::OptLevel;
use baml_compiler2_mir::{
    BlockId, Constant, IntrinsicOp, Local, MirFunctionBody, Operand, Place, Rvalue, StatementKind,
    Terminator, memory,
};
use memory::Resources;

use crate::stack_carry;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum StatementRef {
    Statement(usize),
    Terminator,
}

#[derive(Clone, Debug)]
pub(crate) struct DefLocation {
    pub block: BlockId,
    pub statement_ref: StatementRef,
    pub rvalue: Rvalue,
}

#[derive(Clone, Debug)]
pub(crate) struct UseLocation {
    pub block: BlockId,
    pub statement_ref: StatementRef,
}

#[derive(Clone, Debug)]
pub(crate) struct LocalDefUse {
    pub def: Option<DefLocation>,
    pub uses: Vec<UseLocation>,
    pub all_defs: Vec<(BlockId, StatementRef)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalClassification {
    Parameter,
    Real,
    Virtual,
    PhiLike,
    ReturnPhi,
    CallResultImmediate,
    AggregateOperand,
    CopyOf,
    Dead,
}

#[derive(Debug)]
pub(crate) struct Dominators {
    pub idom: HashMap<BlockId, Option<BlockId>>,
    #[allow(dead_code)]
    rpo_idx: HashMap<BlockId, usize>,
}

impl Dominators {
    pub(crate) fn dominates(&self, dominator: BlockId, block: BlockId) -> bool {
        if dominator == block {
            return true;
        }

        let mut current = block;
        while let Some(Some(idom)) = self.idom.get(&current) {
            if *idom == dominator {
                return true;
            }
            current = *idom;
        }

        false
    }
}

#[derive(Debug)]
pub(crate) struct AnalysisResult {
    pub classifications: HashMap<Local, LocalClassification>,
    pub def_use: HashMap<Local, LocalDefUse>,
    pub rpo: Vec<BlockId>,
    pub redirect_targets: HashMap<BlockId, BlockId>,
    pub copy_sources: HashMap<Local, Local>,
}

impl AnalysisResult {
    pub(crate) fn analyze(body: &MirFunctionBody, arity: usize, opt: OptLevel) -> Self {
        let predecessors = build_predecessors(body);
        let trap_cfg = TrapCfg::new(body);

        let rpo = compute_rpo(body);

        let dominators = compute_dominators(body, &rpo, &predecessors);
        #[cfg(debug_assertions)]
        assert_rebound_slots_dominate_their_reads(body);

        let def_use = collect_def_use(body);

        let initial_redirect_targets = build_redirect_targets(body);

        let clobbers = Clobbers::new(body);
        let cx = ClassifyCx {
            body,
            arity,
            def_use: &def_use,
            dominators: &dominators,
            predecessors: &predecessors,
            trap_cfg: &trap_cfg,
            clobbers: &clobbers,
            track_type_slots: body_rebinds_type_slots(body),
            opt,
        };

        let (mut classifications, mut copy_sources) =
            classify_locals(&cx, &initial_redirect_targets);

        let redirect_targets = build_redirect_targets_with_classifications(body, &classifications);

        if redirect_targets != initial_redirect_targets {
            let (reclassified, recopy_sources) = classify_locals(&cx, &redirect_targets);
            classifications = reclassified;
            copy_sources = recopy_sources;
        }

        Self {
            classifications,
            def_use,
            rpo,
            redirect_targets,
            copy_sources,
        }
    }

    pub(crate) fn resolve_jump_target(&self, target: BlockId) -> BlockId {
        self.redirect_targets
            .get(&target)
            .copied()
            .unwrap_or(target)
    }

    pub(crate) fn resolve_copy_source(&self, local: Local) -> Local {
        let mut current = local;
        while let Some(&source) = self.copy_sources.get(&current) {
            current = source;
        }
        current
    }
}

fn build_predecessors(body: &MirFunctionBody) -> HashMap<BlockId, Vec<BlockId>> {
    build_predecessors_with(body, &|block| successors_of(body, block))
}

fn catch_handlers_of(body: &MirFunctionBody) -> HashMap<BlockId, Vec<BlockId>> {
    body.blocks
        .iter()
        .filter_map(|block| block.unwind.map(|handler| (block.id, vec![handler])))
        .collect()
}

fn successors_with_handlers(
    body: &MirFunctionBody,
    handlers_of: &HashMap<BlockId, Vec<BlockId>>,
    block: BlockId,
) -> Vec<BlockId> {
    let mut successors = successors_of(body, block);
    if let Some(handlers) = handlers_of.get(&block) {
        successors.extend(handlers.iter().copied());
    }
    successors
}

struct TrapCfg {
    handlers_of: HashMap<BlockId, Vec<BlockId>>,
    predecessors: HashMap<BlockId, Vec<BlockId>>,
    unwind_of: Vec<Option<BlockId>>,
}

impl TrapCfg {
    fn new(body: &MirFunctionBody) -> Self {
        let handlers_of = catch_handlers_of(body);
        let predecessors = build_predecessors_with(body, &|block| {
            successors_with_handlers(body, &handlers_of, block)
        });
        Self {
            handlers_of,
            predecessors,
            unwind_of: body.blocks.iter().map(|block| block.unwind).collect(),
        }
    }

    fn same_handler(&self, a: BlockId, b: BlockId) -> bool {
        self.unwind_of[a.0] == self.unwind_of[b.0]
    }

    fn successors(&self, body: &MirFunctionBody, block: BlockId) -> Vec<BlockId> {
        successors_with_handlers(body, &self.handlers_of, block)
    }

    fn predecessors(&self, block: BlockId) -> Vec<BlockId> {
        self.predecessors.get(&block).cloned().unwrap_or_default()
    }
}

fn build_predecessors_with(
    body: &MirFunctionBody,
    successors: &impl Fn(BlockId) -> Vec<BlockId>,
) -> HashMap<BlockId, Vec<BlockId>> {
    let mut preds: HashMap<BlockId, Vec<BlockId>> = HashMap::new();

    for block in &body.blocks {
        preds.insert(block.id, Vec::new());
    }

    for block in &body.blocks {
        for succ in successors(block.id) {
            if let Some(pred_list) = preds.get_mut(&succ) {
                pred_list.push(block.id);
            }
        }
    }

    preds
}

fn rpo_dfs(
    successors: &impl Fn(BlockId) -> Vec<BlockId>,
    block_id: BlockId,
    visited: &mut HashSet<BlockId>,
    postorder: &mut Vec<BlockId>,
) {
    if visited.contains(&block_id) {
        return;
    }
    visited.insert(block_id);

    for succ in successors(block_id) {
        rpo_dfs(successors, succ, visited, postorder);
    }
    postorder.push(block_id);
}

fn compute_rpo(body: &MirFunctionBody) -> Vec<BlockId> {
    compute_rpo_with(body, &|block| successors_of(body, block))
}

fn compute_rpo_with(
    body: &MirFunctionBody,
    successors: &impl Fn(BlockId) -> Vec<BlockId>,
) -> Vec<BlockId> {
    let mut visited = HashSet::new();
    let mut postorder = Vec::new();

    rpo_dfs(successors, body.entry, &mut visited, &mut postorder);

    let mut handler_postorder = Vec::new();
    for (handler, _) in body.handlers() {
        rpo_dfs(successors, handler, &mut visited, &mut handler_postorder);
    }
    handler_postorder.append(&mut postorder);

    handler_postorder.reverse();
    handler_postorder
}

pub(crate) fn is_dead_unreachable_block(block: &baml_compiler2_mir::BasicBlock) -> bool {
    block.statements.is_empty() && matches!(block.terminator, Some(Terminator::Unreachable))
}

fn build_redirect_targets(body: &MirFunctionBody) -> HashMap<BlockId, BlockId> {
    let mut goto_targets: HashMap<BlockId, BlockId> = HashMap::new();

    for block in &body.blocks {
        if block.statements.is_empty() {
            if let Some(Terminator::Goto { target }) = &block.terminator {
                goto_targets.insert(block.id, *target);
            }
        }
    }

    let mut resolved: HashMap<BlockId, BlockId> = HashMap::new();

    for &block_id in goto_targets.keys() {
        let final_target = resolve_redirect_chain(block_id, &goto_targets);
        if final_target != block_id {
            resolved.insert(block_id, final_target);
        }
    }

    resolved
}

fn resolve_redirect_chain(start: BlockId, goto_targets: &HashMap<BlockId, BlockId>) -> BlockId {
    let mut current = start;
    let mut visited = HashSet::new();

    while let Some(&next) = goto_targets.get(&current) {
        if !visited.insert(current) {
            break;
        }
        current = next;
    }

    current
}

fn build_redirect_targets_with_classifications(
    body: &MirFunctionBody,
    classifications: &HashMap<Local, LocalClassification>,
) -> HashMap<BlockId, BlockId> {
    let mut goto_targets: HashMap<BlockId, BlockId> = HashMap::new();

    for block in &body.blocks {
        if let Some(target) = threadable_goto_target(block, classifications) {
            goto_targets.insert(block.id, target);
        }
    }

    let mut resolved: HashMap<BlockId, BlockId> = HashMap::new();

    for &block_id in goto_targets.keys() {
        let final_target = resolve_redirect_chain(block_id, &goto_targets);
        if final_target != block_id {
            resolved.insert(block_id, final_target);
        }
    }

    resolved
}

pub(crate) fn threadable_goto_target(
    block: &baml_compiler2_mir::BasicBlock,
    classifications: &HashMap<Local, LocalClassification>,
) -> Option<BlockId> {
    let Some(Terminator::Goto { target }) = &block.terminator else {
        return None;
    };

    let effectively_empty = block.statements.iter().all(|stmt| {
        matches!(
            &stmt.kind,
            StatementKind::Assign {
                destination: Place::Local(local),
                ..
            } if matches!(
                classifications.get(local),
                Some(
                    LocalClassification::Virtual
                    | LocalClassification::Dead
                    | LocalClassification::CopyOf
                )
            )
        )
    });

    effectively_empty.then_some(*target)
}

fn compute_dominators(
    body: &MirFunctionBody,
    rpo: &[BlockId],
    preds: &HashMap<BlockId, Vec<BlockId>>,
) -> Dominators {
    let rpo_idx: HashMap<BlockId, usize> = rpo.iter().enumerate().map(|(i, &b)| (b, i)).collect();

    let mut idom: HashMap<BlockId, Option<BlockId>> = HashMap::new();

    idom.insert(body.entry, None);

    let mut changed = true;
    while changed {
        changed = false;

        for &block in &rpo[1..] {
            let predecessors = &preds[&block];

            let mut new_idom = None;
            for &p in predecessors {
                if idom.contains_key(&p) {
                    new_idom = Some(p);
                    break;
                }
            }

            if let Some(mut new_idom_val) = new_idom {
                for &p in predecessors {
                    if idom.contains_key(&p) && p != new_idom_val {
                        new_idom_val = intersect(&rpo_idx, &idom, p, new_idom_val);
                    }
                }

                let old = idom.get(&block);
                if old != Some(&Some(new_idom_val)) {
                    idom.insert(block, Some(new_idom_val));
                    changed = true;
                }
            }
        }
    }

    Dominators { idom, rpo_idx }
}

fn intersect(
    rpo_idx: &HashMap<BlockId, usize>,
    idom: &HashMap<BlockId, Option<BlockId>>,
    mut b1: BlockId,
    mut b2: BlockId,
) -> BlockId {
    while b1 != b2 {
        while rpo_idx[&b1] > rpo_idx[&b2] {
            b1 = idom[&b1].expect("should have idom");
        }
        while rpo_idx[&b2] > rpo_idx[&b1] {
            b2 = idom[&b2].expect("should have idom");
        }
    }
    b1
}

fn collect_def_use(body: &MirFunctionBody) -> HashMap<Local, LocalDefUse> {
    let mut def_use: HashMap<Local, LocalDefUse> = HashMap::new();

    for (idx, _) in body.locals.iter().enumerate() {
        let local = Local(idx);
        def_use.insert(
            local,
            LocalDefUse {
                def: None,
                uses: Vec::new(),
                all_defs: Vec::new(),
            },
        );
    }

    for block in &body.blocks {
        for (stmt_idx, stmt) in block.statements.iter().enumerate() {
            let stmt_ref = StatementRef::Statement(stmt_idx);
            match &stmt.kind {
                StatementKind::Assign { destination, value } => {
                    if let Place::Local(local) = destination {
                        if let Some(du) = def_use.get_mut(local) {
                            du.def = Some(DefLocation {
                                block: block.id,
                                statement_ref: stmt_ref,
                                rvalue: value.clone(),
                            });
                            du.all_defs.push((block.id, stmt_ref));
                        }
                    }

                    match destination {
                        Place::Field { base, .. } => {
                            collect_uses_in_place(base, block.id, stmt_ref, &mut def_use);
                        }
                        Place::Index { base, index, .. } => {
                            collect_uses_in_place(base, block.id, stmt_ref, &mut def_use);
                            def_use.get_mut(index).unwrap().uses.push(UseLocation {
                                block: block.id,
                                statement_ref: stmt_ref,
                            });
                        }
                        Place::Local(_) => {}
                        Place::Deref(_) => {
                            collect_uses_in_place(destination, block.id, stmt_ref, &mut def_use);
                        }
                        Place::Capture(_) => {
                            unreachable!("a bare capture is a pointer nothing stores to")
                        }
                    }

                    collect_uses_in_rvalue(value, block.id, stmt_ref, &mut def_use);
                }
                StatementKind::VirtualFieldStore {
                    receiver, value, ..
                } => {
                    collect_uses_in_operand(receiver, block.id, stmt_ref, &mut def_use);
                    collect_uses_in_operand(value, block.id, stmt_ref, &mut def_use);
                }
                StatementKind::StoreGlobal { value, .. } => {
                    collect_uses_in_operand(value, block.id, stmt_ref, &mut def_use);
                }
                StatementKind::Drop(place) => {
                    collect_uses_in_place(place, block.id, stmt_ref, &mut def_use);
                }
                StatementKind::Intrinsic { args, .. } => {
                    for arg in args {
                        collect_uses_in_operand(arg, block.id, stmt_ref, &mut def_use);
                    }
                }
                StatementKind::FreshCell { local, carry_value } => {
                    let du = def_use.get_mut(local).unwrap();
                    du.all_defs.push((block.id, stmt_ref));
                    if *carry_value {
                        du.uses.push(UseLocation {
                            block: block.id,
                            statement_ref: stmt_ref,
                        });
                    }
                }
                StatementKind::Nop => {}
            }
        }

        if let Some(term) = &block.terminator {
            collect_uses_in_terminator(term, block.id, &mut def_use);
        }
    }

    def_use
}

fn walk_place_locals(place: &Place, f: &mut impl FnMut(Local)) {
    match place {
        Place::Local(local) => f(*local),
        Place::Deref(cell) => {
            if let Some(local) = cell.local() {
                f(local);
            }
        }
        Place::Capture(_) => {
        }
        Place::Field { base, .. } => walk_place_locals(base, f),
        Place::Index { base, index, .. } => {
            walk_place_locals(base, f);
            f(*index);
        }
    }
}

fn walk_operand_locals(operand: &Operand, f: &mut impl FnMut(Local)) {
    memory::walk_operand_places(operand, &mut |place| walk_place_locals(place, f));
}

fn walk_rvalue_locals(rvalue: &Rvalue, f: &mut impl FnMut(Local)) {
    memory::walk_rvalue_places(rvalue, &mut |place| walk_place_locals(place, f));
}

#[cfg(debug_assertions)]
fn assert_rebound_slots_dominate_their_reads(body: &MirFunctionBody) {
    let mut writers: HashMap<u32, Vec<(BlockId, usize)>> = HashMap::new();
    for block in &body.blocks {
        for (idx, stmt) in block.statements.iter().enumerate() {
            if let StatementKind::Intrinsic {
                op: IntrinsicOp::BindType { slot, .. },
                ..
            } = &stmt.kind
            {
                writers.entry(*slot).or_default().push((block.id, idx));
            }
        }
    }
    if writers.is_empty() {
        return;
    }
    let handlers_of = catch_handlers_of(body);
    let successors = |block: BlockId| successors_with_handlers(body, &handlers_of, block);
    let rpo = compute_rpo_with(body, &successors);
    let predecessors = build_predecessors_with(body, &successors);
    let dominators = compute_dominators(body, &rpo, &predecessors);
    let bound_before = |slot: u32, block: BlockId, position: usize| {
        if !dominators.idom.contains_key(&block) {
            return true;
        }
        writers.get(&slot).is_none_or(|sites| {
            sites.iter().any(|&(writer_block, writer_idx)| {
                if writer_block == block {
                    writer_idx < position
                } else {
                    dominators.dominates(writer_block, block)
                }
            })
        })
    };
    for block in &body.blocks {
        for (idx, stmt) in block.statements.iter().enumerate() {
            memory::walk_statement_type_slots(&stmt.kind, &mut |slot| {
                assert!(
                    bound_before(slot, block.id, idx),
                    "frame type-arg slot {slot} is read at {:?}[{idx}] before any `BindType` of it has run",
                    block.id
                );
            });
        }
        if let Some(terminator) = &block.terminator {
            memory::walk_terminator_type_slots(terminator, &mut |slot| {
                assert!(
                    bound_before(slot, block.id, block.statements.len()),
                    "frame type-arg slot {slot} is read by the terminator of {:?} before any `BindType` of it has run",
                    block.id
                );
            });
        }
    }
}

fn collect_uses_in_rvalue(
    rvalue: &Rvalue,
    block: BlockId,
    stmt_ref: StatementRef,
    def_use: &mut HashMap<Local, LocalDefUse>,
) {
    walk_rvalue_locals(rvalue, &mut |local| {
        if let Some(du) = def_use.get_mut(&local) {
            du.uses.push(UseLocation {
                block,
                statement_ref: stmt_ref,
            });
        }
    });
}

fn collect_uses_in_operand(
    operand: &Operand,
    block: BlockId,
    stmt_ref: StatementRef,
    def_use: &mut HashMap<Local, LocalDefUse>,
) {
    walk_operand_locals(operand, &mut |local| {
        if let Some(du) = def_use.get_mut(&local) {
            du.uses.push(UseLocation {
                block,
                statement_ref: stmt_ref,
            });
        }
    });
}

fn collect_uses_in_place(
    place: &Place,
    block: BlockId,
    stmt_ref: StatementRef,
    def_use: &mut HashMap<Local, LocalDefUse>,
) {
    walk_place_locals(place, &mut |local| {
        if let Some(du) = def_use.get_mut(&local) {
            du.uses.push(UseLocation {
                block,
                statement_ref: stmt_ref,
            });
        }
    });
}

fn collect_uses_in_terminator(
    term: &Terminator,
    block: BlockId,
    def_use: &mut HashMap<Local, LocalDefUse>,
) {
    match term {
        Terminator::Goto { .. } | Terminator::Unreachable => {}
        Terminator::Return => {
            let return_local = Local(0);
            if let Some(du) = def_use.get_mut(&return_local) {
                du.uses.push(UseLocation {
                    block,
                    statement_ref: StatementRef::Terminator,
                });
            }
        }
        Terminator::Branch { condition, .. } => {
            collect_uses_in_operand(condition, block, StatementRef::Terminator, def_use);
        }
        Terminator::NarrowBind {
            source,
            destination,
            ..
        } => {
            collect_uses_in_operand(source, block, StatementRef::Terminator, def_use);
            if let Some(du) = def_use.get_mut(destination) {
                du.def = Some(DefLocation {
                    block,
                    statement_ref: StatementRef::Terminator,
                    rvalue: Rvalue::Use(source.clone()),
                });
                du.all_defs.push((block, StatementRef::Terminator));
            }
        }
        Terminator::Switch { discriminant, .. } => {
            collect_uses_in_operand(discriminant, block, StatementRef::Terminator, def_use);
        }
        Terminator::Call {
            callee,
            args,
            destination,
            ..
        }
        | Terminator::CallValue {
            callee,
            args,
            destination,
            ..
        } => {
            collect_uses_in_operand(callee, block, StatementRef::Terminator, def_use);
            for arg in args {
                collect_uses_in_operand(arg, block, StatementRef::Terminator, def_use);
            }

            if let Place::Local(local) = destination {
                if let Some(du) = def_use.get_mut(local) {
                    du.def = Some(DefLocation {
                        block,
                        statement_ref: StatementRef::Terminator,
                        rvalue: Rvalue::Use(Operand::Constant(Constant::Null)),
                    });
                    du.all_defs.push((block, StatementRef::Terminator));
                }
            }
        }
        Terminator::VirtualCall {
            args, destination, ..
        } => {
            for arg in args {
                collect_uses_in_operand(arg, block, StatementRef::Terminator, def_use);
            }

            if let Place::Local(local) = destination {
                if let Some(du) = def_use.get_mut(local) {
                    du.def = Some(DefLocation {
                        block,
                        statement_ref: StatementRef::Terminator,
                        rvalue: Rvalue::Use(Operand::Constant(Constant::Null)),
                    });
                    du.all_defs.push((block, StatementRef::Terminator));
                }
            }
        }
        Terminator::Spawn { plan, future, .. } => {
            collect_uses_in_operand(plan, block, StatementRef::Terminator, def_use);
            if let Place::Local(local) = future {
                if let Some(du) = def_use.get_mut(local) {
                    du.def = Some(DefLocation {
                        block,
                        statement_ref: StatementRef::Terminator,
                        rvalue: Rvalue::Use(Operand::Constant(Constant::Null)),
                    });
                    du.all_defs.push((block, StatementRef::Terminator));
                }
            }
        }
        Terminator::Await {
            future,
            destination,
            ..
        } => {
            collect_uses_in_place(future, block, StatementRef::Terminator, def_use);
            if let Place::Local(local) = destination {
                if let Some(du) = def_use.get_mut(local) {
                    du.def = Some(DefLocation {
                        block,
                        statement_ref: StatementRef::Terminator,
                        rvalue: Rvalue::Use(Operand::Constant(Constant::Null)),
                    });
                    du.all_defs.push((block, StatementRef::Terminator));
                }
            }
        }
        Terminator::Throw { value } => {
            collect_uses_in_operand(value, block, StatementRef::Terminator, def_use);
        }
        Terminator::Rethrow { value, context } => {
            collect_uses_in_operand(value, block, StatementRef::Terminator, def_use);
            collect_uses_in_operand(context, block, StatementRef::Terminator, def_use);
        }
        Terminator::HeapCall {
            type_args,
            args,
            destination,
            ..
        } => {
            for arg in type_args {
                collect_uses_in_operand(arg, block, StatementRef::Terminator, def_use);
            }
            for arg in args {
                collect_uses_in_operand(arg, block, StatementRef::Terminator, def_use);
            }
            if let Place::Local(local) = destination {
                if let Some(du) = def_use.get_mut(local) {
                    du.def = Some(DefLocation {
                        block,
                        statement_ref: StatementRef::Terminator,
                        rvalue: Rvalue::Use(Operand::Constant(Constant::Null)),
                    });
                    du.all_defs.push((block, StatementRef::Terminator));
                }
            }
        }
    }
}

struct ClassifyCx<'a> {
    body: &'a MirFunctionBody,
    arity: usize,
    def_use: &'a HashMap<Local, LocalDefUse>,
    dominators: &'a Dominators,
    predecessors: &'a HashMap<BlockId, Vec<BlockId>>,
    trap_cfg: &'a TrapCfg,
    clobbers: &'a Clobbers,
    track_type_slots: bool,
    opt: OptLevel,
}

fn body_rebinds_type_slots(body: &MirFunctionBody) -> bool {
    body.blocks.iter().any(|block| {
        block.statements.iter().any(|stmt| {
            matches!(
                stmt.kind,
                StatementKind::Intrinsic {
                    op: IntrinsicOp::BindType { .. },
                    ..
                }
            )
        })
    })
}

struct BlockClobbers {
    entry: Resources,
    statements: Vec<Resources>,
    terminator: Resources,
    all: Resources,
}

struct Clobbers {
    blocks: Vec<BlockClobbers>,
}

impl Clobbers {
    fn new(body: &MirFunctionBody) -> Self {
        let model = memory::ClobberModel::for_body(body);
        let blocks = body
            .blocks
            .iter()
            .map(|block| {
                let entry = memory::block_entry_clobbers(body, block.id);
                let statements: Vec<Resources> = block
                    .statements
                    .iter()
                    .map(|stmt| memory::statement_clobbers(model, &stmt.kind))
                    .collect();
                let terminator = block
                    .terminator
                    .as_ref()
                    .map(|terminator| memory::terminator_clobbers(model, terminator))
                    .unwrap_or_default();
                let mut all = entry.clone();
                for statement in &statements {
                    all.extend(statement);
                }
                all.extend(&terminator);
                BlockClobbers {
                    entry,
                    statements,
                    terminator,
                    all,
                }
            })
            .collect();
        Self { blocks }
    }

    fn block(&self, id: BlockId) -> &BlockClobbers {
        &self.blocks[id.0]
    }

    fn statements_clobber(
        &self,
        block: BlockId,
        range: std::ops::Range<usize>,
        reads: &Resources,
    ) -> bool {
        self.block(block).statements[range]
            .iter()
            .any(|clobbers| clobbers.intersects(reads))
    }
}

fn transitive_evaluation(cx: &ClassifyCx<'_>, def: &DefLocation) -> (Resources, bool) {
    let mut reads = memory::rvalue_reads(&def.rvalue, cx.track_type_slots);
    let mut once = matches!(
        repeatability(&def.rvalue),
        Repeatability::Movable { once: true }
    );
    let mut worklist: Vec<Local> = reads.locals.iter().copied().collect();
    let mut followed: HashSet<Local> = HashSet::new();
    while let Some(local) = worklist.pop() {
        if !followed.insert(local) {
            continue;
        }
        let du = &cx.def_use[&local];
        if du.all_defs.len() != 1 {
            continue;
        }
        let Some(inner) = &du.def else {
            continue;
        };
        if inner.statement_ref == StatementRef::Terminator {
            continue;
        }
        once |= matches!(
            repeatability(&inner.rvalue),
            Repeatability::Movable { once: true }
        );
        let inner_reads = memory::rvalue_reads(&inner.rvalue, cx.track_type_slots);
        worklist.extend(inner_reads.locals.iter().copied());
        reads.extend(&inner_reads);
    }
    (reads, once)
}

fn clobbered_between(
    cx: &ClassifyCx<'_>,
    def_block: BlockId,
    def_idx: usize,
    use_loc: &UseLocation,
    reads: &Resources,
) -> bool {
    let statement_count = |block: BlockId| cx.body.block(block).statements.len();
    let use_end = match use_loc.statement_ref {
        StatementRef::Statement(index) => index,
        StatementRef::Terminator => statement_count(use_loc.block),
    };
    if def_block == use_loc.block {
        return cx
            .clobbers
            .statements_clobber(def_block, def_idx + 1..use_end, reads);
    }
    if cx
        .clobbers
        .statements_clobber(def_block, def_idx + 1..statement_count(def_block), reads)
        || cx.clobbers.block(def_block).terminator.intersects(reads)
    {
        return true;
    }
    let forward = reachable_avoiding(
        cx.trap_cfg.successors(cx.body, def_block),
        def_block,
        |block| cx.trap_cfg.successors(cx.body, block),
    );
    let backward = reachable_avoiding(
        cx.trap_cfg.predecessors(use_loc.block),
        def_block,
        |block| cx.trap_cfg.predecessors(block),
    );
    if forward
        .intersection(&backward)
        .any(|block| cx.clobbers.block(*block).all.intersects(reads))
    {
        return true;
    }
    cx.clobbers.block(use_loc.block).entry.intersects(reads)
        || cx
            .clobbers
            .statements_clobber(use_loc.block, 0..use_end, reads)
}

enum Repeatability {
    Constant,
    Movable { once: bool },
}

fn repeatability(rvalue: &Rvalue) -> Repeatability {
    if matches!(
        rvalue,
        Rvalue::Use(Operand::Constant(_))
            | Rvalue::Narrow(Operand::Constant(_))
            | Rvalue::Widen(Operand::Constant(_))
    ) {
        Repeatability::Constant
    } else {
        Repeatability::Movable {
            once: memory::rvalue_allocates_identity(rvalue) || memory::rvalue_can_trap(rvalue),
        }
    }
}

fn sinks_into_loop_header(cx: &ClassifyCx<'_>, block: BlockId) -> bool {
    cx.predecessors
        .get(&block)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .any(|&pred| cx.dominators.dominates(block, pred))
}

fn use_repeats_without_definition(
    cx: &ClassifyCx<'_>,
    def_block: BlockId,
    use_block: BlockId,
) -> bool {
    reachable_avoiding(
        cx.trap_cfg.successors(cx.body, use_block),
        def_block,
        |block| cx.trap_cfg.successors(cx.body, block),
    )
    .contains(&use_block)
}

fn rematerializable(cx: &ClassifyCx<'_>, du: &LocalDefUse) -> bool {
    let Some(def) = &du.def else {
        return false;
    };
    if def.statement_ref == StatementRef::Terminator {
        return false;
    }
    if du.all_defs.len() != 1 {
        return false;
    }
    match repeatability(&def.rvalue) {
        Repeatability::Constant => return !du.uses.is_empty(),
        Repeatability::Movable { .. } => {}
    }
    if du.uses.len() != 1 {
        return false;
    }
    let use_loc = &du.uses[0];
    let StatementRef::Statement(def_idx) = def.statement_ref else {
        unreachable!("terminator definitions were rejected above");
    };
    if !cx.dominators.dominates(def.block, use_loc.block) {
        return false;
    }
    if def.block == use_loc.block
        && let StatementRef::Statement(use_idx) = use_loc.statement_ref
        && use_idx <= def_idx
    {
        return false;
    }
    let (reads, once) = transitive_evaluation(cx, def);
    if clobbered_between(cx, def.block, def_idx, use_loc, &reads) {
        return false;
    }
    if def.block != use_loc.block {
        if reads.order && !cx.trap_cfg.same_handler(def.block, use_loc.block) {
            return false;
        }
        if sinks_into_loop_header(cx, use_loc.block) {
            return false;
        }
        if once && use_repeats_without_definition(cx, def.block, use_loc.block) {
            return false;
        }
    }
    true
}

fn copy_source(cx: &ClassifyCx<'_>, du: &LocalDefUse) -> Option<Local> {
    let def = du.def.as_ref()?;
    if def.statement_ref == StatementRef::Terminator || du.all_defs.len() != 1 {
        return None;
    }
    let source = match &def.rvalue {
        Rvalue::Use(Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)))
        | Rvalue::Narrow(
            Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)),
        )
        | Rvalue::Widen(
            Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)),
        ) => *source,
        _ => return None,
    };
    if source.0 == 0 || source.0 > cx.arity {
        return None;
    }
    let StatementRef::Statement(def_idx) = def.statement_ref else {
        unreachable!("terminator definitions were rejected above");
    };
    let reads = memory::rvalue_reads(&def.rvalue, cx.track_type_slots);
    du.uses
        .iter()
        .all(|use_loc| !clobbered_between(cx, def.block, def_idx, use_loc, &reads))
        .then_some(source)
}

fn classify_locals(
    cx: &ClassifyCx<'_>,
    redirect_targets: &HashMap<BlockId, BlockId>,
) -> (HashMap<Local, LocalClassification>, HashMap<Local, Local>) {
    let ClassifyCx {
        body,
        arity,
        def_use,
        predecessors,
        opt,
        ..
    } = *cx;
    let mut classifications = HashMap::new();
    let mut copy_sources: HashMap<Local, Local> = HashMap::new();
    let mut stack_carry_candidates: HashMap<Local, stack_carry::StackCarryKind> = HashMap::new();
    let narrow_bind_destinations: HashSet<Local> = body
        .blocks
        .iter()
        .filter_map(|block| match block.terminator.as_ref() {
            Some(Terminator::NarrowBind { destination, .. }) => Some(*destination),
            _ => None,
        })
        .collect();
    let landing_locals: HashSet<Local> = body
        .handlers()
        .flat_map(|(_, landing)| [landing.error_local, landing.context_local])
        .collect();

    for (idx, _local_decl) in body.locals.iter().enumerate() {
        let local = Local(idx);
        let du = &def_use[&local];

        let local_decl = body.local(local);

        let is_unused_wildcard = du.uses.is_empty() && local_decl.name.as_deref() == Some("_");

        let is_user_local = local_decl.name.is_some();

        let classification = if idx > 0 && idx <= arity {
            LocalClassification::Parameter
        } else if local_decl.is_captured {
            LocalClassification::Real
        } else if narrow_bind_destinations.contains(&local) || landing_locals.contains(&local) {
            LocalClassification::Real
        } else if idx != 0
            && du.uses.is_empty()
            && (local_decl.name.is_none() || is_unused_wildcard)
        {
            LocalClassification::Dead
        } else if idx != 0
            && let Some(source) = copy_source(cx, du)
        {
            if opt == OptLevel::Zero && is_user_local {
                LocalClassification::Real
            } else {
                copy_sources.insert(local, source);
                LocalClassification::CopyOf
            }
        } else if !(opt == OptLevel::Zero && is_user_local)
            && is_call_result_aggregate_operand(local, du, body, def_use)
        {
            stack_carry_candidates.insert(local, stack_carry::StackCarryKind::AggregateOperand);
            if rematerializable(cx, du) {
                LocalClassification::Virtual
            } else {
                LocalClassification::Real
            }
        } else if rematerializable(cx, du) {
            if opt == OptLevel::Zero && is_user_local {
                LocalClassification::Real
            } else {
                LocalClassification::Virtual
            }
        } else if is_stack_covered_phi(local, du, body, predecessors) {
            stack_carry_candidates.insert(local, stack_carry::StackCarryKind::PhiLike);
            LocalClassification::Real
        } else if is_return_phi(local, body, def_use, redirect_targets) {
            stack_carry_candidates.insert(local, stack_carry::StackCarryKind::ReturnPhi);
            LocalClassification::Real
        } else if is_call_result_immediate(local, du, body) {
            stack_carry_candidates.insert(local, stack_carry::StackCarryKind::CallResultImmediate);
            LocalClassification::Real
        } else {
            LocalClassification::Real
        };

        classifications.insert(local, classification);
    }

    stack_carry::refine_stack_carry_classifications(
        body,
        def_use,
        &stack_carry_candidates,
        &mut classifications,
        predecessors,
    );

    (classifications, copy_sources)
}

fn is_stack_covered_phi(
    local: Local,
    du: &LocalDefUse,
    body: &MirFunctionBody,
    predecessors: &HashMap<BlockId, Vec<BlockId>>,
) -> bool {
    if du.uses.len() != 1 || du.all_defs.is_empty() {
        return false;
    }

    let use_block = du.uses[0].block;

    if predecessors
        .get(&use_block)
        .is_none_or(|preds| preds.len() < 2)
    {
        return false;
    }

    let mut visited = HashSet::new();
    let mut covered_defs = HashSet::new();
    if !predecessors_cover_block(
        local,
        use_block,
        body,
        predecessors,
        &mut visited,
        &mut covered_defs,
    ) {
        return false;
    }

    du.all_defs.iter().all(|def| covered_defs.contains(def))
}

fn predecessors_cover_block(
    local: Local,
    block: BlockId,
    body: &MirFunctionBody,
    predecessors: &HashMap<BlockId, Vec<BlockId>>,
    visited: &mut HashSet<BlockId>,
    covered_defs: &mut HashSet<(BlockId, StatementRef)>,
) -> bool {
    if !visited.insert(block) {
        return false;
    }

    if block == body.entry || body.is_handler(block) {
        return false;
    }

    let Some(preds) = predecessors.get(&block).filter(|preds| !preds.is_empty()) else {
        return false;
    };

    for &pred_id in preds {
        let pred = body.block(pred_id);

        if call_result_carried_into(pred.terminator.as_ref(), block) == Some(local) {
            covered_defs.insert((pred_id, StatementRef::Terminator));
            continue;
        }

        let goes_to_block = matches!(
            &pred.terminator,
            Some(Terminator::Goto { target }) if *target == block
        );
        if !goes_to_block {
            return false;
        }

        let Some(last) = pred.statements.last() else {
            if !predecessors_cover_block(local, pred_id, body, predecessors, visited, covered_defs)
            {
                return false;
            }
            continue;
        };

        let assigns_local = matches!(
            &last.kind,
            StatementKind::Assign { destination: Place::Local(l), .. } if *l == local
        );
        if !assigns_local {
            return false;
        }

        covered_defs.insert((pred_id, StatementRef::Statement(pred.statements.len() - 1)));
    }

    true
}

fn call_result_carried_into(terminator: Option<&Terminator>, block: BlockId) -> Option<Local> {
    let (Terminator::Call {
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
    | Terminator::HeapCall {
        destination,
        target,
        unwind,
        ..
    }) = terminator?
    else {
        return None;
    };

    if *target != block || *unwind == Some(block) {
        return None;
    }

    match destination {
        Place::Local(local) => Some(*local),
        _ => None,
    }
}

fn is_stack_neutral_statement(kind: &StatementKind) -> bool {
    match kind {
        StatementKind::FreshCell { .. } => true,
        StatementKind::Intrinsic { .. } => true,
        StatementKind::Nop => true,

        StatementKind::Assign { .. } => false,
        StatementKind::Drop(_) => false,
        StatementKind::VirtualFieldStore { .. } => false,
        StatementKind::StoreGlobal { .. } => false,
    }
}

fn is_return_phi(
    local: Local,
    body: &MirFunctionBody,
    def_use: &HashMap<Local, LocalDefUse>,
    redirect_targets: &HashMap<BlockId, BlockId>,
) -> bool {
    if local.0 != 0 {
        return false;
    }

    let defs = &def_use[&local].all_defs;

    if defs.is_empty() {
        return false;
    }

    let leads_to_return_safely = |start: BlockId| -> bool {
        let mut current = start;
        let mut visited = HashSet::new();

        loop {
            if !visited.insert(current) {
                return false;
            }

            let block = body.block(current);

            if !block
                .statements
                .iter()
                .all(|s| is_stack_neutral_statement(&s.kind))
            {
                return false;
            }

            match &block.terminator {
                Some(Terminator::Return) => return true,
                Some(Terminator::Goto { target }) => {
                    current = redirect_targets.get(target).copied().unwrap_or(*target);
                }
                _ => return false,
            }
        }
    };

    for &(block_id, stmt_ref) in defs {
        let block = body.block(block_id);

        let stmt_idx = match stmt_ref {
            StatementRef::Terminator => {
                let continuation = match &block.terminator {
                    Some(
                        Terminator::Call { target, .. } | Terminator::CallValue { target, .. },
                    ) => Some(*target),
                    Some(Terminator::Await { target, .. }) => Some(*target),
                    _ => None,
                };
                let valid = continuation.is_some_and(leads_to_return_safely);
                if !valid {
                    return false;
                }
                continue;
            }
            StatementRef::Statement(idx) => idx,
        };

        let statements_after_def_are_neutral = block.statements[stmt_idx + 1..]
            .iter()
            .all(|s| is_stack_neutral_statement(&s.kind));
        if !statements_after_def_are_neutral {
            return false;
        }

        let valid_terminator = match &block.terminator {
            Some(Terminator::Return) => true,
            Some(Terminator::Goto { target }) => {
                let resolved = redirect_targets.get(target).copied().unwrap_or(*target);
                leads_to_return_safely(resolved)
            }
            _ => false,
        };

        if !valid_terminator {
            return false;
        }
    }

    true
}

fn successors_of(body: &MirFunctionBody, block: BlockId) -> Vec<BlockId> {
    body.block(block)
        .terminator
        .as_ref()
        .map_or_else(Vec::new, Terminator::successors)
}

fn reachable_avoiding(
    start: Vec<BlockId>,
    barrier: BlockId,
    next: impl Fn(BlockId) -> Vec<BlockId>,
) -> HashSet<BlockId> {
    let mut worklist = start;
    let mut visited = HashSet::new();
    while let Some(block) = worklist.pop() {
        if block == barrier || !visited.insert(block) {
            continue;
        }
        worklist.extend(next(block));
    }
    visited
}

fn is_call_result_immediate(local: Local, du: &LocalDefUse, body: &MirFunctionBody) -> bool {
    if du.uses.len() != 1 || du.all_defs.len() != 1 {
        return false;
    }

    let use_loc = &du.uses[0];
    if let StatementRef::Statement(stmt_idx) = use_loc.statement_ref
        && let Some(StatementKind::Assign {
            value:
                Rvalue::Aggregate {
                    kind: baml_compiler2_mir::AggregateKind::Class { .. },
                    fields,
                },
            ..
        }) = body
            .block(use_loc.block)
            .statements
            .get(stmt_idx)
            .map(|stmt| &stmt.kind)
        && fields.iter().any(is_class_field_copy_operand)
    {
        return false;
    }

    let Some(def) = &du.def else {
        return false;
    };

    if def.statement_ref != StatementRef::Terminator {
        return false;
    }

    let def_block = body.block(def.block);
    match &def_block.terminator {
        Some(
            Terminator::Call { destination, .. }
            | Terminator::CallValue { destination, .. }
            | Terminator::VirtualCall { destination, .. }
            | Terminator::HeapCall { destination, .. },
        ) => {
            matches!(destination, Place::Local(l) if *l == local)
        }
        Some(Terminator::Await { destination, .. }) => {
            matches!(destination, Place::Local(l) if *l == local)
        }
        _ => false,
    }
}

fn is_call_result_aggregate_operand(
    local: Local,
    du: &LocalDefUse,
    body: &MirFunctionBody,
    def_use: &HashMap<Local, LocalDefUse>,
) -> bool {
    if !is_call_like_result_local(local, du, body) {
        return false;
    }

    let [use_loc] = du.uses.as_slice() else {
        return false;
    };
    let Some(operands) = stack_prefix_operands(body, use_loc) else {
        return false;
    };

    let mut found_local = false;
    for operand in operands {
        let Some(operand_local) = operand_local(operand) else {
            return false;
        };

        if operand_local == local {
            found_local = true;
            break;
        }

        let Some(operand_du) = def_use.get(&operand_local) else {
            return false;
        };
        if !is_call_like_result_local(operand_local, operand_du, body) {
            return false;
        }
        let [operand_use] = operand_du.uses.as_slice() else {
            return false;
        };
        if operand_use.block != use_loc.block || operand_use.statement_ref != use_loc.statement_ref
        {
            return false;
        }
    }

    found_local
}

pub(crate) fn stack_prefix_operands<'a>(
    body: &'a MirFunctionBody,
    use_loc: &UseLocation,
) -> Option<Vec<&'a Operand>> {
    let block = body.block(use_loc.block);
    match use_loc.statement_ref {
        StatementRef::Statement(index) => match &block.statements.get(index)?.kind {
            StatementKind::Assign { value, .. } => aggregate_stack_prefix_operands(value),
            _ => None,
        },
        StatementRef::Terminator => match block.terminator.as_ref()? {
            Terminator::Call { args, .. }
            | Terminator::CallValue { args, .. }
            | Terminator::VirtualCall { args, .. }
            | Terminator::HeapCall { args, .. } => Some(args.iter().collect()),
            _ => None,
        },
    }
}

fn aggregate_stack_prefix_operands(rvalue: &Rvalue) -> Option<Vec<&Operand>> {
    match rvalue {
        Rvalue::BinaryOp { left, right, .. } => Some(vec![left, right]),
        Rvalue::Array(_, elements) | Rvalue::ConcatStrings(elements) => {
            Some(elements.iter().collect())
        }
        Rvalue::Map(_, _, entries) => Some(entries.iter().map(|(_key, value)| value).collect()),
        Rvalue::Aggregate {
            kind: baml_compiler2_mir::AggregateKind::Array,
            fields,
        } => Some(fields.iter().collect()),
        Rvalue::Aggregate {
            kind: baml_compiler2_mir::AggregateKind::Tuple { .. },
            fields,
        } => Some(fields.iter().collect()),
        Rvalue::Aggregate {
            kind: baml_compiler2_mir::AggregateKind::Class { .. },
            fields,
        } if !fields.iter().any(is_class_field_copy_operand) => Some(fields.iter().collect()),
        Rvalue::Aggregate { .. } => None,
        _ => None,
    }
}

fn is_class_field_copy_operand(operand: &Operand) -> bool {
    let place = match operand {
        Operand::Copy(place) | Operand::Move(place) => place,
        Operand::Constant(_) => return false,
    };
    matches!(place, Place::Field { .. })
}

fn operand_local(operand: &Operand) -> Option<Local> {
    match operand {
        Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)) => Some(*local),
        _ => None,
    }
}

fn is_call_like_result_local(local: Local, du: &LocalDefUse, body: &MirFunctionBody) -> bool {
    if du.uses.len() != 1 || du.all_defs.len() != 1 {
        return false;
    }

    let Some(def) = &du.def else {
        return false;
    };
    if def.statement_ref != StatementRef::Terminator {
        return def.block != du.uses[0].block
            && matches!(
                def.rvalue,
                Rvalue::Use(Operand::Constant(
                    Constant::Int(_)
                        | Constant::Bool(_)
                        | Constant::Float(_)
                        | Constant::String(_)
                        | Constant::Null
                )) | Rvalue::Widen(Operand::Constant(
                    Constant::Int(_)
                        | Constant::Bool(_)
                        | Constant::Float(_)
                        | Constant::String(_)
                        | Constant::Null
                ))
            );
    }

    let def_block = body.block(def.block);
    match &def_block.terminator {
        Some(
            Terminator::Call { destination, .. }
            | Terminator::CallValue { destination, .. }
            | Terminator::VirtualCall { destination, .. }
            | Terminator::HeapCall { destination, .. }
            | Terminator::Await { destination, .. },
        ) => {
            matches!(destination, Place::Local(l) if *l == local)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use baml_compiler2_mir::{
        BasicBlock, CellId, Constant, Landing, LocalDecl, MirFunctionBody, Operand, Place,
        RuntimeTy, Statement, Terminator,
    };

    use super::*;

    #[test]
    fn test_dominates_entry() {
        let mut idom = HashMap::new();
        idom.insert(BlockId(0), None);
        idom.insert(BlockId(1), Some(BlockId(0)));
        idom.insert(BlockId(2), Some(BlockId(1)));

        let mut rpo_idx = HashMap::new();
        rpo_idx.insert(BlockId(0), 0);
        rpo_idx.insert(BlockId(1), 1);
        rpo_idx.insert(BlockId(2), 2);

        let doms = Dominators { idom, rpo_idx };

        assert!(doms.dominates(BlockId(0), BlockId(0)));
        assert!(doms.dominates(BlockId(0), BlockId(1)));
        assert!(doms.dominates(BlockId(0), BlockId(2)));

        assert!(doms.dominates(BlockId(1), BlockId(2)));

        assert!(!doms.dominates(BlockId(2), BlockId(1)));
    }

    #[test]
    fn aggregate_operand_allows_non_carried_trailing_operands() {
        let target = Local(1);
        let body = MirFunctionBody {
            blocks: vec![
                BasicBlock {
                    id: BlockId(0),
                    statements: vec![],
                    terminator: Some(Terminator::Call {
                        callee: Operand::Constant(Constant::Null),
                        args: vec![],
                        ntypeargs: 0,
                        has_trace: false,
                        destination: Place::Local(target),
                        target: BlockId(1),
                        unwind: None,
                    }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(1),
                    statements: vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::Array(
                                baml_compiler2_mir::TyTemplate::from(
                                    baml_compiler2_mir::RealizedTy::unknown(),
                                ),
                                vec![
                                    Operand::copy_local(target),
                                    Operand::Constant(Constant::Int(1)),
                                ],
                            ),
                        },
                        span: None,
                    }],
                    terminator: Some(Terminator::Return),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![],
        };
        let du = LocalDefUse {
            def: Some(DefLocation {
                block: BlockId(0),
                statement_ref: StatementRef::Terminator,
                rvalue: Rvalue::Use(Operand::Constant(Constant::Null)),
            }),
            uses: vec![UseLocation {
                block: BlockId(1),
                statement_ref: StatementRef::Statement(0),
            }],
            all_defs: vec![(BlockId(0), StatementRef::Terminator)],
        };
        let def_use = HashMap::from([(target, du.clone())]);

        assert!(is_call_result_aggregate_operand(
            target, &du, &body, &def_use,
        ));
    }

    #[test]
    fn call_result_immediate_rejects_incremental_class_spread_init() {
        let result = Local(1);
        let spread_base = Local(2);
        let body = MirFunctionBody {
            blocks: vec![
                BasicBlock {
                    id: BlockId(0),
                    statements: vec![],
                    terminator: Some(Terminator::Call {
                        callee: Operand::Constant(Constant::Null),
                        args: vec![],
                        ntypeargs: 0,
                        has_trace: false,
                        destination: Place::Local(result),
                        target: BlockId(1),
                        unwind: None,
                    }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(1),
                    statements: vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::Aggregate {
                                kind: baml_compiler2_mir::AggregateKind::Class {
                                    class: baml_compiler2_mir::TypeDefId::new(0),
                                    finalizable: false,
                                    type_arg_templates: vec![],
                                },
                                fields: vec![
                                    Operand::copy_local(result),
                                    Operand::Copy(Place::Field {
                                        base: Box::new(Place::Local(spread_base)),
                                        field: 1,
                                    }),
                                ],
                            },
                        },
                        span: None,
                    }],
                    terminator: Some(Terminator::Return),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![],
        };
        let du = LocalDefUse {
            def: Some(DefLocation {
                block: BlockId(0),
                statement_ref: StatementRef::Terminator,
                rvalue: Rvalue::Use(Operand::Constant(Constant::Null)),
            }),
            uses: vec![UseLocation {
                block: BlockId(1),
                statement_ref: StatementRef::Statement(0),
            }],
            all_defs: vec![(BlockId(0), StatementRef::Terminator)],
        };

        assert!(!is_call_result_immediate(result, &du, &body));
    }

    fn int_local_decl(name: Option<&str>) -> LocalDecl {
        LocalDecl {
            name: name.map(baml_base::Name::new),
            ty: RuntimeTy::Int,
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        }
    }

    fn int_list_local_decl(name: Option<&str>) -> LocalDecl {
        LocalDecl {
            name: name.map(baml_base::Name::new),
            ty: RuntimeTy::list(RuntimeTy::int()),
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        }
    }

    fn bool_local_decl(name: Option<&str>) -> LocalDecl {
        LocalDecl {
            name: name.map(baml_base::Name::new),
            ty: RuntimeTy::Bool,
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        }
    }

    fn assign_bool(destination: Local, value: bool) -> Statement {
        Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(destination),
                value: Rvalue::Use(Operand::Constant(Constant::Bool(value))),
            },
            span: None,
        }
    }

    fn return_local_block(id: BlockId, destination: Local) -> BasicBlock {
        BasicBlock {
            id,
            statements: vec![Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::copy_local(destination)),
                },
                span: None,
            }],
            terminator: Some(Terminator::Return),
            span: None,
            terminator_span: None,
            unwind: None,
            handling: None,
            landing: None,
            shielded: false,
            inline: None,
        }
    }

    fn bool_body(blocks: Vec<BasicBlock>, name: Option<&str>) -> MirFunctionBody {
        MirFunctionBody {
            blocks,
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![bool_local_decl(None), bool_local_decl(name)],
        }
    }

    fn is_stack_covered(body: &MirFunctionBody, local: Local) -> bool {
        let def_use = collect_def_use(body);
        let predecessors = build_predecessors(body);

        is_stack_covered_phi(local, &def_use[&local], body, &predecessors)
    }

    fn analyzed_classification(body: &MirFunctionBody, local: Local) -> LocalClassification {
        AnalysisResult::analyze(body, 0, OptLevel::One).classifications[&local]
    }

    fn block(id: usize, statements: Vec<Statement>, terminator: Terminator) -> BasicBlock {
        BasicBlock {
            id: BlockId(id),
            statements,
            terminator: Some(terminator),
            span: None,
            terminator_span: None,
            unwind: None,
            handling: None,
            landing: None,
            shielded: false,
            inline: None,
        }
    }

    fn goto(target: usize) -> Terminator {
        Terminator::Goto {
            target: BlockId(target),
        }
    }

    fn branch(then_block: usize, else_block: usize) -> Terminator {
        Terminator::Branch {
            condition: Operand::Constant(Constant::Bool(true)),
            then_block: BlockId(then_block),
            else_block: BlockId(else_block),
        }
    }

    fn bind_type(slot: u32) -> Statement {
        Statement {
            kind: StatementKind::Intrinsic {
                op: IntrinsicOp::BindType { slot, param: slot },
                args: vec![Operand::Constant(Constant::Null)],
            },
            span: None,
        }
    }

    fn load_type_slot(destination: Local, slot: u32) -> Statement {
        Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(destination),
                value: Rvalue::LoadType {
                    template: baml_compiler2_mir::TyTemplate::TypeArgRef(slot),
                    scoped_ty: None,
                },
            },
            span: None,
        }
    }

    fn copy_into(destination: Local, source: Local) -> Statement {
        Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(destination),
                value: Rvalue::Use(Operand::copy_local(source)),
            },
            span: None,
        }
    }

    fn copy_cell_into(destination: Local, cell: Local) -> Statement {
        Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(destination),
                value: Rvalue::Use(Operand::Copy(Place::Deref(CellId::Local(cell)))),
            },
            span: None,
        }
    }

    fn sibling_rebinding_body(rebinds_between: bool) -> MirFunctionBody {
        let between = if rebinds_between {
            vec![bind_type(0)]
        } else {
            vec![]
        };
        MirFunctionBody {
            blocks: vec![
                block(0, vec![bind_type(0), load_type_slot(Local(1), 0)], goto(1)),
                block(1, between, goto(2)),
                block(2, vec![copy_into(Local(0), Local(1))], Terminator::Return),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![int_local_decl(None), int_local_decl(None)],
        }
    }

    #[test]
    fn a_sibling_rebinding_of_a_read_slot_keeps_the_descriptor_materialized() {
        let body = sibling_rebinding_body(true);
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Real
        );
    }

    #[test]
    fn a_slot_bound_once_lets_its_descriptor_sink_across_blocks() {
        let body = sibling_rebinding_body(false);
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Virtual
        );
    }

    #[test]
    fn a_rebinding_reached_only_through_the_definition_does_not_block_sinking() {
        let body = MirFunctionBody {
            blocks: vec![
                block(0, vec![], goto(1)),
                block(1, vec![], branch(2, 4)),
                block(2, vec![bind_type(0), load_type_slot(Local(1), 0)], goto(3)),
                block(3, vec![copy_into(Local(2), Local(1))], goto(1)),
                block(4, vec![], Terminator::Return),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                int_local_decl(None),
                int_local_decl(None),
            ],
        };
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Virtual
        );
    }

    #[test]
    fn a_rebinding_after_the_use_inside_a_cycle_keeps_the_descriptor_materialized() {
        let body = MirFunctionBody {
            blocks: vec![
                block(0, vec![bind_type(0), load_type_slot(Local(1), 0)], goto(1)),
                block(1, vec![], branch(2, 3)),
                block(
                    2,
                    vec![copy_into(Local(2), Local(1)), bind_type(0)],
                    goto(1),
                ),
                block(3, vec![], Terminator::Return),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                int_local_decl(None),
                int_local_decl(None),
            ],
        };
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Real
        );
    }

    #[test]
    fn a_rebinding_in_a_trap_handler_keeps_the_descriptor_materialized() {
        let mut body = MirFunctionBody {
            blocks: vec![
                block(0, vec![bind_type(0), load_type_slot(Local(1), 0)], goto(1)),
                block(1, vec![], goto(2)),
                block(2, vec![copy_into(Local(0), Local(1))], Terminator::Return),
                block(3, vec![bind_type(0)], goto(2)),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                int_local_decl(None),
                int_local_decl(None),
            ],
        };
        unwinds_to(&mut body, 1, 3, Local(2));
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Real
        );
    }

    fn captured_int_local_decl(name: Option<&str>) -> LocalDecl {
        LocalDecl {
            is_captured: true,
            maybe_omitted: false,
            ..int_local_decl(name)
        }
    }

    fn call_into_dest(destination: Local, target: usize) -> Terminator {
        Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Null),
            args: vec![],
            ntypeargs: 0,
            destination: Place::Local(destination),
            target: BlockId(target),
            unwind: None,
        }
    }

    fn assign_int(destination: Place, value: i64) -> Statement {
        Statement {
            kind: StatementKind::Assign {
                destination,
                value: Rvalue::Use(Operand::Constant(Constant::Int(value))),
            },
            span: None,
        }
    }

    fn captured_read_across_blocks(between: Terminator) -> MirFunctionBody {
        MirFunctionBody {
            blocks: vec![
                block(0, vec![copy_cell_into(Local(1), Local(2))], between),
                block(1, vec![copy_into(Local(0), Local(1))], Terminator::Return),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                int_local_decl(None),
                captured_int_local_decl(Some("x")),
                int_local_decl(None),
            ],
        }
    }

    #[test]
    fn a_captured_read_never_sinks_across_a_call() {
        let body = captured_read_across_blocks(call_into_dest(Local(3), 1));
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Real
        );
    }

    #[test]
    fn a_captured_read_sinks_across_a_bare_jump() {
        let body = captured_read_across_blocks(goto(1));
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Virtual
        );
    }

    #[test]
    fn a_plain_read_still_sinks_across_a_block_boundary() {
        let body = MirFunctionBody {
            blocks: vec![
                block(
                    0,
                    vec![
                        assign_int(Place::Local(Local(2)), 7),
                        copy_into(Local(1), Local(2)),
                    ],
                    goto(1),
                ),
                block(1, vec![copy_into(Local(0), Local(1))], Terminator::Return),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                int_local_decl(None),
                int_local_decl(None),
            ],
        };
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Virtual
        );
    }

    #[test]
    fn a_capture_slot_read_never_sinks_across_a_block_boundary() {
        let read_capture = Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::Use(Operand::Copy(Place::Deref(CellId::Capture(0)))),
            },
            span: None,
        };
        let body = MirFunctionBody {
            blocks: vec![
                block(0, vec![read_capture], goto(1)),
                block(
                    1,
                    vec![
                        assign_int(Place::Deref(CellId::Capture(0)), 5),
                        copy_into(Local(0), Local(1)),
                    ],
                    Terminator::Return,
                ),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![int_local_decl(None), int_local_decl(None)],
        };
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Real
        );
    }

    #[test]
    fn a_captured_parameter_is_never_a_copy_source() {
        let body = MirFunctionBody {
            blocks: vec![
                block(
                    0,
                    vec![copy_cell_into(Local(2), Local(1))],
                    call_into_dest(Local(3), 1),
                ),
                block(1, vec![copy_into(Local(0), Local(2))], Terminator::Return),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                captured_int_local_decl(Some("x")),
                int_local_decl(None),
                int_local_decl(None),
            ],
        };
        let classification =
            AnalysisResult::analyze(&body, 1, OptLevel::One).classifications[&Local(2)];
        assert_eq!(classification, LocalClassification::Real);
    }

    fn field_read_then_store(stored_field: usize) -> MirFunctionBody {
        let read_field = Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(2)),
                value: Rvalue::Use(Operand::Copy(Place::Field {
                    base: Box::new(Place::Local(Local(1))),
                    field: 0,
                })),
            },
            span: None,
        };
        let store = assign_int(
            Place::Field {
                base: Box::new(Place::Local(Local(1))),
                field: stored_field,
            },
            5,
        );
        MirFunctionBody {
            blocks: vec![block(
                0,
                vec![read_field, store, copy_into(Local(0), Local(2))],
                Terminator::Return,
            )],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                int_local_decl(Some("obj")),
                int_local_decl(None),
            ],
        }
    }

    #[test]
    fn a_field_read_does_not_sink_past_a_store_to_that_field() {
        let body = field_read_then_store(0);
        assert_eq!(
            analyzed_classification(&body, Local(2)),
            LocalClassification::Real
        );
    }

    #[test]
    fn a_field_read_sinks_past_a_store_to_another_field() {
        let body = field_read_then_store(1);
        assert_eq!(
            analyzed_classification(&body, Local(2)),
            LocalClassification::Virtual
        );
    }

    fn trapping_read_across_regions(use_protected: bool) -> MirFunctionBody {
        let divide = Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::BinaryOp {
                    op: baml_compiler2_mir::BinOp::Div,
                    kind: baml_compiler2_mir::OperandKind::Int,
                    left: Operand::copy_local(Local(2)),
                    right: Operand::copy_local(Local(3)),
                },
            },
            span: None,
        };
        let mut body = MirFunctionBody {
            blocks: vec![
                block(0, vec![], goto(1)),
                block(1, vec![divide], goto(2)),
                block(2, vec![copy_into(Local(0), Local(1))], Terminator::Return),
                block(3, vec![], Terminator::Return),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                int_local_decl(None),
                int_local_decl(None),
                int_local_decl(None),
                int_local_decl(None),
            ],
        };
        unwinds_to(&mut body, 1, 3, Local(4));
        if use_protected {
            body.blocks[2].unwind = Some(BlockId(3));
        }
        body
    }

    fn unwinds_to(
        body: &mut MirFunctionBody,
        protected: usize,
        handler: usize,
        error_local: Local,
    ) {
        let context_local = Local(body.locals.len());
        body.locals.push(LocalDecl {
            name: None,
            ty: RuntimeTy::Unknown,
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        });
        body.blocks[handler].landing = Some(Landing {
            error_local,
            context_local,
        });
        body.blocks[handler].handling = Some(BlockId(handler));
        body.blocks[protected].unwind = Some(BlockId(handler));
    }

    #[test]
    fn a_trapping_evaluation_does_not_leave_its_handler() {
        let body = trapping_read_across_regions(false);
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Real
        );
    }

    #[test]
    fn a_trapping_evaluation_sinks_within_its_handler() {
        let body = trapping_read_across_regions(true);
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::Virtual
        );
    }

    #[test]
    fn named_scalar_prefix_stays_in_a_slot_at_o0() {
        let mut entry = BasicBlock::new(BlockId(0));
        entry.statements.push(assign_bool(Local(1), true));
        entry.terminator = Some(Terminator::Goto { target: BlockId(1) });
        let mut result = return_local_block(BlockId(1), Local(1));
        result.statements[0].kind = StatementKind::Assign {
            destination: Place::Local(Local(0)),
            value: Rvalue::BinaryOp {
                op: baml_compiler2_mir::BinOp::Eq,
                kind: baml_compiler2_mir::OperandKind::Bool,
                left: Operand::copy_local(Local(1)),
                right: Operand::Constant(Constant::Bool(true)),
            },
        };
        let body = bool_body(vec![entry, result], Some("first"));
        assert_eq!(
            AnalysisResult::analyze(&body, 0, OptLevel::Zero).classifications[&Local(1)],
            LocalClassification::Real
        );
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::AggregateOperand
        );
    }

    fn call_into(target: BlockId, unwind: Option<BlockId>) -> Terminator {
        Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Null),
            args: vec![],
            ntypeargs: 0,
            destination: Place::Local(Local(1)),
            target,
            unwind,
        }
    }

    fn equals_interface() -> baml_compiler2_mir::TyTemplateInterface {
        baml_compiler2_mir::TyTemplateInterface {
            name: baml_compiler2_mir::TypeDefId::new(0),
            generics: Box::new([]),
            associated_types: Box::new([]),
        }
    }

    fn virtual_call_into(target: BlockId) -> Terminator {
        Terminator::VirtualCall {
            has_trace: false,
            layout: baml_type::CallLayout::default(),
            iface: equals_interface(),
            method: "eq".to_string(),
            args: vec![],
            ntypeargs: 0,
            self_arg: 0,
            destination: Place::Local(Local(1)),
            target,
            unwind: None,
        }
    }

    #[test]
    fn virtual_call_result_carries_only_on_single_entry_continuations() {
        let mut entry = BasicBlock::new(BlockId(0));
        entry.terminator = Some(virtual_call_into(BlockId(1)));
        let body = bool_body(
            vec![entry.clone(), return_local_block(BlockId(1), Local(1))],
            None,
        );
        assert_eq!(
            analyzed_classification(&body, Local(1)),
            LocalClassification::CallResultImmediate
        );

        let mut header = BasicBlock::new(BlockId(1));
        header.terminator = Some(Terminator::Branch {
            condition: Operand::copy_local(Local(1)),
            then_block: BlockId(2),
            else_block: BlockId(3),
        });
        let mut backedge = BasicBlock::new(BlockId(2));
        backedge.terminator = Some(Terminator::Goto { target: BlockId(1) });
        let mut exit = BasicBlock::new(BlockId(3));
        exit.statements.push(assign_bool(Local(0), false));
        exit.terminator = Some(Terminator::Return);
        let loop_body = bool_body(vec![entry, header, backedge, exit], None);
        assert_eq!(
            analyzed_classification(&loop_body, Local(1)),
            LocalClassification::Real
        );
    }

    #[test]
    fn call_result_with_a_prior_definition_is_not_carried() {
        for call in [call_into(BlockId(1), None), virtual_call_into(BlockId(1))] {
            let mut entry = BasicBlock::new(BlockId(0));
            entry.statements.push(assign_bool(Local(1), false));
            entry.terminator = Some(call);
            let body = bool_body(vec![entry, return_local_block(BlockId(1), Local(1))], None);
            assert_eq!(
                analyzed_classification(&body, Local(1)),
                LocalClassification::Real
            );
        }
    }

    #[test]
    fn entry_block_as_the_join_is_materialized() {
        let destination = Local(1);
        let body = bool_body(
            vec![
                BasicBlock {
                    id: BlockId(0),
                    statements: vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::Use(Operand::copy_local(destination)),
                        },
                        span: None,
                    }],
                    terminator: Some(Terminator::Branch {
                        condition: Operand::Constant(Constant::Bool(true)),
                        then_block: BlockId(1),
                        else_block: BlockId(2),
                    }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(1),
                    statements: vec![assign_bool(destination, true)],
                    terminator: Some(Terminator::Goto { target: BlockId(0) }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(2),
                    statements: vec![assign_bool(destination, false)],
                    terminator: Some(Terminator::Goto { target: BlockId(0) }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
            ],
            Some("x"),
        );

        assert!(!is_stack_covered(&body, Local(1)));
    }

    fn diamond_body(with_prior_definition: bool) -> MirFunctionBody {
        let destination = Local(1);
        let prior_definition = with_prior_definition.then(|| assign_bool(destination, false));

        bool_body(
            vec![
                BasicBlock {
                    id: BlockId(0),
                    statements: prior_definition.into_iter().collect(),
                    terminator: Some(Terminator::Branch {
                        condition: Operand::Constant(Constant::Bool(true)),
                        then_block: BlockId(1),
                        else_block: BlockId(2),
                    }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(1),
                    statements: vec![assign_bool(destination, true)],
                    terminator: Some(Terminator::Goto { target: BlockId(3) }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(2),
                    statements: vec![assign_bool(destination, false)],
                    terminator: Some(Terminator::Goto { target: BlockId(3) }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                return_local_block(BlockId(3), destination),
            ],
            Some("x"),
        )
    }

    #[test]
    fn assignment_in_every_predecessor_is_stack_carried() {
        assert!(is_stack_covered(&diamond_body(false), Local(1)));
    }

    #[test]
    fn diamond_with_a_definition_outside_the_predecessors_is_materialized() {
        assert!(!is_stack_covered(&diamond_body(true), Local(1)));
    }

    #[test]
    fn repeated_identity_allocation_is_not_virtualized() {
        let array = Local(1);
        let call_result = Local(2);
        let body = MirFunctionBody {
            blocks: vec![
                BasicBlock {
                    id: BlockId(0),
                    statements: vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(array),
                            value: Rvalue::Array(
                                baml_compiler2_mir::TyTemplate::from(
                                    baml_compiler2_mir::RealizedTy::int(),
                                ),
                                vec![],
                            ),
                        },
                        span: None,
                    }],
                    terminator: Some(Terminator::Goto { target: BlockId(1) }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(1),
                    statements: vec![],
                    terminator: Some(Terminator::Call {
                        callee: Operand::Constant(Constant::Null),
                        args: vec![Operand::copy_local(array)],
                        ntypeargs: 0,
                        has_trace: false,
                        destination: Place::Local(call_result),
                        target: BlockId(2),
                        unwind: None,
                    }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(2),
                    statements: vec![],
                    terminator: Some(Terminator::Goto { target: BlockId(1) }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                int_list_local_decl(Some("items")),
                int_local_decl(Some("result")),
            ],
        };

        let analysis = AnalysisResult::analyze(&body, 0, OptLevel::One);
        assert_eq!(
            analysis.classifications.get(&array),
            Some(&LocalClassification::Real)
        );
    }

    #[test]
    fn non_repeating_identity_allocation_stays_virtualized() {
        let array = Local(1);
        let body = MirFunctionBody {
            blocks: vec![
                BasicBlock {
                    id: BlockId(0),
                    statements: vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(array),
                            value: Rvalue::Array(
                                baml_compiler2_mir::TyTemplate::from(
                                    baml_compiler2_mir::RealizedTy::int(),
                                ),
                                vec![],
                            ),
                        },
                        span: None,
                    }],
                    terminator: Some(Terminator::Goto { target: BlockId(1) }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(1),
                    statements: vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::Use(Operand::copy_local(array)),
                        },
                        span: None,
                    }],
                    terminator: Some(Terminator::Return),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_list_local_decl(None),
                int_list_local_decl(Some("items")),
            ],
        };

        let analysis = AnalysisResult::analyze(&body, 0, OptLevel::One);
        assert_eq!(
            analysis.classifications.get(&array),
            Some(&LocalClassification::Virtual)
        );
    }

    fn length_read(between: Terminator) -> MirFunctionBody {
        let arr = Local(1);
        let len = Local(2);
        MirFunctionBody {
            blocks: vec![
                block(
                    0,
                    vec![
                        Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(arr),
                                value: Rvalue::Use(Operand::Constant(Constant::Null)),
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(len),
                                value: Rvalue::Len(Place::Local(arr)),
                            },
                            span: None,
                        },
                    ],
                    between,
                ),
                block(1, vec![copy_into(Local(0), len)], Terminator::Return),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                int_local_decl(None),
                int_list_local_decl(Some("arr")),
                int_local_decl(Some("n")),
                int_local_decl(None),
            ],
        }
    }

    #[test]
    fn an_unmutated_length_read_sinks() {
        let body = length_read(goto(1));
        assert_eq!(
            analyzed_classification(&body, Local(2)),
            LocalClassification::Virtual
        );
    }

    #[test]
    fn a_length_read_does_not_sink_across_a_call() {
        let body = length_read(call_into_dest(Local(3), 1));
        assert_eq!(
            analyzed_classification(&body, Local(2)),
            LocalClassification::Real
        );
    }
}
