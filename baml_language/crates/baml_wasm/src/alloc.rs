//! Liveness-based local allocator (register coalescing for wasm locals).
//!
//! Operates on a `PlannedFunction` after safepoint expansion and before
//! control-flow structuring. Parameter locals (`0..num_params`) keep their
//! fixed indices; non-parameter locals of the same [`ValType`] whose live ranges
//! do not interfere are greedily colored onto shared physical wasm local
//! indices, dramatically reducing local counts and `engine_frame_minimum`.

use wasm_encoder::{Instruction, ValType};

use crate::{
    ir::Inst,
    plan::{PBlock, PTerm, PlannedFunction},
    util::{BitSet, to_u32},
};

/// Compacts non-parameter locals of `pf` by coloring their liveness
/// interference graph.
pub(crate) fn compact_locals(pf: &mut PlannedFunction) {
    let total = pf.local_types.len();
    let num_params = pf.num_params as usize;
    if total <= num_params + 1 {
        return;
    }

    let n_blocks = pf.blocks.len();
    let mut use_b: Vec<BitSet> = (0..n_blocks).map(|_| BitSet::new(total)).collect();
    let mut def_b: Vec<BitSet> = (0..n_blocks).map(|_| BitSet::new(total)).collect();
    let mut touched = BitSet::new(total);

    for (bi, blk) in pf.blocks.iter().enumerate() {
        for inst in &blk.insts {
            match inst {
                Inst::Wasm(Instruction::LocalGet(l)) => {
                    let l = *l as usize;
                    touched.insert(l);
                    if !def_b[bi].contains(l) {
                        use_b[bi].insert(l);
                    }
                }
                Inst::Wasm(Instruction::LocalSet(l) | Instruction::LocalTee(l)) => {
                    let l = *l as usize;
                    touched.insert(l);
                    def_b[bi].insert(l);
                }
                _ => {}
            }
        }
        match blk.term {
            PTerm::Branch { cond, .. } => {
                let l = cond as usize;
                touched.insert(l);
                if !def_b[bi].contains(l) {
                    use_b[bi].insert(l);
                }
            }
            PTerm::Switch { index, .. } => {
                let l = index as usize;
                touched.insert(l);
                if !def_b[bi].contains(l) {
                    use_b[bi].insert(l);
                }
            }
            PTerm::Goto(_) | PTerm::Exit => {}
        }
    }

    // Standard backwards liveness fixpoint.
    let mut live_in: Vec<BitSet> = (0..n_blocks).map(|_| BitSet::new(total)).collect();
    let mut live_out: Vec<BitSet> = (0..n_blocks).map(|_| BitSet::new(total)).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for bi in (0..n_blocks).rev() {
            let mut out = BitSet::new(total);
            for succ in pf.blocks[bi].term.successors() {
                out.union_with(&live_in[succ]);
            }
            live_out[bi] = out;
            let mut next_in = use_b[bi].clone();
            next_in.union_diff(&live_out[bi], &def_b[bi]);
            if next_in != live_in[bi] {
                live_in[bi] = next_in;
                changed = true;
            }
        }
    }

    // Build interference graph among non-parameter locals.
    // A local `d` written at a point interferes with every local currently live
    // right after that write. Also any local live-in to entry (uninitialized
    // zero-value read) interferes with all other locals live-in to entry and
    // must keep zero-init safety (never share with a local written before it
    // if it relies on wasm's default 0). We conservatively mark locals live-in
    // to entry as interfering with every other non-param local so zero-init
    // reads are never polluted!
    let n_non_param = total - num_params;
    let mut adj: Vec<BitSet> = (0..n_non_param).map(|_| BitSet::new(n_non_param)).collect();

    let add_edge = |adj: &mut [BitSet], a: usize, b: usize| {
        if a >= num_params && b >= num_params && a != b {
            adj[a - num_params].insert(b - num_params);
            adj[b - num_params].insert(a - num_params);
        }
    };

    // Any non-parameter local live-in at function entry relies on wasm's
    // zero-initialization; mark it as interfering with all other non-param
    // locals so it always gets its own dedicated slot.
    for l in live_in[pf.entry].iter() {
        if l >= num_params {
            for other in num_params..total {
                add_edge(&mut adj, l, other);
            }
        }
    }

    for (bi, blk) in pf.blocks.iter().enumerate() {
        let mut live = live_out[bi].clone();
        match blk.term {
            PTerm::Branch { cond, .. } => {
                live.insert(cond as usize);
            }
            PTerm::Switch { index, .. } => {
                live.insert(index as usize);
            }
            PTerm::Goto(_) | PTerm::Exit => {}
        }
        // Pairwise interference for locals live at block exit.
        let exit_live: Vec<usize> = live.iter().filter(|&l| l >= num_params).collect();
        for (i, &a) in exit_live.iter().enumerate() {
            for &b in &exit_live[i + 1..] {
                add_edge(&mut adj, a, b);
            }
        }
        for inst in blk.insts.iter().rev() {
            match inst {
                Inst::Wasm(Instruction::LocalSet(l) | Instruction::LocalTee(l)) => {
                    let d = *l as usize;
                    if d >= num_params {
                        for other in live.iter() {
                            add_edge(&mut adj, d, other);
                        }
                    }
                    live.remove(d);
                }
                Inst::Wasm(Instruction::LocalGet(l)) => {
                    let u = *l as usize;
                    live.insert(u);
                }
                _ => {}
            }
        }
    }

    // Greedy coloring grouped by ValType.
    let mut new_types: Vec<ValType> = pf.local_types[..num_params].to_vec();
    let mut remap: Vec<u32> = (0..to_u32(total)).collect();
    // For each physical local index >= num_params, store the set of virtual
    // local indices (offset by num_params) assigned to it.
    let mut color_members: Vec<(ValType, Vec<usize>)> = Vec::new();

    for (v, slot) in remap.iter_mut().enumerate().take(total).skip(num_params) {
        if !touched.contains(v) {
            // Unused local: drop it (map to 0; never referenced).
            *slot = 0;
            continue;
        }
        let ty = pf.local_types[v];
        let v_idx = v - num_params;
        let mut assigned = None;
        for (ci, (cty, members)) in color_members.iter_mut().enumerate() {
            if *cty != ty {
                continue;
            }
            if !members.iter().any(|&m| adj[v_idx].contains(m)) {
                members.push(v_idx);
                assigned = Some(to_u32(num_params + ci));
                break;
            }
        }
        let phys = match assigned {
            Some(p) => p,
            None => {
                let phys = to_u32(new_types.len());
                new_types.push(ty);
                color_members.push((ty, vec![v_idx]));
                phys
            }
        };
        *slot = phys;
    }

    // Rewrite every local reference in `pf`.
    for blk in &mut pf.blocks {
        rewrite_block(blk, &remap);
    }
    pf.local_types = new_types;
}

fn rewrite_block(blk: &mut PBlock, remap: &[u32]) {
    for inst in &mut blk.insts {
        if let Inst::Wasm(
            Instruction::LocalGet(l) | Instruction::LocalSet(l) | Instruction::LocalTee(l),
        ) = inst
        {
            *l = remap[*l as usize];
        }
    }
    match &mut blk.term {
        PTerm::Branch { cond, .. } => *cond = remap[*cond as usize],
        PTerm::Switch { index, .. } => *index = remap[*index as usize],
        PTerm::Goto(_) | PTerm::Exit => {}
    }
}
