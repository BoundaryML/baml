//! The function IR: a control-flow graph over typed wasm locals.
//!
//! A [`Function`] is built by the lowering code. Its blocks hold straight-line
//! wasm instructions ([`Inst`]) and end in a [`Terminator`]. Calls that are
//! safepoints are terminators ([`SafepointCall`]); the planner
//! ([`crate::plan`]) expands them into spills, the call, the status check,
//! and reloads, and adds the prologue and the resume landings.
//!
//! Branch conditions and switch indices are read from `i32` locals, not from
//! the operand stack. Every block starts and ends with an empty operand stack.

use wasm_encoder::{Instruction, ValType};

use crate::util::to_u32;

/// A wasm local of a [`Function`]. The number is the wasm local index.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalId(pub(crate) u32);

impl LocalId {
    /// The wasm local index.
    pub fn index(self) -> u32 {
        self.0
    }
}

/// A block of a [`Function`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub(crate) u32);

impl BlockId {
    /// The block's position in the function's block list.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A function of a [`crate::ModuleBuilder`]: an import, a declared function,
/// or a generated resume thunk.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FuncId(pub(crate) u32);

/// A function type interned in a [`crate::ModuleBuilder`]. The number is the
/// final type index.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeId(pub(crate) u32);

impl TypeId {
    /// The wasm type index.
    pub fn index(self) -> u32 {
        self.0
    }
}

/// What a local holds, as far as the collector and the planner are concerned.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LocalClass {
    /// The `i64` header half of a 16-byte `Value`. Its partner is the payload.
    ValueHeader,
    /// The `i64` payload half of a 16-byte `Value`. Its partner is the header.
    ValuePayload,
    /// An `i32` pointer to the start of a heap object. Spilled at every site
    /// where it is live and listed in the site's reference map.
    RawRef,
    /// A value that is not a heap reference. Spilled only at suspendable sites.
    Scalar,
    /// An interior or otherwise derived pointer. It must not be live across a
    /// site that may collect or suspend; the planner rejects the function if
    /// it is.
    Derived,
    /// The function's incoming `fp` parameter or its frame pointer `my`.
    /// Never spilled; the planner recomputes it.
    FramePointer,
}

/// A parameter of a BAML function, in the wasm signature after the `fp`
/// parameter.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ParamKind {
    /// A 16-byte value passed as `(i64 header, i64 payload)`.
    Value,
    /// An `i32` heap reference.
    RawRef,
    /// A non-reference scalar of the given type.
    Scalar(ValType),
    /// A derived pointer of the given type.
    Derived(ValType),
}

impl ParamKind {
    pub(crate) fn push_wasm_types(self, out: &mut Vec<ValType>) {
        match self {
            ParamKind::Value => {
                out.push(ValType::I64);
                out.push(ValType::I64);
            }
            ParamKind::RawRef => out.push(ValType::I32),
            ParamKind::Scalar(t) | ParamKind::Derived(t) => out.push(t),
        }
    }
}

/// The calling convention of a defined function.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FunctionAbi {
    /// A compiled BAML function: wasm parameter 0 is the caller's frame
    /// pointer `fp`. It may have a frame and resume entry points.
    Baml,
    /// Any other signature (trampolines, adapters). There is no `fp`
    /// parameter, no prologue, and no frame. The lowering sets the
    /// [`Function::frame_local`] itself if a safepoint needs it (for the
    /// `worker.top_fp` store before runtime and indirect calls). A safepoint
    /// that would need a spill or a resume landing is an error.
    Raw,
}

/// A 16-byte value held in two locals.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ValueLocal {
    /// The `i64` header local.
    pub header: LocalId,
    /// The `i64` payload local.
    pub payload: LocalId,
}

#[derive(Clone, Debug)]
pub(crate) struct LocalDecl {
    pub(crate) ty: ValType,
    pub(crate) class: LocalClass,
    /// The other half of a `Value` pair.
    pub(crate) partner: Option<LocalId>,
}

/// A straight-line instruction inside a block.
///
/// Structured control instructions (`block`, `loop`, `if`, `else`, `end`,
/// `br*`, `return*`) and raw `call`/`call_indirect` are not allowed in
/// [`Inst::Wasm`]; use terminators and [`Inst::Call`] / [`Inst::CallIndirect`].
/// Non-safepoint calls are ordinary instructions.
#[derive(Clone, Debug)]
pub enum Inst {
    /// A plain wasm instruction.
    Wasm(Instruction<'static>),
    /// A direct call that is not a safepoint.
    Call(FuncId),
    /// An indirect call through table 0 that is not a safepoint. The table
    /// index is on top of the operand stack.
    CallIndirect(TypeId),
    /// Push the absolute table index of the function as an `i32` (adds the
    /// function to the module's element segment).
    FuncTableIndex(FuncId),
    /// Push the worker address as an `i32`.
    WorkerAddr,
    /// Push `my + offset` as an `i32`: the address of a byte in this
    /// function's frame (see [`Function::reserve_scratch`]). In a function
    /// without a frame `my` equals the incoming `fp`.
    FrameAddr(u32),
    /// `return_call`. Produced by the planner from [`Terminator::TailCall`];
    /// not allowed in blocks built by the lowering.
    ReturnCall(FuncId),
    /// `return_call_indirect` through table 0. Produced by the planner; not
    /// allowed in blocks built by the lowering.
    ReturnCallIndirect(TypeId),
}

impl From<Instruction<'static>> for Inst {
    fn from(i: Instruction<'static>) -> Self {
        Inst::Wasm(i)
    }
}

impl Inst {
    /// `local.get`
    pub fn local_get(l: LocalId) -> Inst {
        Inst::Wasm(Instruction::LocalGet(l.0))
    }
    /// `local.set`
    pub fn local_set(l: LocalId) -> Inst {
        Inst::Wasm(Instruction::LocalSet(l.0))
    }
    /// `local.tee`
    pub fn local_tee(l: LocalId) -> Inst {
        Inst::Wasm(Instruction::LocalTee(l.0))
    }
    /// `i32.const`
    pub fn i32_const(v: i32) -> Inst {
        Inst::Wasm(Instruction::I32Const(v))
    }
    /// `i64.const`
    pub fn i64_const(v: i64) -> Inst {
        Inst::Wasm(Instruction::I64Const(v))
    }
}

/// A simple call argument or return value.
#[derive(Clone, Copy, Debug)]
pub enum Operand {
    /// The value of a local.
    Local(LocalId),
    /// An `i32` constant.
    I32(i32),
    /// An `i64` constant.
    I64(i64),
    /// An `f64` constant.
    F64(f64),
    /// `my + offset`: an address in this function's frame. `FrameAddr(0)` is
    /// the frame pointer to pass as a callee's `fp`.
    FrameAddr(u32),
    /// The `fp` this function was called with (`my + frame_size`). Pass this
    /// as the callee's `fp` in a tail call.
    IncomingFp,
    /// The worker address (an `i32`), as [`Inst::WorkerAddr`] pushes it.
    Worker,
}

/// The target of a safepoint call or a tail call.
#[derive(Clone, Copy, Debug)]
pub enum Callee {
    /// A defined function or an import. Calls to imports are runtime calls
    /// and store `my` to `worker.top_fp` first.
    Direct(FuncId),
    /// A call through table 0 with the given type; `index` is the table
    /// index. Stores `my` to `worker.top_fp` first.
    Indirect {
        /// The callee's function type.
        ty: TypeId,
        /// The table index operand.
        index: Operand,
    },
}

/// The effects of a safepoint call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// The callee may run the collector (directly or by calling BAML code).
    pub may_collect: bool,
    /// The callee may return with an exception pending.
    pub may_throw: bool,
    /// The callee may suspend the task.
    pub may_suspend: bool,
}

impl Effects {
    /// A call to a BAML function that may collect, throw, and suspend.
    pub const ALL: Effects = Effects {
        may_collect: true,
        may_throw: true,
        may_suspend: true,
    };

    pub(crate) fn is_site(self) -> bool {
        self.may_collect || self.may_suspend
    }
}

/// How a suspendable call's result reaches the call's result locals when the
/// function is resumed at this site. The driver always stores a boxed 16-byte
/// value in `worker.resume_value`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeDelivery {
    /// The call has no result.
    None,
    /// The header and payload go to these locals.
    Value {
        /// Receives the header (bytes 0..8).
        header: LocalId,
        /// Receives the payload (bytes 8..16).
        payload: LocalId,
    },
    /// The payload goes to an `i64` local.
    I64(LocalId),
    /// The payload, reinterpreted as `f64`, goes to an `f64` local.
    F64(LocalId),
    /// The low 32 bits of the payload go to an `i32` local.
    I32(LocalId),
    /// The 16 bytes are copied to `my + offset`. Use this when the call
    /// returns its result through an out-pointer into frame scratch space and
    /// the code after the call loads it from there.
    ToFrame(u32),
}

impl ResumeDelivery {
    pub(crate) fn locals(self) -> Vec<LocalId> {
        match self {
            ResumeDelivery::None | ResumeDelivery::ToFrame(_) => vec![],
            ResumeDelivery::Value { header, payload } => vec![header, payload],
            ResumeDelivery::I64(l) | ResumeDelivery::F64(l) | ResumeDelivery::I32(l) => vec![l],
        }
    }
}

/// A call that is a safepoint (or at least needs an exception check).
///
/// Sequence after expansion: spill live references (and, at suspendable
/// sites, live scalars), store the site id at `my + 0`, store `my` to
/// `worker.top_fp` for runtime and indirect calls, push the arguments, call,
/// store the results, check for suspension, reload spilled locals, check for
/// an exception, continue at `next`.
///
/// A call with neither `may_collect` nor `may_suspend` is not a site: it gets
/// no spills, no site id, and no `top_fp` store, only the exception check if
/// `may_throw`.
#[derive(Clone, Debug)]
pub struct SafepointCall {
    /// The function called.
    pub callee: Callee,
    /// The arguments, in wasm parameter order (including the callee's `fp`
    /// for BAML callees, normally [`Operand::FrameAddr`]`(0)`).
    pub args: Vec<Operand>,
    /// Locals that receive the call's results, in result order.
    pub results: Vec<LocalId>,
    /// What the call may do.
    pub effects: Effects,
    /// How the result is delivered when the function is resumed here.
    /// Required to cover exactly the `results` locals when `may_suspend`.
    pub resume: ResumeDelivery,
    /// Where execution continues after a normal return.
    pub next: BlockId,
    /// Where execution continues when an exception is pending after the
    /// call. Required when `may_throw`. The block sees all locals reloaded.
    pub on_exception: Option<BlockId>,
}

/// How a block ends.
#[derive(Clone, Debug)]
pub enum Terminator {
    /// Unconditional jump.
    Goto(BlockId),
    /// Jump to `then_block` if the `i32` local `cond` is nonzero.
    Branch {
        /// The `i32` condition local.
        cond: LocalId,
        /// Target when `cond != 0`.
        then_block: BlockId,
        /// Target when `cond == 0`.
        else_block: BlockId,
    },
    /// `br_table` on the `i32` local `index`.
    Switch {
        /// The `i32` index local.
        index: LocalId,
        /// Targets for index `0..targets.len()`.
        targets: Vec<BlockId>,
        /// Target for any other index.
        default: BlockId,
    },
    /// Return these values.
    Return(Vec<Operand>),
    /// `return_call` / `return_call_indirect`. Pass [`Operand::IncomingFp`]
    /// as a BAML callee's `fp`.
    TailCall {
        /// The callee.
        callee: Callee,
        /// The arguments, in wasm parameter order.
        args: Vec<Operand>,
    },
    /// Trap.
    Unreachable,
    /// A call that is a safepoint.
    Safepoint(Box<SafepointCall>),
}

impl Terminator {
    /// The successor blocks, in order, possibly with duplicates.
    pub fn successors(&self) -> Vec<BlockId> {
        match self {
            Terminator::Goto(b) => vec![*b],
            Terminator::Branch {
                then_block,
                else_block,
                ..
            } => vec![*then_block, *else_block],
            Terminator::Switch {
                targets, default, ..
            } => {
                let mut v = targets.clone();
                v.push(*default);
                v
            }
            Terminator::Return(_) | Terminator::TailCall { .. } | Terminator::Unreachable => {
                vec![]
            }
            Terminator::Safepoint(s) => {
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

/// How the resume thunk turns the function's results into the boxed value it
/// stores in `worker.resume_value`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultBox {
    /// No results; the thunk stores nothing.
    None,
    /// Results are `(i64 header, i64 payload)`, stored as is.
    Value,
    /// One scalar result stored as the payload with this constant header.
    /// `i64` is stored as is, `f64` by bit pattern, `i32` zero-extended.
    ScalarWithHeader(i64),
    /// Pass the results to this function, which returns `(i64, i64)`.
    Call(FuncId),
}

/// What a function with a frame does when the frame would cross
/// `worker.stack_limit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowAction {
    /// Store the incoming `fp` to `worker.top_fp`, call this import (no
    /// parameters, no results; it raises the exception), and return zeros.
    CallAndReturn(FuncId),
    /// Like [`OverflowAction::CallAndReturn`], but the import takes the
    /// worker address as its only parameter and may return one `i32`, which
    /// is dropped.
    CallWithWorkerAndReturn(FuncId),
    /// Jump to this block. `my` is set but the frame is not usable: the block
    /// must not contain safepoints or touch the frame.
    Block(BlockId),
}

/// One function under construction.
///
/// ```
/// use baml_wasm::{Function, FunctionAbi, Inst, Operand, ParamKind, Terminator};
/// use wasm_encoder::ValType;
///
/// let mut f = Function::new("add1", FunctionAbi::Baml, &[ParamKind::Scalar(ValType::I64)], &[ValType::I64]);
/// let x = f.param(0)[0];
/// let b = f.entry();
/// f.push(b, Inst::local_get(x));
/// f.push(b, Inst::i64_const(1));
/// f.push(b, wasm_encoder::Instruction::I64Add.into());
/// f.push(b, Inst::local_set(x));
/// f.terminate(b, Terminator::Return(vec![Operand::Local(x)]));
/// ```
#[derive(Clone, Debug)]
pub struct Function {
    pub(crate) name: String,
    pub(crate) abi: FunctionAbi,
    /// Locals of each parameter (one, or two for a `Value`).
    pub(crate) param_locals: Vec<Vec<LocalId>>,
    pub(crate) results: Vec<ValType>,
    pub(crate) result_box: ResultBox,
    pub(crate) locals: Vec<LocalDecl>,
    /// Number of wasm parameters (including `fp` for BAML functions).
    pub(crate) num_wasm_params: u32,
    pub(crate) fp: Option<LocalId>,
    pub(crate) my: LocalId,
    pub(crate) blocks: Vec<Block>,
    pub(crate) entry: BlockId,
    pub(crate) scratch_end: u32,
    pub(crate) overflow: Option<OverflowAction>,
}

/// First frame offset available for scratch space (after the 16-byte frame
/// header).
pub(crate) const FRAME_HEADER_SIZE: u32 = 16;

impl Function {
    /// Starts a function. For [`FunctionAbi::Baml`] wasm parameter 0 is the
    /// incoming `fp`, followed by `params`. An entry block is created.
    pub fn new(name: &str, abi: FunctionAbi, params: &[ParamKind], results: &[ValType]) -> Self {
        let mut f = Function {
            name: name.to_string(),
            abi,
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

    /// The function's name (used in the name section and in errors).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The calling convention.
    pub fn abi(&self) -> FunctionAbi {
        self.abi
    }

    /// The wasm parameter types, including `fp` for BAML functions.
    pub fn wasm_params(&self) -> Vec<ValType> {
        self.locals[..self.num_wasm_params as usize]
            .iter()
            .map(|d| d.ty)
            .collect()
    }

    /// The wasm result types.
    pub fn results(&self) -> &[ValType] {
        &self.results
    }

    /// The locals of parameter `i` (not counting `fp`): two for a `Value`
    /// (header, payload), one otherwise.
    pub fn param(&self, i: usize) -> &[LocalId] {
        &self.param_locals[i]
    }

    /// The frame pointer `my` (an `i32`). Read it to address the frame; do
    /// not write it in a BAML function.
    pub fn frame_local(&self) -> LocalId {
        self.my
    }

    /// The entry block.
    pub fn entry(&self) -> BlockId {
        self.entry
    }

    /// Makes `b` the entry block.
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

    /// Adds a `Value` local pair.
    pub fn new_value_local(&mut self) -> ValueLocal {
        let header = self.add_decl(ValType::I64, LocalClass::ValueHeader);
        let payload = self.add_decl(ValType::I64, LocalClass::ValuePayload);
        self.locals[header.0 as usize].partner = Some(payload);
        self.locals[payload.0 as usize].partner = Some(header);
        ValueLocal { header, payload }
    }

    /// Adds a local of class `RawRef` (type `i32`), `Scalar`, or `Derived`.
    ///
    /// # Panics
    /// For the `Value*` and `FramePointer` classes, or a `RawRef` that is not
    /// `i32`.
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

    /// The type of a local.
    pub fn local_type(&self, l: LocalId) -> ValType {
        self.locals[l.0 as usize].ty
    }

    /// The class of a local.
    pub fn local_class(&self, l: LocalId) -> LocalClass {
        self.locals[l.0 as usize].class
    }

    /// Adds an empty block without a terminator.
    pub fn new_block(&mut self) -> BlockId {
        let id = BlockId(to_u32(self.blocks.len()));
        self.blocks.push(Block::default());
        id
    }

    /// Appends an instruction to a block.
    pub fn push(&mut self, b: BlockId, inst: Inst) {
        self.blocks[b.index()].insts.push(inst);
    }

    /// Appends instructions to a block.
    pub fn extend(&mut self, b: BlockId, insts: impl IntoIterator<Item = Inst>) {
        self.blocks[b.index()].insts.extend(insts);
    }

    /// Sets a block's terminator, replacing any earlier one.
    pub fn terminate(&mut self, b: BlockId, t: Terminator) {
        self.blocks[b.index()].term = Some(t);
    }

    /// The number of blocks.
    pub fn num_blocks(&self) -> usize {
        self.blocks.len()
    }

    /// The number of locals, parameters included.
    pub fn num_locals(&self) -> usize {
        self.locals.len()
    }

    /// Reserves `size` bytes of frame scratch space with the given alignment
    /// (at most 16) and returns the offset from `my`. A function that reserves
    /// scratch space always has a frame.
    ///
    /// # Panics
    /// If `align` is not a power of two at most 16.
    pub fn reserve_scratch(&mut self, size: u32, align: u32) -> u32 {
        assert!(
            align.is_power_of_two() && align <= 16,
            "scratch alignment must be a power of two <= 16"
        );
        let off = self.scratch_end.next_multiple_of(align);
        self.scratch_end = off + size;
        off
    }

    /// Sets what happens on stack overflow. Required for a BAML function that
    /// ends up with a frame.
    pub fn set_overflow(&mut self, action: OverflowAction) {
        self.overflow = Some(action);
    }

    /// Sets how the resume thunk boxes the results. The default is
    /// [`ResultBox::Value`] for `(i64, i64)` results, [`ResultBox::None`] for
    /// no results, and [`ResultBox::ScalarWithHeader`]`(0)` otherwise.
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
