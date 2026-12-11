//! Site and frame planning: turns safepoint terminators into plain wasm.
//!
//! For one [`Function`] this pass
//!
//! 1. validates the IR,
//! 2. computes liveness over wasm locals,
//! 3. decides, for each site, which locals to spill (references always,
//!    scalars only at suspendable sites) and rejects derived pointers live
//!    across a site,
//! 4. assigns spill slots and the frame size,
//! 5. assigns site ids (suspendable sites first, so the resume dispatch is a
//!    dense `br_table`),
//! 6. expands each safepoint into spills, the site store, the `top_fp` store,
//!    the call, the status checks, and reloads, and adds the prologue, the
//!    resume dispatch, the resume landings, and the shared unwind exit.
//!
//! The result is a [`PlannedFunction`]: a CFG whose terminators are plain
//! jumps, ready for [`crate::structure`].

use wasm_encoder::{Instruction, MemArg, ValType};

use crate::{
    config::{RuntimeConfig, STATUS_SUSPEND_MASK},
    error::EmitError,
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
    /// The block's instructions end in `return`, `return_call*`, or
    /// `unreachable`.
    Exit,
}

impl PTerm {
    pub(crate) fn successors(&self) -> Vec<usize> {
        match self {
            PTerm::Goto(b) => vec![*b],
            PTerm::Branch {
                then_block,
                else_block,
                ..
            } => vec![*then_block, *else_block],
            PTerm::Switch {
                targets, default, ..
            } => {
                let mut v = targets.clone();
                v.push(*default);
                v
            }
            PTerm::Exit => vec![],
        }
    }

    pub(crate) fn replace_target(&mut self, from: usize, to: usize) {
        self.map_targets(|b| if b == from { to } else { b });
    }

    pub(crate) fn map_targets(&mut self, f: impl Fn(usize) -> usize) {
        match self {
            PTerm::Goto(b) => *b = f(*b),
            PTerm::Branch {
                then_block,
                else_block,
                ..
            } => {
                *then_block = f(*then_block);
                *else_block = f(*else_block);
            }
            PTerm::Switch {
                targets, default, ..
            } => {
                for t in targets.iter_mut() {
                    *t = f(*t);
                }
                *default = f(*default);
            }
            PTerm::Exit => {}
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PBlock {
    pub(crate) insts: Vec<Inst>,
    pub(crate) term: PTerm,
}

/// A function after planning.
#[derive(Clone, Debug)]
pub(crate) struct PlannedFunction {
    pub(crate) name: String,
    /// Types of all locals; the first `num_params` are parameters.
    pub(crate) local_types: Vec<ValType>,
    pub(crate) num_params: u32,
    pub(crate) blocks: Vec<PBlock>,
    pub(crate) entry: usize,
    pub(crate) frame_size: u32,
    /// Entries for site ids `first_site_id ..`.
    pub(crate) sites: Vec<SiteEntry>,
}

/// Inputs from the module that planning one function needs.
pub(crate) struct PlanCtx<'a> {
    pub(crate) config: &'a RuntimeConfig,
    /// Whether each `FuncId` is an import.
    pub(crate) func_is_import: &'a [bool],
    /// Number of wasm results of each `FuncId`.
    pub(crate) func_results: &'a [usize],
    /// The id of this function's first site.
    pub(crate) first_site_id: u32,
    /// This function's resume thunk's table index, if it has one.
    pub(crate) thunk_table_index: u32,
}

/// Whether a function will have suspendable sites with resume landings.
pub(crate) fn needs_resume_thunk(f: &Function) -> bool {
    f.abi == FunctionAbi::Baml
        && reachable_blocks(f).iter().any(|&b| {
            matches!(&f.blocks[b].term, Some(Terminator::Safepoint(s)) if s.effects.may_suspend)
        })
}

fn reachable_blocks(f: &Function) -> Vec<usize> {
    let mut seen = vec![false; f.blocks.len()];
    // The overflow block is entered from the prologue.
    let mut stack = vec![f.entry.index()];
    if let Some(OverflowAction::Block(b)) = f.overflow {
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

/// A spilled entity: a `Value` pair (keyed by its header local), or a single
/// raw reference or scalar local.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Spill {
    Value { header: u32, payload: u32 },
    Raw(u32),
    Scalar(u32),
}

struct SiteInfo {
    block: usize,
    call: SafepointCall,
    spills: Vec<Spill>,
    /// Site id, if this site stores one (it is a site and the function has
    /// a frame).
    id: Option<u32>,
    /// Position among the suspendable sites, if it has a resume landing.
    landing: Option<usize>,
}

struct Planner<'a, 'c> {
    f: &'a Function,
    ctx: &'a PlanCtx<'c>,
}

impl Planner<'_, '_> {
    fn err(&self, block: usize, message: impl Into<String>) -> EmitError {
        EmitError::InvalidIr {
            function: self.f.name.clone(),
            block,
            message: message.into(),
        }
    }

    fn check_local(&self, block: usize, l: LocalId) -> Result<(), EmitError> {
        if (l.0 as usize) < self.f.locals.len() {
            Ok(())
        } else {
            Err(self.err(block, format!("local {} does not exist", l.0)))
        }
    }

    fn check_block(&self, block: usize, b: BlockId) -> Result<(), EmitError> {
        if b.index() < self.f.blocks.len() {
            Ok(())
        } else {
            Err(self.err(block, format!("target block {} does not exist", b.0)))
        }
    }

    fn check_operand(&self, block: usize, o: &Operand) -> Result<(), EmitError> {
        match o {
            Operand::Local(l) => {
                self.check_local(block, *l)?;
                self.check_not_fp(block, *l)
            }
            Operand::FrameAddr(off) => self.check_frame_addr(block, *off),
            _ => Ok(()),
        }
    }

    /// In resume mode `fp` has its low bit set, so it may not be read as a
    /// value; `Operand::IncomingFp` and the frame local give the real one.
    fn check_not_fp(&self, block: usize, l: LocalId) -> Result<(), EmitError> {
        if self.f.fp == Some(l) {
            Err(self.err(
                block,
                "reads fp; use Operand::IncomingFp or the frame local",
            ))
        } else {
            Ok(())
        }
    }

    /// A frame address is `my` itself (a callee's `fp`) or lies in the
    /// scratch space from `Function::reserve_scratch`. Anything else would
    /// address the frame header, spill slots, or, in a function without a
    /// frame, the caller's frame.
    fn check_frame_addr(&self, block: usize, off: u32) -> Result<(), EmitError> {
        let f = self.f;
        if off == 0 || (f.has_scratch() && (FRAME_HEADER_SIZE..=f.scratch_end).contains(&off)) {
            Ok(())
        } else {
            Err(self.err(
                block,
                format!(
                    "frame address {off} is outside the reserved scratch space [{FRAME_HEADER_SIZE}, {})",
                    f.scratch_end
                ),
            ))
        }
    }

    fn check_callee(&self, block: usize, c: &Callee) -> Result<(), EmitError> {
        match c {
            Callee::Direct(id) => {
                if (id.0 as usize) < self.ctx.func_is_import.len() {
                    Ok(())
                } else {
                    Err(self.err(block, format!("function {} does not exist", id.0)))
                }
            }
            Callee::Indirect { index, .. } => self.check_operand(block, index),
        }
    }

    fn validate(&self, reachable: &[usize]) -> Result<(), EmitError> {
        let f = self.f;
        for &b in reachable {
            let block = &f.blocks[b];
            for inst in &block.insts {
                match inst {
                    Inst::Wasm(i) => match i {
                        Instruction::LocalGet(l) => {
                            self.check_local(b, LocalId(*l))?;
                            if f.fp == Some(LocalId(*l)) {
                                // In resume mode `fp` has its low bit set.
                                return Err(self.err(
                                    b,
                                    "reads fp; use Operand::IncomingFp or the frame local",
                                ));
                            }
                        }
                        Instruction::LocalSet(l) | Instruction::LocalTee(l) => {
                            self.check_local(b, LocalId(*l))?;
                            let d = &f.locals[*l as usize];
                            if d.class == LocalClass::FramePointer && f.abi == FunctionAbi::Baml {
                                return Err(self.err(b, "writes to fp or the frame local"));
                            }
                        }
                        Instruction::Block(_)
                        | Instruction::Loop(_)
                        | Instruction::If(_)
                        | Instruction::Else
                        | Instruction::End
                        | Instruction::Br(_)
                        | Instruction::BrIf(_)
                        | Instruction::BrTable(..)
                        | Instruction::Return
                        | Instruction::Call(_)
                        | Instruction::CallIndirect { .. }
                        | Instruction::ReturnCall(_)
                        | Instruction::ReturnCallIndirect { .. }
                        | Instruction::CallRef(_)
                        | Instruction::ReturnCallRef(_)
                        | Instruction::Try(_)
                        | Instruction::TryTable(..)
                        | Instruction::Throw(_)
                        | Instruction::ThrowRef
                        | Instruction::Rethrow(_)
                        | Instruction::Delegate(_)
                        | Instruction::Catch(_)
                        | Instruction::CatchAll => {
                            return Err(self.err(
                                b,
                                format!(
                                    "control instruction {i:?} inside a block; use a terminator"
                                ),
                            ));
                        }
                        _ => {}
                    },
                    Inst::ReturnCall(_) | Inst::ReturnCallIndirect(_) => {
                        return Err(
                            self.err(b, "return_call inside a block; use Terminator::TailCall")
                        );
                    }
                    Inst::Call(id) | Inst::FuncTableIndex(id) => {
                        self.check_callee(b, &Callee::Direct(*id))?;
                    }
                    Inst::FrameAddr(off) => self.check_frame_addr(b, *off)?,
                    Inst::CallIndirect(_) | Inst::WorkerAddr => {}
                }
            }
            let Some(term) = &block.term else {
                return Err(self.err(b, "block has no terminator"));
            };
            for s in term.successors() {
                self.check_block(b, s)?;
            }
            match term {
                Terminator::Goto(_) | Terminator::Unreachable => {}
                Terminator::Branch { cond, .. } => {
                    self.check_local(b, *cond)?;
                    self.check_not_fp(b, *cond)?;
                    if f.local_type(*cond) != ValType::I32 {
                        return Err(self.err(b, "branch condition is not an i32 local"));
                    }
                }
                Terminator::Switch { index, .. } => {
                    self.check_local(b, *index)?;
                    self.check_not_fp(b, *index)?;
                    if f.local_type(*index) != ValType::I32 {
                        return Err(self.err(b, "switch index is not an i32 local"));
                    }
                }
                Terminator::Return(ops) => {
                    for o in ops {
                        self.check_operand(b, o)?;
                    }
                }
                Terminator::TailCall { callee, args } => {
                    self.check_callee(b, callee)?;
                    for o in args {
                        self.check_operand(b, o)?;
                    }
                }
                Terminator::Safepoint(sc) => self.validate_safepoint(b, sc)?,
            }
        }
        Ok(())
    }

    fn validate_safepoint(&self, blk: usize, sc: &SafepointCall) -> Result<(), EmitError> {
        let func = self.f;
        self.check_callee(blk, &sc.callee)?;
        for o in &sc.args {
            self.check_operand(blk, o)?;
        }
        for (i, r) in sc.results.iter().enumerate() {
            self.check_local(blk, *r)?;
            if sc.results[..i].contains(r) {
                return Err(self.err(blk, "a local receives two results of one call"));
            }
            if func.local_class(*r) == LocalClass::FramePointer {
                return Err(self.err(blk, "a call result is written to fp or the frame local"));
            }
        }
        if sc.effects.may_throw && sc.on_exception.is_none() {
            return Err(self.err(blk, "may_throw call without an exception target"));
        }
        if sc.effects.may_suspend {
            let delivered = sc.resume.locals();
            for l in &delivered {
                self.check_local(blk, *l)?;
            }
            let mut a = delivered;
            let mut r = sc.results.clone();
            a.sort_unstable();
            r.sort_unstable();
            if a != r {
                return Err(self.err(
                    blk,
                    "resume delivery must write exactly the call's result locals",
                ));
            }
            let want = |l: LocalId, t: ValType| -> Result<(), EmitError> {
                if func.local_type(l) == t {
                    Ok(())
                } else {
                    Err(self.err(blk, format!("resume delivery local {} is not {t:?}", l.0)))
                }
            };
            match sc.resume {
                ResumeDelivery::None => {}
                ResumeDelivery::ToFrame(off) => {
                    let end = off.checked_add(16);
                    if off < FRAME_HEADER_SIZE || end.is_none_or(|e| e > func.scratch_end) {
                        return Err(self.err(
                            blk,
                            format!(
                                "ToFrame({off}) does not lie in the reserved scratch space [{FRAME_HEADER_SIZE}, {})",
                                func.scratch_end
                            ),
                        ));
                    }
                }
                ResumeDelivery::Value { header, payload } => {
                    want(header, ValType::I64)?;
                    want(payload, ValType::I64)?;
                }
                ResumeDelivery::I64(l) => want(l, ValType::I64)?,
                ResumeDelivery::F64(l) => want(l, ValType::F64)?,
                ResumeDelivery::I32(l) => want(l, ValType::I32)?,
            }
        }
        Ok(())
    }
}

/// Locals used and defined by a block, for liveness.
fn block_transfer(f: &Function, b: usize, n: usize) -> (BitSet, BitSet) {
    // Backward scan: `gen` = used before any def, `kill` = defined.
    let mut gen_set = BitSet::new(n);
    let mut kill = BitSet::new(n);
    let tracked = |l: u32| f.locals[l as usize].class != LocalClass::FramePointer;
    let use_op = |o: &Operand, gen_set: &mut BitSet| {
        if let Operand::Local(l) = o {
            if tracked(l.0) {
                gen_set.insert(l.0 as usize);
            }
        }
    };
    let block = &f.blocks[b];
    match block.term.as_ref() {
        Some(Terminator::Branch { cond, .. }) => gen_set.insert(cond.0 as usize),
        Some(Terminator::Switch { index, .. }) => gen_set.insert(index.0 as usize),
        Some(Terminator::Return(ops)) => ops.iter().for_each(|o| use_op(o, &mut gen_set)),
        Some(Terminator::TailCall { callee, args }) => {
            for o in args {
                use_op(o, &mut gen_set);
            }
            if let Callee::Indirect { index, .. } = callee {
                use_op(index, &mut gen_set);
            }
        }
        Some(Terminator::Safepoint(sc)) => {
            // Results are defined after the arguments are used.
            for r in &sc.results {
                kill.insert(r.0 as usize);
            }
            sc.args.iter().for_each(|o| use_op(o, &mut gen_set));
            if let Callee::Indirect { index, .. } = &sc.callee {
                use_op(index, &mut gen_set);
            }
        }
        Some(Terminator::Goto(_) | Terminator::Unreachable) | None => {}
    }
    for inst in block.insts.iter().rev() {
        if let Inst::Wasm(i) = inst {
            match i {
                Instruction::LocalGet(l) if tracked(*l) => {
                    gen_set.insert(*l as usize);
                }
                Instruction::LocalSet(l) | Instruction::LocalTee(l) if tracked(*l) => {
                    gen_set.remove(*l as usize);
                    kill.insert(*l as usize);
                }
                _ => {}
            }
        }
    }
    (gen_set, kill)
}

/// Live-in sets per block (indexed by block; unreachable blocks are empty).
fn liveness(f: &Function, reachable: &[usize]) -> Vec<BitSet> {
    let n = f.locals.len();
    let nb = f.blocks.len();
    let mut transfer: Vec<Option<(BitSet, BitSet)>> = vec![None; nb];
    for &b in reachable {
        transfer[b] = Some(block_transfer(f, b, n));
    }
    let mut live_in = vec![BitSet::new(n); nb];
    let mut changed = true;
    while changed {
        changed = false;
        for &b in reachable.iter().rev() {
            let mut out = BitSet::new(n);
            for s in f.blocks[b]
                .term
                .as_ref()
                .map(Terminator::successors)
                .unwrap_or_default()
            {
                out.union_with(&live_in[s.index()]);
            }
            let (gen_set, kill) = transfer[b].as_ref().expect("reachable block has transfer");
            // in = gen | (out - kill)
            let mut inn = out;
            for k in kill.iter() {
                inn.remove(k);
            }
            inn.union_with(gen_set);
            if inn != live_in[b] {
                live_in[b] = inn;
                changed = true;
            }
        }
    }
    live_in
}

/// The overflow block runs with `my` below `worker.stack_limit`, so no
/// block reachable from it may be a site: the site id store and the spills
/// would write outside the task stack.
fn check_overflow_block(f: &Function) -> Result<(), EmitError> {
    let Some(OverflowAction::Block(start)) = f.overflow else {
        return Ok(());
    };
    let mut seen = vec![false; f.blocks.len()];
    let mut stack = vec![start.index()];
    while let Some(b) = stack.pop() {
        if b >= seen.len() || seen[b] {
            continue;
        }
        seen[b] = true;
        match &f.blocks[b].term {
            Some(Terminator::Safepoint(sc)) if sc.effects.is_site() => {
                return Err(EmitError::InvalidIr {
                    function: f.name.clone(),
                    block: b,
                    message: "a site is reachable from the stack-overflow block".into(),
                });
            }
            Some(t) => stack.extend(t.successors().iter().map(|s| s.index())),
            None => {}
        }
    }
    Ok(())
}

/// Plans one function.
pub(crate) fn plan_function(f: &Function, ctx: &PlanCtx<'_>) -> Result<PlannedFunction, EmitError> {
    let p = Planner { f, ctx };
    let reachable = reachable_blocks(f);
    p.validate(&reachable)?;
    if f.abi == FunctionAbi::Raw && f.has_scratch() {
        return Err(EmitError::FrameInRawFunction {
            function: f.name.clone(),
            reason: "scratch space reserved".into(),
        });
    }

    check_overflow_block(f)?;
    let live_in = liveness(f, &reachable);

    // Collect sites and their spill sets.
    let mut sites: Vec<SiteInfo> = Vec::new();
    for &b in &reachable {
        let Some(Terminator::Safepoint(sc)) = &f.blocks[b].term else {
            continue;
        };
        let mut spills = Vec::new();
        if sc.effects.is_site() {
            let mut across = live_in[sc.next.index()].clone();
            if let Some(e) = sc.on_exception {
                across.union_with(&live_in[e.index()]);
            }
            for r in &sc.results {
                across.remove(r.0 as usize);
            }
            for l in across.iter() {
                let d = &f.locals[l];
                match d.class {
                    LocalClass::FramePointer => {}
                    LocalClass::Derived => {
                        return Err(EmitError::DerivedLiveAcrossSite {
                            function: f.name.clone(),
                            local: to_u32(l),
                            block: b,
                        });
                    }
                    LocalClass::ValueHeader | LocalClass::ValuePayload => {
                        let partner = d.partner.expect("value halves are paired").0;
                        let (header, payload) = if d.class == LocalClass::ValueHeader {
                            (to_u32(l), partner)
                        } else {
                            (partner, to_u32(l))
                        };
                        let s = Spill::Value { header, payload };
                        if !spills.contains(&s) {
                            spills.push(s);
                        }
                    }
                    LocalClass::RawRef => spills.push(Spill::Raw(to_u32(l))),
                    LocalClass::Scalar => {
                        if sc.effects.may_suspend {
                            spills.push(Spill::Scalar(to_u32(l)));
                        }
                    }
                }
            }
            spills.sort_unstable();
        }
        sites.push(SiteInfo {
            block: b,
            call: (**sc).clone(),
            spills,
            id: None,
            landing: None,
        });
    }

    // Frame decision.
    let any_spill = sites.iter().any(|s| !s.spills.is_empty());
    let any_suspend = sites.iter().any(|s| s.call.effects.may_suspend);
    let any_site = sites.iter().any(|s| s.call.effects.is_site());
    let has_frame = match f.abi {
        FunctionAbi::Baml => {
            f.has_scratch()
                || any_spill
                || any_suspend
                || (ctx.config.frame_for_every_call && any_site)
        }
        FunctionAbi::Raw => {
            if any_spill {
                return Err(EmitError::FrameInRawFunction {
                    function: f.name.clone(),
                    reason: "a local is live across a safepoint".into(),
                });
            }
            false
        }
    };
    let has_resume = has_frame && any_suspend;
    if has_resume != needs_resume_thunk(f) {
        return Err(EmitError::Internal {
            function: f.name.clone(),
            message: "resume thunk decision disagrees with planning".into(),
        });
    }

    // Spill slots: one fixed slot per spilled local. Layout from `my`:
    // [0, 16) header (site id, reserved, one free 8-byte slot at 8),
    // [16, scratch_end) scratch, then 16-byte Value slots, then 8-byte slots.
    let slots = assign_slots(f, &sites, ctx.config.engine_stack_charge);

    // Site ids: suspendable sites first, in block order.
    let mut next_id = ctx.first_site_id;
    let mut num_landings = 0;
    if has_frame {
        for s in sites.iter_mut().filter(|s| s.call.effects.may_suspend) {
            s.id = Some(next_id);
            s.landing = Some(num_landings);
            // Wraps only for bases that `ModuleBuilder::finish` rejects.
            next_id = next_id.wrapping_add(1);
            num_landings += 1;
        }
        for s in sites
            .iter_mut()
            .filter(|s| s.call.effects.is_site() && !s.call.effects.may_suspend)
        {
            s.id = Some(next_id);
            // Wraps only for bases that `ModuleBuilder::finish` rejects.
            next_id = next_id.wrapping_add(1);
        }
    }
    let mut site_entries: Vec<(u32, SiteEntry)> = sites
        .iter()
        .filter_map(|s| {
            let id = s.id?;
            let mut refs: Vec<RefSlot> = s
                .spills
                .iter()
                .filter_map(|sp| match sp {
                    Spill::Value { header, .. } => Some(RefSlot {
                        offset: slots.offset_of(*header),
                        kind: RefKind::Value,
                    }),
                    Spill::Raw(l) => Some(RefSlot {
                        offset: slots.offset_of(*l),
                        kind: RefKind::RawPtr,
                    }),
                    Spill::Scalar(_) => None,
                })
                .collect();
            refs.sort_by_key(|r| r.offset);
            Some((
                id,
                SiteEntry {
                    frame_size: slots.frame_size,
                    thunk_table_index: if s.call.effects.may_suspend {
                        ctx.thunk_table_index
                    } else {
                        0
                    },
                    refs,
                },
            ))
        })
        .collect();
    site_entries.sort_by_key(|(id, _)| *id);

    let mut x = Expander {
        f,
        ctx,
        frame_size: if has_frame { slots.frame_size } else { 0 },
        local_types: f.locals.iter().map(|d| d.ty).collect(),
        blocks: Vec::new(),
        status_local: None,
        cond_local: None,
        slots: &slots,
    };
    let mut is_reachable = vec![false; f.blocks.len()];
    for &b in &reachable {
        is_reachable[b] = true;
    }
    x.expand(&is_reachable, &sites, has_frame, has_resume, num_landings)?;
    let entry = x.entry_block();

    Ok(PlannedFunction {
        name: f.name.clone(),
        num_params: f.num_wasm_params,
        local_types: x.local_types,
        entry,
        blocks: x.blocks,
        frame_size: if has_frame { slots.frame_size } else { 0 },
        sites: site_entries.into_iter().map(|(_, e)| e).collect(),
    })
}

struct Slots {
    /// Slot offset per local (the header's offset for a `Value` pair).
    offsets: Vec<Option<u32>>,
    frame_size: u32,
}

impl Slots {
    fn offset_of(&self, l: u32) -> u32 {
        self.offsets[l as usize].expect("spilled local has a slot")
    }
}

/// Assigns one fixed slot per spilled local. Kept separate so a smarter
/// allocator (slot sharing by interference) can replace it.
fn assign_slots(f: &Function, sites: &[SiteInfo], engine_charge: bool) -> Slots {
    let mut values: Vec<u32> = Vec::new();
    let mut eights: Vec<u32> = Vec::new();
    for s in sites {
        for sp in &s.spills {
            match *sp {
                Spill::Value { header, .. } => values.push(header),
                Spill::Raw(l) | Spill::Scalar(l) => eights.push(l),
            }
        }
    }
    values.sort_unstable();
    values.dedup();
    eights.sort_unstable();
    eights.dedup();
    let mut offsets = vec![None; f.locals.len()];
    let mut cursor = f.scratch_end.next_multiple_of(16);
    for v in values {
        offsets[v as usize] = Some(cursor);
        cursor += 16;
    }
    let mut eights = eights.into_iter();
    if let Some(first) = eights.next() {
        // The free word in the frame header.
        offsets[first as usize] = Some(8);
    }
    for l in eights {
        offsets[l as usize] = Some(cursor);
        cursor += 8;
    }
    Slots {
        offsets,
        frame_size: cursor.next_multiple_of(16).max(FRAME_HEADER_SIZE)
            + if engine_charge {
                engine_frame_charge(f.locals.len())
            } else {
                0
            },
    }
}

/// Bytes of the wasm engine's own call stack that a BAML frame costs, per
/// wasm local of the function.
///
/// A baseline compiler (V8's Liftoff) gives every wasm local a stack slot, so
/// a BAML call costs the engine 8 to 10 bytes per local plus a fixed
/// overhead, independent of the linear-memory frame. The engine's stack is
/// about 1 MB in Node and browsers and overflowing it traps the module, while
/// the task stack check raises a catchable `StackOverflow`. Part of the engine
/// cost is charged to the linear-memory frame (as unused padding above the
/// spill slots) so that the task stack bounds the engine stack too. See
/// `WASM_BACKEND.md`, "Linear-memory frames".
pub const ENGINE_BYTES_PER_LOCAL: u32 = 10;

/// Fixed part of the engine cost of a frame: the engine's frame header, a
/// trampoline frame between caller and callee on indirect calls, and
/// operand-stack spills.
pub const ENGINE_FRAME_BASE: u32 = 128;

/// Engine stack bytes that BAML frames may use when the task stack is the
/// default 256 KiB: half of the engine stack, leaving the rest to the host,
/// the runtime, and engines with smaller stacks.
pub const ENGINE_STACK_BUDGET: u32 = 512 * 1024;

/// The default task stack size (`bex2_scheduler::DEFAULT_TASK_STACK_USABLE`).
const DEFAULT_TASK_STACK: u32 = 256 * 1024;

/// The engine stack charge of a function with `locals` wasm locals: its
/// engine cost scaled by `DEFAULT_TASK_STACK / ENGINE_STACK_BUDGET`, a
/// multiple of 16. With the default task stack, BAML frames use at most
/// [`ENGINE_STACK_BUDGET`] bytes of engine stack; a larger configured task
/// stack raises that bound proportionally.
pub fn engine_frame_charge(locals: usize) -> u32 {
    let locals = u32::try_from(locals).unwrap_or(u32::MAX);
    let cost = ENGINE_FRAME_BASE.saturating_add(locals.saturating_mul(ENGINE_BYTES_PER_LOCAL));
    let scaled = u64::from(cost) * u64::from(DEFAULT_TASK_STACK) / u64::from(ENGINE_STACK_BUDGET);
    u32::try_from(scaled)
        .unwrap_or(u32::MAX)
        .next_multiple_of(16)
}

struct Expander<'a, 'c> {
    f: &'a Function,
    ctx: &'a PlanCtx<'c>,
    frame_size: u32,
    local_types: Vec<ValType>,
    blocks: Vec<PBlock>,
    status_local: Option<u32>,
    cond_local: Option<u32>,
    slots: &'a Slots,
}

impl Expander<'_, '_> {
    fn my(&self) -> u32 {
        self.f.my.0
    }

    fn new_block(&mut self, insts: Vec<Inst>, term: PTerm) -> usize {
        self.blocks.push(PBlock { insts, term });
        self.blocks.len() - 1
    }

    fn entry_block(&self) -> usize {
        // The prologue is always the first block after the user blocks.
        self.f.blocks.len()
    }

    fn status_local(&mut self) -> u32 {
        if let Some(l) = self.status_local {
            return l;
        }
        self.local_types.push(ValType::I32);
        let l = to_u32(self.local_types.len() - 1);
        self.status_local = Some(l);
        l
    }

    fn cond_local(&mut self) -> u32 {
        if let Some(l) = self.cond_local {
            return l;
        }
        self.local_types.push(ValType::I32);
        let l = to_u32(self.local_types.len() - 1);
        self.cond_local = Some(l);
        l
    }

    fn push_operand(&self, out: &mut Vec<Inst>, o: &Operand) {
        match *o {
            Operand::Local(l) => out.push(w(Instruction::LocalGet(l.0))),
            Operand::I32(v) => out.push(w(Instruction::I32Const(v))),
            Operand::I64(v) => out.push(w(Instruction::I64Const(v))),
            Operand::F64(v) => out.push(w(Instruction::F64Const(v.into()))),
            Operand::FrameAddr(off) => self.push_frame_addr(out, off),
            Operand::IncomingFp => self.push_frame_addr(out, self.frame_size),
            Operand::Worker => out.push(Inst::WorkerAddr),
        }
    }

    fn push_frame_addr(&self, out: &mut Vec<Inst>, off: u32) {
        out.push(w(Instruction::LocalGet(self.my())));
        if off != 0 {
            out.push(w(Instruction::I32Const(off.cast_signed())));
            out.push(w(Instruction::I32Add));
        }
    }

    fn push_zero(out: &mut Vec<Inst>, t: ValType) {
        out.push(w(match t {
            ValType::I32 => Instruction::I32Const(0),
            ValType::I64 => Instruction::I64Const(0),
            ValType::F32 => Instruction::F32Const(0.0f32.into()),
            ValType::F64 => Instruction::F64Const(0.0f64.into()),
            ValType::V128 => Instruction::V128Const(0),
            ValType::Ref(r) => Instruction::RefNull(r.heap_type),
        }));
    }

    fn is_runtime_callee(&self, c: &Callee) -> bool {
        match c {
            Callee::Direct(id) => self.ctx.func_is_import[id.0 as usize],
            Callee::Indirect { .. } => true,
        }
    }

    fn store_top_fp(&self, out: &mut Vec<Inst>, frame_off: u32) {
        out.push(Inst::WorkerAddr);
        self.push_frame_addr(out, frame_off);
        out.push(w(Instruction::I32Store(mem(
            self.ctx.config.layout.top_fp,
            2,
        ))));
    }

    fn spill_code(&self, out: &mut Vec<Inst>, spills: &[Spill]) {
        let my = self.my();
        for sp in spills {
            match *sp {
                Spill::Value { header, payload } => {
                    let o = self.slots.offset_of(header);
                    out.extend([
                        w(Instruction::LocalGet(my)),
                        w(Instruction::LocalGet(header)),
                        w(Instruction::I64Store(mem(o, 3))),
                        w(Instruction::LocalGet(my)),
                        w(Instruction::LocalGet(payload)),
                        w(Instruction::I64Store(mem(o + 8, 3))),
                    ]);
                }
                Spill::Raw(l) => {
                    let o = self.slots.offset_of(l);
                    out.extend([
                        w(Instruction::LocalGet(my)),
                        w(Instruction::LocalGet(l)),
                        w(Instruction::I64ExtendI32U),
                        w(Instruction::I64Store(mem(o, 3))),
                    ]);
                }
                Spill::Scalar(l) => {
                    let o = self.slots.offset_of(l);
                    let store = match self.local_types[l as usize] {
                        ValType::I32 => Instruction::I32Store(mem(o, 2)),
                        ValType::I64 => Instruction::I64Store(mem(o, 3)),
                        ValType::F32 => Instruction::F32Store(mem(o, 2)),
                        ValType::F64 => Instruction::F64Store(mem(o, 3)),
                        t => unreachable!("scalar local of type {t:?} cannot be spilled"),
                    };
                    out.extend([
                        w(Instruction::LocalGet(my)),
                        w(Instruction::LocalGet(l)),
                        w(store),
                    ]);
                }
            }
        }
    }

    /// Reloads `spills` from their slots. A `Value` pair is spilled whole
    /// when either half is live, but a half that is one of the call's
    /// `results` holds the new result and is not reloaded.
    fn reload_code(&self, out: &mut Vec<Inst>, spills: &[Spill], results: &[LocalId]) {
        let my = self.my();
        for sp in spills {
            match *sp {
                Spill::Value { header, payload } => {
                    let o = self.slots.offset_of(header);
                    for (l, off) in [(header, o), (payload, o + 8)] {
                        if !results.contains(&LocalId(l)) {
                            out.extend([
                                w(Instruction::LocalGet(my)),
                                w(Instruction::I64Load(mem(off, 3))),
                                w(Instruction::LocalSet(l)),
                            ]);
                        }
                    }
                }
                Spill::Raw(l) => {
                    let o = self.slots.offset_of(l);
                    out.extend([
                        w(Instruction::LocalGet(my)),
                        w(Instruction::I32Load(mem(o, 2))),
                        w(Instruction::LocalSet(l)),
                    ]);
                }
                Spill::Scalar(l) => {
                    let o = self.slots.offset_of(l);
                    let load = match self.local_types[l as usize] {
                        ValType::I32 => Instruction::I32Load(mem(o, 2)),
                        ValType::I64 => Instruction::I64Load(mem(o, 3)),
                        ValType::F32 => Instruction::F32Load(mem(o, 2)),
                        ValType::F64 => Instruction::F64Load(mem(o, 3)),
                        t => unreachable!("scalar local of type {t:?} cannot be spilled"),
                    };
                    out.extend([
                        w(Instruction::LocalGet(my)),
                        w(load),
                        w(Instruction::LocalSet(l)),
                    ]);
                }
            }
        }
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

    fn lower_user_insts(&self, insts: &[Inst]) -> Vec<Inst> {
        let mut out = Vec::with_capacity(insts.len());
        for i in insts {
            match i {
                Inst::FrameAddr(off) => self.push_frame_addr(&mut out, *off),
                other => out.push(other.clone()),
            }
        }
        out
    }

    fn push_call(&self, out: &mut Vec<Inst>, callee: &Callee, args: &[Operand], tail: bool) {
        for a in args {
            self.push_operand(out, a);
        }
        match callee {
            Callee::Direct(id) => out.push(if tail {
                Inst::ReturnCall(*id)
            } else {
                Inst::Call(*id)
            }),
            Callee::Indirect { ty, index } => {
                self.push_operand(out, index);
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
        // User blocks keep their indices. Unreachable ones become traps and
        // are dropped by the structurer.
        for b in &f.blocks {
            let insts = self.lower_user_insts(&b.insts);
            self.blocks.push(PBlock {
                insts,
                term: PTerm::Exit,
            });
        }
        for b in &mut self.blocks {
            b.insts.push(w(Instruction::Unreachable));
        }
        // Prologue placeholder at index `nb`; filled in below.
        self.new_block(vec![], PTerm::Exit);
        debug_assert_eq!(self.entry_block(), nb);

        // Shared unwind exit: return zeros.
        let mut unwind_insts = Vec::new();
        for &t in &f.results {
            Self::push_zero(&mut unwind_insts, t);
        }
        unwind_insts.push(w(Instruction::Return));
        let unwind = self.new_block(unwind_insts, PTerm::Exit);

        let mut landing_posts: Vec<(usize, ResumeDelivery)> =
            vec![(0, ResumeDelivery::None); num_landings];
        let site_by_block: rustc_hash::FxHashMap<usize, &SiteInfo> =
            sites.iter().map(|s| (s.block, s)).collect();

        for (bi, block) in f.blocks.iter().enumerate() {
            if !reachable[bi] {
                continue;
            }
            let Some(term) = &block.term else { continue };
            // Remove the placeholder `unreachable` added above.
            let mut insts = std::mem::take(&mut self.blocks[bi].insts);
            insts.pop();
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
                        self.push_operand(&mut insts, o);
                    }
                    insts.push(w(Instruction::Return));
                    PTerm::Exit
                }
                Terminator::TailCall { callee, args } => {
                    if self.is_runtime_callee(callee) {
                        self.store_top_fp(&mut insts, self.frame_size);
                    }
                    self.push_call(&mut insts, callee, args, true);
                    PTerm::Exit
                }
                Terminator::Safepoint(sc) => {
                    let site = site_by_block[&bi];
                    let eff = sc.effects;
                    if let Some(id) = site.id {
                        self.spill_code(&mut insts, &site.spills);
                        insts.extend([
                            w(Instruction::LocalGet(self.my())),
                            w(Instruction::I32Const(id.cast_signed())),
                            w(Instruction::I32Store(mem(0, 2))),
                        ]);
                    }
                    if eff.is_site() && self.is_runtime_callee(&sc.callee) {
                        self.store_top_fp(&mut insts, 0);
                    }
                    self.push_call(&mut insts, &sc.callee, &sc.args, false);
                    for r in sc.results.iter().rev() {
                        insts.push(w(Instruction::LocalSet(r.0)));
                    }
                    let next = sc.next.index();
                    if eff.may_suspend {
                        // Post-call block: the resume landing joins here.
                        let st_local = self.status_local();
                        let c = self.cond_local();
                        let mut post = Vec::new();
                        self.load_status(&mut post);
                        post.extend([
                            w(Instruction::LocalGet(st_local)),
                            w(Instruction::I32Const(STATUS_SUSPEND_MASK)),
                            w(Instruction::I32And),
                            w(Instruction::LocalSet(c)),
                        ]);
                        let mut reload = Vec::new();
                        self.reload_code(&mut reload, &site.spills, &sc.results);
                        let reload_term = match (eff.may_throw, sc.on_exception) {
                            (true, Some(exc)) => PTerm::Branch {
                                cond: st_local,
                                then_block: exc.index(),
                                else_block: next,
                            },
                            _ => PTerm::Goto(next),
                        };
                        let reload_blk = self.new_block(reload, reload_term);
                        let post_blk = self.new_block(
                            post,
                            PTerm::Branch {
                                cond: c,
                                then_block: unwind,
                                else_block: reload_blk,
                            },
                        );
                        if let Some(k) = site.landing {
                            landing_posts[k] = (post_blk, sc.resume);
                        }
                        PTerm::Goto(post_blk)
                    } else if eff.may_throw {
                        let st_local = self.load_status(&mut insts);
                        self.reload_code(&mut insts, &site.spills, &sc.results);
                        PTerm::Branch {
                            cond: st_local,
                            then_block: sc
                                .on_exception
                                .expect("validated: may_throw has a target")
                                .index(),
                            else_block: next,
                        }
                    } else {
                        self.reload_code(&mut insts, &site.spills, &sc.results);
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
                let overflow_target = match f.overflow {
                    None => return Err(EmitError::MissingOverflowAction(f.name.clone())),
                    Some(OverflowAction::Block(b)) => {
                        if b.index() >= nb {
                            return Err(EmitError::InvalidIr {
                                function: f.name.clone(),
                                block: usize::MAX,
                                message: "overflow block does not exist".into(),
                            });
                        }
                        b.index()
                    }
                    Some(
                        a @ (OverflowAction::CallAndReturn(imp)
                        | OverflowAction::CallWithWorkerAndReturn(imp)),
                    ) => {
                        let mut ov = vec![
                            Inst::WorkerAddr,
                            w(Instruction::LocalGet(fp)),
                            w(Instruction::I32Store(mem(self.ctx.config.layout.top_fp, 2))),
                        ];
                        if let OverflowAction::CallWithWorkerAndReturn(_) = a {
                            ov.push(Inst::WorkerAddr);
                        }
                        ov.push(Inst::Call(imp));
                        if let OverflowAction::CallWithWorkerAndReturn(_) = a
                            && self.ctx.func_results[imp.0 as usize] == 1
                        {
                            ov.push(w(Instruction::Drop));
                        }
                        for &t in &f.results {
                            Self::push_zero(&mut ov, t);
                        }
                        ov.push(w(Instruction::Return));
                        self.new_block(ov, PTerm::Exit)
                    }
                };
                let alloc_insts = vec![
                    w(Instruction::LocalGet(fp)),
                    w(Instruction::I32Const(self.frame_size.cast_signed())),
                    w(Instruction::I32Sub),
                    w(Instruction::LocalTee(my)),
                    Inst::WorkerAddr,
                    w(Instruction::I32Load(mem(
                        self.ctx.config.layout.stack_limit,
                        2,
                    ))),
                    w(Instruction::I32LtU),
                    w(Instruction::LocalSet(c)),
                ];
                let alloc_term = PTerm::Branch {
                    cond: c,
                    then_block: overflow_target,
                    else_block: entry,
                };
                if has_resume {
                    let alloc = self.new_block(alloc_insts, alloc_term);
                    // Resume dispatch: my = fp & ~1; index = site(my) - first.
                    let mut landings = Vec::with_capacity(num_landings);
                    for &(post, d) in &landing_posts {
                        let mut li = Vec::new();
                        self.delivery_code(&mut li, d);
                        landings.push(self.new_block(li, PTerm::Goto(post)));
                    }
                    let trap = self.new_block(vec![w(Instruction::Unreachable)], PTerm::Exit);
                    let dispatch = self.new_block(
                        vec![
                            w(Instruction::LocalGet(fp)),
                            w(Instruction::I32Const(-2)),
                            w(Instruction::I32And),
                            w(Instruction::LocalTee(my)),
                            w(Instruction::I32Load(mem(0, 2))),
                            w(Instruction::I32Const(self.ctx.first_site_id.cast_signed())),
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

/// Builds the body of a resume thunk `(my: i32)` for a function with the
/// given wasm parameters and results. Returns the extra local types and the
/// instructions (without the final `end`).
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
        // Stack: header, payload.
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
