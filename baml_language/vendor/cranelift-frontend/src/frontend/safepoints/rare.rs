//! Spilling around rare safepoints only.
//!
//! [`SafepointSpiller::rewrite`] spills a value where it is defined and reloads
//! it at every use, even if the only safepoints it is live across are on paths
//! that almost never run. A loop whose fast path has no safepoint then goes
//! through memory on every iteration.
//!
//! This pass handles the values that are live across safepoints in cold blocks
//! and no others. Each stays in a register, and every such safepoint becomes
//!
//! ```text
//! store v, slot
//! call f()          ; stack map names slot
//! v2 = load slot    ; the collector may have moved the object
//! ```
//!
//! `v2` replaces `v` in everything the safepoint reaches. Where a path through
//! the safepoint meets one that avoids it, a new block parameter takes whichever
//! value arrives. The parameters go at the iterated dominance frontier of the
//! safepoints' blocks, where the value is live: ordinary SSA construction, with
//! each reload as a new definition of the same variable.

use super::*;
use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;

/// The current name of each value that a reload or a block parameter replaced.
/// A value that is missing still has its own name.
type Names = HashMap<ir::Value, ir::Value>;

#[derive(Default)]
pub(super) struct RareSafepoints {
    /// Slots that hold a value only from just before one safepoint to just
    /// after it, so every safepoint uses the same ones. Never shared with the
    /// slots of `StackSlots`, which hold a value for its whole life.
    slots: SlotSizeMap<SmallVec<[ir::StackSlot; 4]>>,
}

impl RareSafepoints {
    pub(super) fn clear(&mut self) {
        self.slots.clear();
    }
}

/// Where the values that reach `block` by more than one name are merged: each
/// value, with the parameter that stands for it from the top of the block.
type Merges = SecondaryMap<ir::Block, SmallVec<[(ir::Value, ir::Value); 2]>>;

impl SafepointSpiller {
    /// Rewrite every value whose safepoints are all in cold blocks, and remove
    /// it from the liveness results, so that [`Self::rewrite`] does not see it.
    pub(super) fn rewrite_rare(&mut self, func: &mut Function, pointer_type: ir::Type) {
        let rare = self.take_rare_values(func);
        if rare.is_empty() {
            return;
        }

        let cfg = ControlFlowGraph::with_function(func);
        let domtree = DominatorTree::with_function(func, &cfg);
        let merges = self.insert_merges(func, &cfg, &domtree, &rare);

        // Each block's names start as those at the end of its immediate
        // dominator: were there a reload on any path between the two, the block
        // would merge the value. Reverse post-order visits the dominator first.
        let mut names_at_end: SecondaryMap<ir::Block, Names> = SecondaryMap::new();
        for block_index in (0..self.liveness.post_order.len()).rev() {
            let block = self.liveness.post_order[block_index];
            let live_in = &self.liveness.live_ins[block_index];
            let mut names = Names::default();
            if let Some(idom) = domtree.idom(block) {
                names.extend(
                    names_at_end[idom]
                        .iter()
                        .filter(|(val, _)| live_in.contains(*val))
                        .map(|(val, name)| (*val, *name)),
                );
            }
            names.extend(merges[block].iter().copied());

            let mut next_inst = func.layout.first_inst(block);
            while let Some(inst) = next_inst {
                next_inst = func.layout.next_inst(inst);
                rename_uses(func, inst, &names);
                if let Some(vals) = rare.get(&inst) {
                    self.spill_around(func, inst, vals, &mut names, pointer_type);
                }
            }
            pass_merged_values(func, block, &merges, &names);
            names_at_end[block] = names;
        }

        // The verifier wants arguments from unreachable predecessors too.
        for block in func.layout.blocks().collect::<SmallVec<[_; 16]>>() {
            if !domtree.is_reachable(block) {
                pass_merged_values(func, block, &merges, &Names::default());
            }
        }

        #[cfg(debug_assertions)]
        self.rare_values_made
            .extend(merges.values().flatten().map(|&(_, param)| param));
    }

    /// The values to handle here, by the safepoints they are live across.
    fn take_rare_values(
        &mut self,
        func: &Function,
    ) -> HashMap<ir::Inst, SmallVec<[ir::Value; 4]>> {
        let mut rare = HashMap::default();

        // A merge in the entry block would change the function's signature.
        let entry = func.layout.entry_block().unwrap();
        let entry_index = self.liveness.block_to_index[entry] as usize;
        if !self.liveness.predecessors[entry_index].is_empty() {
            return rare;
        }

        let liveness = &mut self.liveness;
        let mut frequent = EntitySet::new();
        for (&inst, vals) in &liveness.safepoints {
            // Nothing can be reloaded after a safepoint that ends its block.
            let is_rare = func.layout.is_cold(func.layout.inst_block(inst).unwrap())
                && !func.dfg.insts[inst].opcode().is_terminator();
            if !is_rare {
                frequent.extend(vals.iter().copied());
            }
        }
        for (&inst, vals) in &mut liveness.safepoints {
            let here: SmallVec<[_; 4]> =
                vals.iter().copied().filter(|v| !frequent.contains(*v)).collect();
            if !here.is_empty() {
                vals.retain(|v| frequent.contains(*v));
                rare.insert(inst, here);
            }
        }
        liveness.live_across_any_safepoint = frequent;
        rare
    }

    /// Add the block parameters, without the arguments for them.
    fn insert_merges(
        &self,
        func: &mut Function,
        cfg: &ControlFlowGraph,
        domtree: &DominatorTree,
        rare: &HashMap<ir::Inst, SmallVec<[ir::Value; 4]>>,
    ) -> Merges {
        let mut frontiers: SecondaryMap<ir::Block, SmallVec<[ir::Block; 4]>> = SecondaryMap::new();
        for &block in &self.liveness.post_order {
            let Some(idom) = domtree.idom(block) else {
                continue;
            };
            for pred in cfg.pred_iter(block) {
                let mut runner = pred.block;
                while domtree.is_reachable(runner) && runner != idom {
                    if !frontiers[runner].contains(&block) {
                        frontiers[runner].push(block);
                    }
                    runner = domtree.idom(runner).unwrap();
                }
            }
        }

        let mut reloaded_in: HashMap<ir::Value, SmallVec<[ir::Block; 4]>> = HashMap::default();
        for (&inst, vals) in rare {
            let block = func.layout.inst_block(inst).unwrap();
            for &val in vals {
                reloaded_in.entry(val).or_default().push(block);
            }
        }

        let mut merged: Vec<(ir::Block, ir::Value)> = Vec::new();
        let mut seen = EntitySet::new();
        for (val, mut blocks) in reloaded_in {
            seen.clear();
            while let Some(block) = blocks.pop() {
                for &join in &frontiers[block] {
                    let live_in = &self.liveness.live_ins[self.liveness.block_to_index[join] as usize];
                    if live_in.contains(&val) && seen.insert(join) {
                        merged.push((join, val));
                        blocks.push(join);
                    }
                }
            }
        }

        // Out of hash map order, to keep the output deterministic.
        merged.sort_unstable();
        let mut merges = Merges::new();
        for (block, val) in merged {
            let ty = func.dfg.value_type(val);
            merges[block].push((val, func.dfg.append_block_param(block, ty)));
        }
        merges
    }

    fn spill_around(
        &mut self,
        func: &mut Function,
        safepoint: ir::Inst,
        vals: &[ir::Value],
        names: &mut Names,
        pointer_type: ir::Type,
    ) {
        let mut used = SlotSizeMap::<usize>::new();
        for &val in vals {
            let ty = func.dfg.value_type(val);
            let size = SlotSize::try_from(ty).unwrap();
            let slots = &mut self.rare.slots[size];
            if used[size] == slots.len() {
                slots.push(func.create_sized_stack_slot(ir::StackSlotData::new(
                    ir::StackSlotKind::ExplicitSlot,
                    ty.bytes(),
                    ty.bytes().ilog2().try_into().unwrap(),
                )));
            }
            let slot = slots[used[size]];
            used[size] += 1;

            let mut flags = ir::MemFlagsData::trusted();
            if let Some(make_alias_region) = &self.make_alias_region {
                let region = make_alias_region(&mut func.dfg.alias_regions, ty, slot, 0);
                flags.set_alias_region(region);
            }

            let name = names.get(&val).copied().unwrap_or(val);
            let mut pos = FuncCursor::new(func).at_inst(safepoint);
            let addr = pos.ins().stack_addr(pointer_type, slot, 0);
            pos.ins().store(flags, name, addr, 0);

            func.dfg.append_user_stack_map_entry(
                safepoint,
                ir::UserStackMapEntry {
                    ty,
                    slot,
                    offset: 0,
                },
            );

            let mut pos = FuncCursor::new(func).after_inst(safepoint);
            let addr = pos.ins().stack_addr(pointer_type, slot, 0);
            let reloaded = pos.ins().load(ty, flags, addr, 0);
            names.insert(val, reloaded);
            #[cfg(debug_assertions)]
            self.rare_values_made.push(reloaded);
        }
    }

    /// Check the result rather than trust the two rewrites: no value that needs
    /// a stack map, under any name, may be live across a safepoint.
    #[cfg(debug_assertions)]
    pub(super) fn assert_nothing_live_across_safepoints(
        &mut self,
        func: &mut Function,
        stack_map_values: &EntitySet<ir::Value>,
    ) {
        let mut all = stack_map_values.clone();
        all.extend(self.rare_values_made.drain(..));
        self.liveness.run(func, &all);
        for (inst, vals) in &self.liveness.safepoints {
            assert!(
                vals.is_empty(),
                "{vals:?} stay in registers across the safepoint {inst}: {}\n{}",
                func.dfg.display_inst(*inst),
                func.display()
            );
        }
    }
}

fn rename_uses(func: &mut Function, inst: ir::Inst, names: &Names) {
    if names.is_empty() {
        return;
    }
    let mut renamed_any = false;
    let vals: SmallVec<[_; 8]> = func
        .dfg
        .inst_values(inst)
        .map(|val| match names.get(&func.dfg.resolve_aliases(val)) {
            Some(name) => {
                renamed_any = true;
                *name
            }
            None => val,
        })
        .collect();
    if renamed_any {
        func.dfg.overwrite_inst_values(inst, vals.into_iter());
    }
}

/// Give each successor of `block` the arguments for its new parameters.
fn pass_merged_values(func: &mut Function, block: ir::Block, merges: &Merges, names: &Names) {
    let Some(inst) = func.layout.last_inst(block) else {
        return;
    };
    let dfg = &mut func.dfg;
    for target in
        dfg.insts[inst].branch_destination_mut(&mut dfg.jump_tables, &mut dfg.exception_tables)
    {
        for (val, _) in &merges[target.block(&dfg.value_lists)] {
            let name = names.get(val).copied().unwrap_or(*val);
            target.append_argument(name, &mut dfg.value_lists);
        }
    }
}
