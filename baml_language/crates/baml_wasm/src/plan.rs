//! Site and frame planning: expands safepoint terminators into plain wasm CFG.
//!
//! Optimizations:
//! - Interference-based spill-slot sharing (non-overlapping locals share slots).
//! - Clean-in-slot dirty tracking (skip re-spilling unmodified locals).
//! - Lazy reload & **zero scalar reloads on normal call returns** (scalars are
//!   reloaded only on resume landings; refs are reloaded on normal returns only
//!   when `effects.may_collect`).
//! - Overflow-safe prologue stack check: `(my <u limit) | (my >u fp)`, where the
//!   limit is `stack_limit` if recursion can go through the function, else `stack_floor`.
//! - Constant `FrameAddr` folding into `MemArg.offset`.
//! - Runs `alloc::compact_locals` before finalizing `engine_frame_minimum`.
//! - Runs `gc_verify::verify_function` on every planned function.

use bex2_heap_types::site_table::{FRAME_ALIGN, MAX_FRAME_SIZE};
use rustc_hash::FxHashMap;
use wasm_encoder::{Instruction, MemArg, ValType};

use crate::{
    alloc::compact_locals,
    config::{RuntimeConfig, STATUS_SUSPEND_MASK},
    error::EmitError,
    gc_verify::{VerifiedSite, verify_function},
    ir::{
        BlockId, Callee, FRAME_HEADER_SIZE, FuncId, Function, FunctionAbi, Inst, LocalClass,
        LocalId, Operand, OverflowAction, ResultBox, ResumeDelivery, SafepointCall, Terminator,
    },
    site_table::{RefKind, RefSlot, SiteEntry},
    util::{BitSet, to_u32},
};

/// A terminator of a planned block.
#[derive(Clone, Debug)]
pub(crate) enum PTerm {
    Goto(usize),
    Branch {
        cond: u32,
        then_block: usize,
        else_block: usize,
    },
    Switch {
        index: u32,
        targets: Vec<usize>,
        default: usize,
    },
    Exit,
}

impl PTerm {
    pub(crate) fn successors(&self) -> Vec<usize> {
        match self {
            Self::Goto(b) => vec![*b],
            Self::Branch {
                then_block,
                else_block,
                ..
            } => vec![*then_block, *else_block],
            Self::Switch {
                targets, default, ..
            } => {
                let mut v = targets.clone();
                v.push(*default);
                v
            }
            Self::Exit => vec![],
        }
    }

    pub(crate) fn replace_target(&mut self, from: usize, to: usize) {
        self.map_targets(|b| if b == from { to } else { b });
    }

    pub(crate) fn map_targets(&mut self, f: impl Fn(usize) -> usize) {
        match self {
            Self::Goto(b) => *b = f(*b),
            Self::Branch {
                then_block,
                else_block,
                ..
            } => {
                *then_block = f(*then_block);
                *else_block = f(*else_block);
            }
            Self::Switch {
                targets, default, ..
            } => {
                for t in targets.iter_mut() {
                    *t = f(*t);
                }
                *default = f(*default);
            }
            Self::Exit => {}
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PBlock {
    pub(crate) insts: Vec<Inst>,
    pub(crate) term: PTerm,
}

/// A function after planning and local compaction.
#[derive(Clone, Debug)]
pub(crate) struct PlannedFunction {
    pub(crate) name: String,
    pub(crate) local_types: Vec<ValType>,
    pub(crate) num_params: u32,
    pub(crate) blocks: Vec<PBlock>,
    pub(crate) entry: usize,
    pub(crate) frame_size: u32,
    pub(crate) sites: Vec<SiteEntry>,
    /// Debug frame-chain index parallel to `sites` (`u32::MAX` if none).
    pub(crate) site_debug_chains: Vec<u32>,
}

/// Module-level context for planning one function.
pub(crate) struct PlanCtx<'a> {
    pub(crate) config: &'a RuntimeConfig,
    pub(crate) func_is_import: &'a [bool],
    pub(crate) func_results: &'a [usize],
    pub(crate) first_site_id: u32,
    /// Table index of the resume thunk (dynamic `.wasm` mode), or `0` in `.o` mode.
    pub(crate) thunk_table_index: u32,
    /// `FuncId` of the resume thunk (relocatable `.o` mode), if any.
    pub(crate) thunk_func: Option<FuncId>,
}

/// Smallest frame of a function with `num_locals` locals (16-byte aligned): a
/// quarter of a conservative estimate of what the engine's own call stack uses
/// for it. `ENGINE_STACK_BUDGET` bytes of frames therefore never stand for more
/// than four times that much engine stack.
/// Because `compact_locals` shrinks local counts dramatically, this rarely
/// makes a frame larger.
pub(crate) fn engine_frame_minimum(num_locals: usize) -> u32 {
    let bytes = 64usize.saturating_add(num_locals.saturating_mul(8)) / 4;
    let rounded = bytes.next_multiple_of(FRAME_ALIGN);
    u32::try_from(rounded).unwrap_or(MAX_FRAME_SIZE)
}

/// Whether `f` has any reachable suspendable safepoint needing a resume thunk.
pub(crate) fn needs_resume_thunk(f: &Function) -> bool {
    f.abi == FunctionAbi::Baml
        && reachable_blocks(f).iter().any(|&b| {
            matches!(&f.blocks[b].term, Some(Terminator::Safepoint(s)) if s.effects.may_suspend)
        })
}

fn reachable_blocks(f: &Function) -> Vec<usize> {
    let mut seen = vec![false; f.blocks.len()];
    let mut stack = vec![f.entry.index()];
    if let Some(OverflowAction::Block(b) | OverflowAction::SuspendOrCall { suspend: b, .. }) =
        f.overflow
    {
        stack.push(b.index());
    }
    let mut out = Vec::new();
    while let Some(b) = stack.pop() {
        if b >= seen.len() || seen[b] {
            continue;
        }
        seen[b] = true;
        out.push(b);
        if let Some(t) = &f.blocks[b].term {
            for s in t.successors() {
                stack.push(s.index());
            }
        }
    }
    out.sort_unstable();
    out
}

fn mem(offset: u32, align: u32) -> MemArg {
    MemArg {
        offset: u64::from(offset),
        align,
        memory_index: 0,
    }
}

fn w(i: Instruction<'static>) -> Inst {
    Inst::Wasm(i)
}

/// One spillable entity (either a 16B `Value` pair, an 8B `RawRef`, or a `Scalar`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Spill {
    Value { header: u32, payload: u32 },
    Raw(u32),
    Scalar(u32),
}

impl Spill {
    fn is_ref(self) -> bool {
        matches!(self, Self::Value { .. } | Self::Raw(_))
    }

    fn size_and_align(self, f: &Function) -> (u32, u32) {
        match self {
            Self::Value { .. } => (16, 16),
            Self::Raw(_) => (8, 8),
            Self::Scalar(l) => match f.locals[l as usize].ty {
                ValType::I32 | ValType::F32 => (4, 4),
                _ => (8, 8),
            },
        }
    }

    fn key_local(self) -> usize {
        match self {
            Self::Value { header, .. } => header as usize,
            Self::Raw(l) | Self::Scalar(l) => l as usize,
        }
    }

    fn contains_local(self, l: u32) -> bool {
        match self {
            Self::Value { header, payload } => l == header || l == payload,
            Self::Raw(x) | Self::Scalar(x) => l == x,
        }
    }
}

struct SiteInfo {
    block: usize,
    live_after: BitSet,
    /// All entities live across this site that must be in frame slots.
    spills: Vec<Spill>,
    /// Subset of `spills` that must actually be written before this call
    /// (excludes entities already guaranteed clean in their slot!).
    dirty_spills: Vec<Spill>,
    id: Option<u32>,
    landing: Option<usize>,
}

/// Placeholder constant for `frame_size` patched after `compact_locals` computes
/// the final `engine_frame_minimum`.
struct FramePatch {
    block: usize,
    inst: usize,
    /// `true` = `I32Const(frame_size)` (prologue subtract); `false` = `I32Const(frame_size)` (tail call add).
    is_add: bool,
}

/// Plans `f`: validates, analyzes liveness, allocates shared spill slots,
/// computes clean-in-slot dirty sets, expands safepoints, compacts locals,
/// computes final `engine_frame_minimum`, and runs the compile-time GC verifier.
pub(crate) fn plan(f: &Function, ctx: &PlanCtx<'_>) -> Result<PlannedFunction, EmitError> {
    let reachable_list = reachable_blocks(f);
    let mut reachable = vec![false; f.blocks.len()];
    for &b in &reachable_list {
        reachable[b] = true;
    }

    validate_ir(f, &reachable)?;
    let (live_in, live_out) = compute_liveness(f, &reachable);

    // Collect all safepoint blocks and compute `live_after` for each.
    let mut raw_sites: Vec<(usize, SafepointCall, BitSet, Vec<Spill>)> = Vec::new();
    for &bi in &reachable_list {
        let Some(Terminator::Safepoint(sc)) = &f.blocks[bi].term else {
            continue;
        };
        let mut live_after = BitSet::new(f.locals.len());
        live_after.union_with(&live_in[sc.next.index()]);
        if let Some(exc) = sc.on_exception {
            live_after.union_with(&live_in[exc.index()]);
        }
        for r in &sc.results {
            live_after.remove(r.0 as usize);
        }
        // Keep Value pairs paired in live_after if either half is live.
        let snapshot: Vec<usize> = live_after.iter().collect();
        for l in snapshot {
            if let Some(p) = f.locals[l].partner {
                live_after.insert(p.0 as usize);
            }
        }

        let mut spills = Vec::new();
        if sc.effects.is_site() {
            for l in live_after.iter() {
                let decl = &f.locals[l];
                match decl.class {
                    LocalClass::Derived => {
                        return Err(EmitError::DerivedPointerAcrossSafepoint {
                            function: f.name.clone(),
                            block: bi,
                            local: to_u32(l),
                        });
                    }
                    LocalClass::ValueHeader => {
                        let p = decl.partner.expect("ValueHeader has partner");
                        spills.push(Spill::Value {
                            header: to_u32(l),
                            payload: p.0,
                        });
                    }
                    LocalClass::RawRef => spills.push(Spill::Raw(to_u32(l))),
                    LocalClass::Scalar if sc.effects.may_suspend => {
                        spills.push(Spill::Scalar(to_u32(l)));
                    }
                    LocalClass::ValuePayload | LocalClass::Scalar | LocalClass::FramePointer => {}
                }
            }
            spills.sort_unstable();
            spills.dedup();
        }
        raw_sites.push((bi, (**sc).clone(), live_after, spills));
    }

    // Decide whether the function needs a linear-memory frame.
    let any_site = raw_sites.iter().any(|(_, sc, _, _)| sc.effects.is_site());
    let any_spill = raw_sites.iter().any(|(_, _, _, sp)| !sp.is_empty());
    let any_suspend = raw_sites.iter().any(|(_, sc, _, _)| sc.effects.may_suspend);
    let has_frame = match f.abi {
        FunctionAbi::Raw => {
            if any_spill || any_suspend || f.has_scratch() {
                return Err(EmitError::InvalidIr {
                    function: f.name.clone(),
                    block: 0,
                    message: "Raw ABI function cannot spill, suspend, or reserve frame scratch"
                        .into(),
                });
            }
            false
        }
        FunctionAbi::Baml => {
            f.has_scratch()
                || any_spill
                || any_suspend
                || (ctx.config.frame_for_every_call && any_site)
        }
    };

    // Assign spill slots using interference-based slot sharing across sites!
    let (spill_slots, slot_for_local, base_frame_size) =
        assign_shared_spill_slots(f, &raw_sites, &live_in, &live_out, has_frame)?;

    // Compute clean-in-slot dirty tracking (forward dataflow) to skip
    // redundant spills of unmodified locals.
    let dirty_map = compute_dirty_spills(f, &reachable, &raw_sites, &spill_slots);

    // Order sites: suspendable sites first (dense `br_table` resume dispatch!),
    // then collecting-only sites.
    let mut site_infos: Vec<SiteInfo> = Vec::with_capacity(raw_sites.len());
    let mut suspend_indices = Vec::new();
    let mut other_indices = Vec::new();
    for (idx, (bi, sc, live_after, spills)) in raw_sites.into_iter().enumerate() {
        let dirty_spills = dirty_map
            .get(&bi)
            .cloned()
            .unwrap_or_else(|| spills.clone());
        if sc.effects.may_suspend {
            suspend_indices.push(idx);
        } else if sc.effects.is_site() {
            other_indices.push(idx);
        }
        site_infos.push(SiteInfo {
            block: bi,
            live_after,
            spills,
            dirty_spills,
            id: None,
            landing: None,
        });
    }

    let mut next_site_id = ctx.first_site_id;
    let mut site_entries: Vec<SiteEntry> = Vec::new();
    let mut site_debug_chains: Vec<u32> = Vec::new();
    let mut num_landings = 0usize;

    if has_frame {
        let total_sites = u32::try_from(suspend_indices.len().saturating_add(other_indices.len()))
            .ok()
            .and_then(|n| ctx.first_site_id.checked_add(n));
        if total_sites.is_none() {
            return Err(EmitError::Module("site table ID overflow".into()));
        }
        for &idx in &suspend_indices {
            let id = next_site_id;
            next_site_id = next_site_id
                .checked_add(1)
                .ok_or_else(|| EmitError::Module("site table ID overflow".into()))?;
            let landing = num_landings;
            num_landings += 1;
            let info = &mut site_infos[idx];
            info.id = Some(id);
            info.landing = Some(landing);
            let bi = BlockId(u32::try_from(info.block).expect("block id fits u32"));
            site_debug_chains.push(f.block_debug_chain.get(&bi).copied().unwrap_or(u32::MAX));
            site_entries.push(build_site_entry(
                base_frame_size,
                ctx.thunk_table_index,
                ctx.thunk_func,
                &info.spills,
                &spill_slots,
            ));
        }
        for &idx in &other_indices {
            let id = next_site_id;
            next_site_id = next_site_id
                .checked_add(1)
                .ok_or_else(|| EmitError::Module("site table ID overflow".into()))?;
            let info = &mut site_infos[idx];
            info.id = Some(id);
            let bi = BlockId(u32::try_from(info.block).expect("block id fits u32"));
            site_debug_chains.push(f.block_debug_chain.get(&bi).copied().unwrap_or(u32::MAX));
            site_entries.push(build_site_entry(
                base_frame_size,
                0,
                None,
                &info.spills,
                &spill_slots,
            ));
        }
    }

    // Expand CFG into `PlannedFunction`.
    let mut exp = Expander {
        f,
        ctx,
        spill_slots: &spill_slots,
        frame_size: base_frame_size,
        local_types: f.locals.iter().map(|d| d.ty).collect(),
        blocks: Vec::new(),
        status_local: None,
        cond_local: None,
        frame_patches: Vec::new(),
    };
    exp.expand(
        &reachable,
        &site_infos,
        has_frame,
        num_landings > 0,
        num_landings,
    )?;

    let frame_patches = std::mem::take(&mut exp.frame_patches);
    let mut pf = PlannedFunction {
        name: f.name.clone(),
        local_types: exp.local_types,
        num_params: f.num_wasm_params,
        blocks: exp.blocks,
        entry: f.blocks.len(),
        frame_size: base_frame_size,
        sites: site_entries,
        site_debug_chains,
    };

    // Compact non-parameter locals BEFORE computing `engine_frame_minimum`!
    compact_locals(&mut pf);

    // Raise the frame to its engine stack minimum (based on compacted local count!) and
    // patch frame_size.
    if has_frame && ctx.config.engine_stack_charge {
        let final_size = base_frame_size.max(engine_frame_minimum(pf.local_types.len()));
        if final_size > MAX_FRAME_SIZE {
            return Err(EmitError::FrameTooLarge {
                function: f.name.clone(),
                size: final_size,
                limit: MAX_FRAME_SIZE,
            });
        }
        pf.frame_size = final_size;
        for entry in &mut pf.sites {
            entry.frame_size = final_size;
        }
        for patch in frame_patches {
            let _ = patch.is_add;
            pf.blocks[patch.block].insts[patch.inst] =
                w(Instruction::I32Const(final_size.cast_signed()));
        }
    }

    // Run compile-time GC-root verifier!
    let mut site_entry_idx_by_block: FxHashMap<usize, usize> = FxHashMap::default();
    for (entry_idx, &idx) in suspend_indices.iter().chain(&other_indices).enumerate() {
        if has_frame {
            site_entry_idx_by_block.insert(site_infos[idx].block, entry_idx);
        }
    }
    let verified_sites: Vec<VerifiedSite<'_>> = site_infos
        .iter()
        .map(|s| VerifiedSite {
            block: s.block,
            live_after: &s.live_after,
            entry: site_entry_idx_by_block
                .get(&s.block)
                .map(|&ei| &pf.sites[ei]),
            frame_size: pf.frame_size,
        })
        .collect();
    verify_function(f, &verified_sites, &slot_for_local)?;

    Ok(pf)
}

fn build_site_entry(
    frame_size: u32,
    thunk_table_index: u32,
    thunk_func: Option<FuncId>,
    spills: &[Spill],
    spill_slots: &FxHashMap<Spill, u32>,
) -> SiteEntry {
    let mut refs = Vec::new();
    for &sp in spills {
        match sp {
            Spill::Value { .. } => refs.push(RefSlot {
                offset: spill_slots[&sp],
                kind: RefKind::Value,
            }),
            Spill::Raw(_) => refs.push(RefSlot {
                offset: spill_slots[&sp],
                kind: RefKind::RawPtr,
            }),
            Spill::Scalar(_) => {}
        }
    }
    refs.sort_unstable_by_key(|r| r.offset);
    SiteEntry {
        frame_size,
        thunk_table_index,
        thunk_func,
        refs,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SpillPool {
    Value16,
    Raw8,
    Scalar8,
    Scalar4,
}

/// Assigns frame spill slots with interference-based sharing across non-overlapping
/// live ranges, preserving exact alignment (`Value`: 16B, `RawRef`: 8B, `Scalar`: 4B/8B).
#[allow(clippy::type_complexity)]
fn assign_shared_spill_slots(
    f: &Function,
    raw_sites: &[(usize, SafepointCall, BitSet, Vec<Spill>)],
    live_in: &[BitSet],
    live_out: &[BitSet],
    has_frame: bool,
) -> Result<(FxHashMap<Spill, u32>, Vec<Option<u32>>, u32), EmitError> {
    if !has_frame {
        return Ok((FxHashMap::default(), vec![None; f.locals.len()], 0));
    }

    let mut all_spills: Vec<Spill> = Vec::new();
    for (_, _, _, sp) in raw_sites {
        all_spills.extend_from_slice(sp);
    }
    all_spills.sort_unstable();
    all_spills.dedup();

    // Two spills interfere if they are ever simultaneously live at any block
    // boundary or safepoint site.
    let n = all_spills.len();
    let mut interferes: Vec<BitSet> = (0..n).map(|_| BitSet::new(n)).collect();
    let mark_clique = |interferes: &mut [BitSet], live: &BitSet| {
        let active: Vec<usize> = all_spills
            .iter()
            .enumerate()
            .filter(|(_, sp)| live.contains(sp.key_local()))
            .map(|(i, _)| i)
            .collect();
        for (i, &a) in active.iter().enumerate() {
            for &b in &active[i + 1..] {
                interferes[a].insert(b);
                interferes[b].insert(a);
            }
        }
    };
    for lb in live_in.iter().chain(live_out.iter()) {
        mark_clique(&mut interferes, lb);
    }
    for (_, _, live_after, _) in raw_sites {
        mark_clique(&mut interferes, live_after);
    }

    // Group spills by `(size, align)` descending (16B Values, then 8B RawRef/I64/F64, then 4B I32/F32)
    // so alignment padding is minimized.
    // Note: keep ref classes (`Value` vs `RawRef` vs `Scalar`) in separate slot
    // pools so GC ref-map slots and non-ref scalar slots never alias confusingly
    // across clean-in-slot tracking.
    let pool_of = |sp: Spill| match sp {
        Spill::Value { .. } => SpillPool::Value16,
        Spill::Raw(_) => SpillPool::Raw8,
        Spill::Scalar(_) => {
            if sp.size_and_align(f).0 == 4 {
                SpillPool::Scalar4
            } else {
                SpillPool::Scalar8
            }
        }
    };

    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| (pool_of(all_spills[i]), all_spills[i]));

    let mut cursor = f.scratch_end;
    let mut pools: Vec<(SpillPool, u32, Vec<usize>)> = Vec::new();
    let mut spill_slots: FxHashMap<Spill, u32> = FxHashMap::default();
    let mut slot_for_local: Vec<Option<u32>> = vec![None; f.locals.len()];

    for i in order {
        let sp = all_spills[i];
        let pool = pool_of(sp);
        let mut chosen = None;
        for (p, off, members) in &mut pools {
            if *p != pool {
                continue;
            }
            if !members.iter().any(|&m| interferes[i].contains(m)) {
                members.push(i);
                chosen = Some(*off);
                break;
            }
        }
        let off = match chosen {
            Some(o) => o,
            None => {
                let (size, align) = sp.size_and_align(f);
                let o = cursor.next_multiple_of(align);
                cursor = o + size;
                pools.push((pool, o, vec![i]));
                o
            }
        };
        spill_slots.insert(sp, off);
        match sp {
            Spill::Value { header, payload } => {
                slot_for_local[header as usize] = Some(off);
                slot_for_local[payload as usize] = Some(off);
            }
            Spill::Raw(l) | Spill::Scalar(l) => {
                slot_for_local[l as usize] = Some(off);
            }
        }
    }

    let align = u32::try_from(FRAME_ALIGN).expect("FRAME_ALIGN fits in u32");
    let base_frame_size = cursor.max(FRAME_HEADER_SIZE).next_multiple_of(align);
    if base_frame_size > MAX_FRAME_SIZE {
        return Err(EmitError::FrameTooLarge {
            function: f.name.clone(),
            size: base_frame_size,
            limit: MAX_FRAME_SIZE,
        });
    }

    Ok((spill_slots, slot_for_local, base_frame_size))
}

/// Forward must-analysis computing which spills are ALREADY guaranteed clean in
/// their assigned frame slots at each safepoint block, so unmodified locals are
/// never re-spilled.
fn compute_dirty_spills(
    f: &Function,
    reachable: &[bool],
    raw_sites: &[(usize, SafepointCall, BitSet, Vec<Spill>)],
    spill_slots: &FxHashMap<Spill, u32>,
) -> FxHashMap<usize, Vec<Spill>> {
    let mut all_spills: Vec<Spill> = spill_slots.keys().copied().collect();
    all_spills.sort_unstable();
    let n = all_spills.len();
    if n == 0 {
        return FxHashMap::default();
    }
    let idx_of: FxHashMap<Spill, usize> = all_spills
        .iter()
        .enumerate()
        .map(|(i, &s)| (s, i))
        .collect();
    let site_by_block: FxHashMap<usize, &(usize, SafepointCall, BitSet, Vec<Spill>)> =
        raw_sites.iter().map(|r| (r.0, r)).collect();

    // Precompute which spill indices share each slot offset.
    let mut slot_sharers: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
    for (i, &sp) in all_spills.iter().enumerate() {
        slot_sharers.entry(spill_slots[&sp]).or_default().push(i);
    }

    // Precompute locals written inside each block's instructions.
    let mut written_in_block: Vec<BitSet> = (0..f.blocks.len()).map(|_| BitSet::new(n)).collect();
    for (bi, blk) in f.blocks.iter().enumerate() {
        if !reachable[bi] {
            continue;
        }
        for inst in &blk.insts {
            if let Inst::Wasm(Instruction::LocalSet(l) | Instruction::LocalTee(l)) = inst {
                for (si, &sp) in all_spills.iter().enumerate() {
                    if sp.contains_local(*l) {
                        written_in_block[bi].insert(si);
                    }
                }
            }
        }
    }

    // Build predecessor lists for reachable blocks.
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); f.blocks.len()];
    for (bi, blk) in f.blocks.iter().enumerate() {
        if !reachable[bi] {
            continue;
        }
        if let Some(term) = &blk.term {
            for succ in term.successors() {
                if reachable[succ.index()] {
                    preds[succ.index()].push(bi);
                }
            }
        }
    }

    let mut all_ones = BitSet::new(n);
    for i in 0..n {
        all_ones.insert(i);
    }

    let mut clean_in: Vec<BitSet> = (0..f.blocks.len())
        .map(|bi| {
            if bi == f.entry.index() {
                BitSet::new(n)
            } else {
                all_ones.clone()
            }
        })
        .collect();
    let mut clean_out: Vec<BitSet> = vec![all_ones.clone(); f.blocks.len()];
    let mut clean_at_call: Vec<BitSet> = vec![BitSet::new(n); f.blocks.len()];

    let mut changed = true;
    while changed {
        changed = false;
        for bi in 0..f.blocks.len() {
            if !reachable[bi] {
                continue;
            }
            let next_in = if bi == f.entry.index() || preds[bi].is_empty() {
                BitSet::new(n)
            } else {
                let mut acc = all_ones.clone();
                for &p in &preds[bi] {
                    acc.intersect_with(&clean_out[p]);
                }
                acc
            };
            if next_in != clean_in[bi] {
                clean_in[bi] = next_in;
                changed = true;
            }

            // Apply block instruction writes.
            let mut cur = clean_in[bi].clone();
            for wi in written_in_block[bi].iter() {
                cur.remove(wi);
            }
            clean_at_call[bi] = cur.clone();

            // Apply safepoint spills & call result writes.
            if let Some((_, sc, _, spills)) = site_by_block.get(&bi) {
                if sc.effects.is_site() {
                    for &sp in spills {
                        let si = idx_of[&sp];
                        if !cur.contains(si) {
                            // Writing this spill invalidates any other spill sharing its slot.
                            for &other in &slot_sharers[&spill_slots[&sp]] {
                                cur.remove(other);
                            }
                            cur.insert(si);
                        }
                    }
                    // If the call may suspend, resuming from this site reloads
                    // ONLY `spills` — any other spill not in `spills` could be
                    // clobbered by another local sharing its slot or uninitialized,
                    // so restrict `cur` to `spills` (they are still clean after reload!).
                    if sc.effects.may_suspend {
                        let mut only_spilled = BitSet::new(n);
                        for &sp in spills {
                            only_spilled.insert(idx_of[&sp]);
                        }
                        cur.intersect_with(&only_spilled);
                    }
                }
                for r in &sc.results {
                    for (si, &sp) in all_spills.iter().enumerate() {
                        if sp.contains_local(r.0) {
                            cur.remove(si);
                        }
                    }
                }
            }

            if cur != clean_out[bi] {
                clean_out[bi] = cur;
                changed = true;
            }
        }
    }

    let mut result = FxHashMap::default();
    for (bi, _, _, spills) in raw_sites {
        let clean = &clean_at_call[*bi];
        let dirty: Vec<Spill> = spills
            .iter()
            .copied()
            .filter(|sp| !clean.contains(idx_of[sp]))
            .collect();
        result.insert(*bi, dirty);
    }
    result
}

fn compute_liveness(f: &Function, reachable: &[bool]) -> (Vec<BitSet>, Vec<BitSet>) {
    let n_blocks = f.blocks.len();
    let n_locals = f.locals.len();
    let mut use_b: Vec<BitSet> = (0..n_blocks).map(|_| BitSet::new(n_locals)).collect();
    let mut def_b: Vec<BitSet> = (0..n_blocks).map(|_| BitSet::new(n_locals)).collect();

    let note_use = |l: LocalId, u: &mut BitSet, d: &BitSet| {
        if !d.contains(l.0 as usize) {
            u.insert(l.0 as usize);
        }
    };
    let note_op = |op: &Operand, u: &mut BitSet, d: &BitSet| {
        if let Operand::Local(l) = op {
            note_use(*l, u, d);
        }
    };

    for (bi, blk) in f.blocks.iter().enumerate() {
        if !reachable[bi] {
            continue;
        }
        let u = &mut use_b[bi];
        let d = &mut def_b[bi];
        for inst in &blk.insts {
            match inst {
                Inst::Wasm(Instruction::LocalGet(l)) => note_use(LocalId(*l), u, d),
                Inst::Wasm(Instruction::LocalSet(l) | Instruction::LocalTee(l)) => {
                    d.insert(*l as usize);
                }
                Inst::KeepAlive(header, payload) => {
                    note_use(*header, u, d);
                    note_use(*payload, u, d);
                }
                _ => {}
            }
        }
        if let Some(term) = &blk.term {
            match term {
                Terminator::Branch { cond, .. } => note_use(*cond, u, d),
                Terminator::Switch { index, .. } => note_use(*index, u, d),
                Terminator::Return(ops) => {
                    for op in ops {
                        note_op(op, u, d);
                    }
                }
                Terminator::TailCall { callee, args } => {
                    for op in args {
                        note_op(op, u, d);
                    }
                    if let Callee::Indirect { index, .. } = callee {
                        note_op(index, u, d);
                    }
                }
                Terminator::Safepoint(sc) => {
                    for op in &sc.args {
                        note_op(op, u, d);
                    }
                    if let Callee::Indirect { index, .. } = &sc.callee {
                        note_op(index, u, d);
                    }
                    for r in &sc.results {
                        d.insert(r.0 as usize);
                    }
                }
                Terminator::Goto(_) | Terminator::Unreachable => {}
            }
        }
    }

    let mut live_in: Vec<BitSet> = (0..n_blocks).map(|_| BitSet::new(n_locals)).collect();
    let mut live_out: Vec<BitSet> = (0..n_blocks).map(|_| BitSet::new(n_locals)).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for bi in (0..n_blocks).rev() {
            if !reachable[bi] {
                continue;
            }
            let mut out = BitSet::new(n_locals);
            if let Some(term) = &f.blocks[bi].term {
                for succ in term.successors() {
                    out.union_with(&live_in[succ.index()]);
                }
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
    (live_in, live_out)
}

fn validate_ir(f: &Function, reachable: &[bool]) -> Result<(), EmitError> {
    let err = |block: usize, msg: String| EmitError::InvalidIr {
        function: f.name.clone(),
        block,
        message: msg,
    };
    let check_local = |block: usize, l: LocalId| -> Result<(), EmitError> {
        if (l.0 as usize) >= f.locals.len() {
            return Err(err(block, format!("local {} out of bounds", l.0)));
        }
        if f.fp == Some(l) {
            return Err(err(
                block,
                "directly references fp; use Operand::IncomingFp or frame_local()".into(),
            ));
        }
        Ok(())
    };
    let check_block = |block: usize, target: BlockId| -> Result<(), EmitError> {
        if target.index() >= f.blocks.len() {
            return Err(err(
                block,
                format!("target block {} out of bounds", target.0),
            ));
        }
        Ok(())
    };
    let check_op = |block: usize, op: &Operand| -> Result<(), EmitError> {
        match op {
            Operand::Local(l) => check_local(block, *l),
            Operand::FrameAddr(off) => {
                if *off == 0
                    || (f.has_scratch() && (FRAME_HEADER_SIZE..=f.scratch_end).contains(off))
                {
                    Ok(())
                } else {
                    Err(err(block, format!("invalid FrameAddr({off})")))
                }
            }
            _ => Ok(()),
        }
    };

    for (bi, blk) in f.blocks.iter().enumerate() {
        if !reachable[bi] {
            continue;
        }
        for inst in &blk.insts {
            match inst {
                Inst::Wasm(
                    Instruction::LocalGet(l) | Instruction::LocalSet(l) | Instruction::LocalTee(l),
                ) => check_local(bi, LocalId(*l))?,
                Inst::KeepAlive(h, p) => {
                    check_local(bi, *h)?;
                    check_local(bi, *p)?;
                }
                Inst::FrameAddr(off) => {
                    if !(*off == 0
                        || (f.has_scratch() && (FRAME_HEADER_SIZE..=f.scratch_end).contains(off)))
                    {
                        return Err(err(bi, format!("invalid FrameAddr({off})")));
                    }
                }
                Inst::ReturnCall(_) | Inst::ReturnCallIndirect(_) => {
                    return Err(err(bi, "return_call not allowed in user IR".into()));
                }
                _ => {}
            }
        }
        let term = blk
            .term
            .as_ref()
            .ok_or_else(|| err(bi, "reachable block missing terminator".into()))?;
        match term {
            Terminator::Goto(t) => check_block(bi, *t)?,
            Terminator::Branch {
                cond,
                then_block,
                else_block,
            } => {
                check_local(bi, *cond)?;
                check_block(bi, *then_block)?;
                check_block(bi, *else_block)?;
            }
            Terminator::Switch {
                index,
                targets,
                default,
            } => {
                check_local(bi, *index)?;
                for t in targets {
                    check_block(bi, *t)?;
                }
                check_block(bi, *default)?;
            }
            Terminator::Return(ops) => {
                if ops.len() != f.results.len() {
                    return Err(err(
                        bi,
                        format!(
                            "return arity {} != function results {}",
                            ops.len(),
                            f.results.len()
                        ),
                    ));
                }
                for op in ops {
                    check_op(bi, op)?;
                }
            }
            Terminator::TailCall { callee, args } => {
                for op in args {
                    check_op(bi, op)?;
                }
                if let Callee::Indirect { index, .. } = callee {
                    check_op(bi, index)?;
                }
            }
            Terminator::Safepoint(sc) => {
                for op in &sc.args {
                    check_op(bi, op)?;
                }
                if let Callee::Indirect { index, .. } = &sc.callee {
                    check_op(bi, index)?;
                }
                for r in &sc.results {
                    check_local(bi, *r)?;
                }
                check_block(bi, sc.next)?;
                if let Some(exc) = sc.on_exception {
                    check_block(bi, exc)?;
                } else if sc.effects.may_throw {
                    return Err(err(bi, "may_throw safepoint missing on_exception".into()));
                }
                if sc.effects.may_suspend {
                    let delivered = sc.resume.locals();
                    if delivered != sc.results && !matches!(sc.resume, ResumeDelivery::ToFrame(_)) {
                        return Err(err(
                            bi,
                            "may_suspend safepoint resume delivery does not match results".into(),
                        ));
                    }
                }
            }
            Terminator::Unreachable => {}
        }
    }
    Ok(())
}

struct Expander<'a, 'c> {
    f: &'a Function,
    ctx: &'a PlanCtx<'c>,
    spill_slots: &'a FxHashMap<Spill, u32>,
    frame_size: u32,
    local_types: Vec<ValType>,
    blocks: Vec<PBlock>,
    status_local: Option<u32>,
    cond_local: Option<u32>,
    frame_patches: Vec<FramePatch>,
}

impl Expander<'_, '_> {
    fn my(&self) -> u32 {
        self.f.my.0
    }

    fn alloc_local(&mut self, ty: ValType) -> u32 {
        let id = to_u32(self.local_types.len());
        self.local_types.push(ty);
        id
    }

    fn status_local(&mut self) -> u32 {
        if let Some(l) = self.status_local {
            l
        } else {
            let l = self.alloc_local(ValType::I32);
            self.status_local = Some(l);
            l
        }
    }

    fn cond_local(&mut self) -> u32 {
        if let Some(l) = self.cond_local {
            l
        } else {
            let l = self.alloc_local(ValType::I32);
            self.cond_local = Some(l);
            l
        }
    }

    fn new_block(&mut self, insts: Vec<Inst>, term: PTerm) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(PBlock { insts, term });
        idx
    }

    fn is_runtime_callee(&self, callee: &Callee) -> bool {
        match callee {
            Callee::Direct(id) => self.ctx.func_is_import[id.0 as usize],
            Callee::Indirect { .. } => true,
        }
    }

    fn push_zero(out: &mut Vec<Inst>, ty: ValType) {
        match ty {
            ValType::I32 => out.push(w(Instruction::I32Const(0))),
            ValType::I64 => out.push(w(Instruction::I64Const(0))),
            ValType::F32 => out.push(w(Instruction::F32Const(0.0.into()))),
            ValType::F64 => out.push(w(Instruction::F64Const(0.0.into()))),
            _ => out.push(w(Instruction::I32Const(0))),
        }
    }

    fn push_frame_addr(&self, out: &mut Vec<Inst>, off: u32) {
        out.push(w(Instruction::LocalGet(self.my())));
        if off != 0 {
            out.push(w(Instruction::I32Const(off.cast_signed())));
            out.push(w(Instruction::I32Add));
        }
    }

    fn push_incoming_fp(&mut self, block_idx: usize, out: &mut Vec<Inst>) {
        out.push(w(Instruction::LocalGet(self.my())));
        if self.frame_size != 0 {
            let inst_idx = out.len();
            out.push(w(Instruction::I32Const(self.frame_size.cast_signed())));
            self.frame_patches.push(FramePatch {
                block: block_idx,
                inst: inst_idx,
                is_add: true,
            });
            out.push(w(Instruction::I32Add));
        }
    }

    fn push_operand(&mut self, block_idx: usize, out: &mut Vec<Inst>, op: &Operand) {
        match op {
            Operand::Local(l) => out.push(w(Instruction::LocalGet(l.0))),
            Operand::I32(v) => out.push(w(Instruction::I32Const(*v))),
            Operand::I64(v) => out.push(w(Instruction::I64Const(*v))),
            Operand::F64(v) => out.push(w(Instruction::F64Const((*v).into()))),
            Operand::FrameAddr(off) => self.push_frame_addr(out, *off),
            Operand::IncomingFp => self.push_incoming_fp(block_idx, out),
            Operand::Worker => out.push(Inst::WorkerAddr),
            Operand::DataAddr { segment, offset } => out.push(Inst::DataAddr {
                segment: *segment,
                offset: *offset,
            }),
            Operand::ArenaRoAddr { id, addend } => out.push(Inst::ArenaRoAddr {
                id: *id,
                addend: *addend,
            }),
            Operand::ArenaDataAddr { id, addend } => out.push(Inst::ArenaDataAddr {
                id: *id,
                addend: *addend,
            }),
            Operand::FuncTableIndex(f) => out.push(Inst::FuncTableIndex(*f)),
        }
    }

    fn store_top_fp(&mut self, block_idx: usize, out: &mut Vec<Inst>, use_incoming: bool) {
        out.push(Inst::WorkerAddr);
        if use_incoming {
            self.push_incoming_fp(block_idx, out);
        } else {
            out.push(w(Instruction::LocalGet(self.my())));
        }
        out.push(w(Instruction::I32Store(mem(
            self.ctx.config.layout.top_fp,
            2,
        ))));
    }

    /// `c = (my <u worker[limit]) | (my >u fp)`: whether the new frame starts
    /// below a limit or wrapped around the address space.
    fn frame_below(&self, limit: u32, fp: u32, c: u32) -> Vec<Inst> {
        let my = self.my();
        vec![
            w(Instruction::LocalGet(my)),
            Inst::WorkerAddr,
            w(Instruction::I32Load(mem(limit, 2))),
            w(Instruction::I32LtU),
            w(Instruction::LocalGet(my)),
            w(Instruction::LocalGet(fp)),
            w(Instruction::I32GtU),
            w(Instruction::I32Or),
            w(Instruction::LocalSet(c)),
        ]
    }

    fn load_status(&mut self, out: &mut Vec<Inst>) -> u32 {
        let st = self.status_local();
        out.extend([
            Inst::WorkerAddr,
            w(Instruction::I32Load16U(mem(
                self.ctx.config.layout.status,
                1,
            ))),
            w(Instruction::LocalSet(st)),
        ]);
        st
    }

    fn spill_code(&self, out: &mut Vec<Inst>, spills: &[Spill]) {
        let my = self.my();
        for &sp in spills {
            let off = self.spill_slots[&sp];
            match sp {
                Spill::Value { header, payload } => {
                    out.extend([
                        w(Instruction::LocalGet(my)),
                        w(Instruction::LocalGet(header)),
                        w(Instruction::I64Store(mem(off, 3))),
                        w(Instruction::LocalGet(my)),
                        w(Instruction::LocalGet(payload)),
                        w(Instruction::I64Store(mem(off + 8, 3))),
                    ]);
                }
                Spill::Raw(l) => {
                    // Store as 8-byte zero-extended AbiSlot (`i64.store`) so high 4 bytes are 0.
                    out.extend([
                        w(Instruction::LocalGet(my)),
                        w(Instruction::LocalGet(l)),
                        w(Instruction::I64ExtendI32U),
                        w(Instruction::I64Store(mem(off, 3))),
                    ]);
                }
                Spill::Scalar(l) => {
                    out.push(w(Instruction::LocalGet(my)));
                    out.push(w(Instruction::LocalGet(l)));
                    let store = match self.f.locals[l as usize].ty {
                        ValType::I32 => Instruction::I32Store(mem(off, 2)),
                        ValType::I64 => Instruction::I64Store(mem(off, 3)),
                        ValType::F32 => Instruction::F32Store(mem(off, 2)),
                        ValType::F64 => Instruction::F64Store(mem(off, 3)),
                        _ => Instruction::I32Store(mem(off, 2)),
                    };
                    out.push(w(store));
                }
            }
        }
    }

    /// Emits reloads. When `refs_only` is `true` (normal call return path),
    /// skips ALL scalar reloads because wasm locals survive calls untouched!
    fn reload_code(
        &self,
        out: &mut Vec<Inst>,
        spills: &[Spill],
        overwritten: &[LocalId],
        refs_only: bool,
    ) {
        let my = self.my();
        for &sp in spills {
            if refs_only && !sp.is_ref() {
                continue;
            }
            let off = self.spill_slots[&sp];
            match sp {
                Spill::Value { header, payload } => {
                    if !overwritten.iter().any(|r| r.0 == header) {
                        out.extend([
                            w(Instruction::LocalGet(my)),
                            w(Instruction::I64Load(mem(off, 3))),
                            w(Instruction::LocalSet(header)),
                        ]);
                    }
                    if !overwritten.iter().any(|r| r.0 == payload) {
                        out.extend([
                            w(Instruction::LocalGet(my)),
                            w(Instruction::I64Load(mem(off + 8, 3))),
                            w(Instruction::LocalSet(payload)),
                        ]);
                    }
                }
                Spill::Raw(l) => {
                    if !overwritten.iter().any(|r| r.0 == l) {
                        out.extend([
                            w(Instruction::LocalGet(my)),
                            w(Instruction::I32Load(mem(off, 2))),
                            w(Instruction::LocalSet(l)),
                        ]);
                    }
                }
                Spill::Scalar(l) => {
                    if !overwritten.iter().any(|r| r.0 == l) {
                        out.push(w(Instruction::LocalGet(my)));
                        let load = match self.f.locals[l as usize].ty {
                            ValType::I32 => Instruction::I32Load(mem(off, 2)),
                            ValType::I64 => Instruction::I64Load(mem(off, 3)),
                            ValType::F32 => Instruction::F32Load(mem(off, 2)),
                            ValType::F64 => Instruction::F64Load(mem(off, 3)),
                            _ => Instruction::I32Load(mem(off, 2)),
                        };
                        out.push(w(load));
                        out.push(w(Instruction::LocalSet(l)));
                    }
                }
            }
        }
    }

    fn delivery_code(&self, out: &mut Vec<Inst>, d: ResumeDelivery) {
        let rv = self.ctx.config.layout.resume_value;
        match d {
            ResumeDelivery::None => {}
            ResumeDelivery::Value { header, payload } => out.extend([
                Inst::WorkerAddr,
                w(Instruction::I64Load(mem(rv, 3))),
                w(Instruction::LocalSet(header.0)),
                Inst::WorkerAddr,
                w(Instruction::I64Load(mem(rv + 8, 3))),
                w(Instruction::LocalSet(payload.0)),
            ]),
            ResumeDelivery::I64(l) => out.extend([
                Inst::WorkerAddr,
                w(Instruction::I64Load(mem(rv + 8, 3))),
                w(Instruction::LocalSet(l.0)),
            ]),
            ResumeDelivery::F64(l) => out.extend([
                Inst::WorkerAddr,
                w(Instruction::F64Load(mem(rv + 8, 3))),
                w(Instruction::LocalSet(l.0)),
            ]),
            ResumeDelivery::I32(l) => out.extend([
                Inst::WorkerAddr,
                w(Instruction::I32Load(mem(rv + 8, 2))),
                w(Instruction::LocalSet(l.0)),
            ]),
            ResumeDelivery::ToFrame(off) => {
                for half in [0, 8] {
                    out.extend([
                        w(Instruction::LocalGet(self.my())),
                        Inst::WorkerAddr,
                        w(Instruction::I64Load(mem(rv + half, 3))),
                        w(Instruction::I64Store(mem(off + half, 3))),
                    ]);
                }
            }
        }
    }

    /// Lowers `Inst::FrameAddr(off)` with constant-offset folding into an
    /// immediately following memory load instruction!
    fn lower_user_insts(&self, insts: &[Inst]) -> Vec<Inst> {
        let mut out = Vec::with_capacity(insts.len());
        let mut i = 0;
        while i < insts.len() {
            if matches!(insts[i], Inst::KeepAlive(..)) {
                i += 1;
                continue;
            }
            if let Inst::FrameAddr(off) = insts[i] {
                if let Some(Inst::Wasm(next_w)) = insts.get(i + 1)
                    && let Some(folded) = fold_load_offset(next_w, u64::from(off))
                {
                    out.push(w(Instruction::LocalGet(self.my())));
                    out.push(w(folded));
                    i += 2;
                    continue;
                }
                self.push_frame_addr(&mut out, off);
            } else {
                out.push(insts[i].clone());
            }
            i += 1;
        }
        out
    }

    fn push_call(
        &mut self,
        block_idx: usize,
        out: &mut Vec<Inst>,
        callee: &Callee,
        args: &[Operand],
        tail: bool,
    ) {
        for a in args {
            self.push_operand(block_idx, out, a);
        }
        match callee {
            Callee::Direct(id) => out.push(if tail {
                Inst::ReturnCall(*id)
            } else {
                Inst::Call(*id)
            }),
            Callee::Indirect { ty, index } => {
                self.push_operand(block_idx, out, index);
                out.push(if tail {
                    Inst::ReturnCallIndirect(*ty)
                } else {
                    Inst::CallIndirect(*ty)
                });
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn expand(
        &mut self,
        reachable: &[bool],
        sites: &[SiteInfo],
        has_frame: bool,
        has_resume: bool,
        num_landings: usize,
    ) -> Result<(), EmitError> {
        let f = self.f;
        let nb = f.blocks.len();
        for b in &f.blocks {
            let mut insts = self.lower_user_insts(&b.insts);
            insts.push(w(Instruction::Unreachable));
            self.blocks.push(PBlock {
                insts,
                term: PTerm::Exit,
            });
        }
        // Prologue block at index `nb`.
        self.new_block(vec![], PTerm::Exit);

        // Shared unwind exit: return zeros.
        let mut unwind_insts = Vec::new();
        for &t in &f.results {
            Self::push_zero(&mut unwind_insts, t);
        }
        unwind_insts.push(w(Instruction::Return));
        let unwind = self.new_block(unwind_insts, PTerm::Exit);

        let mut landings: Vec<usize> = vec![0; num_landings];
        let site_by_block: FxHashMap<usize, &SiteInfo> =
            sites.iter().map(|s| (s.block, s)).collect();

        for (bi, block) in f.blocks.iter().enumerate() {
            if !reachable[bi] {
                continue;
            }
            let Some(term) = &block.term else { continue };
            let mut insts = std::mem::take(&mut self.blocks[bi].insts);
            insts.pop(); // remove placeholder `unreachable`
            let pterm = match term {
                Terminator::Goto(t) => PTerm::Goto(t.index()),
                Terminator::Branch {
                    cond,
                    then_block,
                    else_block,
                } => {
                    if then_block == else_block {
                        PTerm::Goto(then_block.index())
                    } else {
                        PTerm::Branch {
                            cond: cond.0,
                            then_block: then_block.index(),
                            else_block: else_block.index(),
                        }
                    }
                }
                Terminator::Switch {
                    index,
                    targets,
                    default,
                } => PTerm::Switch {
                    index: index.0,
                    targets: targets.iter().map(|t| t.index()).collect(),
                    default: default.index(),
                },
                Terminator::Unreachable => {
                    insts.push(w(Instruction::Unreachable));
                    PTerm::Exit
                }
                Terminator::Return(ops) => {
                    for o in ops {
                        self.push_operand(bi, &mut insts, o);
                    }
                    insts.push(w(Instruction::Return));
                    PTerm::Exit
                }
                Terminator::TailCall { callee, args } => {
                    if f.abi == FunctionAbi::Baml && self.is_runtime_callee(callee) {
                        self.store_top_fp(bi, &mut insts, true);
                    }
                    self.push_call(bi, &mut insts, callee, args, true);
                    PTerm::Exit
                }
                Terminator::Safepoint(sc) => {
                    let site = site_by_block[&bi];
                    let eff = sc.effects;
                    if let Some(id) = site.id {
                        // Clean-in-slot: only spill dirty (unspilled / modified) locals!
                        self.spill_code(&mut insts, &site.dirty_spills);
                        insts.extend([
                            w(Instruction::LocalGet(self.my())),
                            Inst::SiteId(id),
                            w(Instruction::I32Store(mem(0, 2))),
                        ]);
                    }
                    if eff.is_site()
                        && f.abi == FunctionAbi::Baml
                        && self.is_runtime_callee(&sc.callee)
                    {
                        self.store_top_fp(bi, &mut insts, false);
                    }
                    self.push_call(bi, &mut insts, &sc.callee, &sc.args, false);
                    for r in sc.results.iter().rev() {
                        insts.push(w(Instruction::LocalSet(r.0)));
                    }
                    let next = sc.next.index();

                    if eff.may_suspend {
                        // 1. Separate resume landing (outside the normal loop SCC!):
                        //    deliver resume_value, reload ALL spills (refs + scalars),
                        //    check exception if may_throw, jump directly to next/exc.
                        if let Some(k) = site.landing {
                            let mut li = Vec::new();
                            self.delivery_code(&mut li, sc.resume);
                            self.reload_code(&mut li, &site.spills, &sc.results, false);
                            let land_term = match (eff.may_throw, sc.on_exception) {
                                (true, Some(exc)) => {
                                    let st = self.load_status(&mut li);
                                    PTerm::Branch {
                                        cond: st,
                                        then_block: exc.index(),
                                        else_block: next,
                                    }
                                }
                                _ => PTerm::Goto(next),
                            };
                            landings[k] = self.new_block(li, land_term);
                        }

                        // 2. Normal call return path: check suspend; if NOT suspended,
                        //    reload ONLY refs (if may_collect) — ZERO scalar reloads!
                        let st_local = self.load_status(&mut insts);
                        let c = self.cond_local();
                        insts.extend([
                            w(Instruction::LocalGet(st_local)),
                            w(Instruction::I32Const(STATUS_SUSPEND_MASK)),
                            w(Instruction::I32And),
                            w(Instruction::LocalSet(c)),
                        ]);
                        let mut normal_reload = Vec::new();
                        if eff.may_collect {
                            self.reload_code(&mut normal_reload, &site.spills, &sc.results, true);
                        }
                        let normal_term = match (eff.may_throw, sc.on_exception) {
                            (true, Some(exc)) => PTerm::Branch {
                                cond: st_local,
                                then_block: exc.index(),
                                else_block: next,
                            },
                            _ => PTerm::Goto(next),
                        };
                        let normal_blk = self.new_block(normal_reload, normal_term);
                        PTerm::Branch {
                            cond: c,
                            then_block: unwind,
                            else_block: normal_blk,
                        }
                    } else if eff.may_throw {
                        let st_local = self.load_status(&mut insts);
                        if eff.may_collect {
                            self.reload_code(&mut insts, &site.spills, &sc.results, true);
                        }
                        PTerm::Branch {
                            cond: st_local,
                            then_block: sc.on_exception.expect("validated").index(),
                            else_block: next,
                        }
                    } else {
                        if eff.may_collect {
                            self.reload_code(&mut insts, &site.spills, &sc.results, true);
                        }
                        PTerm::Goto(next)
                    }
                }
            };
            self.blocks[bi].insts = insts;
            self.blocks[bi].term = pterm;
        }

        // Prologue.
        let entry = f.entry.index();
        let my = self.my();
        let prologue_insts;
        let prologue_term;
        match (f.abi, has_frame) {
            (FunctionAbi::Raw, _) => {
                prologue_insts = vec![];
                prologue_term = PTerm::Goto(entry);
            }
            (FunctionAbi::Baml, false) => {
                let fp = f.fp.expect("BAML functions have fp").0;
                prologue_insts = vec![w(Instruction::LocalGet(fp)), w(Instruction::LocalSet(my))];
                prologue_term = PTerm::Goto(entry);
            }
            (FunctionAbi::Baml, true) => {
                let fp = f.fp.expect("BAML functions have fp").0;
                let c = self.cond_local();
                let mut limit = self.ctx.config.layout.stack_floor;
                let overflow_target = match f.overflow {
                    None => {
                        return Err(EmitError::InvalidIr {
                            function: f.name.clone(),
                            block: 0,
                            message: "function with frame missing OverflowAction".into(),
                        });
                    }
                    Some(OverflowAction::Block(b)) => b.index(),
                    Some(
                        a @ (OverflowAction::CallAndReturn(imp)
                        | OverflowAction::CallWithWorkerAndReturn(imp)
                        | OverflowAction::SuspendOrCall { overflow: imp, .. }),
                    ) => {
                        let with_worker = !matches!(a, OverflowAction::CallAndReturn(_));
                        let mut ov = vec![
                            Inst::WorkerAddr,
                            w(Instruction::LocalGet(fp)),
                            w(Instruction::I32Store(mem(self.ctx.config.layout.top_fp, 2))),
                        ];
                        if with_worker {
                            ov.push(Inst::WorkerAddr);
                        }
                        ov.push(Inst::Call(imp));
                        if with_worker && self.ctx.func_results[imp.0 as usize] == 1 {
                            ov.push(w(Instruction::Drop));
                        }
                        for &t in &f.results {
                            Self::push_zero(&mut ov, t);
                        }
                        ov.push(w(Instruction::Return));
                        let raise = self.new_block(ov, PTerm::Exit);
                        if let OverflowAction::SuspendOrCall { suspend, .. } = a {
                            limit = self.ctx.config.layout.stack_limit;
                            let below_floor =
                                self.frame_below(self.ctx.config.layout.stack_floor, fp, c);
                            self.new_block(
                                below_floor,
                                PTerm::Branch {
                                    cond: c,
                                    then_block: raise,
                                    else_block: suspend.index(),
                                },
                            )
                        } else {
                            raise
                        }
                    }
                };

                // Overflow-safe stack check:
                //   my = fp - frame_size;
                //   overflow = (my <u limit) | (my >u fp);
                let alloc_block_idx = if has_resume { self.blocks.len() } else { nb };
                let mut alloc_insts = vec![
                    w(Instruction::LocalGet(fp)),
                    w(Instruction::I32Const(self.frame_size.cast_signed())),
                    w(Instruction::I32Sub),
                    w(Instruction::LocalSet(my)),
                ];
                alloc_insts.extend(self.frame_below(limit, fp, c));
                self.frame_patches.push(FramePatch {
                    block: alloc_block_idx,
                    inst: 1,
                    is_add: false,
                });
                let alloc_term = PTerm::Branch {
                    cond: c,
                    then_block: overflow_target,
                    else_block: entry,
                };
                if has_resume {
                    let alloc = self.new_block(alloc_insts, alloc_term);
                    debug_assert_eq!(alloc, alloc_block_idx);
                    let trap = self.new_block(vec![w(Instruction::Unreachable)], PTerm::Exit);
                    let dispatch = self.new_block(
                        vec![
                            w(Instruction::LocalGet(fp)),
                            w(Instruction::I32Const(-2)),
                            w(Instruction::I32And),
                            w(Instruction::LocalTee(my)),
                            w(Instruction::I32Load(mem(0, 2))),
                            Inst::SiteId(self.ctx.first_site_id),
                            w(Instruction::I32Sub),
                            w(Instruction::LocalSet(c)),
                        ],
                        PTerm::Switch {
                            index: c,
                            targets: landings,
                            default: trap,
                        },
                    );
                    prologue_insts = vec![
                        w(Instruction::LocalGet(fp)),
                        w(Instruction::I32Const(1)),
                        w(Instruction::I32And),
                        w(Instruction::LocalSet(c)),
                    ];
                    prologue_term = PTerm::Branch {
                        cond: c,
                        then_block: dispatch,
                        else_block: alloc,
                    };
                } else {
                    prologue_insts = alloc_insts;
                    prologue_term = alloc_term;
                }
            }
        }
        self.blocks[nb] = PBlock {
            insts: prologue_insts,
            term: prologue_term,
        };
        Ok(())
    }
}

fn fold_load_offset(inst: &Instruction<'static>, extra: u64) -> Option<Instruction<'static>> {
    let add = |mut m: MemArg| -> Option<MemArg> {
        m.offset = m.offset.checked_add(extra)?;
        Some(m)
    };
    Some(match *inst {
        Instruction::I32Load(m) => Instruction::I32Load(add(m)?),
        Instruction::I64Load(m) => Instruction::I64Load(add(m)?),
        Instruction::F32Load(m) => Instruction::F32Load(add(m)?),
        Instruction::F64Load(m) => Instruction::F64Load(add(m)?),
        Instruction::I32Load8S(m) => Instruction::I32Load8S(add(m)?),
        Instruction::I32Load8U(m) => Instruction::I32Load8U(add(m)?),
        Instruction::I32Load16S(m) => Instruction::I32Load16S(add(m)?),
        Instruction::I32Load16U(m) => Instruction::I32Load16U(add(m)?),
        _ => return None,
    })
}

/// Builds the body of a resume thunk `(my: i32)` for a BAML function.
pub(crate) fn thunk_body(
    target: FuncId,
    wasm_params: &[ValType],
    results: &[ValType],
    result_box: ResultBox,
    config: &RuntimeConfig,
) -> (Vec<ValType>, Vec<Inst>) {
    let rv = config.layout.resume_value;
    let mut locals = Vec::new();
    let mut out = vec![
        w(Instruction::LocalGet(0)),
        w(Instruction::I32Const(1)),
        w(Instruction::I32Or),
    ];
    for &t in &wasm_params[1..] {
        Expander::push_zero(&mut out, t);
    }
    out.push(Inst::Call(target));
    let store_pair = |out: &mut Vec<Inst>, locals: &mut Vec<ValType>| {
        locals.push(ValType::I64);
        locals.push(ValType::I64);
        let h = 1;
        let p = 2;
        out.extend([
            w(Instruction::LocalSet(p)),
            w(Instruction::LocalSet(h)),
            Inst::WorkerAddr,
            w(Instruction::LocalGet(h)),
            w(Instruction::I64Store(mem(rv, 3))),
            Inst::WorkerAddr,
            w(Instruction::LocalGet(p)),
            w(Instruction::I64Store(mem(rv + 8, 3))),
        ]);
    };
    match result_box {
        ResultBox::None => {
            for _ in results {
                out.push(w(Instruction::Drop));
            }
        }
        ResultBox::Value => store_pair(&mut out, &mut locals),
        ResultBox::Call(boxer) => {
            out.push(Inst::Call(boxer));
            store_pair(&mut out, &mut locals);
        }
        ResultBox::ScalarWithHeader(header) => {
            let t = results.first().copied().unwrap_or(ValType::I64);
            locals.push(t);
            out.push(w(Instruction::LocalSet(1)));
            out.extend([
                Inst::WorkerAddr,
                w(Instruction::I64Const(header)),
                w(Instruction::I64Store(mem(rv, 3))),
                Inst::WorkerAddr,
                w(Instruction::LocalGet(1)),
            ]);
            match t {
                ValType::I32 => out.push(w(Instruction::I64ExtendI32U)),
                ValType::F32 => out.extend([
                    w(Instruction::I32ReinterpretF32),
                    w(Instruction::I64ExtendI32U),
                ]),
                ValType::F64 => out.push(w(Instruction::I64ReinterpretF64)),
                _ => {}
            }
            out.push(w(Instruction::I64Store(mem(rv + 8, 3))));
        }
    }
    (locals, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Callee, Effects, FuncId, FunctionAbi, ResumeDelivery, SafepointCall};

    #[test]
    fn keep_alive_keeps_boxed_pair_live_across_safepoint() {
        let make_func = |with_keep_alive: bool| {
            let mut func = Function::new("keep_alive_test", FunctionAbi::Baml, &[], &[]);
            let val = func.new_value_local();
            let b0 = func.entry;
            let b1 = func.new_block();

            func.push(b0, Inst::Wasm(Instruction::I64Const(0)));
            func.push(b0, Inst::Wasm(Instruction::LocalSet(val.header.0)));
            func.push(b0, Inst::Wasm(Instruction::I64Const(0)));
            func.push(b0, Inst::Wasm(Instruction::LocalSet(val.payload.0)));
            func.terminate(
                b0,
                Terminator::Safepoint(Box::new(SafepointCall {
                    callee: Callee::Direct(FuncId(1)),
                    args: vec![],
                    results: vec![],
                    effects: Effects::ALL,
                    resume: ResumeDelivery::None,
                    next: b1,
                    on_exception: None,
                })),
            );

            if with_keep_alive {
                func.push(b1, Inst::KeepAlive(val.header, val.payload));
            }
            func.terminate(b1, Terminator::Return(vec![]));
            (func, val)
        };

        let (without_fn, val_no) = make_func(false);
        let (_, live_out_no) = compute_liveness(&without_fn, &[true, true]);
        assert!(
            !live_out_no[0].contains(val_no.header.0 as usize)
                && !live_out_no[0].contains(val_no.payload.0 as usize),
            "without KeepAlive, dead boxed locals must not be live across the safepoint"
        );

        let (with_fn, val_yes) = make_func(true);
        let (_, live_out_yes) = compute_liveness(&with_fn, &[true, true]);
        assert!(
            live_out_yes[0].contains(val_yes.header.0 as usize)
                && live_out_yes[0].contains(val_yes.payload.0 as usize),
            "KeepAlive must keep boxed (header, payload) live across the preceding safepoint"
        );
    }
}
