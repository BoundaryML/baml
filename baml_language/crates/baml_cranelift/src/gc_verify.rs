//! Debug-only CLIF safepoint-liveness verifier for GC-rooting soundness.
//!
//! Runs right before `Context::compile()` under `#[cfg(debug_assertions)]` (zero
//! release/runtime cost). Verifies two invariants across the entire CFG of every
//! lowered Cranelift function:
//!
//! 1. **No `I128` `Value`, and no raw heap pointer (`I64`) derived from one, is
//!    live after any GC safepoint call.** A use after the call must load the
//!    `Value` from a stack slot the call's stack map names, because the
//!    collector updates slots and not registers.
//!    - Every `isplit` payload (`result[1]`) of an `I128` value is marked tainted
//!      unless explicitly listed in `known_scalar_values` (known `int`/`float`/`bool`
//!      scalar unboxes).
//!    - Taint propagates through pointer arithmetic (`iadd`, `iadd_imm`, `isub`,
//!      `isub_imm`, `select`, block parameters) and stops at `iconcat` (re-boxing
//!      into a GC-tracked `I128`) and boolean/tag reductions (`icmp`, `band`, etc.).
//!    - Being passed as an argument to a safepoint call with **no uses after that
//!      call** is permitted (the callee roots its own parameters immediately).
//!
//! 2. **No unrooted `ExplicitSlot` holding a tainted value is live across a
//!    subsequent safepoint call.**
//!    - Store-populated `ExplicitSlot`s (e.g. `value_array_slot` argument
//!      buffers) become live at their call/load consumer and are killed at offset-0
//!      stores; any safepoint between a store into the slot and the consuming call
//!      fails verification.
//!    - Call-populated `ExplicitSlot`s (e.g. an `Out` helper's / `out_type_args`
//!      buffers) are defined by their writing call and consumed by their subsequent
//!      load/call; any *intervening* safepoint between writer and reader fails
//!      verification.
//!    - A call the lowering lists in `call_output_slots` only writes that slot, so
//!      it defines the slot even when stores fill the rest of it afterwards (the
//!      `out_type_args` buffer of `baml_rt_virtual_resolve`).

use cranelift_codegen::{
    flowgraph::ControlFlowGraph,
    ir::{
        self, Block, ExternalName, Function, Inst, InstructionData, Opcode, StackSlot,
        StackSlotKind, Value, types,
    },
};
use rustc_hash::{FxHashMap, FxHashSet};

/// A GC-rooting violation detected in CLIF IR before Cranelift register allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GcSafepointViolation {
    pub func_name: String,
    pub block: Block,
    pub safepoint_inst: Inst,
    pub detail: String,
}

impl std::fmt::Display for GcSafepointViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "GC safepoint liveness violation in `{}` at {} ({}): {}",
            self.func_name, self.block, self.safepoint_inst, self.detail
        )
    }
}

/// Whether `inst` widens a constant to `I128`. Cranelift does this with zero for a
/// variable that has no value yet on some path. The payload half is zero, so it
/// points to no object and a collection cannot make it stale.
fn is_constant_i128(func: &Function, inst: Inst) -> bool {
    let InstructionData::Unary {
        opcode: Opcode::Uextend,
        arg,
    } = func.dfg.insts[inst]
    else {
        return false;
    };
    func.dfg
        .value_def(arg)
        .inst()
        .is_some_and(|def| func.dfg.insts[def].opcode() == Opcode::Iconst)
}

/// The blocks that can run, in layout order.
///
/// Cranelift's safepoint pass leaves the others as they are, for example the
/// landing block of a `defer` after code that cannot throw, so checking them
/// would reject correct code.
fn reachable_blocks(func: &Function) -> Vec<Block> {
    let cfg = ControlFlowGraph::with_function(func);
    let mut reachable: FxHashSet<Block> = FxHashSet::default();
    let mut stack: Vec<Block> = func.layout.entry_block().into_iter().collect();
    while let Some(bb) = stack.pop() {
        if reachable.insert(bb) {
            stack.extend(cfg.succ_iter(bb));
        }
    }
    func.layout
        .blocks()
        .filter(|bb| reachable.contains(bb))
        .collect()
}

/// Verifies that no GC value (`I128`), raw heap pointer derived from one (`I64`)
/// or unrooted `ExplicitSlot` holding one is live across any safepoint call in
/// `func`.
pub(crate) fn verify_gc_safepoints(
    func: &Function,
    func_name: &str,
    non_safepoint_funcs: &FxHashSet<u32>,
    known_scalar_values: &FxHashSet<Value>,
    call_output_slots: &FxHashSet<(Inst, StackSlot)>,
) -> Result<(), GcSafepointViolation> {
    // 1. Collect all blocks and track `ExplicitSlot` address aliases + byte offsets.
    let blocks = reachable_blocks(func);
    if blocks.is_empty() {
        return Ok(());
    }

    // Maps `ir::Value -> (ExplicitSlot, offset_from_slot_base)` for addresses
    // derived from `stack_addr` of an `ExplicitSlot`.
    let mut slot_alias: FxHashMap<Value, (StackSlot, i64)> = FxHashMap::default();
    let mut const_i64: FxHashMap<Value, i64> = FxHashMap::default();
    for &bb in &blocks {
        for inst in func.layout.block_insts(bb) {
            match func.dfg.insts[inst] {
                InstructionData::StackAddr {
                    stack_slot, offset, ..
                } => {
                    if func.sized_stack_slots[stack_slot].kind == StackSlotKind::ExplicitSlot {
                        let res = func.dfg.first_result(inst);
                        slot_alias.insert(res, (stack_slot, i64::from(i32::from(offset))));
                    }
                }
                InstructionData::UnaryImm {
                    opcode: Opcode::Iconst,
                    imm,
                } => {
                    let res = func.dfg.first_result(inst);
                    const_i64.insert(res, i64::from(imm));
                }
                _ => {}
            }
        }
    }

    // Propagate `slot_alias` through `iadd` (one-sided) / block params.
    let mut changed = true;
    while changed {
        changed = false;
        for &bb in &blocks {
            for inst in func.layout.block_insts(bb) {
                if let InstructionData::Binary {
                    opcode: Opcode::Iadd,
                    args: [lhs, rhs],
                } = func.dfg.insts[inst]
                {
                    let l = func.dfg.resolve_aliases(lhs);
                    let r = func.dfg.resolve_aliases(rhs);
                    let found = match (slot_alias.get(&l), slot_alias.get(&r)) {
                        (Some(&(slot, base)), None) => {
                            let off = if base >= 0
                                && let Some(&c) = const_i64.get(&r)
                            {
                                base.saturating_add(c)
                            } else {
                                -1
                            };
                            Some((slot, off))
                        }
                        (None, Some(&(slot, base))) => {
                            let off = if base >= 0
                                && let Some(&c) = const_i64.get(&l)
                            {
                                base.saturating_add(c)
                            } else {
                                -1
                            };
                            Some((slot, off))
                        }
                        _ => None,
                    };
                    if let Some(next) = found {
                        let res = func.dfg.first_result(inst);
                        if slot_alias.insert(res, next) != Some(next) {
                            changed = true;
                        }
                    }
                }
                // Propagate across branch/jump block arguments.
                for_each_branch_arg(func, inst, |dst_param, src_val| {
                    let s = func.dfg.resolve_aliases(src_val);
                    if let Some(&info) = slot_alias.get(&s)
                        && !slot_alias.contains_key(&dst_param)
                    {
                        slot_alias.insert(dst_param, info);
                        changed = true;
                    }
                });
            }
        }
    }

    // 2. Forward taint analysis for derived `I64` raw heap pointers and store-populated
    //    `ExplicitSlot`s.
    let mut tainted_vals: FxHashSet<Value> = FxHashSet::default();
    for &bb in &blocks {
        let is_gc_value = |v: &Value| func.dfg.value_type(*v) == types::I128;
        tainted_vals.extend(
            func.dfg
                .block_params(bb)
                .iter()
                .copied()
                .filter(is_gc_value),
        );
        for inst in func.layout.block_insts(bb) {
            if !is_constant_i128(func, inst) {
                tainted_vals.extend(
                    func.dfg
                        .inst_results(inst)
                        .iter()
                        .copied()
                        .filter(is_gc_value),
                );
            }
            if let InstructionData::Unary {
                opcode: Opcode::Isplit,
                arg,
            } = func.dfg.insts[inst]
            {
                let a = func.dfg.resolve_aliases(arg);
                if func.dfg.value_type(a) == types::I128 {
                    let results = func.dfg.inst_results(inst);
                    if results.len() == 2 {
                        let pay = results[1];
                        if !known_scalar_values.contains(&pay) {
                            tainted_vals.insert(pay);
                        }
                    }
                }
            }
        }
    }

    // Propagate SSA taint through pointer-preserving ops & block params.
    let mut changed = true;
    while changed {
        changed = false;
        for &bb in &blocks {
            for inst in func.layout.block_insts(bb) {
                match func.dfg.insts[inst] {
                    InstructionData::Binary {
                        opcode: Opcode::Iadd | Opcode::Isub,
                        args: [lhs, rhs],
                    } => {
                        let l = func.dfg.resolve_aliases(lhs);
                        let r = func.dfg.resolve_aliases(rhs);
                        if (tainted_vals.contains(&l) || tainted_vals.contains(&r))
                            && func.dfg.value_type(func.dfg.first_result(inst)) == types::I64
                            && tainted_vals.insert(func.dfg.first_result(inst))
                        {
                            changed = true;
                        }
                    }
                    InstructionData::Ternary {
                        opcode: Opcode::Select,
                        args: [_cond, then_v, else_v],
                    } => {
                        let t = func.dfg.resolve_aliases(then_v);
                        let e = func.dfg.resolve_aliases(else_v);
                        if (tainted_vals.contains(&t) || tainted_vals.contains(&e))
                            && func.dfg.value_type(func.dfg.first_result(inst)) == types::I64
                            && tainted_vals.insert(func.dfg.first_result(inst))
                        {
                            changed = true;
                        }
                    }
                    _ => {}
                }
                for_each_branch_arg(func, inst, |dst_param, src_val| {
                    let s = func.dfg.resolve_aliases(src_val);
                    if tainted_vals.contains(&s) && tainted_vals.insert(dst_param) {
                        changed = true;
                    }
                });
            }
        }
    }

    // Identify `ExplicitSlot`s that receive a tainted `I64` or `I128` via `Store` / `AtomicStore`.
    let mut store_tainted_slots: FxHashSet<StackSlot> = FxHashSet::default();
    for &bb in &blocks {
        for inst in func.layout.block_insts(bb) {
            if let Some((slot, _off, stored_val)) =
                store_into_explicit_slot(func, inst, &slot_alias)
            {
                let v = func.dfg.resolve_aliases(stored_val);
                if func.dfg.value_type(v) == types::I128 || tainted_vals.contains(&v) {
                    store_tainted_slots.insert(slot);
                }
            }
        }
    }

    // Identify `ExplicitSlot`s that are NEVER directly stored into, but are passed to a
    // call (out-param slot) AND later loaded or passed to another call (e.g., `out_slot` / `out_tas`).
    let mut call_out_slots: FxHashSet<StackSlot> = FxHashSet::default();
    {
        let mut slot_loaded_from: FxHashSet<StackSlot> = FxHashSet::default();
        let mut slot_call_count: FxHashMap<StackSlot, usize> = FxHashMap::default();
        for &bb in &blocks {
            for inst in func.layout.block_insts(bb) {
                if let Some((slot, load_ty)) = load_from_explicit_slot(func, inst, &slot_alias) {
                    if load_ty == types::I128 || load_ty == types::I64 {
                        slot_loaded_from.insert(slot);
                    }
                }
                if is_any_call(func, inst) {
                    let mut seen_in_call = FxHashSet::default();
                    for arg in call_value_args(func, inst) {
                        let a = func.dfg.resolve_aliases(arg);
                        if let Some(&(slot, _)) = slot_alias.get(&a) {
                            if seen_in_call.insert(slot) {
                                *slot_call_count.entry(slot).or_default() += 1;
                            }
                        }
                    }
                }
            }
        }
        for (slot, count) in slot_call_count {
            if !store_tainted_slots.contains(&slot)
                && (slot_loaded_from.contains(&slot) || count >= 2)
            {
                // Skip non-GC scalar out slots (e.g. `out_n_frame: *mut usize`, size 8).
                if func.sized_stack_slots[slot].size >= 16 {
                    call_out_slots.insert(slot);
                }
            }
        }
    }

    if tainted_vals.is_empty() && store_tainted_slots.is_empty() && call_out_slots.is_empty() {
        return Ok(());
    }

    // 3. Build CFG successor & predecessor maps for dataflow analysis.
    let mut succs: FxHashMap<Block, Vec<Block>> = FxHashMap::default();
    let mut preds: FxHashMap<Block, Vec<Block>> = FxHashMap::default();
    for &bb in &blocks {
        let mut s = Vec::new();
        if let Some(term) = func.layout.last_inst(bb) {
            for target in func.dfg.insts[term]
                .branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables)
            {
                let dst = target.block(&func.dfg.value_lists);
                s.push(dst);
                preds.entry(dst).or_default().push(bb);
            }
        }
        succs.insert(bb, s);
    }

    // 3b. Forward may-be-written analysis for `store_tainted_slots`: a store-populated
    //     `ExplicitSlot` can only hold a stale GC pointer at safepoint `C` if it was
    //     actually stored into on some path BEFORE `C` (prevents false positives when
    //     an unwritten buffer address is passed alongside `count = 0`).
    let mut written_in_slots: FxHashMap<Block, FxHashSet<StackSlot>> = FxHashMap::default();
    let mut written_out_slots: FxHashMap<Block, FxHashSet<StackSlot>> = FxHashMap::default();
    if !store_tainted_slots.is_empty() {
        let mut changed = true;
        while changed {
            changed = false;
            for &bb in &blocks {
                let mut cur = FxHashSet::default();
                if let Some(bb_preds) = preds.get(&bb) {
                    for &pred in bb_preds {
                        if let Some(po) = written_out_slots.get(&pred) {
                            cur.extend(po.iter().copied());
                        }
                    }
                }
                written_in_slots.insert(bb, cur.clone());
                for inst in func.layout.block_insts(bb) {
                    mark_written(
                        func,
                        inst,
                        &slot_alias,
                        &store_tainted_slots,
                        call_output_slots,
                        &mut cur,
                    );
                }
                if written_out_slots.get(&bb) != Some(&cur) {
                    written_out_slots.insert(bb, cur);
                    changed = true;
                }
            }
        }
    }

    // 4. Backward liveness fixed point for tainted SSA values AND tracked `ExplicitSlot`s.
    let mut live_in_vals: FxHashMap<Block, FxHashSet<Value>> = FxHashMap::default();
    let mut live_out_vals: FxHashMap<Block, FxHashSet<Value>> = FxHashMap::default();
    let mut live_in_slots: FxHashMap<Block, FxHashSet<StackSlot>> = FxHashMap::default();
    let mut live_out_slots: FxHashMap<Block, FxHashSet<StackSlot>> = FxHashMap::default();

    let mut changed = true;
    while changed {
        changed = false;
        for &bb in blocks.iter().rev() {
            let mut out_v = FxHashSet::default();
            let mut out_s = FxHashSet::default();
            if let Some(bb_succs) = succs.get(&bb) {
                for &succ in bb_succs {
                    if let Some(iv) = live_in_vals.get(&succ) {
                        out_v.extend(iv.iter().copied());
                    }
                    if let Some(is) = live_in_slots.get(&succ) {
                        out_s.extend(is.iter().copied());
                    }
                }
            }
            live_out_vals.insert(bb, out_v.clone());
            live_out_slots.insert(bb, out_s.clone());

            let (mut cur_v, mut cur_s) = (out_v, out_s);
            let insts: Vec<Inst> = func.layout.block_insts(bb).collect();
            for &inst in insts.iter().rev() {
                step_backward(
                    func,
                    inst,
                    &slot_alias,
                    &tainted_vals,
                    &store_tainted_slots,
                    &call_out_slots,
                    call_output_slots,
                    &mut cur_v,
                    &mut cur_s,
                );
            }
            for &param in func.dfg.block_params(bb) {
                cur_v.remove(&param);
            }

            if live_in_vals.get(&bb) != Some(&cur_v) {
                live_in_vals.insert(bb, cur_v);
                changed = true;
            }
            if live_in_slots.get(&bb) != Some(&cur_s) {
                live_in_slots.insert(bb, cur_s);
                changed = true;
            }
        }
    }

    // 5. Final check per block: compute per-inst `written_before` forward and
    //    walk backward to check every safepoint call's `live_after` set.
    for &bb in &blocks {
        let insts: Vec<Inst> = func.layout.block_insts(bb).collect();
        let mut written_before_inst: Vec<FxHashSet<StackSlot>> = Vec::with_capacity(insts.len());
        {
            let mut cur_w = written_in_slots.remove(&bb).unwrap_or_default();
            for &inst in &insts {
                written_before_inst.push(cur_w.clone());
                mark_written(
                    func,
                    inst,
                    &slot_alias,
                    &store_tainted_slots,
                    call_output_slots,
                    &mut cur_w,
                );
            }
        }

        let mut cur_v = live_out_vals.remove(&bb).unwrap_or_default();
        let mut cur_s = live_out_slots.remove(&bb).unwrap_or_default();
        for (idx, &inst) in insts.iter().enumerate().rev() {
            if is_safepoint_call(func, inst, non_safepoint_funcs) {
                // Any tainted SSA value live strictly AFTER this safepoint is a GC bug!
                if let Some(&bad_val) = cur_v.iter().min_by_key(|v| v.as_u32()) {
                    return Err(GcSafepointViolation {
                        func_name: func_name.to_owned(),
                        block: bb,
                        safepoint_inst: inst,
                        detail: format!(
                            "tainted GC value or raw payload/pointer `{bad_val}` is live across safepoint `{}`",
                            func.dfg.display_inst(inst)
                        ),
                    });
                }

                // Any store-tainted `ExplicitSlot` written BEFORE and live strictly AFTER this
                // safepoint (without a Cranelift GC stack-map entry) is a GC bug!
                // Any call-out `ExplicitSlot` live strictly AFTER a safepoint other than its
                // own writing call is also a GC bug!
                let call_slots = explicit_slots_in_call_args(func, inst, &slot_alias);
                let rooted_slots = func.dfg.user_stack_map_entries(inst).unwrap_or(&[]);
                for &slot in &cur_s {
                    let is_own_out_slot = (call_out_slots.contains(&slot)
                        && call_slots.contains(&slot))
                        || call_output_slots.contains(&(inst, slot));
                    let is_gc_rooted = rooted_slots.iter().any(|e| e.slot == slot);
                    let is_unwritten_store_slot = store_tainted_slots.contains(&slot)
                        && !written_before_inst[idx].contains(&slot);
                    if !is_own_out_slot && !is_gc_rooted && !is_unwritten_store_slot {
                        return Err(GcSafepointViolation {
                            func_name: func_name.to_owned(),
                            block: bb,
                            safepoint_inst: inst,
                            detail: format!(
                                "unrooted ExplicitSlot `{slot}` holding GC value(s) is live across safepoint `{}`",
                                func.dfg.display_inst(inst)
                            ),
                        });
                    }
                }
            }

            step_backward(
                func,
                inst,
                &slot_alias,
                &tainted_vals,
                &store_tainted_slots,
                &call_out_slots,
                call_output_slots,
                &mut cur_v,
                &mut cur_s,
            );
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn step_backward(
    func: &Function,
    inst: Inst,
    slot_alias: &FxHashMap<Value, (StackSlot, i64)>,
    tainted_vals: &FxHashSet<Value>,
    store_tainted_slots: &FxHashSet<StackSlot>,
    call_out_slots: &FxHashSet<StackSlot>,
    call_output_slots: &FxHashSet<(Inst, StackSlot)>,
    cur_v: &mut FxHashSet<Value>,
    cur_s: &mut FxHashSet<StackSlot>,
) {
    // 1. Kill defined SSA results.
    for &res in func.dfg.inst_results(inst) {
        cur_v.remove(&res);
    }

    // 2. Kill / use tracked `ExplicitSlot`s.
    if let Some((slot, off, _val)) = store_into_explicit_slot(func, inst, slot_alias) {
        if store_tainted_slots.contains(&slot) && off == 0 {
            // Offset-0 store starts a fresh spill sequence into `slot`, killing any
            // dead contents from an earlier loop iteration.
            cur_s.remove(&slot);
        }
    }
    if let Some((slot, _ty)) = load_from_explicit_slot(func, inst, slot_alias) {
        if store_tainted_slots.contains(&slot) || call_out_slots.contains(&slot) {
            cur_s.insert(slot);
        }
    }
    if is_any_call(func, inst) {
        for slot in explicit_slots_in_call_args(func, inst, slot_alias) {
            if call_output_slots.contains(&(inst, slot)) {
                // The call writes `slot` and reads nothing it held before.
                cur_s.remove(&slot);
            } else if store_tainted_slots.contains(&slot) {
                // Store-populated buffer is consumed (read) by this call.
                cur_s.insert(slot);
            } else if call_out_slots.contains(&slot) {
                if cur_s.contains(&slot) {
                    // This call is the writer defining `slot` for downstream readers: kill `slot`!
                    cur_s.remove(&slot);
                } else {
                    // This call is a consumer (e.g. `call_indirect` reading `out_tas` written by an earlier call).
                    cur_s.insert(slot);
                }
            }
        }
    }

    // 3. Gen used tainted SSA values (regular args + branch args).
    for &arg in func.dfg.inst_args(inst) {
        let a = func.dfg.resolve_aliases(arg);
        if tainted_vals.contains(&a) {
            cur_v.insert(a);
        }
    }
    for_each_branch_arg(func, inst, |_dst_param, src_val| {
        let s = func.dfg.resolve_aliases(src_val);
        if tainted_vals.contains(&s) {
            cur_v.insert(s);
        }
    });
}

/// Adds the store-populated `ExplicitSlot` that `inst` writes, by a store or as a
/// call's output, to `written`.
fn mark_written(
    func: &Function,
    inst: Inst,
    slot_alias: &FxHashMap<Value, (StackSlot, i64)>,
    store_tainted_slots: &FxHashSet<StackSlot>,
    call_output_slots: &FxHashSet<(Inst, StackSlot)>,
    written: &mut FxHashSet<StackSlot>,
) {
    if let Some((slot, _off, _val)) = store_into_explicit_slot(func, inst, slot_alias)
        && store_tainted_slots.contains(&slot)
    {
        written.insert(slot);
    }
    if is_any_call(func, inst) {
        written.extend(
            explicit_slots_in_call_args(func, inst, slot_alias)
                .into_iter()
                .filter(|slot| {
                    store_tainted_slots.contains(slot) && call_output_slots.contains(&(inst, *slot))
                }),
        );
    }
}

fn for_each_branch_arg(func: &Function, inst: Inst, mut f: impl FnMut(Value, Value)) {
    for target in
        func.dfg.insts[inst].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables)
    {
        let dst_bb = target.block(&func.dfg.value_lists);
        let dst_params = func.dfg.block_params(dst_bb);
        for (&dst_param, arg) in dst_params.iter().zip(target.args(&func.dfg.value_lists)) {
            if let ir::BlockArg::Value(v) = arg {
                f(dst_param, v);
            }
        }
    }
}

fn store_into_explicit_slot(
    func: &Function,
    inst: Inst,
    slot_alias: &FxHashMap<Value, (StackSlot, i64)>,
) -> Option<(StackSlot, i64, Value)> {
    match func.dfg.insts[inst] {
        InstructionData::Store {
            opcode: Opcode::Store,
            args: [val, addr],
            offset,
            ..
        } => {
            let a = func.dfg.resolve_aliases(addr);
            let &(slot, base_off) = slot_alias.get(&a)?;
            let total_off = if base_off < 0 {
                -1
            } else {
                base_off.saturating_add(i64::from(i32::from(offset)))
            };
            Some((slot, total_off, val))
        }
        InstructionData::StoreNoOffset {
            opcode: Opcode::AtomicStore,
            args: [val, addr],
            ..
        } => {
            let a = func.dfg.resolve_aliases(addr);
            let &(slot, base_off) = slot_alias.get(&a)?;
            Some((slot, base_off, val))
        }
        _ => None,
    }
}

fn load_from_explicit_slot(
    func: &Function,
    inst: Inst,
    slot_alias: &FxHashMap<Value, (StackSlot, i64)>,
) -> Option<(StackSlot, ir::Type)> {
    match func.dfg.insts[inst] {
        InstructionData::Load {
            opcode: Opcode::Load,
            arg,
            ..
        }
        | InstructionData::LoadNoOffset {
            opcode: Opcode::AtomicLoad,
            arg,
            ..
        } => {
            let a = func.dfg.resolve_aliases(arg);
            let &(slot, _) = slot_alias.get(&a)?;
            Some((slot, func.dfg.value_type(func.dfg.first_result(inst))))
        }
        _ => None,
    }
}

fn is_any_call(func: &Function, inst: Inst) -> bool {
    matches!(
        func.dfg.insts[inst],
        InstructionData::Call { .. } | InstructionData::CallIndirect { .. }
    )
}

fn call_value_args(func: &Function, inst: Inst) -> Vec<Value> {
    match func.dfg.insts[inst] {
        InstructionData::Call { args, .. } => args.as_slice(&func.dfg.value_lists).to_vec(),
        InstructionData::CallIndirect { args, .. } => {
            // `args[0]` is the callee function pointer; `args[1..]` are call arguments.
            let slice = args.as_slice(&func.dfg.value_lists);
            slice.get(1..).unwrap_or(&[]).to_vec()
        }
        _ => Vec::new(),
    }
}

fn explicit_slots_in_call_args(
    func: &Function,
    inst: Inst,
    slot_alias: &FxHashMap<Value, (StackSlot, i64)>,
) -> FxHashSet<StackSlot> {
    let mut out = FxHashSet::default();
    for arg in call_value_args(func, inst) {
        let a = func.dfg.resolve_aliases(arg);
        if let Some(&(slot, _)) = slot_alias.get(&a) {
            out.insert(slot);
        }
    }
    out
}

fn is_safepoint_call(func: &Function, inst: Inst, non_safepoint_funcs: &FxHashSet<u32>) -> bool {
    match func.dfg.insts[inst] {
        // Tail calls never return to this frame, so nothing is live after them.
        InstructionData::Call {
            opcode: Opcode::ReturnCall,
            ..
        }
        | InstructionData::CallIndirect {
            opcode: Opcode::ReturnCallIndirect,
            ..
        } => false,
        InstructionData::CallIndirect { .. } => true,
        InstructionData::Call { func_ref, .. } => {
            let ext = &func.dfg.ext_funcs[func_ref];
            match ext.name {
                ExternalName::User(uref) => {
                    let uname = &func.params.user_named_funcs()[uref];
                    !non_safepoint_funcs.contains(&uname.index)
                }
                _ => true,
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::{
        ir::{
            AbiParam, ExtFuncData, ExternalName, Function, InstBuilder, MemFlagsData, Signature,
            StackSlotData, StackSlotKind, UserExternalName, UserFuncName, types,
        },
        isa::{CallConv, TargetFrontendConfig},
    };
    use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
    use target_lexicon::PointerWidth;

    use super::*;

    const TEST_CFG: TargetFrontendConfig = TargetFrontendConfig {
        default_call_conv: CallConv::SystemV,
        pointer_width: PointerWidth::U64,
        page_size_align_log2: 12,
    };

    fn make_sig(params: &[ir::Type], rets: &[ir::Type]) -> Signature {
        let mut sig = Signature::new(CallConv::SystemV);
        sig.params.extend(params.iter().map(|&p| AbiParam::new(p)));
        sig.returns.extend(rets.iter().map(|&r| AbiParam::new(r)));
        sig
    }

    /// `u0:index(params) -> rets` whose body `body` emits, starting in the
    /// entry block that holds the parameters; every block is sealed afterwards.
    fn build(
        index: u32,
        params: &[ir::Type],
        rets: &[ir::Type],
        body: impl FnOnce(&mut FunctionBuilder<'_>, &[Value]),
    ) -> Function {
        let mut func =
            Function::with_name_signature(UserFuncName::user(0, index), make_sig(params, rets));
        let mut fb_ctx = FunctionBuilderContext::new();
        let mut builder = FunctionBuilder::new(&mut func, &mut fb_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        let params = builder.block_params(entry).to_vec();
        body(&mut builder, &params);
        builder.seal_all_blocks();
        builder.finalize(TEST_CFG);
        func
    }

    fn import_user_fn(builder: &mut FunctionBuilder<'_>, id: u32, sig: Signature) -> ir::FuncRef {
        let sig_ref = builder.import_signature(sig);
        let uref = builder
            .func
            .declare_imported_user_function(UserExternalName {
                namespace: 0,
                index: id,
            });
        builder.import_function(ExtFuncData {
            name: ExternalName::User(uref),
            signature: sig_ref,
            colocated: true,
            patchable: false,
        })
    }

    /// Calls user function `id` of signature `(params) -> ()`.
    fn call_user_fn(
        builder: &mut FunctionBuilder<'_>,
        id: u32,
        params: &[ir::Type],
        args: &[Value],
    ) -> Inst {
        let callee = import_user_fn(builder, id, make_sig(params, &[]));
        builder.ins().call(callee, args)
    }

    /// Calls the safepoint `id` with no arguments.
    fn safepoint(builder: &mut FunctionBuilder<'_>, id: u32) {
        call_user_fn(builder, id, &[], &[]);
    }

    /// A 16-byte-aligned `size`-byte explicit stack slot's address.
    fn explicit_slot(builder: &mut FunctionBuilder<'_>, size: u32) -> Value {
        let slot = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size,
            4,
        ));
        builder.ins().stack_addr(types::I64, slot, 0)
    }

    /// Verifies `func` with every call a safepoint and no known scalar.
    fn verify(func: &Function, name: &str) -> Result<(), GcSafepointViolation> {
        verify_gc_safepoints(
            func,
            name,
            &FxHashSet::default(),
            &FxHashSet::default(),
            &FxHashSet::default(),
        )
    }

    /// Asserts the verifier rejects `func` with a detail containing `detail`.
    fn assert_rejected(func: &Function, name: &str, detail: &str, why: &str) {
        let err = verify(func, name).expect_err(why);
        assert!(err.detail.contains(detail), "{err}");
    }

    const TAINTED: &str = "tainted GC value or raw payload/pointer";

    #[test]
    fn catches_stale_isplit_payload_across_safepoint() {
        let func = build(1, &[types::I128], &[types::I64], |b, params| {
            let (_hdr, raw_ptr) = b.ins().isplit(params[0]);
            safepoint(b, 10);
            // BUG: `raw_ptr` is used AFTER the safepoint call!
            b.ins().return_(&[raw_ptr]);
        });
        assert_rejected(
            &func,
            "bad_stale_ptr",
            TAINTED,
            "verifier MUST reject stale raw pointer live across safepoint",
        );
    }

    /// What the safepoint pass must never leave behind: a `Value` that stays in
    /// a register across a call which can move the object it points to.
    #[test]
    fn catches_gc_value_held_across_safepoint() {
        let func = build(9, &[types::I128], &[types::I64], |b, params| {
            // BUG: `params[0]` was never declared to need a stack map.
            safepoint(b, 10);
            let (_hdr, raw_ptr) = b.ins().isplit(params[0]);
            b.ins().return_(&[raw_ptr]);
        });
        assert_rejected(
            &func,
            "bad_gc_value",
            TAINTED,
            "verifier MUST reject a GC value live across a safepoint",
        );
    }

    /// A `defer` after code that cannot throw leaves a landing block nothing
    /// jumps to. The safepoint pass skips it, so it must not be rejected.
    #[test]
    fn accepts_unreachable_block_the_safepoint_pass_skipped() {
        let func = build(9, &[types::I128], &[types::I64], |b, _| {
            let unreachable = b.create_block();
            b.append_block_param(unreachable, types::I128);
            let zero = b.ins().iconst(types::I64, 0);
            b.ins().return_(&[zero]);

            b.switch_to_block(unreachable);
            let gc_val = b.block_params(unreachable)[0];
            b.declare_value_needs_stack_map(gc_val);
            safepoint(b, 10);
            let (_hdr, raw_ptr) = b.ins().isplit(gc_val);
            b.ins().return_(&[raw_ptr]);
        });
        verify(&func, "unreachable_landing_block")
            .expect("a block that cannot run is not a violation");
    }

    #[test]
    fn catches_derived_pointer_arithmetic_across_safepoint() {
        let func = build(2, &[types::I128], &[types::I64], |b, params| {
            let (_hdr, raw_ptr) = b.ins().isplit(params[0]);
            let field_ptr = b.ins().iadd_imm_s(raw_ptr, 32);
            safepoint(b, 10);
            let loaded = b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), field_ptr, 0);
            b.ins().return_(&[loaded]);
        });
        assert_rejected(
            &func,
            "bad_field_ptr",
            TAINTED,
            "verifier MUST reject derived field pointer live across safepoint",
        );
    }

    #[test]
    fn catches_explicit_slot_spilled_before_safepoint() {
        let func = build(3, &[types::I128], &[], |b, params| {
            let addr = explicit_slot(b, 32);
            let (h, p) = b.ins().isplit(params[0]);
            b.ins().store(MemFlagsData::trusted(), h, addr, 0);
            b.ins().store(MemFlagsData::trusted(), p, addr, 8);

            // BUG: intervening safepoint while `slot` holds an unrooted GC pointer!
            safepoint(b, 10);

            call_user_fn(b, 11, &[types::I64], &[addr]);
            b.ins().return_(&[]);
        });
        assert_rejected(
            &func,
            "bad_slot",
            "ExplicitSlot",
            "verifier MUST reject unrooted ExplicitSlot live across safepoint",
        );
    }

    #[test]
    fn allows_immediate_call_arg_known_scalar_and_non_safepoint() {
        let mut known_scalars = FxHashSet::default();
        let func = build(
            4,
            &[types::I128, types::I128],
            &[types::I64],
            |b, params| {
                let (obj_val, int_val) = (params[0], params[1]);

                // Known scalar unbox is allowed across safepoints.
                let (_, scalar_i64) = b.ins().isplit(int_val);
                known_scalars.insert(scalar_i64);

                // Unpacking across a non-safepoint helper (id=20) is allowed.
                let (h1, p1) = b.ins().isplit(obj_val);
                call_user_fn(b, 20, &[types::I64, types::I64], &[h1, p1]);

                // Passing unpacked (h, p) directly to a safepoint call with NO later uses is allowed.
                call_user_fn(b, 10, &[types::I64, types::I64], &[h1, p1]);

                b.ins().return_(&[scalar_i64]);
            },
        );

        let non_safepoints: FxHashSet<u32> = [20].into_iter().collect();
        verify_gc_safepoints(
            &func,
            "ok_fn",
            &non_safepoints,
            &known_scalars,
            &FxHashSet::default(),
        )
        .expect("safe patterns must pass verification");
    }

    #[test]
    fn catches_stale_pointer_across_loop_backedge_safepoint() {
        let func = build(5, &[types::I128, types::I64], &[types::I64], |b, params| {
            let loop_bb = b.create_block();
            let exit_bb = b.create_block();
            b.append_block_param(loop_bb, types::I64);

            let (gc_val, count) = (params[0], params[1]);
            let (_hdr, raw_ptr) = b.ins().isplit(gc_val);
            b.ins().jump(loop_bb, &[count.into()]);

            b.switch_to_block(loop_bb);
            let i = b.block_params(loop_bb)[0];
            // BUG: `raw_ptr` is read on every iteration across a safepoint inside the loop!
            let loaded = b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), raw_ptr, 0);
            safepoint(b, 10);
            let next_i = b.ins().iadd_imm_s(i, -1);
            let done = b.ins().icmp_imm_s(ir::condcodes::IntCC::Equal, next_i, 0);
            b.ins().brif(done, exit_bb, &[], loop_bb, &[next_i.into()]);

            b.switch_to_block(exit_bb);
            b.ins().return_(&[loaded]);
        });
        assert_rejected(
            &func,
            "bad_loop_ptr",
            TAINTED,
            "verifier MUST reject stale raw pointer live across loop safepoint",
        );
    }

    #[test]
    fn catches_call_out_slot_across_intervening_safepoint() {
        let func = build(6, &[], &[types::I64], |b, _| {
            let out_addr = explicit_slot(b, 16);
            call_user_fn(b, 10, &[types::I64], &[out_addr]);

            // BUG: another safepoint runs BEFORE loading the GC `Value` out of `out_slot`!
            safepoint(b, 11);

            let pay = b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), out_addr, 8);
            b.ins().return_(&[pay]);
        });
        assert_rejected(
            &func,
            "bad_out_slot",
            "ExplicitSlot",
            "verifier MUST reject call-out ExplicitSlot live across intervening safepoint",
        );
    }

    #[test]
    fn catches_tainted_pointer_through_block_param_across_safepoint() {
        let func = build(
            7,
            &[types::I128, types::I128, types::I8],
            &[types::I64],
            |b, params| {
                let left_bb = b.create_block();
                let right_bb = b.create_block();
                let merge_bb = b.create_block();
                b.append_block_param(merge_bb, types::I64);

                let (a, bv, cond) = (params[0], params[1], params[2]);
                b.ins().brif(cond, left_bb, &[], right_bb, &[]);

                b.switch_to_block(left_bb);
                let (_, pa) = b.ins().isplit(a);
                b.ins().jump(merge_bb, &[pa.into()]);

                b.switch_to_block(right_bb);
                let (_, pb) = b.ins().isplit(bv);
                b.ins().jump(merge_bb, &[pb.into()]);

                b.switch_to_block(merge_bb);
                let merged_ptr = b.block_params(merge_bb)[0];
                safepoint(b, 10);
                // BUG: `merged_ptr` (tainted via block-param phi) used after safepoint!
                b.ins().return_(&[merged_ptr]);
            },
        );
        assert_rejected(
            &func,
            "bad_phi_ptr",
            TAINTED,
            "verifier MUST track taint across block parameters",
        );
    }

    #[test]
    fn allows_call_out_slot_loaded_immediately_before_next_safepoint() {
        let func = build(8, &[], &[types::I64], |b, _| {
            let out_addr = explicit_slot(b, 16);
            call_user_fn(b, 10, &[types::I64], &[out_addr]);

            // Immediately load into a GC-tracked I128 BEFORE the next safepoint!
            let h = b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), out_addr, 0);
            let p = b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), out_addr, 8);
            let gc_val = b.ins().iconcat(h, p);
            b.declare_value_needs_stack_map(gc_val);

            safepoint(b, 11);

            // Re-unpack fresh AFTER the safepoint — completely sound!
            let (_h2, p2) = b.ins().isplit(gc_val);
            b.ins().return_(&[p2]);
        });

        verify(&func, "ok_out_slot")
            .expect("loading out_slot into GC-tracked I128 before next safepoint must pass");
    }

    /// `baml_rt_virtual_resolve` in a loop: it writes the first type arguments
    /// into a buffer, stores at an offset known only at run time write the rest,
    /// and the call after reads them. What the buffer held from the previous
    /// iteration is never read, so a collection elsewhere in the loop cannot leave
    /// anything stale in it. A collection between the writes and the read can.
    #[test]
    fn call_that_only_writes_a_slot_defines_it() {
        let build = |collect_before_read: bool| {
            let mut func = Function::with_name_signature(
                UserFuncName::user(0, 11),
                make_sig(&[types::I128, types::I64], &[]),
            );
            let mut fb_ctx = FunctionBuilderContext::new();
            let resolve_call;
            let buf;
            {
                let mut builder = FunctionBuilder::new(&mut func, &mut fb_ctx);
                let entry = builder.create_block();
                let head = builder.create_block();
                let exit = builder.create_block();
                builder.append_block_params_for_function_params(entry);
                builder.switch_to_block(entry);
                let type_arg = builder.block_params(entry)[0];
                let n = builder.block_params(entry)[1];
                builder.declare_value_needs_stack_map(type_arg);
                buf = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    48,
                    4,
                ));
                builder.ins().jump(head, &[]);

                builder.switch_to_block(head);
                let alloc = import_user_fn(&mut builder, 10, make_sig(&[], &[]));
                let _ = builder.ins().call(alloc, &[]);
                let buf_addr = builder.ins().stack_addr(types::I64, buf, 0);
                let resolve = import_user_fn(&mut builder, 11, make_sig(&[types::I64], &[]));
                resolve_call = builder.ins().call(resolve, &[buf_addr]);
                let byte_off = builder.ins().imul_imm_s(n, 16);
                let rest = builder.ins().iadd(buf_addr, byte_off);
                builder
                    .ins()
                    .store(MemFlagsData::trusted(), type_arg, rest, 0);
                if collect_before_read {
                    let _ = builder.ins().call(alloc, &[]);
                }
                let read = import_user_fn(&mut builder, 12, make_sig(&[types::I64], &[]));
                let _ = builder.ins().call(read, &[buf_addr]);
                builder.ins().brif(n, head, &[], exit, &[]);

                builder.switch_to_block(exit);
                builder.ins().return_(&[]);
                builder.seal_all_blocks();
                builder.finalize(TEST_CFG);
            }
            (func, (resolve_call, buf))
        };
        let verify = |func: &Function, outputs: &[(Inst, StackSlot)]| {
            verify_gc_safepoints(
                func,
                "virtual_resolve_loop",
                &FxHashSet::default(),
                &FxHashSet::default(),
                &outputs.iter().copied().collect(),
            )
        };

        let (func, output) = build(false);
        verify(&func, &[output]).expect("the buffer is dead before the call that writes it");
        let err = verify(&func, &[]).expect_err("an unknown call may read the buffer");
        assert!(err.detail.contains("ExplicitSlot"), "{err}");

        let (func, output) = build(true);
        let err = verify(&func, &[output])
            .expect_err("verifier MUST reject a collection between the writes and the read");
        assert!(err.detail.contains("ExplicitSlot"), "{err}");
    }

    /// A loop whose only safepoint is in a cold block: the value is spilled and
    /// reloaded there, the two paths merge it, and the fast path does not touch
    /// the stack.
    #[test]
    fn value_live_across_a_cold_safepoint_stays_out_of_memory_on_the_fast_path() {
        let mut func = Function::with_name_signature(
            UserFuncName::user(0, 10),
            make_sig(&[types::I128, types::I64], &[types::I64]),
        );
        let mut fb_ctx = FunctionBuilderContext::new();
        let (fast, cold) = {
            let mut builder = FunctionBuilder::new(&mut func, &mut fb_ctx);
            let entry = builder.create_block();
            let head = builder.create_block();
            let cold = builder.create_block();
            let latch = builder.create_block();
            let exit = builder.create_block();
            builder.set_cold_block(cold);
            builder.append_block_params_for_function_params(entry);
            builder.append_block_param(head, types::I64);

            builder.switch_to_block(entry);
            let gc_val = builder.block_params(entry)[0];
            let count = builder.block_params(entry)[1];
            builder.declare_value_needs_stack_map(gc_val);
            builder.ins().jump(head, &[count.into()]);

            builder.switch_to_block(head);
            let i = builder.block_params(head)[0];
            let (_hdr, ptr) = builder.ins().isplit(gc_val);
            let must_stop = builder
                .ins()
                .load(types::I64, MemFlagsData::trusted(), ptr, 0);
            builder.ins().brif(must_stop, cold, &[], latch, &[]);

            builder.switch_to_block(cold);
            let safepoint = import_user_fn(&mut builder, 10, make_sig(&[], &[]));
            let _ = builder.ins().call(safepoint, &[]);
            builder.ins().jump(latch, &[]);

            builder.switch_to_block(latch);
            let next_i = builder.ins().iadd_imm_s(i, -1);
            builder
                .ins()
                .brif(next_i, head, &[next_i.into()], exit, &[]);

            builder.switch_to_block(exit);
            let (_hdr, ptr) = builder.ins().isplit(gc_val);
            builder.ins().return_(&[ptr]);
            builder.seal_all_blocks();
            builder.finalize(TEST_CFG);
            ([entry, head, latch, exit], cold)
        };

        verify(&func, "cold_safepoint").expect("the value is reloaded after the cold safepoint");
        let stack_addrs = |block| {
            func.layout
                .block_insts(block)
                .filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::StackAddr)
                .count()
        };
        for block in fast {
            assert_eq!(stack_addrs(block), 0, "{block} uses the stack:\n{func}");
        }
        assert_eq!(stack_addrs(cold), 2, "one spill and one reload:\n{func}");
        let call = func
            .layout
            .block_insts(cold)
            .find(|&inst| is_any_call(&func, inst))
            .unwrap();
        assert_eq!(
            func.dfg.user_stack_map_entries(call).map(<[_]>::len),
            Some(1)
        );
    }
}
