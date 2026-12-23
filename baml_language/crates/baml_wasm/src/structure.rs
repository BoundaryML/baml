//! Control-flow structuring: from a planned CFG to nested wasm `block`,
//! `loop`, `if`, and `br*` instructions.
//!
//! 1. Unreachable blocks are dropped.
//! 2. The graph is made reducible. Every strongly connected region with more
//!    than one entry gets a dispatch block that becomes its only header: each
//!    edge into an entry is redirected through a new block that stores the
//!    entry's number in a label local and jumps to the dispatch block, which
//!    `br_table`s on the label. The pass recurses into each region's body.
//!    This is the transformation of LLVM's
//!    `WebAssemblyFixIrreducibleControlFlow`.
//! 3. The reducible graph is translated with the dominator-tree algorithm of
//!    Ramsey, "Beyond Relooper: Recursive Translation of Unstructured Control
//!    Flow to Structured Control Flow" (ICFP 2022). Loop headers become
//!    `loop`s; each merge node (two or more forward in-edges) becomes the code
//!    after a `block` placed inside its immediate dominator, ordered by
//!    reverse postorder. No block is duplicated.
//! 4. A peephole pass removes `br 0` immediately before the `end` (or
//!    `else`) of a `block` or `if`, where falling through has the same effect.

use rustc_hash::FxHashMap;
use wasm_encoder::{BlockType, Instruction, ValType};

use crate::{
    error::EmitError,
    ir::Inst,
    plan::{PBlock, PTerm, PlannedFunction},
    util::to_u32,
};

/// Structures a planned function. Returns the function body (without the
/// final `end`) and adds any label local to `pf.local_types`.
pub(crate) fn structure(pf: &mut PlannedFunction) -> Result<Vec<Inst>, EmitError> {
    let internal = |m: &str| EmitError::Internal {
        function: pf.name.clone(),
        message: m.to_string(),
    };
    let (mut blocks, entry) = prune_unreachable(&pf.blocks, pf.entry);
    let mut label_local = None;
    fix_irreducible(&mut blocks, entry, &mut pf.local_types, &mut label_local);
    let g = Analysis::new(&blocks, entry);
    g.check_reducible(&blocks).map_err(|m| internal(&m))?;
    let mut em = Emitter {
        blocks: &blocks,
        g: &g,
        out: Vec::new(),
        ctx: Vec::new(),
        failed: None,
    };
    em.do_tree(entry);
    if let Some(m) = em.failed {
        return Err(internal(&m));
    }
    let mut out = peephole(em.out);
    if !ends_in_transfer(&out) {
        out.push(Inst::Wasm(Instruction::Unreachable));
    }
    Ok(out)
}

fn ends_in_transfer(out: &[Inst]) -> bool {
    matches!(
        out.last(),
        Some(
            Inst::Wasm(
                Instruction::Return
                    | Instruction::Unreachable
                    | Instruction::Br(_)
                    | Instruction::BrTable(..)
            ) | Inst::ReturnCall(_)
                | Inst::ReturnCallIndirect(_)
        )
    )
}

/// Keeps the blocks reachable from `entry`, renumbered in their original
/// order.
fn prune_unreachable(blocks: &[PBlock], entry: usize) -> (Vec<PBlock>, usize) {
    let mut seen = vec![false; blocks.len()];
    let mut stack = vec![entry];
    while let Some(b) = stack.pop() {
        if seen[b] {
            continue;
        }
        seen[b] = true;
        stack.extend(blocks[b].term.successors());
    }
    let mut map = vec![usize::MAX; blocks.len()];
    let mut out = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        if seen[i] {
            map[i] = out.len();
            out.push(b.clone());
        }
    }
    for b in &mut out {
        b.term.map_targets(|t| map[t]);
    }
    (out, map[entry])
}

fn distinct_successors(t: &PTerm) -> Vec<usize> {
    let mut v = t.successors();
    let mut seen = rustc_hash::FxHashSet::default();
    seen.reserve(v.len());
    v.retain(|s| seen.insert(*s));
    v
}

fn predecessors(blocks: &[PBlock]) -> Vec<Vec<usize>> {
    let mut preds = vec![Vec::new(); blocks.len()];
    for (i, b) in blocks.iter().enumerate() {
        for s in distinct_successors(&b.term) {
            preds[s].push(i);
        }
    }
    preds
}

/// Strongly connected components of the subgraph induced by `region`
/// (iterative Tarjan). Each component is sorted.
fn sccs(blocks: &[PBlock], region: &[bool]) -> Vec<Vec<usize>> {
    let n = blocks.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut next = 0;
    let mut out = Vec::new();
    let succ: Vec<Vec<usize>> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| {
            if region[i] {
                distinct_successors(&b.term)
                    .into_iter()
                    .filter(|&s| region[s])
                    .collect()
            } else {
                Vec::new()
            }
        })
        .collect();
    for root in 0..n {
        if !region[root] || index[root] != usize::MAX {
            continue;
        }
        // (node, next successor position)
        let mut call: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (v, ref mut pos)) = call.last_mut() {
            if *pos < succ[v].len() {
                let s = succ[v][*pos];
                *pos += 1;
                if index[s] == usize::MAX {
                    index[s] = next;
                    low[s] = next;
                    next += 1;
                    stack.push(s);
                    on_stack[s] = true;
                    call.push((s, 0));
                } else if on_stack[s] {
                    low[v] = low[v].min(index[s]);
                }
            } else {
                call.pop();
                if let Some(&(parent, _)) = call.last() {
                    low[parent] = low[parent].min(low[v]);
                }
                if low[v] == index[v] {
                    let mut comp = Vec::new();
                    loop {
                        let x = stack.pop().expect("tarjan stack");
                        on_stack[x] = false;
                        comp.push(x);
                        if x == v {
                            break;
                        }
                    }
                    comp.sort_unstable();
                    out.push(comp);
                }
            }
        }
    }
    out.sort();
    out
}

/// Makes the CFG reducible by adding dispatch blocks (see the module doc).
fn fix_irreducible(
    blocks: &mut Vec<PBlock>,
    entry: usize,
    local_types: &mut Vec<ValType>,
    label_local: &mut Option<u32>,
) {
    let mut region = vec![true; blocks.len()];
    // Work list of regions (as membership vectors) to process.
    let mut work = vec![std::mem::take(&mut region)];
    while let Some(mut region) = work.pop() {
        // Blocks added since the region was recorded are outside it.
        region.resize(blocks.len(), false);
        let preds = predecessors(blocks);
        for comp in sccs(blocks, &region) {
            let is_cycle =
                comp.len() > 1 || distinct_successors(&blocks[comp[0]].term).contains(&comp[0]);
            if !is_cycle {
                continue;
            }
            let n = blocks.len();
            let mut in_comp = vec![false; n];
            for &c in &comp {
                in_comp[c] = true;
            }
            let entries: Vec<usize> = comp
                .iter()
                .copied()
                .filter(|&c| c == entry || preds[c].iter().any(|&p| !in_comp[p]))
                .collect();
            let header = if entries.len() > 1 {
                let label = *label_local.get_or_insert_with(|| {
                    local_types.push(ValType::I32);
                    to_u32(local_types.len() - 1)
                });
                let dispatch = blocks.len();
                blocks.push(PBlock {
                    insts: vec![],
                    term: PTerm::Switch {
                        index: label,
                        targets: entries.clone(),
                        default: entries[0],
                    },
                });
                in_comp.push(true);
                for (k, &e) in entries.iter().enumerate() {
                    for &p in &preds[e] {
                        let setter = blocks.len();
                        blocks.push(PBlock {
                            insts: vec![
                                Inst::Wasm(Instruction::I32Const(
                                    i32::try_from(k).expect("entry count fits i32"),
                                )),
                                Inst::Wasm(Instruction::LocalSet(label)),
                            ],
                            term: PTerm::Goto(dispatch),
                        });
                        in_comp.push(in_comp[p]);
                        blocks[p].term.replace_target(e, setter);
                    }
                }
                dispatch
            } else {
                entries[0]
            };
            let mut body = in_comp;
            body.resize(blocks.len(), false);
            body[header] = false;
            work.push(body);
        }
    }
}

/// RPO numbering and dominators of a reducible-or-not CFG.
struct Analysis {
    rpo: Vec<usize>,
    /// Position of each block in `rpo`.
    rpo_num: Vec<usize>,
    idom: Vec<usize>,
    dom_children: Vec<Vec<usize>>,
    is_merge: Vec<bool>,
    is_loop_header: Vec<bool>,
}

impl Analysis {
    fn new(blocks: &[PBlock], entry: usize) -> Self {
        let n = blocks.len();
        let succ: Vec<Vec<usize>> = blocks
            .iter()
            .map(|b| distinct_successors(&b.term))
            .collect();
        // Iterative DFS postorder.
        let mut post = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        let mut stack: Vec<(usize, usize)> = vec![(entry, 0)];
        seen[entry] = true;
        while let Some(&mut (v, ref mut pos)) = stack.last_mut() {
            if *pos < succ[v].len() {
                let s = succ[v][*pos];
                *pos += 1;
                if !seen[s] {
                    seen[s] = true;
                    stack.push((s, 0));
                }
            } else {
                post.push(v);
                stack.pop();
            }
        }
        let rpo: Vec<usize> = post.into_iter().rev().collect();
        let mut rpo_num = vec![usize::MAX; n];
        for (i, &b) in rpo.iter().enumerate() {
            rpo_num[b] = i;
        }
        let mut preds = vec![Vec::new(); n];
        for (i, s) in succ.iter().enumerate() {
            for &t in s {
                preds[t].push(i);
            }
        }
        // Cooper, Harvey, Kennedy: "A Simple, Fast Dominance Algorithm".
        let mut idom = vec![usize::MAX; n];
        idom[entry] = entry;
        let mut changed = true;
        while changed {
            changed = false;
            for &b in rpo.iter().skip(1) {
                let mut new_idom = usize::MAX;
                for &p in &preds[b] {
                    if idom[p] == usize::MAX {
                        continue;
                    }
                    new_idom = if new_idom == usize::MAX {
                        p
                    } else {
                        let (mut a, mut c) = (p, new_idom);
                        while a != c {
                            while rpo_num[a] > rpo_num[c] {
                                a = idom[a];
                            }
                            while rpo_num[c] > rpo_num[a] {
                                c = idom[c];
                            }
                        }
                        a
                    };
                }
                if idom[b] != new_idom {
                    idom[b] = new_idom;
                    changed = true;
                }
            }
        }
        let mut dom_children = vec![Vec::new(); n];
        for &b in &rpo {
            if b != entry {
                dom_children[idom[b]].push(b);
            }
        }
        let mut forward_in = vec![0usize; n];
        let mut is_loop_header = vec![false; n];
        for (i, s) in succ.iter().enumerate() {
            for &t in s {
                if rpo_num[t] > rpo_num[i] {
                    forward_in[t] += 1;
                } else {
                    is_loop_header[t] = true;
                }
            }
        }
        let is_merge = forward_in.iter().map(|&c| c >= 2).collect();
        Analysis {
            rpo,
            rpo_num,
            idom,
            dom_children,
            is_merge,
            is_loop_header,
        }
    }

    fn dominates(&self, a: usize, mut b: usize) -> bool {
        loop {
            if a == b {
                return true;
            }
            let p = self.idom[b];
            if p == b {
                return false;
            }
            b = p;
        }
    }

    /// Every retreating edge must go to a dominator of its source.
    fn check_reducible(&self, blocks: &[PBlock]) -> Result<(), String> {
        for &b in &self.rpo {
            for t in distinct_successors(&blocks[b].term) {
                if self.rpo_num[t] <= self.rpo_num[b] && !self.dominates(t, b) {
                    return Err(format!("edge {b} -> {t} is irreducible after the fix"));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctx {
    LoopHeadedBy(usize),
    BlockFollowedBy(usize),
    IfThenElse,
    SwitchCase,
}

struct Emitter<'a> {
    blocks: &'a [PBlock],
    g: &'a Analysis,
    out: Vec<Inst>,
    /// Enclosing constructs, innermost last.
    ctx: Vec<Ctx>,
    failed: Option<String>,
}

impl Emitter<'_> {
    fn emit(&mut self, i: Instruction<'static>) {
        self.out.push(Inst::Wasm(i));
    }

    /// Translates the dominator subtree rooted at `x`.
    ///
    /// The translation is the recursive one of Ramsey's paper, run with an
    /// explicit stack of pending [`Task`]s so that its depth (the depth of
    /// the dominator tree, which grows with the number of sites in a
    /// function) does not consume the compiler's own stack. A handler that
    /// would make several recursive calls in sequence pushes them in
    /// reverse order, and a call in tail position is pushed instead of made;
    /// state that the recursive version computes before a call (`self.ctx`,
    /// emitted code) is updated at the same point.
    fn do_tree(&mut self, x: usize) {
        let mut stack = vec![Task::Tree(x)];
        while let Some(t) = stack.pop() {
            match t {
                Task::Tree(x) => self.tree(x, &mut stack),
                Task::Within(x, merges) => self.node_within(x, merges, &mut stack),
                Task::Branch(src, tgt) => self.do_branch(src, tgt, &mut stack),
                Task::Emit(i) => self.emit(i),
                Task::PushCtx(c, n) => self.ctx.extend(std::iter::repeat_n(c, n)),
                Task::PopCtx(n) => {
                    let len = self.ctx.len() - n;
                    self.ctx.truncate(len);
                }
            }
        }
    }

    fn tree(&mut self, x: usize, stack: &mut Vec<Task>) {
        let mut merges: Vec<usize> = self.g.dom_children[x]
            .iter()
            .copied()
            .filter(|&c| self.g.is_merge[c])
            .collect();
        // Highest RPO number first: its block is outermost, so its code comes
        // last.
        merges.sort_by_key(|&c| std::cmp::Reverse(self.g.rpo_num[c]));
        if self.g.is_loop_header[x] {
            self.emit(Instruction::Loop(BlockType::Empty));
            self.ctx.push(Ctx::LoopHeadedBy(x));
            stack.extend([
                Task::Emit(Instruction::End),
                Task::PopCtx(1),
                Task::Within(x, merges),
            ]);
        } else {
            stack.push(Task::Within(x, merges));
        }
    }

    /// `merges` is consumed from the front.
    fn node_within(&mut self, x: usize, mut merges: Vec<usize>, stack: &mut Vec<Task>) {
        if merges.is_empty() {
            self.out.extend(self.blocks[x].insts.iter().cloned());
            self.translate_term(x, stack);
        } else {
            let y = merges.remove(0);
            self.emit(Instruction::Block(BlockType::Empty));
            self.ctx.push(Ctx::BlockFollowedBy(y));
            stack.extend([
                Task::Tree(y),
                Task::Emit(Instruction::End),
                Task::PopCtx(1),
                Task::Within(x, merges),
            ]);
        }
    }

    fn depth_of(&mut self, want: Ctx) -> u32 {
        match self.ctx.iter().rev().position(|&c| c == want) {
            Some(d) => to_u32(d),
            None => {
                self.failed
                    .get_or_insert_with(|| format!("branch target {want:?} not in context"));
                0
            }
        }
    }

    /// The label depth a branch from `src` to `tgt` uses, if it is a label
    /// branch (backward edge or merge target); `None` if `tgt` is placed
    /// inline.
    fn label_for(&mut self, src: usize, tgt: usize) -> Option<u32> {
        if self.g.rpo_num[tgt] <= self.g.rpo_num[src] {
            Some(self.depth_of(Ctx::LoopHeadedBy(tgt)))
        } else if self.g.is_merge[tgt] {
            Some(self.depth_of(Ctx::BlockFollowedBy(tgt)))
        } else {
            None
        }
    }

    fn do_branch(&mut self, src: usize, tgt: usize, stack: &mut Vec<Task>) {
        match self.label_for(src, tgt) {
            Some(d) => self.emit(Instruction::Br(d)),
            None => stack.push(Task::Tree(tgt)),
        }
    }

    fn translate_term(&mut self, x: usize, stack: &mut Vec<Task>) {
        match &self.blocks[x].term {
            PTerm::Exit => {}
            PTerm::Goto(t) => self.do_branch(x, *t, stack),
            PTerm::Branch {
                cond,
                then_block,
                else_block,
            } => {
                let (cond, t, e) = (*cond, *then_block, *else_block);
                self.emit(Instruction::LocalGet(cond));
                if let Some(d) = self.label_for(x, t) {
                    self.emit(Instruction::BrIf(d));
                    self.do_branch(x, e, stack);
                } else if let Some(d) = self.label_for(x, e) {
                    self.emit(Instruction::I32Eqz);
                    self.emit(Instruction::BrIf(d));
                    self.do_branch(x, t, stack);
                } else {
                    self.emit(Instruction::If(BlockType::Empty));
                    self.ctx.push(Ctx::IfThenElse);
                    stack.extend([
                        Task::Emit(Instruction::End),
                        Task::PopCtx(1),
                        Task::Branch(x, e),
                        Task::Emit(Instruction::Else),
                        Task::Branch(x, t),
                    ]);
                }
            }
            PTerm::Switch {
                index,
                targets,
                default,
            } => {
                let index = *index;
                let mut all = targets.clone();
                all.push(*default);
                // Distinct targets in order of first appearance.
                let mut distinct: Vec<usize> = Vec::new();
                let mut seen_targets = rustc_hash::FxHashSet::default();
                seen_targets.reserve(all.len());
                for &t in &all {
                    if seen_targets.insert(t) {
                        distinct.push(t);
                    }
                }
                // Targets placed inline get a block each; the innermost block
                // is followed by the first inline target.
                let inline: Vec<usize> = distinct
                    .iter()
                    .copied()
                    .filter(|&t| self.label_for(x, t).is_none())
                    .collect();
                let k = inline.len();
                for _ in &inline {
                    self.emit(Instruction::Block(BlockType::Empty));
                }
                for _ in &inline {
                    self.ctx.push(Ctx::SwitchCase);
                }
                let mut depth_of_target: FxHashMap<usize, u32> = FxHashMap::default();
                depth_of_target.reserve(distinct.len());
                for (i, &u) in inline.iter().enumerate() {
                    depth_of_target.insert(u, to_u32(i));
                }
                for &t in &distinct {
                    depth_of_target
                        .entry(t)
                        .or_insert_with(|| self.label_for(x, t).expect("label target"));
                }
                for _ in &inline {
                    self.ctx.pop();
                }
                let table: Vec<u32> = targets.iter().map(|t| depth_of_target[t]).collect();
                let def = depth_of_target[default];
                self.emit(Instruction::LocalGet(index));
                self.emit(Instruction::BrTable(table.into(), def));
                // Close blocks from the innermost; after closing block i the
                // code for inline target i runs inside the remaining blocks.
                // Pushed in reverse so that target 0 runs first.
                for (i, &u) in inline.iter().enumerate().rev() {
                    let remaining = k - i - 1;
                    stack.extend([
                        Task::PopCtx(remaining),
                        Task::Tree(u),
                        Task::PushCtx(Ctx::SwitchCase, remaining),
                        Task::Emit(Instruction::End),
                    ]);
                }
            }
        }
    }
}

/// A pending step of [`Emitter::do_tree`].
enum Task {
    /// Translate the dominator subtree rooted at a block.
    Tree(usize),
    /// `node_within(x, merges)` of the paper.
    Within(usize, Vec<usize>),
    /// A branch from the first block to the second.
    Branch(usize, usize),
    Emit(Instruction<'static>),
    /// Push `n` copies of a context entry.
    PushCtx(Ctx, usize),
    /// Pop `n` context entries.
    PopCtx(usize),
}

/// Removes `br 0` directly before the `end` or `else` of a `block` or `if`.
fn peephole(insts: Vec<Inst>) -> Vec<Inst> {
    #[derive(Clone, Copy, PartialEq)]
    enum K {
        Block,
        Loop,
        If,
    }
    let mut out: Vec<Inst> = Vec::with_capacity(insts.len());
    let mut stack: Vec<K> = Vec::new();
    for i in insts {
        if let Inst::Wasm(w) = &i {
            match w {
                Instruction::Block(_) => stack.push(K::Block),
                Instruction::Loop(_) => stack.push(K::Loop),
                Instruction::If(_) => stack.push(K::If),
                Instruction::Else | Instruction::End => {
                    let top = stack.last().copied();
                    if matches!(top, Some(K::Block | K::If))
                        && matches!(out.last(), Some(Inst::Wasm(Instruction::Br(0))))
                    {
                        out.pop();
                    }
                    if matches!(w, Instruction::End) {
                        stack.pop();
                    }
                }
                _ => {}
            }
        }
        out.push(i);
    }
    out
}
