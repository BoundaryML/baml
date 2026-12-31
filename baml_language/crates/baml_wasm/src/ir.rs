//! Typed CFG IR over wasm virtual locals with explicit GC root classes.
//!
//! Every virtual local carries a [`LocalClass`] (`ValueHeader`, `ValuePayload`,
//! `RawRef`, `Scalar`, `Derived`, `FramePointer`) — including all safepoint
//! call results. The planner ([`crate::plan`]), GC verifier
//! ([`crate::gc_verify`]), and local allocator ([`crate::alloc`]) operate on
//! this IR before [`crate::structure`] produces structured wasm bytecode.

use bex2_heap_types::{IdIn, section};
use rustc_hash::FxHashMap;
use wasm_encoder::{Instruction, ValType};

use crate::util::to_u32;

/// A virtual local of a [`Function`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalId(pub(crate) u32);

impl LocalId {
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// A basic block of a [`Function`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub(crate) u32);

impl BlockId {
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// A function of a [`crate::module::ModuleBuilder`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FuncId(pub(crate) u32);

impl FuncId {
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// A data segment allocated in a [`crate::module::ModuleBuilder`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DataSegId(pub(crate) u32);

impl DataSegId {
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// An interned function type in a [`crate::module::ModuleBuilder`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeId(pub(crate) u32);

impl TypeId {
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// GC / liveness class of a virtual local.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum LocalClass {
    /// `i64` header half of a 16-byte `Value`. Partner is `ValuePayload`.
    ValueHeader,
    /// `i64` payload half of a 16-byte `Value`. Partner is `ValueHeader`.
    ValuePayload,
    /// `i32` pointer to the start of a GC heap object.
    RawRef,
    /// Non-reference scalar (only spilled at suspendable sites).
    Scalar,
    /// Interior/derived pointer; forbidden from crossing any safepoint.
    Derived,
    /// Incoming `fp` parameter or `my` frame pointer. Never spilled.
    FramePointer,
}

/// A parameter of a function (in BAML ABI, after the implicit `fp` param).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ParamKind {
    Value,
    RawRef,
    Scalar(ValType),
    Derived(ValType),
}

impl ParamKind {
    pub(crate) fn push_wasm_types(self, out: &mut Vec<ValType>) {
        match self {
            Self::Value => {
                out.push(ValType::I64);
                out.push(ValType::I64);
            }
            Self::RawRef => out.push(ValType::I32),
            Self::Scalar(t) | Self::Derived(t) => out.push(t),
        }
    }
}

/// Calling convention of a defined function.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FunctionAbi {
    /// Compiled BAML function: wasm param 0 is caller's `fp`.
    Baml,
    /// Raw signature (trampolines, adapters, init).
    Raw,
}

/// A 16-byte BAML `Value` held in two `i64` locals.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ValueLocal {
    pub header: LocalId,
    pub payload: LocalId,
}

#[derive(Clone, Debug)]
pub(crate) struct LocalDecl {
    pub(crate) ty: ValType,
    pub(crate) class: LocalClass,
    pub(crate) partner: Option<LocalId>,
}

/// Straight-line instruction inside a basic block.
#[derive(Clone, Debug)]
pub enum Inst {
    /// A plain wasm instruction (no control-flow or raw call instructions).
    Wasm(Instruction<'static>),
    /// Direct non-safepoint call.
    Call(FuncId),
    /// Indirect non-safepoint call through table 0.
    CallIndirect(TypeId),
    /// Push the indirect function table index of `FuncId` as `i32`.
    FuncTableIndex(FuncId),
    /// Push the `OSWorker` address as `i32`.
    WorkerAddr,
    /// Push the address of `segment + offset` as `i32` (relocated in `.o`,
    /// constant in dynamic `.wasm`).
    DataAddr { segment: DataSegId, offset: u32 },
    /// Push the address of a named data symbol + `offset` as `i32` (relocated in `.o`).
    DataSymAddr { symbol: String, offset: u32 },
    /// Push `my + offset` as `i32`.
    FrameAddr(u32),
    /// Push `env.__baml_ro_base + offset_of(id) + addend` (scion mode only).
    ArenaRoAddr {
        id: IdIn<section::ReadOnly>,
        addend: u32,
    },
    /// Push `env.__baml_data_base + offset_of(id) + addend` (scion mode only).
    ArenaDataAddr {
        id: IdIn<section::Data>,
        addend: u32,
    },
    /// Push `site_id` (`i32.const` in `.o`/dynamic mode, or `env.__baml_site_base + id` in scion mode).
    SiteId(u32),
    /// `return_call` (produced by the planner from [`Terminator::TailCall`]).
    ReturnCall(FuncId),
    /// `return_call_indirect` (produced by the planner from [`Terminator::TailCall`]).
    ReturnCallIndirect(TypeId),
    /// Zero-bytecode liveness barrier keeping a boxed `(header, payload)` pair
    /// rooted across preceding safepoints; dropped during planning.
    KeepAlive(LocalId, LocalId),
}

impl From<Instruction<'static>> for Inst {
    fn from(i: Instruction<'static>) -> Self {
        Self::Wasm(i)
    }
}

impl Inst {
    pub fn local_get(l: LocalId) -> Self {
        Self::Wasm(Instruction::LocalGet(l.0))
    }
    pub fn local_set(l: LocalId) -> Self {
        Self::Wasm(Instruction::LocalSet(l.0))
    }
    pub fn local_tee(l: LocalId) -> Self {
        Self::Wasm(Instruction::LocalTee(l.0))
    }
    pub fn i32_const(v: i32) -> Self {
        Self::Wasm(Instruction::I32Const(v))
    }
    pub fn i64_const(v: i64) -> Self {
        Self::Wasm(Instruction::I64Const(v))
    }
}

/// A call argument or return operand.
#[derive(Clone, Copy, Debug)]
pub enum Operand {
    Local(LocalId),
    I32(i32),
    I64(i64),
    F64(f64),
    FrameAddr(u32),
    IncomingFp,
    Worker,
    DataAddr {
        segment: DataSegId,
        offset: u32,
    },
    ArenaRoAddr {
        id: IdIn<section::ReadOnly>,
        addend: u32,
    },
    ArenaDataAddr {
        id: IdIn<section::Data>,
        addend: u32,
    },
    FuncTableIndex(FuncId),
}

/// Target of a safepoint or tail call.
#[derive(Clone, Debug)]
pub enum Callee {
    Direct(FuncId),
    Indirect { ty: TypeId, index: Box<Operand> },
}

/// Effects of a safepoint call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub may_collect: bool,
    pub may_throw: bool,
    pub may_suspend: bool,
}

impl Effects {
    pub const ALL: Self = Self {
        may_collect: true,
        may_throw: true,
        may_suspend: true,
    };

    pub const fn is_site(self) -> bool {
        self.may_collect || self.may_suspend
    }
}

/// How a suspendable call's result reaches its result locals upon resume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeDelivery {
    None,
    Value { header: LocalId, payload: LocalId },
    I64(LocalId),
    F64(LocalId),
    I32(LocalId),
    ToFrame(u32),
}

impl ResumeDelivery {
    pub(crate) fn locals(self) -> Vec<LocalId> {
        match self {
            Self::None | Self::ToFrame(_) => vec![],
            Self::Value { header, payload } => vec![header, payload],
            Self::I64(l) | Self::F64(l) | Self::I32(l) => vec![l],
        }
    }
}

/// A call that is a safepoint (or needs an exception check).
#[derive(Clone, Debug)]
pub struct SafepointCall {
    pub callee: Callee,
    pub args: Vec<Operand>,
    pub results: Vec<LocalId>,
    pub effects: Effects,
    pub resume: ResumeDelivery,
    pub next: BlockId,
    pub on_exception: Option<BlockId>,
}

/// Block terminator.
#[derive(Clone, Debug)]
pub enum Terminator {
    Goto(BlockId),
    Branch {
        cond: LocalId,
        then_block: BlockId,
        else_block: BlockId,
    },
    Switch {
        index: LocalId,
        targets: Vec<BlockId>,
        default: BlockId,
    },
    Return(Vec<Operand>),
    TailCall {
        callee: Callee,
        args: Vec<Operand>,
    },
    Unreachable,
    Safepoint(Box<SafepointCall>),
}

impl Terminator {
    pub fn successors(&self) -> Vec<BlockId> {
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
            Self::Return(_) | Self::TailCall { .. } | Self::Unreachable => vec![],
            Self::Safepoint(s) => {
                let mut v = vec![s.next];
                v.extend(s.on_exception);
                v
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Block {
    pub(crate) insts: Vec<Inst>,
    pub(crate) term: Option<Terminator>,
}

/// How the resume thunk boxes this function's results into `worker.resume_value`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultBox {
    None,
    Value,
    ScalarWithHeader(i64),
    Call(FuncId),
}

/// Action taken when the prologue stack check detects stack overflow.
///
/// The check compares the new frame with `worker.stack_floor`, the end of the
/// task's stack, except in [`Self::SuspendOrCall`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowAction {
    /// For functions that recursion can go through. The check compares with
    /// `worker.stack_limit`, which the driver sets above the floor so that the
    /// JS engine's own stack, or a task stack that can still grow, never runs
    /// out unnoticed. A frame below the limit but above the floor continues at
    /// `suspend`, which suspends the task and then enters the function; one
    /// below the floor calls `overflow` with the worker and returns.
    SuspendOrCall {
        suspend: BlockId,
        overflow: FuncId,
    },
    CallAndReturn(FuncId),
    CallWithWorkerAndReturn(FuncId),
    Block(BlockId),
}

/// First frame offset available for scratch space (after the 16-byte frame header).
pub(crate) const FRAME_HEADER_SIZE: u32 = 16;

/// One function under construction.
#[derive(Clone, Debug)]
pub struct Function {
    pub(crate) name: String,
    pub(crate) abi: FunctionAbi,
    pub(crate) param_kinds: Vec<ParamKind>,
    pub(crate) param_locals: Vec<Vec<LocalId>>,
    pub(crate) results: Vec<ValType>,
    pub(crate) result_box: ResultBox,
    pub(crate) locals: Vec<LocalDecl>,
    pub(crate) num_wasm_params: u32,
    pub(crate) fp: Option<LocalId>,
    pub(crate) my: LocalId,
    pub(crate) blocks: Vec<Block>,
    pub(crate) entry: BlockId,
    pub(crate) scratch_end: u32,
    pub(crate) overflow: Option<OverflowAction>,
    /// Optional debug frame-chain index per block that terminates in a safepoint.
    pub(crate) block_debug_chain: FxHashMap<BlockId, u32>,
}

impl Function {
    pub fn new(name: &str, abi: FunctionAbi, params: &[ParamKind], results: &[ValType]) -> Self {
        let mut f = Self {
            name: name.to_string(),
            abi,
            param_kinds: params.to_vec(),
            param_locals: Vec::new(),
            results: results.to_vec(),
            result_box: default_result_box(results),
            locals: Vec::new(),
            num_wasm_params: 0,
            fp: None,
            my: LocalId(0),
            blocks: Vec::new(),
            entry: BlockId(0),
            scratch_end: FRAME_HEADER_SIZE,
            overflow: None,
            block_debug_chain: FxHashMap::default(),
        };
        if abi == FunctionAbi::Baml {
            f.fp = Some(f.add_decl(ValType::I32, LocalClass::FramePointer));
        }
        for &p in params {
            let locals = match p {
                ParamKind::Value => {
                    let v = f.new_value_local();
                    vec![v.header, v.payload]
                }
                ParamKind::RawRef => vec![f.add_decl(ValType::I32, LocalClass::RawRef)],
                ParamKind::Scalar(t) => vec![f.add_decl(t, LocalClass::Scalar)],
                ParamKind::Derived(t) => vec![f.add_decl(t, LocalClass::Derived)],
            };
            f.param_locals.push(locals);
        }
        f.num_wasm_params = to_u32(f.locals.len());
        f.my = f.add_decl(ValType::I32, LocalClass::FramePointer);
        f.entry = f.new_block();
        f
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn set_block_debug_chain(&mut self, block: BlockId, chain: u32) {
        self.block_debug_chain.insert(block, chain);
    }

    pub fn abi(&self) -> FunctionAbi {
        self.abi
    }

    pub fn wasm_params(&self) -> Vec<ValType> {
        self.locals[..self.num_wasm_params as usize]
            .iter()
            .map(|d| d.ty)
            .collect()
    }

    pub fn param_kinds(&self) -> &[ParamKind] {
        &self.param_kinds
    }

    pub fn results(&self) -> &[ValType] {
        &self.results
    }

    pub fn param(&self, i: usize) -> &[LocalId] {
        &self.param_locals[i]
    }

    pub fn frame_local(&self) -> LocalId {
        self.my
    }

    pub fn entry(&self) -> BlockId {
        self.entry
    }

    pub fn set_entry(&mut self, b: BlockId) {
        self.entry = b;
    }

    fn add_decl(&mut self, ty: ValType, class: LocalClass) -> LocalId {
        let id = LocalId(to_u32(self.locals.len()));
        self.locals.push(LocalDecl {
            ty,
            class,
            partner: None,
        });
        id
    }

    pub fn new_value_local(&mut self) -> ValueLocal {
        let header = self.add_decl(ValType::I64, LocalClass::ValueHeader);
        let payload = self.add_decl(ValType::I64, LocalClass::ValuePayload);
        self.locals[header.0 as usize].partner = Some(payload);
        self.locals[payload.0 as usize].partner = Some(header);
        ValueLocal { header, payload }
    }

    pub fn new_local(&mut self, ty: ValType, class: LocalClass) -> LocalId {
        match class {
            LocalClass::RawRef => assert_eq!(ty, ValType::I32, "RawRef locals are i32"),
            LocalClass::Scalar | LocalClass::Derived => {}
            LocalClass::ValueHeader | LocalClass::ValuePayload | LocalClass::FramePointer => {
                panic!("use new_value_local for Value locals; FramePointer locals are built in")
            }
        }
        self.add_decl(ty, class)
    }

    pub fn local_type(&self, l: LocalId) -> ValType {
        self.locals[l.0 as usize].ty
    }

    pub fn local_class(&self, l: LocalId) -> LocalClass {
        self.locals[l.0 as usize].class
    }

    pub fn new_block(&mut self) -> BlockId {
        let id = BlockId(to_u32(self.blocks.len()));
        self.blocks.push(Block::default());
        id
    }

    pub fn push(&mut self, b: BlockId, inst: Inst) {
        self.blocks[b.index()].insts.push(inst);
    }

    pub fn extend(&mut self, b: BlockId, insts: impl IntoIterator<Item = Inst>) {
        self.blocks[b.index()].insts.extend(insts);
    }

    pub fn terminate(&mut self, b: BlockId, t: Terminator) {
        self.blocks[b.index()].term = Some(t);
    }

    pub fn num_blocks(&self) -> usize {
        self.blocks.len()
    }

    pub fn num_locals(&self) -> usize {
        self.locals.len()
    }

    pub fn reserve_scratch(&mut self, size: u32, align: u32) -> Result<u32, crate::EmitError> {
        assert!(
            align.is_power_of_two() && align <= 16,
            "scratch alignment must be a power of two <= 16"
        );
        let limit = bex2_heap_types::site_table::MAX_FRAME_SIZE;
        let off = self
            .scratch_end
            .checked_next_multiple_of(align)
            .ok_or_else(|| crate::EmitError::FrameTooLarge {
                function: self.name.clone(),
                size: u32::MAX,
                limit,
            })?;
        let end = off
            .checked_add(size)
            .ok_or_else(|| crate::EmitError::FrameTooLarge {
                function: self.name.clone(),
                size: u32::MAX,
                limit,
            })?;
        if end > limit {
            return Err(crate::EmitError::FrameTooLarge {
                function: self.name.clone(),
                size: end,
                limit,
            });
        }
        self.scratch_end = end;
        Ok(off)
    }

    pub fn set_overflow(&mut self, action: OverflowAction) {
        self.overflow = Some(action);
    }

    pub fn set_result_box(&mut self, rb: ResultBox) {
        self.result_box = rb;
    }

    pub(crate) fn has_scratch(&self) -> bool {
        self.scratch_end > FRAME_HEADER_SIZE
    }
}

fn default_result_box(results: &[ValType]) -> ResultBox {
    match results {
        [] => ResultBox::None,
        [ValType::I64, ValType::I64] => ResultBox::Value,
        _ => ResultBox::ScalarWithHeader(0),
    }
}
