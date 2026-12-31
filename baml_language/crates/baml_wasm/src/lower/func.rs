//! Per-function lowering state, locals, the prologue, statements, and
//! exception transfer.

use baml_bcu::{
    BcuSpan,
    mir::{
        BlockId as MirBlockId, CellId, InlineScopeId, IntrinsicOp, Landing, Local, MirFunctionBody,
        Place, RuntimeTy, Rvalue, StatementKind, Terminator as MirTerminator,
    },
};
use baml_native_plan::{
    patterns::{count_all_local_non_drop_mentions, match_plain_spawn_with_counts},
    reach::{CallValAbi, CompiledFuncSpec},
    runtime_imports::RtImport,
    safepoint::analyze_safepoint_points,
};
use bex2_abi::{
    OS_WORKER_FUEL_OFFSET, OS_WORKER_HANDLING_CTX_OFFSET, OS_WORKER_STATUS_OFFSET,
    OS_WORKER_THROWN_CONTEXT_OFFSET, OS_WORKER_THROWN_VALUE_OFFSET,
};
use bex2_heap_types::TruncatedTypeTag;
use rustc_hash::{FxHashMap, FxHashSet};
use wasm_encoder::{Instruction as I, MemArg, ValType};

use super::{ModCx, UnsupportedMir, rt::A, u32_of};
use crate::ir::{
    BlockId, Callee, Effects, Function, Inst, LocalClass, LocalId, Operand, OverflowAction,
    ParamKind, ResultBox, ResumeDelivery, SafepointCall, Terminator, ValueLocal,
};

pub(crate) type R<T> = Result<T, UnsupportedMir>;

/// Wasm parameter kinds and results of a compiled BAML function (after the
/// `fp` parameter): `[closure: i32], type args as values, params...`.
pub(crate) fn internal_signature(spec: &CompiledFuncSpec) -> (Vec<ParamKind>, Vec<ValType>) {
    let mut p = Vec::new();
    if spec.is_closure() {
        p.push(ParamKind::RawRef);
    }
    for _ in 0..spec.type_arity {
        p.push(ParamKind::Value);
    }
    for &abi in &spec.param_abis {
        p.push(abi_param(abi));
    }
    (p, abi_results(spec.ret_abi))
}

pub(crate) fn abi_param(abi: CallValAbi) -> ParamKind {
    match abi {
        CallValAbi::Boxed => ParamKind::Value,
        CallValAbi::Int => ParamKind::Scalar(ValType::I64),
        CallValAbi::Float => ParamKind::Scalar(ValType::F64),
        CallValAbi::Bool => ParamKind::Scalar(ValType::I32),
    }
}

pub(crate) fn abi_results(abi: CallValAbi) -> Vec<ValType> {
    match abi {
        CallValAbi::Boxed => vec![ValType::I64, ValType::I64],
        CallValAbi::Int => vec![ValType::I64],
        CallValAbi::Float => vec![ValType::F64],
        CallValAbi::Bool => vec![ValType::I32],
    }
}

/// The result box of a function returning `abi` (see [`ResultBox`]).
pub(crate) fn abi_result_box(abi: CallValAbi) -> ResultBox {
    match abi {
        CallValAbi::Boxed => ResultBox::Value,
        CallValAbi::Int => ResultBox::ScalarWithHeader(i64::from(TruncatedTypeTag::INT.raw())),
        CallValAbi::Float => ResultBox::ScalarWithHeader(i64::from(TruncatedTypeTag::FLOAT.raw())),
        CallValAbi::Bool => ResultBox::ScalarWithHeader(i64::from(TruncatedTypeTag::BOOL.raw())),
    }
}

/// A lowered value: a boxed `Value` or an unboxed scalar in a local.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Val {
    Boxed(ValueLocal),
    Int(LocalId),
    Float(LocalId),
    /// An `i32` 0 or 1.
    Bool(LocalId),
}

/// An unwind handler block and its landing locals.
#[derive(Clone, Copy)]
pub(crate) struct Unwind {
    pub(crate) block: MirBlockId,
    pub(crate) landing: Landing,
}

pub(crate) fn mem(offset: u32, align_log2: u32) -> MemArg {
    MemArg {
        offset: u64::from(offset),
        align: align_log2,
        memory_index: 0,
    }
}

/// Lowering state for one function.
pub(crate) struct FnCx<'m, 'a> {
    pub(crate) m: &'m mut ModCx<'a>,
    pub(crate) spec: &'a CompiledFuncSpec,
    pub(crate) body: &'a MirFunctionBody,
    pub(crate) f: Function,
    pub(crate) cur: BlockId,
    pub(crate) blocks: Vec<BlockId>,
    pub(crate) locals: Vec<Val>,
    pub(crate) type_args: Vec<ValueLocal>,
    pub(crate) closure: Option<LocalId>,
    pub(crate) shielded: Option<LocalId>,
    pub(crate) saved_handling: Option<ValueLocal>,
    /// The current MIR block's unwind target.
    pub(crate) unwind: Option<Unwind>,
    /// Scratch bytes in use by the current construct and the high-water mark.
    pub(crate) scratch: u32,
    pub(crate) scratch_hwm: u32,
    exc_blocks: FxHashMap<Option<usize>, BlockId>,
    polls: FxHashSet<(usize, usize)>,
    /// Whether this function may suspend (from the module-wide analysis).
    pub(crate) suspends: bool,
    /// Whether the current MIR block is shielded.
    pub(crate) cur_shielded: bool,
    /// Debug frame-chain index for the current MIR statement/terminator (`u32::MAX` if unset).
    pub(crate) cur_debug_chain: u32,
}

/// Offset of the scratch area in the frame (after the 16-byte header).
pub(crate) const SCRATCH_BASE: u32 = 16;

impl FnCx<'_, '_> {
    pub(crate) fn is_shielded(&self) -> bool {
        self.cur_shielded
    }

    pub(crate) fn set_mir_debug_loc(
        &mut self,
        inline: Option<InlineScopeId>,
        span: Option<BcuSpan>,
    ) {
        let mir_fn = self.spec.key.resolve(self.m.program);
        self.cur_debug_chain = self.m.debug.intern_site_chain(
            self.m.program,
            self.spec,
            &mir_fn.inline_scopes,
            inline,
            span,
        );
    }

    pub(crate) fn unsupported(&self, construct: &str, detail: impl Into<String>) -> UnsupportedMir {
        UnsupportedMir {
            function: self.spec.display_name.clone(),
            construct: construct.to_string(),
            detail: detail.into(),
        }
    }

    // ---- emission primitives ----

    pub(crate) fn i(&mut self, ins: I<'static>) {
        self.f.push(self.cur, Inst::Wasm(ins));
    }

    pub(crate) fn inst(&mut self, ins: Inst) {
        self.f.push(self.cur, ins);
    }

    pub(crate) fn get(&mut self, l: LocalId) {
        self.i(I::LocalGet(l.index()));
    }

    pub(crate) fn set(&mut self, l: LocalId) {
        self.i(I::LocalSet(l.index()));
    }

    pub(crate) fn i32c(&mut self, v: i32) {
        self.i(I::I32Const(v));
    }

    pub(crate) fn i64c(&mut self, v: i64) {
        self.i(I::I64Const(v));
    }

    pub(crate) fn worker(&mut self) {
        self.inst(Inst::WorkerAddr);
    }

    pub(crate) fn new_i32(&mut self) -> LocalId {
        self.f.new_local(ValType::I32, LocalClass::Scalar)
    }

    pub(crate) fn new_i64(&mut self) -> LocalId {
        self.f.new_local(ValType::I64, LocalClass::Scalar)
    }

    pub(crate) fn new_f64(&mut self) -> LocalId {
        self.f.new_local(ValType::F64, LocalClass::Scalar)
    }

    /// An `i32` pointer derived from a value's payload; never live across a
    /// safepoint.
    pub(crate) fn new_derived(&mut self) -> LocalId {
        self.f.new_local(ValType::I32, LocalClass::Derived)
    }

    pub(crate) fn new_val(&mut self) -> ValueLocal {
        self.f.new_value_local()
    }

    /// Pops an `i32` into a fresh scalar local.
    pub(crate) fn pop_i32(&mut self) -> LocalId {
        let l = self.new_i32();
        self.set(l);
        l
    }

    pub(crate) fn pop_i64(&mut self) -> LocalId {
        let l = self.new_i64();
        self.set(l);
        l
    }

    pub(crate) fn pop_f64(&mut self) -> LocalId {
        let l = self.new_f64();
        self.set(l);
        l
    }

    pub(crate) fn pop_derived(&mut self) -> LocalId {
        let l = self.new_derived();
        self.set(l);
        l
    }

    pub(crate) fn block(&mut self) -> BlockId {
        self.f.new_block()
    }

    pub(crate) fn switch_to(&mut self, b: BlockId) {
        self.cur = b;
    }

    pub(crate) fn term(&mut self, t: Terminator) {
        self.f.terminate(self.cur, t);
    }

    pub(crate) fn goto(&mut self, b: BlockId) {
        self.term(Terminator::Goto(b));
    }

    pub(crate) fn br(&mut self, cond: LocalId, then_block: BlockId, else_block: BlockId) {
        self.term(Terminator::Branch {
            cond,
            then_block,
            else_block,
        });
    }

    /// Pops an `i32` condition and branches on it.
    pub(crate) fn br_stack(&mut self, then_block: BlockId, else_block: BlockId) {
        let c = self.pop_i32();
        self.br(c, then_block, else_block);
    }

    /// Reserves `size` bytes of frame scratch for the current construct and
    /// returns its frame offset.
    pub(crate) fn scratch(&mut self, size: u32) -> u32 {
        let off = self.scratch.next_multiple_of(16);
        self.scratch = off + size;
        self.scratch_hwm = self.scratch_hwm.max(self.scratch);
        SCRATCH_BASE + off
    }

    /// Releases all construct scratch (at statement boundaries).
    pub(crate) fn release_scratch(&mut self) {
        self.scratch = 0;
    }

    pub(crate) fn frame_addr(&mut self, off: u32) {
        self.inst(Inst::FrameAddr(off));
    }

    // ---- values ----

    pub(crate) fn const_val(&mut self, h: i64, p: i64) -> ValueLocal {
        let v = self.new_val();
        self.i64c(h);
        self.set(v.header);
        self.i64c(p);
        self.set(v.payload);
        v
    }

    pub(crate) fn null_val(&mut self) -> ValueLocal {
        self.const_val(0, 0)
    }

    /// A value with a constant header and the payload on the stack (`i64`).
    pub(crate) fn val_with_header(&mut self, h: i64) -> ValueLocal {
        let v = self.new_val();
        self.set(v.payload);
        self.i64c(h);
        self.set(v.header);
        v
    }

    /// A value with a constant header and an `i32` pointer on the stack.
    pub(crate) fn ptr_val(&mut self, h: u32) -> ValueLocal {
        self.i(I::I64ExtendI32U);
        self.val_with_header(i64::from(h))
    }

    pub(crate) fn assign_val(&mut self, dst: ValueLocal, src: ValueLocal) {
        if dst == src {
            return;
        }
        self.get(src.header);
        self.set(dst.header);
        self.get(src.payload);
        self.set(dst.payload);
    }

    /// Pushes the payload of `v` as an `i32` pointer.
    pub(crate) fn push_ptr(&mut self, v: ValueLocal) {
        self.get(v.payload);
        self.i(I::I32WrapI64);
    }

    /// The payload of `v` as a derived `i32` pointer local.
    pub(crate) fn derived_ptr(&mut self, v: ValueLocal) -> LocalId {
        self.push_ptr(v);
        self.pop_derived()
    }

    /// Loads a 16-byte value from `[base + off]`; `base` is an `i32` local.
    pub(crate) fn load_val(&mut self, base: LocalId, off: u32) -> ValueLocal {
        let v = self.new_val();
        self.get(base);
        self.i(I::I64Load(mem(off, 3)));
        self.set(v.header);
        self.get(base);
        self.i(I::I64Load(mem(off + 8, 3)));
        self.set(v.payload);
        v
    }

    /// Loads a 16-byte value from the worker at `off`.
    pub(crate) fn load_worker_val(&mut self, off: usize) -> ValueLocal {
        let v = self.new_val();
        self.worker();
        self.i(I::I64Load(mem(u32_of(off), 3)));
        self.set(v.header);
        self.worker();
        self.i(I::I64Load(mem(u32_of(off) + 8, 3)));
        self.set(v.payload);
        v
    }

    pub(crate) fn store_worker_val(&mut self, off: usize, v: ValueLocal) {
        self.worker();
        self.get(v.header);
        self.i(I::I64Store(mem(u32_of(off), 3)));
        self.worker();
        self.get(v.payload);
        self.i(I::I64Store(mem(u32_of(off) + 8, 3)));
    }

    /// Loads a 16-byte value from frame scratch.
    pub(crate) fn load_frame_val(&mut self, off: u32) -> ValueLocal {
        let v = self.new_val();
        self.frame_addr(off);
        self.i(I::I64Load(mem(0, 3)));
        self.set(v.header);
        self.frame_addr(off);
        self.i(I::I64Load(mem(8, 3)));
        self.set(v.payload);
        v
    }

    pub(crate) fn store_frame_val(&mut self, off: u32, v: ValueLocal) {
        self.frame_addr(off);
        self.get(v.header);
        self.i(I::I64Store(mem(0, 3)));
        self.frame_addr(off);
        self.get(v.payload);
        self.i(I::I64Store(mem(8, 3)));
    }

    pub(crate) fn zero_frame(&mut self, off: u32, bytes: u32) {
        let mut o = 0;
        while o < bytes {
            self.frame_addr(off);
            self.i64c(0);
            self.i(I::I64Store(mem(o, 3)));
            o += 8;
        }
    }

    /// Stores `v` to `[base + off]` with the card-marking write barrier.
    pub(crate) fn store_val_barrier(&mut self, base: LocalId, off: u32, v: ValueLocal) {
        self.store_val_plain(base, off, v);
        // card = card_table_bias + ((base + off) >> CARD_SHIFT); *card = 0.
        self.worker();
        self.i(I::I32Load(mem(
            u32_of(bex2_abi::OS_WORKER_CARD_TABLE_BIAS_OFFSET),
            2,
        )));
        self.get(base);
        if off != 0 {
            self.i32c(off.cast_signed());
            self.i(I::I32Add);
        }
        self.i32c(super::i32_of(bex2_abi::CARD_SHIFT));
        self.i(I::I32ShrU);
        self.i(I::I32Add);
        self.i32c(0);
        self.i(I::I32Store8(mem(0, 0)));
    }

    pub(crate) fn store_val_plain(&mut self, base: LocalId, off: u32, v: ValueLocal) {
        self.get(base);
        self.get(v.header);
        self.i(I::I64Store(mem(off, 3)));
        self.get(base);
        self.get(v.payload);
        self.i(I::I64Store(mem(off + 8, 3)));
    }

    /// Boxes a lowered value.
    pub(crate) fn boxed(&mut self, v: Val) -> ValueLocal {
        match v {
            Val::Boxed(b) => b,
            Val::Int(l) => {
                self.get(l);
                self.val_with_header(i64::from(TruncatedTypeTag::INT.raw()))
            }
            Val::Float(l) => {
                self.get(l);
                self.i(I::I64ReinterpretF64);
                self.val_with_header(i64::from(TruncatedTypeTag::FLOAT.raw()))
            }
            Val::Bool(l) => {
                self.get(l);
                self.i(I::I64ExtendI32U);
                self.val_with_header(i64::from(TruncatedTypeTag::BOOL.raw()))
            }
        }
    }

    /// Pushes `v` as an `i64` (the payload, or the bits of a float).
    pub(crate) fn push_i64(&mut self, v: Val) {
        match v {
            Val::Boxed(b) => self.get(b.payload),
            Val::Int(l) => self.get(l),
            Val::Float(l) => {
                self.get(l);
                self.i(I::I64ReinterpretF64);
            }
            Val::Bool(l) => {
                self.get(l);
                self.i(I::I64ExtendI32U);
            }
        }
    }

    pub(crate) fn push_f64(&mut self, v: Val) {
        match v {
            Val::Float(l) => self.get(l),
            other => {
                self.push_i64(other);
                self.i(I::F64ReinterpretI64);
            }
        }
    }

    /// Pushes `v` as an `i32` bool reading the payload (a known bool).
    pub(crate) fn push_bool_payload(&mut self, v: Val) {
        match v {
            Val::Bool(l) => self.get(l),
            Val::Int(l) => {
                self.get(l);
                self.i64c(0);
                self.i(I::I64Ne);
            }
            Val::Float(l) => {
                self.get(l);
                self.i(I::F64Const(0.0f64.into()));
                self.i(I::F64Ne);
            }
            Val::Boxed(b) => {
                self.get(b.payload);
                self.i(I::I32WrapI64);
            }
        }
    }

    // ---- MIR locals ----

    pub(crate) fn read_local(&mut self, l: Local) -> Val {
        self.locals[l.0]
    }

    pub(crate) fn read_local_boxed(&mut self, l: Local) -> ValueLocal {
        let v = self.locals[l.0];
        self.boxed(v)
    }

    pub(crate) fn write_local(&mut self, l: Local, v: Val) {
        match self.locals[l.0] {
            Val::Boxed(d) => {
                let b = self.boxed(v);
                self.assign_val(d, b);
            }
            Val::Int(d) => {
                self.push_i64(v);
                self.set(d);
            }
            Val::Float(d) => {
                self.push_f64(v);
                self.set(d);
            }
            Val::Bool(d) => {
                self.push_bool_payload(v);
                self.set(d);
            }
        }
    }

    // ---- exceptions ----

    pub(crate) fn validate_unwind(&self, raw: Option<MirBlockId>) -> R<Option<Unwind>> {
        raw.map(|block| {
            let landing = self.body.blocks[block.0].landing.ok_or_else(|| {
                self.unsupported(
                    "UnwindHandler",
                    format!(
                        "unwind handler block bb{} has no Landing metadata (would discard exception)",
                        block.0
                    ),
                )
            })?;
            Ok(Unwind { block, landing })
        })
        .transpose()
    }

    /// The block that transfers a pending exception to `target` (or returns
    /// it to the caller).
    pub(crate) fn exc_block(&mut self, target: Option<Unwind>) -> BlockId {
        let key = target.map(|u| u.block.0);
        if let Some(&b) = self.exc_blocks.get(&key) {
            return b;
        }
        let b = self.block();
        self.exc_blocks.insert(key, b);
        let saved = self.cur;
        self.switch_to(b);
        self.emit_unwind_transfer(target);
        self.switch_to(saved);
        b
    }

    /// Ends the current block with a transfer of the pending exception.
    pub(crate) fn unwind_transfer(&mut self) {
        let b = self.exc_block(self.unwind);
        self.goto(b);
    }

    fn emit_unwind_transfer(&mut self, target: Option<Unwind>) {
        if let Some(h) = target {
            let err = self.load_worker_val(OS_WORKER_THROWN_VALUE_OFFSET);
            let ctx = self.load_worker_val(OS_WORKER_THROWN_CONTEXT_OFFSET);
            self.write_local(h.landing.error_local, Val::Boxed(err));
            self.write_local(h.landing.context_local, Val::Boxed(ctx));
            let null = self.null_val();
            self.store_worker_val(OS_WORKER_THROWN_VALUE_OFFSET, null);
            self.store_worker_val(OS_WORKER_THROWN_CONTEXT_OFFSET, null);
            self.worker();
            self.i64c(0);
            self.i(I::I64Store(mem(u32_of(OS_WORKER_STATUS_OFFSET), 3)));
            let t = self.blocks[h.block.0];
            self.goto(t);
        } else {
            self.leave_shield_and_handling();
            let zeros = self.zero_return();
            self.term(Terminator::Return(zeros));
        }
    }

    pub(crate) fn zero_return(&self) -> Vec<Operand> {
        match self.spec.ret_abi {
            CallValAbi::Boxed => vec![Operand::I64(0), Operand::I64(0)],
            CallValAbi::Int => vec![Operand::I64(0)],
            CallValAbi::Float => vec![Operand::F64(0.0)],
            CallValAbi::Bool => vec![Operand::I32(0)],
        }
    }

    pub(crate) fn leave_shield_and_handling(&mut self) {
        self.sync_shielded(false);
        if let Some(saved) = self.saved_handling {
            self.store_worker_val(OS_WORKER_HANDLING_CTX_OFFSET, saved);
        }
    }

    /// Branches to the exception block when the status word's exception byte
    /// is set; continues in a new block otherwise.
    pub(crate) fn exception_check(&mut self) {
        self.worker();
        self.i(I::I32Load8U(mem(u32_of(OS_WORKER_STATUS_OFFSET), 0)));
        let exc = self.exc_block(self.unwind);
        let cont = self.block();
        self.br_stack(exc, cont);
        self.switch_to(cont);
    }

    fn sync_shielded(&mut self, want: bool) {
        let Some(s) = self.shielded else {
            return;
        };
        self.get(s);
        self.i32c(i32::from(want));
        self.i(I::I32Ne);
        let toggle = self.block();
        let cont = self.block();
        self.br_stack(toggle, cont);
        self.switch_to(toggle);
        let imp = if want {
            RtImport::ShieldEnter
        } else {
            RtImport::ShieldExit
        };
        // Shield calls have no effects: they never fail into this path.
        let _ = self.rt_inline(imp, &[A::W]);
        self.i32c(i32::from(want));
        self.set(s);
        self.goto(cont);
        self.switch_to(cont);
    }

    fn sync_handling(&mut self, handling: Option<MirBlockId>) {
        let Some(saved) = self.saved_handling else {
            return;
        };
        let desired = match handling.and_then(|h| self.body.blocks[h.0].landing) {
            Some(l) => self.read_local_boxed(l.context_local),
            None => saved,
        };
        self.store_worker_val(OS_WORKER_HANDLING_CTX_OFFSET, desired);
    }

    // ---- preemption ----

    /// Whether the MIR edge `from -> to` gets a fuel poll.
    pub(crate) fn is_poll_edge(&self, from: usize, to: usize) -> bool {
        self.polls.contains(&(from, to))
    }

    /// Jumps to MIR block `to`, polling fuel first on a back edge.
    ///
    /// Uses [`Self::emit_fuel_poll_to`] so the yield safepoint's continuation
    /// goes directly to `self.blocks[to]` (the loop header), keeping normal
    /// loops 100% reducible!
    pub(crate) fn jump_mir(&mut self, from: usize, to: usize) {
        let t = self.blocks[to];
        if self.is_poll_edge(from, to) {
            self.emit_fuel_poll_to(t);
        } else {
            self.goto(t);
        }
    }

    /// The IR block to branch to for MIR edge `from -> to`: the target, or a
    /// new block that polls fuel and then jumps there.
    pub(crate) fn edge_target(&mut self, from: usize, to: usize) -> BlockId {
        if !self.is_poll_edge(from, to) {
            return self.blocks[to];
        }
        let saved = self.cur;
        let b = self.block();
        self.switch_to(b);
        self.jump_mir(from, to);
        self.switch_to(saved);
        b
    }

    /// `worker.fuel -= 1`; when it goes negative, `baml_rt_safepoint_poll`;
    /// when that returns nonzero, `baml_rt_yield` (suspendable) with
    /// `SafepointCall.next = target` directly so loops stay reducible.
    pub(crate) fn emit_fuel_poll_to(&mut self, target: BlockId) {
        let off = u32_of(OS_WORKER_FUEL_OFFSET);
        self.worker();
        self.worker();
        self.i(I::I32Load(mem(off, 2)));
        self.i32c(1);
        self.i(I::I32Sub);
        let fuel = self.new_i32();
        self.i(I::LocalTee(fuel.index()));
        self.i(I::I32Store(mem(off, 2)));
        self.get(fuel);
        self.i32c(0);
        self.i(I::I32LtS);
        let poll = self.block();
        self.br_stack(poll, target);
        self.switch_to(poll);
        let r = self.rt_nocheck(RtImport::SafepointPoll, &[A::W]);
        let yield_b = self.block();
        self.br(r[0], yield_b, target);
        self.switch_to(yield_b);
        let yield_f = self.rt_import(RtImport::YieldTask);
        if self.cur_debug_chain != u32::MAX {
            self.f.set_block_debug_chain(self.cur, self.cur_debug_chain);
        }
        self.term(Terminator::Safepoint(Box::new(SafepointCall {
            callee: Callee::Direct(yield_f),
            args: vec![],
            results: vec![],
            effects: Effects {
                may_collect: true,
                may_throw: false,
                may_suspend: true,
            },
            resume: ResumeDelivery::None,
            next: target,
            on_exception: None,
        })));
    }

    /// The block that suspends the task with this function's parameters saved
    /// and then enters it (see [`OverflowAction::SuspendOrCall`]).
    fn stack_suspend_block(&mut self) -> R<BlockId> {
        let entry = self.f.entry();
        let suspend = self.block();
        self.switch_to(suspend);
        self.unwind = None;
        self.cur_debug_chain = u32::MAX;
        self.shielded = None;
        self.saved_handling = None;
        self.exc_blocks.clear();
        self.rt_check(RtImport::StackSuspend, &[])?;
        self.goto(entry);
        Ok(suspend)
    }

    /// Inline fuel poll (used before recursive tail calls) continuing in a fresh block.
    pub(crate) fn emit_fuel_poll(&mut self) {
        let cont = self.block();
        self.emit_fuel_poll_to(cont);
        self.switch_to(cont);
    }
}

/// Lowers one compiled function.
pub(crate) fn lower_function<'a>(
    m: &mut ModCx<'a>,
    spec: &'a CompiledFuncSpec,
) -> Result<Function, super::CompileError> {
    let body = spec.mir_body(m.program);
    let fid = m.internal[spec.id.as_usize()];
    let f = m.mb.new_function(fid);
    let polls = if m.options.preemption_polls {
        analyze_safepoint_points(body).backedge_poll_edges
    } else {
        FxHashSet::default()
    };
    let suspends = m.may_suspend[spec.id.as_usize()];
    let mut cx = FnCx {
        m,
        spec,
        body,
        cur: f.entry(),
        f,
        blocks: Vec::new(),
        locals: Vec::new(),
        type_args: Vec::new(),
        closure: None,
        shielded: None,
        saved_handling: None,
        unwind: None,
        scratch: 0,
        scratch_hwm: 0,
        exc_blocks: FxHashMap::default(),
        polls,
        suspends,
        cur_shielded: false,
        cur_debug_chain: u32::MAX,
    };
    cx.lower_body()?;
    if cx.scratch_hwm > 0 {
        let base = cx.f.reserve_scratch(cx.scratch_hwm, 16)?;
        debug_assert_eq!(base, SCRATCH_BASE);
    }
    let overflow = cx.rt_import(RtImport::SafepointOrOverflow);
    if cx.m.may_recurse[spec.id.as_usize()] {
        let suspend = cx.stack_suspend_block()?;
        cx.f.set_overflow(OverflowAction::SuspendOrCall { suspend, overflow });
    } else {
        cx.f.set_overflow(OverflowAction::CallWithWorkerAndReturn(overflow));
    }
    cx.f.set_result_box(abi_result_box(spec.ret_abi));
    Ok(cx.f)
}

/// Locals that must stay boxed: landing locals, cells, `IsOmitted` roots.
fn must_box(body: &MirFunctionBody) -> Vec<bool> {
    let mut mb = vec![false; body.locals.len()];
    let mut mark = |l: Local| {
        if l.0 < mb.len() {
            mb[l.0] = true;
        }
    };
    for bb in &body.blocks {
        if let Some(landing) = bb.landing {
            mark(landing.error_local);
            mark(landing.context_local);
        }
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::FreshCell { local, .. } => mark(*local),
                StatementKind::Assign {
                    value: Rvalue::IsOmitted(place),
                    ..
                } => {
                    let mut cur = place;
                    loop {
                        match cur {
                            Place::Local(l) | Place::Deref(CellId::Local(l)) => {
                                mark(*l);
                                break;
                            }
                            Place::Field { base, .. } | Place::Index { base, .. } => cur = base,
                            Place::Capture(_) | Place::Deref(CellId::Capture(_)) => break,
                        }
                    }
                }
                _ => {}
            }
        }
    }
    mb
}

impl FnCx<'_, '_> {
    fn lower_body(&mut self) -> R<()> {
        for _ in 0..self.body.blocks.len() {
            let b = self.block();
            self.blocks.push(b);
        }
        let mb = must_box(self.body);
        for (idx, local) in self.body.locals.iter().enumerate() {
            let param_allows_unbox = if idx >= 1 && idx <= self.spec.arity() {
                matches!(
                    (&local.ty, self.spec.param_abis[idx - 1]),
                    (RuntimeTy::Int, CallValAbi::Int)
                        | (RuntimeTy::Float, CallValAbi::Float)
                        | (RuntimeTy::Bool, CallValAbi::Bool)
                )
            } else {
                true
            };
            let v = if !local.is_captured && !local.maybe_omitted && !mb[idx] && param_allows_unbox
            {
                match local.ty {
                    RuntimeTy::Int => Val::Int(self.new_i64()),
                    RuntimeTy::Float => Val::Float(self.new_f64()),
                    RuntimeTy::Bool => Val::Bool(self.new_i32()),
                    _ => Val::Boxed(self.new_val()),
                }
            } else {
                Val::Boxed(self.new_val())
            };
            self.locals.push(v);
        }

        // Parameters.
        let mut pi = 0usize;
        if self.spec.is_closure() {
            let p = self.f.param(pi)[0];
            let c = self.f.new_local(ValType::I32, LocalClass::RawRef);
            self.get(p);
            self.set(c);
            self.closure = Some(c);
            pi += 1;
        }
        for _ in 0..self.spec.type_arity {
            let p = self.f.param(pi).to_vec();
            pi += 1;
            let v = self.new_val();
            self.get(p[0]);
            self.set(v.header);
            self.get(p[1]);
            self.set(v.payload);
            self.type_args.push(v);
        }
        for p_idx in 0..self.spec.arity() {
            let p = self.f.param(pi).to_vec();
            pi += 1;
            let incoming = match self.spec.param_abis[p_idx] {
                CallValAbi::Boxed => Val::Boxed(ValueLocal {
                    header: p[0],
                    payload: p[1],
                }),
                CallValAbi::Int => Val::Int(p[0]),
                CallValAbi::Float => Val::Float(p[0]),
                CallValAbi::Bool => Val::Bool(p[0]),
            };
            if 1 + p_idx < self.locals.len() {
                self.write_local(Local(1 + p_idx), incoming);
            }
        }
        // Captured parameters live in fresh cells.
        for p_idx in 0..self.spec.arity() {
            let l = 1 + p_idx;
            if l < self.body.locals.len() && self.body.locals[l].is_captured {
                let v = self.read_local_boxed(Local(l));
                let cell = self.alloc_cell_fast(v)?;
                self.write_local(Local(l), Val::Boxed(cell));
            }
        }
        if self.body.blocks.iter().any(|b| b.shielded) {
            let s = self.new_i32();
            self.shielded = Some(s);
        }
        if self.body.blocks.iter().any(|b| b.handling.is_some()) {
            let prev = self.load_worker_val(OS_WORKER_HANDLING_CTX_OFFSET);
            self.saved_handling = Some(prev);
        }
        self.release_scratch();
        let entry = self.blocks[self.body.entry.0];
        self.goto(entry);

        let mut local_mention_counts: Option<Vec<usize>> = None;
        for bb_idx in 0..self.body.blocks.len() {
            let mir_bb = &self.body.blocks[bb_idx];
            self.switch_to(self.blocks[bb_idx]);
            self.set_mir_debug_loc(mir_bb.inline, mir_bb.span);
            self.cur_shielded = mir_bb.shielded;
            self.sync_shielded(mir_bb.shielded);
            self.sync_handling(mir_bb.handling);
            self.unwind = self.validate_unwind(mir_bb.unwind)?;
            let plain_spawn = if matches!(mir_bb.terminator, Some(MirTerminator::Spawn { .. })) {
                let counts = local_mention_counts
                    .get_or_insert_with(|| count_all_local_non_drop_mentions(self.body));
                match_plain_spawn_with_counts(
                    self.m.program,
                    self.m.reach,
                    self.body,
                    bb_idx,
                    counts,
                )
            } else {
                None
            };
            for (si, stmt) in mir_bb.statements.iter().enumerate() {
                if let Some(ps) = &plain_spawn
                    && ps.skip_stmts.contains(&si)
                {
                    continue;
                }
                self.set_mir_debug_loc(mir_bb.inline, stmt.span.or(mir_bb.span));
                self.lower_statement(&stmt.kind)?;
                self.release_scratch();
            }
            self.set_mir_debug_loc(mir_bb.inline, mir_bb.terminator_span.or(mir_bb.span));
            match &mir_bb.terminator {
                Some(MirTerminator::Spawn { future, resume, .. }) if plain_spawn.is_some() => {
                    let ps = plain_spawn.expect("checked");
                    self.lower_plain_spawn(
                        bb_idx,
                        &ps.body_operand,
                        ps.future_ty_template.as_ref(),
                        future,
                        *resume,
                    )?;
                }
                Some(t) => self.lower_terminator(bb_idx, t)?,
                None => self.term(Terminator::Unreachable),
            }
            self.release_scratch();
        }
        Ok(())
    }

    fn lower_statement(&mut self, kind: &StatementKind) -> R<()> {
        match kind {
            StatementKind::Assign { destination, value } => {
                let v = self.lower_rvalue(value, Some(destination))?;
                self.write_place_val(destination, v)?;
            }
            StatementKind::FreshCell { local, carry_value } => {
                let init = if *carry_value {
                    let cell = self.read_local_boxed(*local);
                    let p = self.derived_ptr(cell);
                    self.load_val(p, u32_of(bex2_abi::CELL_VALUE_OFFSET))
                } else {
                    self.null_val()
                };
                let cell = self.alloc_cell_fast(init)?;
                self.write_local(*local, Val::Boxed(cell));
            }
            StatementKind::StoreGlobal { global, value } => {
                let v = self.lower_operand(value)?;
                let g = self.globals_ptr();
                if self.m.is_scion() {
                    let addr = self.scion_global_addr(g, *global);
                    self.store_val_plain(addr, 0, v);
                } else {
                    let slot = self.m.reloc.global_slot(*global);
                    self.store_val_plain(g, u32_of(slot * bex2_abi::VALUE_SIZE), v);
                }
            }
            StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                value,
                ..
            } => {
                let recv = self.lower_operand(receiver)?;
                let v = self.lower_operand(value)?;
                let ip = self.interface_ptr_operand(iface.name)?;
                let mut ia = Vec::new();
                for t in &iface.generics {
                    ia.push(self.eval_ty_template_val(t, "StatementKind::VirtualFieldStore")?);
                }
                let s1 = self.val_slice(&ia);
                self.rt_check(
                    RtImport::VirtualFieldSet,
                    &[
                        A::W,
                        A::V(recv),
                        A::P(ip),
                        A::P(s1),
                        A::P(Operand::I32(i32::try_from(ia.len()).unwrap_or(i32::MAX))),
                        A::I32(Operand::I32(
                            i32::try_from(*field_index).unwrap_or(i32::MAX),
                        )),
                        A::V(v),
                    ],
                )?;
            }
            StatementKind::Drop(_) | StatementKind::Nop => {}
            StatementKind::Intrinsic { op, args } => match op {
                IntrinsicOp::BindType { slot, .. } => {
                    let Some(first) = args.first() else {
                        return Err(self.unsupported(
                            "IntrinsicOp::BindType",
                            "BindType missing type operand",
                        ));
                    };
                    let slot = *slot as usize;
                    if slot >= self.type_args.len() {
                        return Err(self.unsupported(
                            "IntrinsicOp::BindType",
                            format!(
                                "BindType slot {slot} out of bounds for frame type_arity {}",
                                self.type_args.len()
                            ),
                        ));
                    }
                    let v = self.lower_operand(first)?;
                    let dst = self.type_args[slot];
                    self.assign_val(dst, v);
                }
                IntrinsicOp::KeepAlive => {
                    for arg in args {
                        if let Val::Boxed(v) = self.lower_operand_val(arg)? {
                            self.inst(Inst::KeepAlive(v.header, v.payload));
                        }
                    }
                }
                IntrinsicOp::ApplyTraceHook | IntrinsicOp::BuiltinTraceHook(_) => {}
            },
        }
        Ok(())
    }

    /// `worker.globals_ptr` as a derived `i32`.
    pub(crate) fn globals_ptr(&mut self) -> LocalId {
        self.worker();
        self.i(I::I32Load(mem(
            u32_of(bex2_abi::OS_WORKER_GLOBALS_PTR_OFFSET),
            2,
        )));
        self.pop_derived()
    }

    /// Returns from the function with Local(0).
    pub(crate) fn emit_return(&mut self) {
        self.leave_shield_and_handling();
        let v = self.locals[0];
        let ops = match self.spec.ret_abi {
            CallValAbi::Boxed => {
                let b = self.boxed(v);
                vec![Operand::Local(b.header), Operand::Local(b.payload)]
            }
            CallValAbi::Int => {
                self.push_i64(v);
                vec![Operand::Local(self.pop_i64())]
            }
            CallValAbi::Float => {
                self.push_f64(v);
                vec![Operand::Local(self.pop_f64())]
            }
            CallValAbi::Bool => {
                self.push_bool_payload(v);
                vec![Operand::Local(self.pop_i32())]
            }
        };
        self.term(Terminator::Return(ops));
    }
}
