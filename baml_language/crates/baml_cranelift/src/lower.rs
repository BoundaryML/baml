//! MIR -> Cranelift CLIF lowering for a single [`CompiledFuncSpec`].
//!
//! ## Value Representation & GC Safety
//! Every MIR `Local` is a Cranelift `Variable` of type `types::I128` (16-byte
//! `bex2_heap_types::Value`: low 64 bits = `header`, high 64 bits = `payload`)
//! marked with `declare_var_needs_stack_map`. Every intermediate `I128` value
//! is also registered for stack-map tracking, and a pre-`finalize()` SSA
//! alias-resolution pass guarantees no resolved `I128` value escapes tracking
//! across any call safepoint.
//!
//! For closures, the incoming `closure_ptr` (`I64`) is packed into a
//! `declare_var_needs_stack_map` `I128` `Value` (`TAG_OBJ_FUNCTION`,
//! `closure_ptr`) so it goes through the uniform `I128` GC-rooting and
//! `gc_verify` path across all calls and safepoints.

use baml_bcu::{
    BcuSpan, FuncId, LocalTypeDecl, TypeDefId, WellKnownType,
    mir::{
        AggregateKind, BinOp, BlockId, CallHeapOp, CellId, Constant, FallibleHeapOp,
        InPlaceMutAllocHeapOp, IndexKind, InlineHeapOp, InlineScopeId, IntrinsicOp, Landing, Local,
        MirFunctionBody, MirFunctionKind, Operand, OperandKind, Place, RuntimeTy, Rvalue,
        StatementKind, SwitchKey, Terminator, TyTemplate, TyTemplateInterface, TypeTest, UnaryOp,
    },
};
use baml_mir_linker::{
    LinkedMirProgram,
    escape::{EscapeFacts, ProgramEscape, Release},
};
use baml_native_plan::{
    patterns::{self, PlainSpawnMatch, StdlibInlineMethod, TailCallFrame},
    safepoint::{SafepointPlan, analyze_safepoint_points},
    threads::ThreadModel,
};
use baml_type::{Literal, typetag};
use bex2_abi::{
    ARRAY_LEN_OFFSET, ARRAY_PTR_OFFSET, ARRAY_STORAGE_CAPACITY_OFFSET, ARRAY_STORAGE_DATA_OFFSET,
    ARRAY_STORAGE_ELEM_TAG_OFFSET, ARRAY_STORAGE_LARGE_MIN_CAPACITY, BOUND_METHOD_ENTRY_OFFSET,
    BOUND_METHOD_RECEIVER_OFFSET, BYTES_LEN_OFFSET, BigintOp, CARD_SHIFT, CELL_VALUE_OFFSET,
    CLOSURE_CAPTURES_OFFSET, CLOSURE_ENTRY_OFFSET, ENUM_VARIANT_INDEX_OFFSET, FUTURE_STATE_OFFSET,
    FUTURE_VALUE_OFFSET, HOOK_STEP_ARGC_OFFSET, HOOK_STEP_ARGS_OFFSET, HOOK_STEP_DONE,
    HOOK_STEP_FN_PTR_OFFSET, HOOK_STEP_OUT_SIZE, HOOK_STEP_ROOTS_OFFSET,
    HOOK_STEP_STATE_OR_RESULT_OFFSET, HOOK_STEP_TAIL_CALL, HOOK_STEP_TYPE_ARG_COUNT_OFFSET,
    HOOK_STEP_TYPE_ARGS_ARR_OFFSET, INSTANCE_CLASS_OFFSET, INSTANCE_IDENTITY_ID_OFFSET,
    INSTANCE_SLOTS_OFFSET, INSTANCE_TYPE_ARGS_OFFSET, INSTANCE_TYPE_TAG_OFFSET,
    LARGE_OBJECT_THRESHOLD, MAP_LEN_OFFSET, OBJECT_HEADER_LAYOUT_OFFSET,
    OS_WORKER_ALLOCATION_CURSOR_OFFSET, OS_WORKER_ALLOCATION_LIMIT_OFFSET,
    OS_WORKER_ASYNC_FAST_RESULT_OFFSET, OS_WORKER_CARD_TABLE_BIAS_OFFSET,
    OS_WORKER_GLOBALS_PTR_OFFSET, OS_WORKER_HANDLING_CTX_OFFSET, OS_WORKER_HAS_EXCEPTION_OFFSET,
    OS_WORKER_STACK_LIMIT_OFFSET, OS_WORKER_THROWN_CONTEXT_OFFSET, OS_WORKER_THROWN_VALUE_OFFSET,
    PANIC_BIT, PREPARED_CALL_ARGS_ARG_COUNT_OFFSET, PREPARED_CALL_ARGS_ARGS_OFFSET,
    PREPARED_CALL_ARGS_SIZE, PREPARED_CALL_ARGS_TYPE_ARG_COUNT_OFFSET,
    PREPARED_CALL_ARGS_TYPE_ARGS_OFFSET, RAW_FUNCTION_ENTRY_OFFSET, RUST_INSTANCE_SLOTS_OFFSET,
    RUST_INSTANCE_TYPE_ARGS_OFFSET, RUST_INSTANCE_TYPE_TAG_OFFSET, RtTrap, TAG_OBJ_ARRAY,
    TAG_OBJ_CELL, TAG_OBJ_FUNCTION, TAG_OBJ_MAP, TAG_OBJ_STRING, TAG_OBJ_TYPE, TUPLE_DATA_OFFSET,
    TUPLE_LEN_OFFSET, TUPLE_SLOT_SIZE, TUPLE_SLOT_VALUE_OFFSET, TYPE_ID_MASK, VALUE_HEADER_OFFSET,
    VALUE_PAYLOAD_OFFSET, VALUE_SIZE, WORD_SIZE, instance_alloc_size, truncate_class_tag,
    truncate_enum_tag,
};
use bex2_heap_types::{
    FUTURE_READY, ObjectLayout, TAG_TRUNC_CLASS, TAG_TRUNC_ENUM, TYPE_CANONICAL_ID_BIGINT,
    TYPE_CANONICAL_ID_BOOL, TYPE_CANONICAL_ID_FLOAT, TYPE_CANONICAL_ID_INT,
    TYPE_CANONICAL_ID_NOMINAL_MIN, TYPE_CANONICAL_ID_NULL, TYPE_CANONICAL_ID_STRING,
    TYPE_CANONICAL_ID_TYPE, TYPE_CANONICAL_ID_UINT8ARRAY, TYPE_OBJECT_CANONICAL_ID_OFFSET,
    TruncatedTypeTag, TypeTag,
};
use cranelift_codegen::{
    ir::{
        self, BlockCall, InstBuilder, JumpTableData, MemFlagsData, StackSlotData, StackSlotKind,
        condcodes::{FloatCC, IntCC},
        types,
    },
    isa::TargetFrontendConfig,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataId, FuncId as CraneliftFuncId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    RuntimeProfile, UnsupportedMir,
    heap_ops::{HeapLowering, Lowering, Opnd},
    reach::{
        BINARY_OPS, Bep092RustFnSpec, BuiltinCallee, CallValAbi, CompiledFuncKey, CompiledFuncSpec,
        NamedType, ReachableSet, RustCallAbi, ScalarAbi, TypeKey, scalar_tag, template_to_type_key,
    },
    rodata::{RuntimeTable, instance_value_header, nominal_type_tag},
    symbols::{
        CallValAbiClifExt, CompiledSymbols, PtrSource, Rt, RtRet, RuntimeCallSpec, RuntimeFuncs,
        ScalarAbiClifExt, internal_baml_sig, ret, trampoline_sig,
    },
};

/// An ABI offset or size as a CLIF memory offset.
pub(crate) fn off(x: impl TryInto<i32, Error: std::fmt::Debug>) -> i32 {
    x.try_into().unwrap()
}

/// An ABI offset, size or constant as a CLIF `i64` immediate.
pub(crate) fn imm(x: impl TryInto<i64, Error: std::fmt::Debug>) -> i64 {
    x.try_into().unwrap()
}

/// An `ExplicitSlot` of `bytes` bytes aligned to `1 << align_shift`.
pub(crate) fn explicit_slot(
    b: &mut FunctionBuilder<'_>,
    bytes: usize,
    align_shift: u8,
) -> ir::StackSlot {
    let bytes = u32::try_from(bytes).expect("stack buffer fits u32");
    b.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        bytes,
        align_shift,
    ))
}

/// Where a heap op checks for a pending exception relative to boxing its result.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExcCheck {
    Never,
    BeforeBox,
    AfterBox,
}

/// What a runtime helper call produced, by its [`RtRet`].
#[derive(Clone, Copy)]
enum Called {
    Void,
    Val(LoweredVal),
    /// A `TrampolineFn` pointer and the `PreparedCallArgs` slot it reads.
    Prepared(ir::Value, ir::StackSlot),
}

/// The Rust type a call to a helper with return-shape marker `Self` yields.
trait RtVal: 'static {
    type Val;
    fn take(called: Called) -> Self::Val;
}

macro_rules! rt_vals {
    ($($ret:ident: $val:ty = $pat:pat => $e:expr;)*) => {$(
        impl RtVal for ret::$ret {
            type Val = $val;
            fn take(called: Called) -> $val {
                match called {
                    $pat => $e,
                    _ => unreachable!(concat!("helper declared `", stringify!($ret), "` returned another shape")),
                }
            }
        }
    )*};
}

rt_vals! {
    Void: () = Called::Void => ();
    Int: ir::Value = Called::Val(LoweredVal::Int(v)) => v;
    Bool: ir::Value = Called::Val(LoweredVal::Bool(v)) => v;
    WordBool: ir::Value = Called::Val(LoweredVal::Bool(v)) => v;
    Float: ir::Value = Called::Val(LoweredVal::Float(v)) => v;
    Pair: GcVal = Called::Val(LoweredVal::Boxed(v)) => v;
    Out: GcVal = Called::Val(LoweredVal::Boxed(v)) => v;
    Resumable: GcVal = Called::Val(LoweredVal::Boxed(v)) => v;
    Prepared: (ir::Value, ir::StackSlot) = Called::Prepared(p, slot) => (p, slot);
}

/// Program-wide facts that decide which heap accesses need atomics.
pub(crate) struct SharingAnalysis {
    pub(crate) escape: ProgramEscape,
    pub(crate) threads: ThreadModel,
}

/// Whether a heap access must be ordered against other threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sharing {
    /// Another thread may access the object at the same time: `Value` slots
    /// are relaxed atomics, containers are locked.
    Shared,
    /// Only this thread can reach the object: plain loads and stores.
    Local,
}

/// Which of one function's heap accesses must be ordered against other
/// threads.
struct AccessSharing {
    /// No other task can run this program's code at the same time.
    single_threaded: bool,
    facts: EscapeFacts,
}

impl AccessSharing {
    fn when(&self, proven_local: bool) -> Sharing {
        if self.single_threaded || proven_local {
            Sharing::Local
        } else {
            Sharing::Shared
        }
    }

    /// The sharing of the object `place` evaluates to.
    fn of(&self, place: &Place) -> Sharing {
        self.when(self.facts.object_is_thread_local(place))
    }

    /// The sharing of the object `operand` evaluates to.
    fn of_operand(&self, operand: &Operand) -> Sharing {
        self.when(self.proven_local(operand))
    }

    /// The sharing of the object a heap op works on: its first argument.
    fn of_receiver(&self, args: &[Operand]) -> Sharing {
        args.first()
            .map_or(Sharing::Shared, |arg| self.of_operand(arg))
    }

    /// Whether escape analysis proves no other thread can reach the object
    /// `operand` evaluates to: then the runtime may also release memory only
    /// that object refers to.
    fn proven_local(&self, operand: &Operand) -> bool {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => self.facts.object_is_thread_local(place),
            Operand::Constant(_) => false,
        }
    }

    /// The sharing of an object the analysis does not name: cells, globals.
    fn of_unknown(&self) -> Sharing {
        self.when(false)
    }
}

/// Zero-cost witness that an allocated heap pointer resides strictly in the
/// nursery (inline TLAB bump-allocation path, `alloc_size <= LARGE_OBJECT_THRESHOLD`),
/// whose cards are unconditionally pre-dirtied (`NB-06`). Only
/// [`FreshNurseryPtr`] may be initialized via unbarriered
/// `NoSafepoint::store_fresh_nursery_slot`; objects obtained from
/// `baml_rt_alloc_instance` (which may live in LOS or have clean cards) must
/// go through barriered `NoSafepoint::store_value_atomic`.
#[derive(Clone, Copy)]
struct FreshNurseryPtr(ir::Value);

/// Zero-cost proof that an unwind handler block carries [`Landing`] metadata
/// (`NB-37`). Constructed exclusively via [`FuncLowerer::validate_unwind`], so
/// `emit_unwind_transfer` can never silently clear `has_exception` on a
/// landing-less handler block.
#[derive(Clone, Copy)]
struct ValidUnwindTarget {
    block: BlockId,
    landing: Landing,
}

/// One deduplicated MIR source location (`inline` scope + `span`) tagged on
/// Cranelift IR instructions via `FunctionBuilder::set_srcloc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MirSourceLoc {
    pub(crate) inline: Option<InlineScopeId>,
    pub(crate) span: Option<BcuSpan>,
}

pub(crate) struct LoweredFunction {
    pub(crate) func: ir::Function,
    pub(crate) source_locs: Vec<MirSourceLoc>,
    /// `I64` payloads produced by explicit known-scalar (`int`/`float`/`bool`)
    /// unboxing of an `I128` `Value`, exempted from GC-pointer taint in
    /// [`crate::gc_verify::verify_gc_safepoints`].
    #[cfg(any(debug_assertions, test))]
    pub(crate) known_scalar_values: rustc_hash::FxHashSet<ir::Value>,
}

/// Lowers one reachable MIR function (or flattened lambda) into a finalized
/// Cranelift [`ir::Function`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_mir_function(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    spec: &CompiledFuncSpec,
    profile: RuntimeProfile,
    sharing: &SharingAnalysis,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> Result<LoweredFunction, UnsupportedMir> {
    let cl_id = symbols.internal_func_id(spec.id);
    let sig = internal_baml_sig(spec);
    let mut func =
        ir::Function::with_name_signature(ir::UserFuncName::user(0, cl_id.as_u32()), sig);

    let body = spec.mir_body(program);
    let safepoints = analyze_safepoint_points(body);
    let access = AccessSharing {
        single_threaded: sharing.threads == ThreadModel::Single,
        facts: sharing
            .escape
            .facts(&program.type_defs, body, spec.key.resolve(program).arity),
    };

    let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
    let mut lowerer = FuncLowerer {
        program,
        reach,
        symbols,
        spec,
        body,
        profile,
        access,
        builder: &mut builder,
        closure_var: None,
        type_arg_vars: Vec::with_capacity(spec.type_arity),
        local_vars: Vec::with_capacity(body.locals.len()),
        blocks: Vec::with_capacity(body.blocks.len()),
        func_refs: FxHashMap::default(),
        data_gvs: FxHashMap::default(),
        trampoline_sig_ref: None,
        safepoints,
        shielded_var: None,
        current_block_shielded: false,
        saved_handling_ctx_var: None,
        source_locs: Vec::new(),
        source_loc_map: FxHashMap::default(),
        #[cfg(any(debug_assertions, test))]
        known_scalar_values: rustc_hash::FxHashSet::default(),
    };

    lowerer.lower_body()?;
    let source_locs = lowerer.source_locs;
    #[cfg(any(debug_assertions, test))]
    let known_scalar_values = lowerer.known_scalar_values;

    // Pre-finalize SSA alias-resolution pass: ensure every resolved `I128`
    // (`Value`) in the function is registered in `stack_map_values` so no
    // GC-managed value can slip past Cranelift's safepoint spiller through
    // trivial-phi elimination / aliasing.
    resolve_and_register_stack_map_values(&mut builder);

    builder.finalize(frontend_config);
    Ok(LoweredFunction {
        func,
        source_locs,
        #[cfg(any(debug_assertions, test))]
        known_scalar_values,
    })
}

/// Ensures every non-alias `I128` value (representing a 16-byte `Value`) in
/// `builder.func` is registered with `declare_value_needs_stack_map`.
fn resolve_and_register_stack_map_values(builder: &mut FunctionBuilder<'_>) {
    let mut to_mark = Vec::new();
    let mut cursor = builder.func.layout.entry_block();
    while let Some(block) = cursor {
        for &param in builder.func.dfg.block_params(block) {
            if builder.func.dfg.value_type(param) == types::I128 {
                let resolved = builder.func.dfg.resolve_aliases(param);
                to_mark.push(resolved);
            }
        }
        let mut inst_opt = builder.func.layout.first_inst(block);
        while let Some(inst) = inst_opt {
            for &res in builder.func.dfg.inst_results(inst) {
                if builder.func.dfg.value_type(res) == types::I128 {
                    let resolved = builder.func.dfg.resolve_aliases(res);
                    to_mark.push(resolved);
                }
            }
            for &arg in builder.func.dfg.inst_args(inst) {
                if builder.func.dfg.value_type(arg) == types::I128 {
                    let resolved = builder.func.dfg.resolve_aliases(arg);
                    to_mark.push(resolved);
                }
            }
            inst_opt = builder.func.layout.next_inst(inst);
        }
        cursor = builder.func.layout.next_block(block);
    }
    for val in to_mark {
        builder.declare_value_needs_stack_map(val);
    }
}

/// A branch target: a MIR block, or a fresh CLIF block.
#[derive(Clone, Copy)]
enum Edge {
    Mir(BlockId),
    Block(ir::Block),
}

/// Where a safepoint poll sits: the function prologue or a loop backedge.
#[derive(Clone, Copy)]
enum SafepointSite {
    Prologue,
    Backedge,
}

/// Storage representation for a MIR local variable inside Cranelift SSA construction.
///
/// Strictly scalar, non-captured, non-omittable locals (`int`, `float`, `bool`) stay
/// unboxed in native scalar registers with **no** GC stack-map entry, eliminating
/// `I128` boxing/spill/reload overhead around loops and safepoints.
#[derive(Clone, Copy)]
enum LocalVar {
    /// GC-tracked 16-byte `Value` (`types::I128` + `declare_var_needs_stack_map`).
    Boxed(Variable),
    /// Unboxed `int` (`types::I64`, no stack map).
    Int(Variable),
    /// Unboxed `float` (`types::F64`, no stack map).
    Float(Variable),
    /// Unboxed `bool` (`types::I64`, `0` or `1`, no stack map).
    Bool(Variable),
}

/// Type-level GC-rooting guard for MIR -> CLIF lowering.
///
/// [`GcVal`] wraps a GC-tracked 16-byte `Value` (`types::I128`) whose inner
/// `ir::Value` is private to this module, preventing the rest of `FuncLowerer`
/// from directly emitting `isplit` or retaining raw heap pointers across
/// safepoints. Every call instruction is emitted here:
///
/// - Passing GC values or slices of GC values to calls goes through [`RtArg`]
///   (`call_rt_spec`, `call_baml`, `call_trampoline`), which performs every
///   `isplit` and `ExplicitSlot` spill back-to-back *immediately* before
///   `ins().call` / `ins().call_indirect`.
/// - Inline non-allocating IR fast paths enter [`FuncLowerer::no_safepoint`],
///   whose [`NoSafepoint`] handle does not expose allocating or safepoint ops.
/// - Known-scalar (`int`/`float`/`bool`) unboxes go through
///   `FuncLowerer::unpack_known_scalar`, which also registers the exempted
///   payload with [`crate::gc_verify::verify_gc_safepoints`].
mod gc_guard {
    use super::{
        ARRAY_LEN_OFFSET, ARRAY_PTR_OFFSET, ARRAY_STORAGE_DATA_OFFSET,
        ARRAY_STORAGE_ELEM_TAG_OFFSET, CARD_SHIFT, Called, FreshNurseryPtr, FuncLowerer,
        FunctionBuilder, HOOK_STEP_ARGC_OFFSET, HOOK_STEP_ARGS_OFFSET, HOOK_STEP_DONE,
        HOOK_STEP_FN_PTR_OFFSET, HOOK_STEP_OUT_SIZE, HOOK_STEP_ROOTS_OFFSET,
        HOOK_STEP_STATE_OR_RESULT_OFFSET, HOOK_STEP_TAIL_CALL, HOOK_STEP_TYPE_ARG_COUNT_OFFSET,
        HOOK_STEP_TYPE_ARGS_ARR_OFFSET, InstBuilder, IntCC, LoweredVal, MemFlagsData,
        OBJECT_HEADER_LAYOUT_OFFSET, OS_WORKER_CARD_TABLE_BIAS_OFFSET, ObjectLayout,
        PREPARED_CALL_ARGS_SIZE, RtRet, RuntimeCallSpec, Sharing, TYPE_ID_MASK, TruncatedTypeTag,
        VALUE_HEADER_OFFSET, VALUE_PAYLOAD_OFFSET, VALUE_SIZE, Variable, imm, ir, off,
        trampoline_sig, types,
    };

    /// Zero-cost newtype wrapping a GC-tracked 16-byte `Value` (`types::I128`).
    #[derive(Clone, Copy)]
    #[repr(transparent)]
    pub(super) struct GcVal(ir::Value);

    impl GcVal {
        /// Wraps a newly produced `I128` `ir::Value` and registers it with
        /// Cranelift's GC stack-map tracker.
        fn from_tracked(builder: &mut FunctionBuilder<'_>, val: ir::Value) -> Self {
            debug_assert_eq!(builder.func.dfg.value_type(val), types::I128);
            builder.declare_value_needs_stack_map(val);
            Self(val)
        }

        /// Converts to a `BlockArg` for jumping to an `I128` block parameter.
        pub(super) fn as_block_arg(self) -> ir::BlockArg {
            self.0.into()
        }

        /// Returns the raw `I128` `ir::Value` for storing into a stack-mapped
        /// `I128` `Variable` or `select.i128`.
        pub(super) fn as_tracked_i128(self) -> ir::Value {
            self.0
        }
    }

    /// Typed call argument for runtime, trampoline, and internal BAML calls.
    #[derive(Clone, Copy)]
    pub(super) enum RtArg<'a> {
        /// Loads the pinned `mutator: *mut OSWorker` register right before the call.
        Mutator,
        /// Unpacks a GC-tracked `Value` into `(header: I64, payload: I64)`.
        Val(GcVal),
        /// Unpacks ONLY `payload: I64` (e.g. `*const TypeObject`) right before the call.
        Payload(GcVal),
        /// Allocates a fresh 16-byte-aligned `ExplicitSlot`, spills all `GcVal`s
        /// into it right before the call, and passes the base pointer (or `0` if empty).
        ValSlice(&'a [GcVal]),
        /// Like [`Self::ValSlice`], passing TWO args: `(ptr: I64, len: I64)`.
        ValSliceWithLen(&'a [GcVal]),
        /// Passes a non-GC scalar (`I64`, `I32`, `I8`, `F64`, or `.rodata` pointer).
        Raw(ir::Value),
    }

    /// The `(argv, argc)` of a `TrampolineFn` call.
    #[derive(Clone, Copy)]
    pub(super) enum Argv<'a> {
        /// Spilled right before the call.
        Vals(&'a [GcVal]),
        Raw(ir::Value, ir::Value),
    }

    /// The `(type_args, type_arg_count)` of a `TrampolineFn` call.
    #[derive(Clone, Copy)]
    pub(super) enum TypeArgv<'a> {
        Raw(ir::Value, ir::Value),
        /// The callee's bound type arguments when it has any (a non-zero count),
        /// else these call-site ones, spilled right before the call.
        BoundOr(Option<(ir::Value, ir::Value)>, &'a [GcVal]),
    }

    fn pack_val(builder: &mut FunctionBuilder<'_>, hdr: ir::Value, pay: ir::Value) -> GcVal {
        let v = builder.ins().iconcat(hdr, pay);
        GcVal::from_tracked(builder, v)
    }

    /// Emits a zero-runtime-cost SSA use of `val` so `FunctionBuilder::finalize`
    /// keeps `val` rooted in GC stack maps across every preceding safepoint up
    /// to this program point. The dead `isplit` result is eliminated after
    /// `finalize()` has already inserted the spill and attached stack-map entries.
    pub(super) fn emit_keep_alive(builder: &mut FunctionBuilder<'_>, val: GcVal) {
        let _ = builder.ins().isplit(val.0);
    }

    /// A 16-byte-aligned `ExplicitSlot` for `count` (at least one) `Value`s.
    fn value_array_slot(builder: &mut FunctionBuilder<'_>, count: usize) -> ir::StackSlot {
        super::explicit_slot(builder, count.max(1) * VALUE_SIZE, 4)
    }

    /// A `Value` slot for a call's `out` pointer, zeroed because a helper that
    /// raises may leave it unwritten.
    fn zeroed_out_slot(builder: &mut FunctionBuilder<'_>) -> (ir::StackSlot, ir::Value) {
        let slot = value_array_slot(builder, 1);
        let addr = builder.ins().stack_addr(types::I64, slot, 0);
        zero_value_slot(builder, addr);
        (slot, addr)
    }

    fn zero_value_slot(builder: &mut FunctionBuilder<'_>, addr: ir::Value) {
        let zero = builder.ins().iconst(types::I64, 0);
        let mem = MemFlagsData::trusted();
        builder
            .ins()
            .store(mem, zero, addr, off(VALUE_HEADER_OFFSET));
        builder
            .ins()
            .store(mem, zero, addr, off(VALUE_PAYLOAD_OFFSET));
    }

    fn load_out(builder: &mut FunctionBuilder<'_>, slot: ir::StackSlot) -> GcVal {
        let addr = builder.ins().stack_addr(types::I64, slot, 0);
        load_value_at(builder, addr, 0)
    }

    fn load_value_at(
        builder: &mut FunctionBuilder<'_>,
        base: ir::Value,
        byte_offset: i32,
    ) -> GcVal {
        let mem = MemFlagsData::trusted();
        let h = builder.ins().load(
            types::I64,
            mem,
            base,
            byte_offset + off(VALUE_HEADER_OFFSET),
        );
        let p = builder.ins().load(
            types::I64,
            mem,
            base,
            byte_offset + off(VALUE_PAYLOAD_OFFSET),
        );
        pack_val(builder, h, p)
    }

    fn store_value_at(
        builder: &mut FunctionBuilder<'_>,
        base: ir::Value,
        byte_offset: i32,
        val: GcVal,
    ) {
        let (h, p) = builder.ins().isplit(val.0);
        let mem = MemFlagsData::trusted();
        builder
            .ins()
            .store(mem, h, base, byte_offset + off(VALUE_HEADER_OFFSET));
        builder
            .ins()
            .store(mem, p, base, byte_offset + off(VALUE_PAYLOAD_OFFSET));
    }

    /// Spills `vals` into a fresh slot and returns its address, or `0` when empty.
    fn spill_vals(builder: &mut FunctionBuilder<'_>, vals: &[GcVal]) -> ir::Value {
        if vals.is_empty() {
            return builder.ins().iconst(types::I64, 0);
        }
        let slot = value_array_slot(builder, vals.len());
        let base = builder.ins().stack_addr(types::I64, slot, 0);
        for (i, &v) in vals.iter().enumerate() {
            store_value_at(builder, base, off(i * VALUE_SIZE), v);
        }
        base
    }

    /// [`spill_vals`] followed by the count (the same `0` when empty).
    fn spill_vals_with_len(
        builder: &mut FunctionBuilder<'_>,
        vals: &[GcVal],
    ) -> (ir::Value, ir::Value) {
        let base = spill_vals(builder, vals);
        if vals.is_empty() {
            (base, base)
        } else {
            (base, builder.ins().iconst(types::I64, imm(vals.len())))
        }
    }

    fn expand_rt_args(builder: &mut FunctionBuilder<'_>, args: &[RtArg<'_>]) -> Vec<ir::Value> {
        let mut raw = Vec::with_capacity(args.len() * 2);
        for &arg in args {
            match arg {
                RtArg::Mutator => raw.push(builder.ins().get_pinned_reg(types::I64)),
                RtArg::Val(v) => {
                    let (h, p) = builder.ins().isplit(v.0);
                    raw.extend([h, p]);
                }
                RtArg::Payload(v) => raw.push(builder.ins().isplit(v.0).1),
                RtArg::ValSlice(vs) => raw.push(spill_vals(builder, vs)),
                RtArg::ValSliceWithLen(vs) => {
                    let (base, len) = spill_vals_with_len(builder, vs);
                    raw.extend([base, len]);
                }
                RtArg::Raw(r) => raw.push(r),
            }
        }
        raw
    }

    /// Calls `fn_ptr` as a `TrampolineFn` whose result lands in the zeroed `out` slot.
    fn emit_trampoline_call(
        builder: &mut FunctionBuilder<'_>,
        sig: ir::SigRef,
        (out_slot, out_addr): (ir::StackSlot, ir::Value),
        fn_ptr: ir::Value,
        argv: Argv<'_>,
        type_argv: TypeArgv<'_>,
    ) -> GcVal {
        let (ta_ptr, nta) = match type_argv {
            TypeArgv::Raw(ptr, len) | TypeArgv::BoundOr(Some((ptr, len)), []) => (ptr, len),
            TypeArgv::BoundOr(bound, fallback) => {
                let (fb_base, fb_len) = spill_vals_with_len(builder, fallback);
                match bound {
                    Some((b_ptr, b_len)) => {
                        let has_bound = builder.ins().icmp_imm_s(IntCC::NotEqual, b_len, 0);
                        let ptr = builder.ins().select(has_bound, b_ptr, fb_base);
                        let len = builder.ins().select(has_bound, b_len, fb_len);
                        (ptr, len)
                    }
                    None => (fb_base, fb_len),
                }
            }
        };
        let mut args = vec![RtArg::Mutator];
        match argv {
            Argv::Vals(vs) => args.push(RtArg::ValSliceWithLen(vs)),
            Argv::Raw(ptr, len) => args.extend([RtArg::Raw(ptr), RtArg::Raw(len)]),
        }
        args.extend([RtArg::Raw(out_addr), RtArg::Raw(ta_ptr), RtArg::Raw(nta)]);
        let raw = expand_rt_args(builder, &args);
        builder.ins().call_indirect(sig, fn_ptr, &raw);
        load_out(builder, out_slot)
    }

    impl FuncLowerer<'_, '_> {
        /// Packs `(header: I64, payload: I64)` into a GC-tracked `I128` `Value`.
        pub(super) fn pack_val(&mut self, hdr: ir::Value, pay: ir::Value) -> GcVal {
            pack_val(self.builder, hdr, pay)
        }

        /// Unboxes the scalar payload (`I64`) of a known-scalar (`int`/`float`/`bool`)
        /// `I128` `Value`, marking it exempt from GC-pointer taint in the debug CLIF
        /// safepoint verifier.
        pub(super) fn unpack_known_scalar(&mut self, val: GcVal) -> ir::Value {
            let (_, pay) = self.builder.ins().isplit(val.0);
            #[cfg(any(debug_assertions, test))]
            self.known_scalar_values.insert(pay);
            pay
        }

        pub(super) fn use_gc_var(&mut self, var: Variable) -> GcVal {
            GcVal(self.builder.use_var(var))
        }

        pub(super) fn append_gc_block_param(&mut self, block: ir::Block) -> GcVal {
            let p = self.builder.append_block_param(block, types::I128);
            GcVal::from_tracked(self.builder, p)
        }

        /// A 16-byte-aligned `ExplicitSlot` for `count` (at least one) `Value`s.
        pub(super) fn value_array_slot(&mut self, count: usize) -> ir::StackSlot {
            value_array_slot(self.builder, count)
        }

        fn trampoline_sig_ref(&mut self) -> ir::SigRef {
            if let Some(sr) = self.trampoline_sig_ref {
                return sr;
            }
            let sr = self
                .builder
                .import_signature(trampoline_sig(self.symbols.c_conv));
            self.trampoline_sig_ref = Some(sr);
            sr
        }

        /// Calls a runtime helper the way its [`RtRet`] says: `Out` helpers
        /// write into a zeroed slot, `Resumable` ones run the `HookStepOut`
        /// driver loop. Exception checks are the caller's.
        pub(super) fn call_rt_spec(
            &mut self,
            spec: &RuntimeCallSpec,
            args: &[RtArg<'_>],
        ) -> Called {
            let fref = self.func_ref(spec.call_target());
            match spec.ret {
                RtRet::Out => {
                    let (slot, addr) = zeroed_out_slot(self.builder);
                    let mut raw = expand_rt_args(self.builder, args);
                    raw.push(addr);
                    self.builder.ins().call(fref, &raw);
                    Called::Val(LoweredVal::Boxed(load_out(self.builder, slot)))
                }
                RtRet::Resumable => Called::Val(LoweredVal::Boxed(self.resumable_loop(fref, args))),
                RtRet::Prepared => {
                    let slot = super::explicit_slot(self.builder, PREPARED_CALL_ARGS_SIZE, 3);
                    let mut raw = expand_rt_args(self.builder, args);
                    raw.push(self.builder.ins().stack_addr(types::I64, slot, 0));
                    let call = self.builder.ins().call(fref, &raw);
                    Called::Prepared(self.builder.inst_results(call)[0], slot)
                }
                ret => {
                    let raw = expand_rt_args(self.builder, args);
                    let call = self.builder.ins().call(fref, &raw);
                    let res = self.builder.inst_results(call);
                    match ret {
                        RtRet::Int => Called::Val(LoweredVal::Int(res[0])),
                        RtRet::Bool | RtRet::WordBool => Called::Val(LoweredVal::Bool(res[0])),
                        RtRet::Float => Called::Val(LoweredVal::Float(res[0])),
                        RtRet::Pair => {
                            let (h, p) = (res[0], res[1]);
                            Called::Val(LoweredVal::Boxed(self.pack_val(h, p)))
                        }
                        _ => Called::Void,
                    }
                }
            }
        }

        /// Calls an internal `CallConv::Tail` BAML function, or tail-calls it.
        pub(super) fn call_baml(
            &mut self,
            cl_id: super::CraneliftFuncId,
            args: &[RtArg<'_>],
            tail: bool,
        ) -> ir::Inst {
            let fref = self.func_ref(cl_id);
            let raw = expand_rt_args(self.builder, args);
            if tail {
                self.builder.ins().return_call(fref, &raw)
            } else {
                self.builder.ins().call(fref, &raw)
            }
        }

        /// Calls `fn_ptr` as a 6-argument `TrampolineFn` and loads its result.
        pub(super) fn call_trampoline(
            &mut self,
            fn_ptr: ir::Value,
            argv: Argv<'_>,
            type_argv: TypeArgv<'_>,
        ) -> GcVal {
            let sig = self.trampoline_sig_ref();
            let out = zeroed_out_slot(self.builder);
            emit_trampoline_call(self.builder, sig, out, fn_ptr, argv, type_argv)
        }

        /// Runs a resumable runtime operation (`baml_rt_*_start`) and, while it
        /// asks for a BAML hook or interface method, calls that method through
        /// its `TrampolineFn` and resumes with `baml_rt_driver_resume`, all on
        /// the compiled BAML stack frame (zero Rust frames).
        fn resumable_loop(&mut self, start: ir::FuncRef, args: &[RtArg<'_>]) -> GcVal {
            let resume = self.func_ref(self.symbols.runtime.driver_resume.call_target());
            let sig = self.trampoline_sig_ref();
            let b = &mut *self.builder;
            let mem = MemFlagsData::trusted();
            let step_slot = super::explicit_slot(b, HOOK_STEP_OUT_SIZE, 4);
            let hook_out_slot = value_array_slot(b, 1);
            let step_addr = b.ins().stack_addr(types::I64, step_slot, 0);
            let hook_out_addr = b.ins().stack_addr(types::I64, hook_out_slot, 0);
            zero_value_slot(b, hook_out_addr);

            let mut start_args = expand_rt_args(b, args);
            start_args.push(step_addr);
            let start_call = b.ins().call(start, &start_args);
            let status0 = b.inst_results(start_call)[0];

            let check_bb = b.create_block();
            let done_load_bb = b.create_block();
            let call_bb = b.create_block();
            let ta_load_bb = b.create_block();
            let ta_merge_bb = b.create_block();
            let resume_bb = b.create_block();
            let done_bb = b.create_block();
            for cold in [call_bb, ta_load_bb, ta_merge_bb, resume_bb] {
                b.set_cold_block(cold);
            }

            let status = b.append_block_param(check_bb, types::I8);
            let ta_ptr_param = b.append_block_param(ta_merge_bb, types::I64);
            let result_raw = b.append_block_param(done_bb, types::I128);
            let result_val = GcVal::from_tracked(b, result_raw);

            b.ins().jump(check_bb, &[status0.into()]);

            b.switch_to_block(check_bb);
            let is_done = b
                .ins()
                .icmp_imm_s(IntCC::Equal, status, i64::from(HOOK_STEP_DONE));
            b.ins().brif(is_done, done_load_bb, &[], call_bb, &[]);

            b.switch_to_block(done_load_bb);
            let done_val = load_value_at(b, step_addr, off(HOOK_STEP_STATE_OR_RESULT_OFFSET));
            b.ins().jump(done_bb, &[done_val.as_block_arg()]);

            b.switch_to_block(call_bb);
            let state_val = load_value_at(b, step_addr, off(HOOK_STEP_STATE_OR_RESULT_OFFSET));
            let roots_val = load_value_at(b, step_addr, off(HOOK_STEP_ROOTS_OFFSET));
            let fn_ptr = b
                .ins()
                .load(types::I64, mem, step_addr, off(HOOK_STEP_FN_PTR_OFFSET));
            let argc = b
                .ins()
                .load(types::I64, mem, step_addr, off(HOOK_STEP_ARGC_OFFSET));
            let args_ptr = b.ins().iadd_imm_s(step_addr, imm(HOOK_STEP_ARGS_OFFSET));
            let ntypeargs = b.ins().load(
                types::I64,
                mem,
                step_addr,
                off(HOOK_STEP_TYPE_ARG_COUNT_OFFSET),
            );
            let type_args_arr = load_value_at(b, step_addr, off(HOOK_STEP_TYPE_ARGS_ARR_OFFSET));
            let has_ta = b.ins().icmp_imm_s(IntCC::NotEqual, ntypeargs, 0);
            let zero = b.ins().iconst(types::I64, 0);
            b.ins()
                .brif(has_ta, ta_load_bb, &[], ta_merge_bb, &[zero.into()]);

            b.switch_to_block(ta_load_bb);
            let (_, ta_arr_ptr) = b.ins().isplit(type_args_arr.0);
            let ta_storage = b
                .ins()
                .load(types::I64, mem, ta_arr_ptr, off(ARRAY_PTR_OFFSET));
            let ta_data = b
                .ins()
                .iadd_imm_s(ta_storage, imm(ARRAY_STORAGE_DATA_OFFSET));
            b.ins().jump(ta_merge_bb, &[ta_data.into()]);

            b.switch_to_block(ta_merge_bb);
            zero_value_slot(b, hook_out_addr);
            let hook_ret = emit_trampoline_call(
                b,
                sig,
                (hook_out_slot, hook_out_addr),
                fn_ptr,
                Argv::Raw(args_ptr, argc),
                TypeArgv::Raw(ta_ptr_param, ntypeargs),
            );
            let is_tail = b
                .ins()
                .icmp_imm_s(IntCC::Equal, status, i64::from(HOOK_STEP_TAIL_CALL));
            b.ins()
                .brif(is_tail, done_bb, &[hook_ret.as_block_arg()], resume_bb, &[]);

            b.switch_to_block(resume_bb);
            let (sh, sp) = b.ins().isplit(state_val.0);
            let (rh, rp) = b.ins().isplit(roots_val.0);
            let (reth, retp) = b.ins().isplit(hook_ret.0);
            let m_res = b.ins().get_pinned_reg(types::I64);
            let resume_call = b
                .ins()
                .call(resume, &[m_res, sh, sp, rh, rp, reth, retp, step_addr]);
            let next_status = b.inst_results(resume_call)[0];
            b.ins().jump(check_bb, &[next_status.into()]);

            b.switch_to_block(done_bb);
            result_val
        }
    }

    /// Non-allocating IR scope handle passed to [`FuncLowerer::no_safepoint`].
    ///
    /// Deliberately exposes ONLY non-allocating IR operations and does NOT
    /// expose `FuncLowerer` or any allocating/safepoint call methods.
    pub(super) struct NoSafepoint<'a, 'b> {
        builder: &'b mut FunctionBuilder<'a>,
    }

    impl<'a, 'b> NoSafepoint<'a, 'b> {
        pub(super) fn new(builder: &'b mut FunctionBuilder<'a>) -> Self {
            Self { builder }
        }

        pub(super) fn unpack_val(&mut self, val: GcVal) -> (ir::Value, ir::Value) {
            self.builder.ins().isplit(val.0)
        }

        pub(super) fn pack_val(&mut self, hdr: ir::Value, pay: ir::Value) -> GcVal {
            pack_val(self.builder, hdr, pay)
        }

        pub(super) fn mutator(&mut self) -> ir::Value {
            self.builder.ins().get_pinned_reg(types::I64)
        }

        pub(super) fn ins(&mut self) -> cranelift_frontend::FuncInstBuilder<'_, 'a> {
            self.builder.ins()
        }

        pub(super) fn load_value_at(&mut self, base: ir::Value, byte_offset: i32) -> GcVal {
            load_value_at(self.builder, base, byte_offset)
        }

        pub(super) fn store_value_at(&mut self, base: ir::Value, byte_offset: i32, val: GcVal) {
            store_value_at(self.builder, base, byte_offset, val);
        }

        /// Unbarriered slot initialization gated on [`FreshNurseryPtr`] (`NB-06`).
        pub(super) fn store_fresh_nursery_slot(
            &mut self,
            base: FreshNurseryPtr,
            byte_offset: i32,
            val: GcVal,
        ) {
            store_value_at(self.builder, base.0, byte_offset, val);
        }

        fn value_addr(&mut self, base: ir::Value, byte_offset: i32) -> ir::Value {
            if byte_offset == 0 {
                base
            } else {
                self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
            }
        }

        pub(super) fn load_value_atomic(&mut self, base: ir::Value, byte_offset: i32) -> GcVal {
            let addr = self.value_addr(base, byte_offset);
            let val = self.builder.ins().atomic_load(
                types::I128,
                MemFlagsData::trusted().with_relaxed(true),
                addr,
            );
            GcVal::from_tracked(self.builder, val)
        }

        /// Loads the slot at `addr`. When its static type fixes its `header`, only
        /// the payload is read: one word cannot tear, so no 128-bit atomic is needed.
        pub(super) fn load_slot_value(
            &mut self,
            addr: ir::Value,
            header: Option<u64>,
            sharing: Sharing,
        ) -> GcVal {
            let Some(header) = header else {
                return self.load_value(addr, 0, sharing);
            };
            let hdr = self.builder.ins().iconst(types::I64, header.cast_signed());
            let mem = MemFlagsData::trusted();
            // Compilers built for tests check the static type against the real tag. The
            // flags may differ: a host's panic may be a string, which is caught marked.
            if cfg!(debug_assertions) {
                let real = self
                    .ins()
                    .load(types::I64, mem, addr, off(VALUE_HEADER_OFFSET));
                let real = self.type_id(real);
                let tag = self.type_id(hdr);
                let wrong = self.ins().icmp(IntCC::NotEqual, real, tag);
                self.ins().trapnz(wrong, ir::TrapCode::unwrap_user(1));
            }
            let pay = self
                .builder
                .ins()
                .load(types::I64, mem, addr, off(VALUE_PAYLOAD_OFFSET));
            self.pack_val(hdr, pay)
        }

        /// Writes a slot that always holds an `int`, `float` or `bool`: its header
        /// stays the same and it never points into the heap, so it needs no barrier.
        pub(super) fn store_scalar_slot(&mut self, addr: ir::Value, val: GcVal) {
            let (_, pay) = self.builder.ins().isplit(val.0);
            let mem = MemFlagsData::trusted();
            self.builder
                .ins()
                .store(mem, pay, addr, off(VALUE_PAYLOAD_OFFSET));
        }

        /// Loads a `Value` slot: atomically when another thread may store to it.
        pub(super) fn load_value(
            &mut self,
            base: ir::Value,
            byte_offset: i32,
            sharing: Sharing,
        ) -> GcVal {
            match sharing {
                Sharing::Shared => self.load_value_atomic(base, byte_offset),
                Sharing::Local => self.load_value_at(base, byte_offset),
            }
        }

        /// Stores a `Value` slot, atomically when another thread may load it,
        /// then marks its card (the write barrier).
        pub(super) fn store_value(
            &mut self,
            base: ir::Value,
            byte_offset: i32,
            val: GcVal,
            sharing: Sharing,
        ) {
            match sharing {
                Sharing::Shared => self.store_value_atomic(base, byte_offset, val),
                Sharing::Local => {
                    let addr = self.value_addr(base, byte_offset);
                    store_value_at(self.builder, addr, 0, val);
                    self.emit_card_mark(addr);
                }
            }
        }

        /// Stores a global slot: globals are roots, so no card mark.
        pub(super) fn store_value_global(
            &mut self,
            base: ir::Value,
            byte_offset: i32,
            val: GcVal,
            sharing: Sharing,
        ) {
            match sharing {
                Sharing::Shared => self.store_value_atomic_global(base, byte_offset, val),
                Sharing::Local => store_value_at(self.builder, base, byte_offset, val),
            }
        }

        /// Relaxed atomic store followed by a card mark (the write barrier).
        pub(super) fn store_value_atomic(&mut self, base: ir::Value, byte_offset: i32, val: GcVal) {
            let addr = self.store_value_atomic_unbarriered(base, byte_offset, val);
            self.emit_card_mark(addr);
        }

        /// Relaxed atomic store into a global slot: globals are roots, so no card mark.
        pub(super) fn store_value_atomic_global(
            &mut self,
            base: ir::Value,
            byte_offset: i32,
            val: GcVal,
        ) {
            self.store_value_atomic_unbarriered(base, byte_offset, val);
        }

        fn store_value_atomic_unbarriered(
            &mut self,
            base: ir::Value,
            byte_offset: i32,
            val: GcVal,
        ) -> ir::Value {
            let addr = self.value_addr(base, byte_offset);
            self.builder.ins().atomic_store(
                MemFlagsData::trusted().with_relaxed(true),
                val.0,
                addr,
            );
            addr
        }

        pub(super) fn emit_card_mark(&mut self, slot_addr: ir::Value) {
            let mem = MemFlagsData::trusted();
            let m = self.mutator();
            let ct_bias =
                self.builder
                    .ins()
                    .load(types::I64, mem, m, off(OS_WORKER_CARD_TABLE_BIAS_OFFSET));
            let card_idx = self.builder.ins().ushr_imm_s(slot_addr, imm(CARD_SHIFT));
            let card_ptr = self.builder.ins().iadd(ct_bias, card_idx);
            let cur = self.builder.ins().load(types::I8, mem, card_ptr, 0);
            let is_dirty = self.builder.ins().icmp_imm_s(IntCC::Equal, cur, 0);

            let dirty_bb = self.builder.create_block();
            let done_bb = self.builder.create_block();
            self.builder.set_cold_block(dirty_bb);
            self.builder
                .ins()
                .brif(is_dirty, done_bb, &[], dirty_bb, &[]);

            self.builder.switch_to_block(dirty_bb);
            let zero = self.builder.ins().iconst(types::I8, 0);
            self.builder.ins().store(mem, zero, card_ptr, 0);
            self.builder.ins().jump(done_bb, &[]);

            self.builder.switch_to_block(done_bb);
        }

        /// The type id (`TYPE_ID_MASK` bits) of a `Value` header.
        pub(super) fn type_id(&mut self, hdr: ir::Value) -> ir::Value {
            self.builder.ins().band_imm_u(hdr, imm(TYPE_ID_MASK))
        }

        /// Whether type id `tid` is `tag`.
        pub(super) fn tid_is(&mut self, tid: ir::Value, tag: TruncatedTypeTag) -> ir::Value {
            self.builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tid, i64::from(tag.raw()))
        }

        /// Whether the `Value` with header `hdr` has type tag `tag`.
        pub(super) fn has_tag(&mut self, hdr: ir::Value, tag: TruncatedTypeTag) -> ir::Value {
            let tid = self.type_id(hdr);
            self.tid_is(tid, tag)
        }

        /// Consistent snapshot of an array's `(len, storage_ptr)`.
        ///
        /// Writers publish both words at once and never reuse the storage of a shared
        /// array before a safepoint, so a length read between two equal storage
        /// pointers is that storage's. `atomic_load` orders these reads and the
        /// element load after them.
        pub(super) fn snapshot_array(
            &mut self,
            arr_ptr: ir::Value,
            sharing: Sharing,
        ) -> (ir::Value, ir::Value) {
            if sharing == Sharing::Local {
                let mem = MemFlagsData::trusted();
                let len = self
                    .builder
                    .ins()
                    .load(types::I64, mem, arr_ptr, off(ARRAY_LEN_OFFSET));
                let ptr = self
                    .builder
                    .ins()
                    .load(types::I64, mem, arr_ptr, off(ARRAY_PTR_OFFSET));
                return (len, ptr);
            }
            let load = |ns: &mut Self, offset: usize| {
                let addr = ns.ins().iadd_imm_s(arr_ptr, imm(offset));
                ns.ins()
                    .atomic_load(types::I64, MemFlagsData::trusted(), addr)
            };
            let read_bb = self.create_block();
            let done_bb = self.create_block();
            self.ins().jump(read_bb, &[]);
            self.switch_to_block(read_bb);
            let storage = load(self, ARRAY_PTR_OFFSET);
            let len = load(self, ARRAY_LEN_OFFSET);
            let again = load(self, ARRAY_PTR_OFFSET);
            let same = self.ins().icmp(IntCC::Equal, storage, again);
            self.ins().brif(same, done_bb, &[], read_bb, &[]);
            self.switch_to_block(done_bb);
            (len, storage)
        }

        /// Branches on whether the array storage at `storage_ptr` is packed, to
        /// `(packed, slots)`. `likely` is what the static type says of it; the other
        /// block is laid out of line, because a loop over an array is short enough
        /// for one more taken jump to show.
        ///
        /// The storage has the last word: `T[]` may be an `int[]`, and an array made
        /// where its element type was not known is not packed. Also returns the tag
        /// of every element, 0 if not packed.
        pub(super) fn branch_if_packed(
            &mut self,
            storage_ptr: ir::Value,
            likely: Option<bool>,
        ) -> (ir::Block, ir::Block, ir::Value) {
            let packed_bb = self.create_block();
            let slots_bb = self.create_block();
            match likely {
                Some(true) => self.set_cold_block(slots_bb),
                Some(false) => self.set_cold_block(packed_bb),
                None => {}
            }
            let elem_tag = self.ins().uload32(
                MemFlagsData::trusted(),
                storage_ptr,
                off(ARRAY_STORAGE_ELEM_TAG_OFFSET),
            );
            self.ins().brif(elem_tag, packed_bb, &[], slots_bb, &[]);
            (packed_bb, slots_bb, elem_tag)
        }

        /// Loads element `idx` of an array storage, atomically when shared.
        /// `header` is the header of every element, if the static type fixes it, and
        /// `likely_packed` is as for [`Self::branch_if_packed`].
        pub(super) fn load_array_elem(
            &mut self,
            storage_ptr: ir::Value,
            idx: ir::Value,
            header: Option<u64>,
            likely_packed: Option<bool>,
            sharing: Sharing,
        ) -> GcVal {
            let data = self
                .ins()
                .iadd_imm_s(storage_ptr, imm(ARRAY_STORAGE_DATA_OFFSET));
            let (packed_bb, slots_bb, elem_tag) = self.branch_if_packed(storage_ptr, likely_packed);
            let merge_bb = self.create_block();
            let merge_val = self.append_gc_block_param(merge_bb);

            self.switch_to_block(packed_bb);
            let byte_off = self.ins().ishl_imm_u(idx, 3);
            let addr = self.ins().iadd(data, byte_off);
            let pay = self
                .ins()
                .load(types::I64, MemFlagsData::trusted(), addr, 0);
            let hdr = match header {
                Some(header) => self.ins().iconst(types::I64, header.cast_signed()),
                // Payload 0 is `null` in an array of objects.
                None => {
                    let omitted = i64::from(TruncatedTypeTag::OMITTED.raw());
                    let objects =
                        self.ins()
                            .icmp_imm_u(IntCC::UnsignedGreaterThan, elem_tag, omitted);
                    let zero = self.ins().icmp_imm_u(IntCC::Equal, pay, 0);
                    let is_null = self.ins().band(objects, zero);
                    let null = self.ins().iconst(types::I64, 0);
                    self.ins().select(is_null, null, elem_tag)
                }
            };
            let val = self.pack_val(hdr, pay);
            self.ins().jump(merge_bb, &[val.as_block_arg()]);

            self.switch_to_block(slots_bb);
            let byte_off = self.ins().ishl_imm_u(idx, 4);
            let addr = self.ins().iadd(data, byte_off);
            let val = self.load_slot_value(addr, header, sharing);
            self.ins().jump(merge_bb, &[val.as_block_arg()]);

            self.switch_to_block(merge_bb);
            merge_val
        }

        pub(super) fn emit_is_object_with_layout(
            &mut self,
            hdr: ir::Value,
            ptr: ir::Value,
            layout: ObjectLayout,
        ) -> ir::Value {
            let tid = self.type_id(hdr);
            let is_obj = self.builder.ins().icmp_imm_s(
                IntCC::UnsignedGreaterThan,
                tid,
                i64::from(TruncatedTypeTag::OMITTED.raw()),
            );
            self.emit_if(
                is_obj,
                false,
                types::I8,
                |ns| ns.layout_is(ptr, layout),
                |ns| ns.ins().iconst(types::I8, 0),
            )
        }

        /// Whether the object at `ptr` has `layout`.
        pub(super) fn layout_is(&mut self, ptr: ir::Value, layout: ObjectLayout) -> ir::Value {
            let obj_layout = self.builder.ins().load(
                types::I8,
                MemFlagsData::trusted(),
                ptr,
                off(OBJECT_HEADER_LAYOUT_OFFSET),
            );
            self.builder
                .ins()
                .icmp_imm_s(IntCC::Equal, obj_layout, i64::from(layout as u8))
        }

        /// `if cond { then } else { otherwise }` as a `ty` value, with the `then`
        /// block cold when `cold_then`.
        pub(super) fn emit_if(
            &mut self,
            cond: ir::Value,
            cold_then: bool,
            ty: ir::Type,
            then: impl FnOnce(&mut Self) -> ir::Value,
            otherwise: impl FnOnce(&mut Self) -> ir::Value,
        ) -> ir::Value {
            let then_bb = self.builder.create_block();
            let else_bb = self.builder.create_block();
            let merge_bb = self.builder.create_block();
            if cold_then {
                self.builder.set_cold_block(then_bb);
            }
            self.builder.append_block_param(merge_bb, ty);
            self.builder.ins().brif(cond, then_bb, &[], else_bb, &[]);

            self.builder.switch_to_block(then_bb);
            let v = then(self);
            self.builder.ins().jump(merge_bb, &[v.into()]);

            self.builder.switch_to_block(else_bb);
            let v = otherwise(self);
            self.builder.ins().jump(merge_bb, &[v.into()]);

            self.builder.switch_to_block(merge_bb);
            self.builder.block_params(merge_bb)[0]
        }

        pub(super) fn create_block(&mut self) -> ir::Block {
            self.builder.create_block()
        }

        pub(super) fn switch_to_block(&mut self, block: ir::Block) {
            self.builder.switch_to_block(block);
        }

        pub(super) fn set_cold_block(&mut self, block: ir::Block) {
            self.builder.set_cold_block(block);
        }

        pub(super) fn append_block_param(&mut self, block: ir::Block, ty: ir::Type) -> ir::Value {
            self.builder.append_block_param(block, ty)
        }

        pub(super) fn append_gc_block_param(&mut self, block: ir::Block) -> GcVal {
            let p = self.builder.append_block_param(block, types::I128);
            GcVal::from_tracked(self.builder, p)
        }

        pub(super) fn block_params(&self, block: ir::Block) -> &[ir::Value] {
            self.builder.block_params(block)
        }
    }
}

use gc_guard::{Argv, GcVal, NoSafepoint, RtArg, TypeArgv};

impl NoSafepoint<'_, '_> {
    /// The `typetag` paired with `key`'s value in `pairs`, else `typetag::UNKNOWN`.
    fn select_typetag(
        &mut self,
        key: ir::Value,
        pairs: impl IntoIterator<Item = (i64, i64)>,
    ) -> ir::Value {
        let mut res = self.ins().iconst(types::I64, typetag::UNKNOWN);
        for (k, mir_tag) in pairs {
            let m = self.ins().icmp_imm_s(IntCC::Equal, key, k);
            let c = self.ins().iconst(types::I64, mir_tag);
            res = self.ins().select(m, c, res);
        }
        res
    }

    /// `worker.globals_ptr`, the base of the global `Value` slots.
    fn globals_ptr(&mut self) -> ir::Value {
        let m = self.mutator();
        self.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            m,
            off(OS_WORKER_GLOBALS_PTR_OFFSET),
        )
    }
}

/// Splits a call's `args` into its leading `ntypeargs` type arguments and its
/// value arguments, dropping the trailing trace operand.
fn split_call_args(
    args: &[Operand],
    has_trace: bool,
    ntypeargs: usize,
) -> (&[Operand], &[Operand]) {
    let args = &args[..args.len().saturating_sub(usize::from(has_trace))];
    args.split_at(ntypeargs.min(args.len()))
}

/// The signed integer condition of a comparison operator.
fn int_cc(op: BinOp) -> IntCC {
    match op {
        BinOp::Eq => IntCC::Equal,
        BinOp::Ne => IntCC::NotEqual,
        BinOp::Lt => IntCC::SignedLessThan,
        BinOp::Le => IntCC::SignedLessThanOrEqual,
        BinOp::Gt => IntCC::SignedGreaterThan,
        BinOp::Ge => IntCC::SignedGreaterThanOrEqual,
        _ => unreachable!("{op:?} is not a comparison"),
    }
}

/// A static-metadata pointer table keyed by `TypeDefId`.
#[derive(Clone, Copy)]
enum MetaTable {
    Class,
    Enum,
    Interface,
}

/// Where an indirect call's leading receiver argument comes from.
#[derive(Clone, Copy)]
enum Receiver {
    /// The closure object itself.
    Callee,
    /// The bound method's receiver.
    Bound,
    /// No receiver.
    None,
}

/// The value arguments of a direct call.
#[derive(Clone, Copy)]
enum DirectArgs<'x> {
    /// MIR operands, evaluated straight into each parameter's ABI.
    Operands(&'x [Operand]),
    /// Already-boxed values, unpacked into each parameter's ABI.
    Boxed(&'x [GcVal]),
}

/// SSA result of lowering a MIR expression before deciding whether the destination
/// needs a boxed GC-tracked `I128` `Value` or an unboxed scalar register.
#[derive(Clone, Copy)]
enum LoweredVal {
    Boxed(GcVal),
    Int(ir::Value),
    Float(ir::Value),
    /// `types::I8` or `types::I64` (`0` or `1`).
    Bool(ir::Value),
}

struct FuncLowerer<'a, 'b> {
    program: &'a LinkedMirProgram,
    reach: &'a ReachableSet,
    symbols: &'a CompiledSymbols,
    spec: &'a CompiledFuncSpec,
    body: &'a MirFunctionBody,
    profile: RuntimeProfile,
    access: AccessSharing,
    builder: &'b mut FunctionBuilder<'a>,

    closure_var: Option<Variable>,
    type_arg_vars: Vec<Variable>,
    local_vars: Vec<LocalVar>,
    blocks: Vec<ir::Block>,

    func_refs: FxHashMap<CraneliftFuncId, ir::FuncRef>,
    data_gvs: FxHashMap<DataId, ir::GlobalValue>,
    trampoline_sig_ref: Option<ir::SigRef>,
    safepoints: SafepointPlan,
    /// Per-function `I8` state tracking whether this frame currently holds a
    /// `+1` `task.shielded_depth` increment (only allocated if any block has `shielded == true`).
    shielded_var: Option<Variable>,
    /// `true` while lowering a `BasicBlock` with `shielded == true`.
    current_block_shielded: bool,
    /// Per-function GC-tracked `I128` variable saving the caller's `worker.ext.handling_ctx`
    /// (only allocated when any block in this function has `block.handling.is_some()`).
    saved_handling_ctx_var: Option<Variable>,
    /// Deduplicated MIR `(inline, span)` table indexed by Cranelift `SourceLoc::bits()`.
    source_locs: Vec<MirSourceLoc>,
    source_loc_map: FxHashMap<MirSourceLoc, u32>,
    /// `I64` payloads produced by explicit known-scalar unboxes (`int`/`float`/`bool`).
    #[cfg(any(debug_assertions, test))]
    known_scalar_values: rustc_hash::FxHashSet<ir::Value>,
}

impl<'a> FuncLowerer<'a, '_> {
    /// Reads the `mutator: *mut Mutator` pointer from the target pinned register
    /// (`x21` on `AArch64`, `r15` on `x86_64`) without keeping a live SSA value
    /// across calls.
    #[inline]
    fn mutator(&mut self) -> ir::Value {
        self.builder.ins().get_pinned_reg(types::I64)
    }

    fn unsupported(
        &self,
        construct: impl Into<String>,
        detail: impl Into<String>,
    ) -> UnsupportedMir {
        UnsupportedMir {
            function: self.spec.display_name.clone(),
            construct: construct.into(),
            detail: detail.into(),
        }
    }

    fn func_ref(&mut self, cl_id: CraneliftFuncId) -> ir::FuncRef {
        if let Some(&fref) = self.func_refs.get(&cl_id) {
            return fref;
        }
        let fref = self
            .symbols
            .decls
            .import_func_in_func(cl_id, self.builder.func);
        self.func_refs.insert(cl_id, fref);
        fref
    }

    fn data_addr(&mut self, data_id: DataId) -> ir::Value {
        let gv = if let Some(&gv) = self.data_gvs.get(&data_id) {
            gv
        } else {
            let gv = self
                .symbols
                .decls
                .import_data_in_func(data_id, self.builder.func);
            self.data_gvs.insert(data_id, gv);
            gv
        };
        self.builder.ins().symbol_value(types::I64, gv)
    }

    /// Loads an 8-byte thin pointer from a runtime `.bss` pointer table at slot `idx`.
    fn load_table_ptr(&mut self, table_did: DataId, idx: usize) -> ir::Value {
        let base = self.data_addr(table_did);
        self.builder.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            base,
            off(idx * WORD_SIZE),
        )
    }

    /// Resolves a scion [`PtrSource`] to a runtime thin pointer (`i64`).
    fn resolve_ptr_source(&mut self, src: PtrSource) -> ir::Value {
        match src {
            PtrSource::DirectAddr(did) => self.data_addr(did),
            PtrSource::IndirectSlot(did) => {
                let addr = self.data_addr(did);
                self.builder
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), addr, 0)
            }
        }
    }

    /// Loads a 4-byte unsigned `u32` from a graft-patched scion `data` slot and
    /// zero-extends it to `i64`.
    fn load_scion_u32_slot(&mut self, did: DataId) -> ir::Value {
        let addr = self.data_addr(did);
        let v32 = self
            .builder
            .ins()
            .load(types::I32, MemFlagsData::trusted(), addr, 0);
        self.builder.ins().uextend(types::I64, v32)
    }

    /// Loads an 8-byte `i64` from a graft-patched scion `data` slot.
    fn load_scion_u64_slot(&mut self, did: DataId) -> ir::Value {
        let addr = self.data_addr(did);
        self.builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), addr, 0)
    }

    /// Truncates a dynamic 64-bit nominal `TypeTag` to a 32-bit `Value` header
    /// tag (`if tag <= u32::MAX { tag } else { fallback }`, plus `| PANIC_BIT` if `is_panic`).
    fn emit_truncate_nominal_tag(
        &mut self,
        raw_tag: ir::Value,
        fallback: TypeTag,
        is_panic: bool,
    ) -> ir::Value {
        let fits = self.builder.ins().icmp_imm_s(
            IntCC::UnsignedLessThanOrEqual,
            raw_tag,
            i64::from(u32::MAX),
        );
        let fb = self
            .builder
            .ins()
            .iconst(types::I64, fallback.raw().cast_signed());
        let trunc = self.builder.ins().select(fits, raw_tag, fb);
        if is_panic {
            self.builder.ins().bor_imm_s(trunc, PANIC_BIT.cast_signed())
        } else {
            trunc
        }
    }

    /// Loads slot `idx` of table `t`, which must be declared.
    fn load_slot(&mut self, t: RuntimeTable, idx: usize) -> ir::Value {
        let did = self
            .symbols
            .table(t)
            .unwrap_or_else(|| panic!("{} table declared", t.name()));
        self.load_table_ptr(did, idx)
    }

    /// Loads slot `idx` of table `t`, or `None` when `t` is not declared.
    fn try_load_slot(&mut self, t: RuntimeTable, idx: usize) -> Option<ir::Value> {
        let did = self.symbols.table(t)?;
        Some(self.load_table_ptr(did, idx))
    }

    fn meta_table(&self, t: MetaTable) -> (&'a FxHashMap<TypeDefId, u32>, RuntimeTable) {
        let plan = self.symbols.static_meta_plan();
        match t {
            MetaTable::Class => (&plan.class_idx, RuntimeTable::Classes),
            MetaTable::Enum => (&plan.enum_idx, RuntimeTable::Enums),
            MetaTable::Interface => (&plan.interface_idx, RuntimeTable::Interfaces),
        }
    }

    /// Loads the `t` metadata pointer of `tid`, which must be in the table.
    fn load_meta_ptr(&mut self, t: MetaTable, tid: TypeDefId) -> ir::Value {
        if let Some(scion) = &self.symbols.scion {
            let src = match t {
                MetaTable::Class => scion.class_ptrs[&tid],
                MetaTable::Enum => scion.enum_ptrs[&tid],
                MetaTable::Interface => scion.interface_ptrs[&tid],
            };
            return self.resolve_ptr_source(src);
        }
        let (idx, table) = self.meta_table(t);
        self.load_slot(table, idx[&tid] as usize)
    }

    /// Loads the `t` metadata pointer of `tid`, or null when it has none.
    fn load_optional_meta_ptr(&mut self, t: MetaTable, tid: Option<TypeDefId>) -> ir::Value {
        if let Some(scion) = &self.symbols.scion {
            let src = tid.and_then(|id| match t {
                MetaTable::Class => scion.class_ptrs.get(&id).copied(),
                MetaTable::Enum => scion.enum_ptrs.get(&id).copied(),
                MetaTable::Interface => scion.interface_ptrs.get(&id).copied(),
            });
            return match src {
                Some(s) => self.resolve_ptr_source(s),
                None => self.builder.ins().iconst(types::I64, 0),
            };
        }
        let (idx, table) = self.meta_table(t);
        tid.and_then(|t| idx.get(&t))
            .and_then(|&idx| self.try_load_slot(table, idx as usize))
            .unwrap_or_else(|| self.builder.ins().iconst(types::I64, 0))
    }

    fn load_variant_ptr(&mut self, enum_ref: TypeDefId, index: u32) -> ir::Value {
        if let Some(scion) = &self.symbols.scion {
            let src = scion.variant_ptrs[&(enum_ref, index)];
            return self.resolve_ptr_source(src);
        }
        let idx = self.symbols.static_meta_plan().variant_idx[&(enum_ref, index)] as usize;
        self.load_slot(RuntimeTable::Variants, idx)
    }

    fn load_type_ptr(&mut self, key: &TypeKey) -> ir::Value {
        let idx = self.reach.static_types.index(key);
        if let Some(scion) = &self.symbols.scion {
            return self.data_addr(scion.type_ptrs[idx]);
        }
        self.load_slot(RuntimeTable::Types, idx)
    }

    fn load_raw_func_ptr(&mut self, fid: FuncId) -> Option<ir::Value> {
        if let Some(scion) = &self.symbols.scion {
            let src = *scion.raw_func_ptrs.get(&fid)?;
            return Some(self.resolve_ptr_source(src));
        }
        let idx = *self.symbols.static_meta_plan().raw_func_idx.get(&fid)? as usize;
        self.try_load_slot(RuntimeTable::Funcs, idx)
    }

    /// The `RawFunctionObject` pointer of `fid`, which must have one.
    fn raw_func_ptr(&mut self, fid: FuncId, construct: &str) -> Result<ir::Value, UnsupportedMir> {
        match self.load_raw_func_ptr(fid) {
            Some(ptr) => Ok(ptr),
            None => Err(self.unsupported(
                construct,
                format!("function FuncId({}) has no RawFunctionObject", fid.raw()),
            )),
        }
    }

    /// A function value: the raw function, or it realized with `type_args`.
    fn func_val(&mut self, ptr: ir::Value, type_args: &[GcVal]) -> GcVal {
        if type_args.is_empty() {
            return self.ptr_val(TAG_OBJ_FUNCTION.raw(), ptr);
        }
        self.call_rt(
            |r| &r.alloc_realized_func,
            &[
                RtArg::Mutator,
                RtArg::Raw(ptr),
                RtArg::ValSliceWithLen(type_args),
            ],
        )
    }

    fn load_lambda_func_ptr(&mut self, cfid: crate::reach::CompiledFuncId) -> Option<ir::Value> {
        if let Some(scion) = &self.symbols.scion {
            let did = *scion.lambda_func_ptrs.get(&cfid)?;
            return Some(self.data_addr(did));
        }
        let idx = *self.symbols.static_meta_plan().lambda_func_idx.get(&cfid)? as usize;
        self.try_load_slot(RuntimeTable::Funcs, idx)
    }

    fn load_string_val(&mut self, s: &str) -> GcVal {
        let idx = self.reach.strings.index(s);
        if let Some(&smol_did) = self.symbols.small_string_data.get(&idx) {
            let ptr = self.data_addr(smol_did);
            self.ptr_val(TAG_OBJ_STRING.raw(), ptr)
        } else if let Some(scion) = &self.symbols.scion {
            let ptr = self.data_addr(scion.long_string_ptrs[&idx]);
            self.ptr_val(TAG_OBJ_STRING.raw(), ptr)
        } else {
            let long_idx = self.symbols.static_meta_plan().long_string_idx[&idx] as usize;
            let ptr = self.load_slot(RuntimeTable::Strings, long_idx);
            self.ptr_val(TAG_OBJ_STRING.raw(), ptr)
        }
    }

    /// Runs a non-allocating inline IR sequence with access to unpacked raw
    /// pointers via [`NoSafepoint`]. Because `self` is borrowed for the closure's
    /// lifetime, Rust prevents invoking any allocating or safepoint method on
    /// `FuncLowerer` inside `f`.
    #[inline]
    fn no_safepoint<R>(&mut self, f: impl FnOnce(&mut NoSafepoint<'a, '_>) -> R) -> R {
        let mut guard = NoSafepoint::new(self.builder);
        f(&mut guard)
    }

    #[inline]
    fn def_gc_var(&mut self, var: Variable, val: GcVal) {
        self.builder.def_var(var, val.as_tracked_i128());
    }

    fn null_val(&mut self) -> GcVal {
        let z = self.builder.ins().iconst(types::I64, 0);
        self.pack_val(z, z)
    }

    fn omitted_val(&mut self) -> GcVal {
        let h = self
            .builder
            .ins()
            .iconst(types::I64, i64::from(TruncatedTypeTag::OMITTED.raw()));
        let z = self.builder.ins().iconst(types::I64, 0);
        self.pack_val(h, z)
    }

    fn scalar_val(&mut self, s: ScalarAbi, v: ir::Value) -> GcVal {
        let pay = s.box_payload(self.builder, v);
        self.ptr_val(scalar_tag(s).raw(), pay)
    }

    fn ptr_val(&mut self, type_tag: u32, ptr: ir::Value) -> GcVal {
        let h = self.builder.ins().iconst(types::I64, i64::from(type_tag));
        self.pack_val(h, ptr)
    }

    /// Calls the runtime helper `f` selects; what it returns follows from its row.
    fn call_rt<R: RtVal>(
        &mut self,
        f: impl FnOnce(&'a RuntimeFuncs) -> &'a Rt<R>,
        args: &[RtArg<'_>],
    ) -> R::Val {
        let spec = f(&self.symbols.runtime);
        R::take(self.call_rt_spec(spec, args))
    }

    /// [`Self::call_rt`] followed by an exception check.
    fn call_rt_checked<R: RtVal>(
        &mut self,
        f: impl FnOnce(&'a RuntimeFuncs) -> &'a Rt<R>,
        args: &[RtArg<'_>],
        unwind: Option<ValidUnwindTarget>,
    ) -> R::Val {
        let val = self.call_rt(f, args);
        self.emit_exception_check(unwind);
        val
    }

    /// Boxes a runtime helper's result (`null` for `Void`).
    fn box_called(&mut self, called: Called) -> GcVal {
        match called {
            Called::Val(v) => self.box_lowered_val(v),
            Called::Void => self.null_val(),
            Called::Prepared(..) => unreachable!("a prepared call has no value"),
        }
    }

    /// Whether the current block is shielded from cancellation, as an `I64` flag.
    fn shielded_flag(&mut self) -> ir::Value {
        self.builder
            .ins()
            .iconst(types::I64, i64::from(self.current_block_shielded))
    }

    fn box_lowered_val(&mut self, val: LoweredVal) -> GcVal {
        match val {
            LoweredVal::Boxed(v) => v,
            LoweredVal::Int(n) => self.scalar_val(ScalarAbi::Int, n),
            LoweredVal::Float(f) => self.scalar_val(ScalarAbi::Float, f),
            LoweredVal::Bool(b) => self.scalar_val(ScalarAbi::Bool, b),
        }
    }

    /// The value carried by `abi`'s CLIF `words` (a call result or an incoming
    /// parameter).
    fn abi_val(&mut self, abi: CallValAbi, words: &[ir::Value]) -> LoweredVal {
        match abi {
            CallValAbi::Boxed => LoweredVal::Boxed(self.pack_val(words[0], words[1])),
            CallValAbi::Int => LoweredVal::Int(words[0]),
            CallValAbi::Float => LoweredVal::Float(words[0]),
            CallValAbi::Bool => LoweredVal::Bool(words[0]),
        }
    }

    fn read_local_val(&mut self, l: Local) -> LoweredVal {
        match self.local_vars[l.0] {
            LocalVar::Boxed(v) => LoweredVal::Boxed(self.use_gc_var(v)),
            LocalVar::Int(v) => LoweredVal::Int(self.builder.use_var(v)),
            LocalVar::Float(v) => LoweredVal::Float(self.builder.use_var(v)),
            LocalVar::Bool(v) => LoweredVal::Bool(self.builder.use_var(v)),
        }
    }

    fn read_local_boxed(&mut self, l: Local) -> GcVal {
        let lv = self.read_local_val(l);
        self.box_lowered_val(lv)
    }

    /// The `i64` payload of `v`, with a float's bits reinterpreted.
    fn lowered_i64(&mut self, v: LoweredVal) -> ir::Value {
        match v {
            LoweredVal::Int(n) | LoweredVal::Bool(n) => n,
            LoweredVal::Float(f) => self
                .builder
                .ins()
                .bitcast(types::I64, MemFlagsData::new(), f),
            LoweredVal::Boxed(boxed) => self.unpack_known_scalar(boxed),
        }
    }

    /// The `f64` of `v`, with an integer payload's bits reinterpreted.
    fn lowered_f64(&mut self, v: LoweredVal) -> ir::Value {
        let bits = match v {
            LoweredVal::Float(f) => return f,
            LoweredVal::Int(n) | LoweredVal::Bool(n) => n,
            LoweredVal::Boxed(boxed) => self.unpack_known_scalar(boxed),
        };
        self.builder
            .ins()
            .bitcast(types::F64, MemFlagsData::new(), bits)
    }

    /// A local's value as is, or any other operand boxed.
    fn local_or_boxed(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        match op {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                Ok(self.read_local_val(*l))
            }
            _ => self.lower_operand(op, unwind).map(LoweredVal::Boxed),
        }
    }

    /// A local as a `Bool`-ABI `I8`: a bool or boxed payload narrowed, an int or
    /// float tested for truthiness.
    fn read_local_bool_i8(&mut self, l: Local) -> ir::Value {
        match self.read_local_val(l) {
            v @ (LoweredVal::Bool(_) | LoweredVal::Boxed(_)) => {
                let n = self.lowered_i64(v);
                self.builder.ins().ireduce(types::I8, n)
            }
            v => self.truthy_i8(v, &Operand::Copy(Place::Local(l))),
        }
    }

    fn write_local_boxed(&mut self, l: Local, val: GcVal) {
        self.write_local_val(l, LoweredVal::Boxed(val));
    }

    fn write_local_val(&mut self, l: Local, val: LoweredVal) {
        let (var, v) = match (self.local_vars[l.0], val) {
            (LocalVar::Boxed(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                self.def_gc_var(v, boxed);
                return;
            }
            (LocalVar::Int(v), LoweredVal::Int(n)) | (LocalVar::Float(v), LoweredVal::Float(n)) => {
                (v, n)
            }
            (LocalVar::Bool(v), LoweredVal::Bool(b)) => {
                (v, ScalarAbi::Bool.box_payload(self.builder, b))
            }
            (LocalVar::Int(v) | LocalVar::Bool(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                (v, self.lowered_i64(LoweredVal::Boxed(boxed)))
            }
            (LocalVar::Float(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                (v, self.lowered_f64(LoweredVal::Boxed(boxed)))
            }
        };
        self.builder.def_var(var, v);
    }

    /// Declares a variable of type `ty` that is tracked by the stack maps.
    fn declare_mapped_var(&mut self, ty: ir::Type) -> Variable {
        let var = self.builder.declare_var(ty);
        self.builder.declare_var_needs_stack_map(var);
        var
    }

    fn lower_body(&mut self) -> Result<(), UnsupportedMir> {
        // 1. Pre-create Cranelift blocks for every MIR basic block + one prologue entry block.
        let prologue = self.builder.create_block();
        self.builder
            .append_block_params_for_function_params(prologue);
        for _ in 0..self.body.blocks.len() {
            self.blocks.push(self.builder.create_block());
        }

        // Identify locals that must stay `LocalVar::Boxed` because they hold a
        // `CellObject`, participate in `Rvalue::IsOmitted`, or receive landing-pad values.
        let mut must_box = vec![false; self.body.locals.len()];
        let mut mark = |l: Local| {
            if let Some(b) = must_box.get_mut(l.0) {
                *b = true;
            }
        };
        for bb in &self.body.blocks {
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
                    } => place.base_local().into_iter().for_each(&mut mark),
                    _ => {}
                }
            }
        }

        // 2. Declare GC-tracked `I128` variables for frame type args, and either
        // unboxed scalar (`I64`/`F64`) or GC-tracked `I128` variables for MIR locals.
        for _ in 0..self.spec.type_arity {
            let tvar = self.declare_mapped_var(types::I128);
            self.type_arg_vars.push(tvar);
        }
        for (idx, local) in self.body.locals.iter().enumerate() {
            // A parameter stays unboxed only if it is passed unboxed.
            let param_abi = idx.checked_sub(1).and_then(|p| self.spec.param_abis.get(p));
            let unboxed = !local.is_captured && !local.maybe_omitted && !must_box[idx];
            let lv = match (&local.ty, param_abi) {
                (RuntimeTy::Int, None | Some(CallValAbi::Int)) if unboxed => {
                    LocalVar::Int(self.builder.declare_var(types::I64))
                }
                (RuntimeTy::Float, None | Some(CallValAbi::Float)) if unboxed => {
                    LocalVar::Float(self.builder.declare_var(types::F64))
                }
                (RuntimeTy::Bool, None | Some(CallValAbi::Bool)) if unboxed => {
                    LocalVar::Bool(self.builder.declare_var(types::I64))
                }
                _ => LocalVar::Boxed(self.declare_mapped_var(types::I128)),
            };
            self.local_vars.push(lv);
        }

        // 3. Emit entry prologue.
        self.builder.switch_to_block(prologue);
        let mut params = self.builder.block_params(prologue).to_vec().into_iter();
        let mut param = || params.next().expect("signature declares every word");

        if self.spec.is_closure() {
            let closure_ptr_param = param();
            let closure_val = self.ptr_val(TAG_OBJ_FUNCTION.raw(), closure_ptr_param);
            let cvar = self.declare_mapped_var(types::I128);
            self.def_gc_var(cvar, closure_val);
            self.closure_var = Some(cvar);
        }

        // Copy incoming runtime type arguments into `type_arg_vars[0..type_arity]`.
        for t_idx in 0..self.spec.type_arity {
            let (hdr, pay) = (param(), param());
            let tval = self.pack_val(hdr, pay);
            self.def_gc_var(self.type_arg_vars[t_idx], tval);
        }

        // Initialize all locals (`Value::NULL` for boxed GC slots, `0`/`0.0` for unboxed scalars).
        let (mut null, mut zero_i64, mut zero_f64) = (None, None, None);
        for idx in 0..self.local_vars.len() {
            let (var, zero) = match self.local_vars[idx] {
                LocalVar::Boxed(v) => (
                    v,
                    null.get_or_insert_with(|| self.null_val())
                        .as_tracked_i128(),
                ),
                LocalVar::Int(v) | LocalVar::Bool(v) => (
                    v,
                    *zero_i64.get_or_insert_with(|| self.builder.ins().iconst(types::I64, 0)),
                ),
                LocalVar::Float(v) => (
                    v,
                    *zero_f64.get_or_insert_with(|| self.builder.ins().f64const(0.0)),
                ),
            };
            self.builder.def_var(var, zero);
        }

        // Copy incoming arguments into `Local(1..=arity)`, keeping unboxed scalar
        // parameters directly in unboxed `LocalVar`s with zero boxing.
        let spec = self.spec;
        for (p_idx, &abi) in spec.param_abis.iter().enumerate() {
            let words: Vec<ir::Value> = (0..abi.clif_types().len()).map(|_| param()).collect();
            let incoming = self.abi_val(abi, &words);
            if 1 + p_idx < self.local_vars.len() {
                self.write_local_val(Local(1 + p_idx), incoming);
            }
        }
        debug_assert_eq!(params.len(), 0);

        // Wrap any captured parameter in a fresh `CellObject` (matching VM preamble semantics).
        let body = self.body;
        for (idx, local) in body
            .locals
            .iter()
            .enumerate()
            .take(1 + spec.arity())
            .skip(1)
        {
            if local.is_captured {
                let incoming = self.read_local_boxed(Local(idx));
                let cell = self.call_rt(|r| &r.alloc_cell, &[RtArg::Mutator, RtArg::Val(incoming)]);
                self.write_local_boxed(Local(idx), cell);
            }
        }

        // Emit combined function-prologue stack-limit / safepoint check after all
        // stack-map locals are initialized (skipped for tiny call-free leaf functions).
        if self.safepoints.needs_prologue_check {
            self.emit_safepoint(SafepointSite::Prologue);
        }

        if self.body.blocks.iter().any(|b| b.shielded) {
            let svar = self.builder.declare_var(types::I8);
            let zero_i8 = self.builder.ins().iconst(types::I8, 0);
            self.builder.def_var(svar, zero_i8);
            self.shielded_var = Some(svar);
        }

        if self.body.blocks.iter().any(|b| b.handling.is_some()) {
            let hvar = self.declare_mapped_var(types::I128);
            let prev = self.no_safepoint(|ns| {
                let m = ns.mutator();
                ns.load_value_at(m, off(OS_WORKER_HANDLING_CTX_OFFSET))
            });
            self.def_gc_var(hvar, prev);
            self.saved_handling_ctx_var = Some(hvar);
        }

        let entry_bb = self.blocks[self.body.entry.0];
        self.builder.ins().jump(entry_bb, &[]);

        // 4. Detect chains of parameterized `TypeTest::Class` checks on the same
        //    `(scrutinee, class_id)` (e.g. `Id<T1> | Id<T2> | ...`) so Cranelift
        //    emits ONE outer tag check + ONE `type_args[slot]` canonical_id load
        //    + ONE `br_table` / binary search instead of N `baml_rt_is_type` calls.
        let mut local_mention_counts: Option<Vec<usize>> = None;
        let (type_arg_chains, skipped_blocks) =
            self.detect_type_arg_switch_chains(&mut local_mention_counts);
        let releases = self.access.facts.releases(self.body);

        // 5. Lower every MIR basic block.
        for bb_idx in 0..self.body.blocks.len() {
            if skipped_blocks.get(bb_idx).copied().unwrap_or(false) {
                self.builder.switch_to_block(self.blocks[bb_idx]);
                self.builder.ins().trap(ir::TrapCode::unwrap_user(1));
                continue;
            }
            let mir_bb = &self.body.blocks[bb_idx];
            self.builder.switch_to_block(self.blocks[bb_idx]);
            self.set_mir_srcloc(mir_bb.inline, mir_bb.span);
            self.current_block_shielded = mir_bb.shielded;
            self.emit_sync_shielded_state(mir_bb.shielded);
            self.emit_sync_handling_ctx(mir_bb.handling);
            let unwind = self.validate_unwind(mir_bb.unwind)?;
            self.emit_releases(&releases[bb_idx]);

            let ta_chain = type_arg_chains.get(&bb_idx);

            // Detect modifier-free plain `spawn { body }` where `Plan.new` was
            // inlined into `Aggregate::Class(Plan, [body, _, [], [], false])`:
            // skip the dead Plan & empty-array allocations and emit direct C-ABI
            // `baml_rt_spawn_closure(worker, body_hdr, body_pay, out_ptr)`.
            let plain_spawn = if ta_chain.is_none()
                && matches!(mir_bb.terminator, Some(Terminator::Spawn { .. }))
            {
                let counts = local_mention_counts
                    .get_or_insert_with(|| patterns::count_all_local_non_drop_mentions(self.body));
                patterns::match_plain_spawn_with_counts(
                    self.program,
                    self.reach,
                    self.body,
                    bb_idx,
                    counts,
                )
            } else {
                None
            };

            for (stmt_idx, stmt) in mir_bb.statements.iter().enumerate() {
                if let Some(ps) = &plain_spawn
                    && ps.skip_stmts.contains(&stmt_idx)
                {
                    continue;
                }
                if let Some(chain) = ta_chain
                    && chain.head_skip_stmt == Some(stmt_idx)
                {
                    continue;
                }
                self.set_mir_srcloc(mir_bb.inline, stmt.span.or(mir_bb.span));
                self.lower_statement(&stmt.kind, unwind)?;
            }

            self.set_mir_srcloc(mir_bb.inline, mir_bb.terminator_span.or(mir_bb.span));
            if let Some(chain) = ta_chain {
                self.lower_type_arg_switch_chain(bb_idx, chain)?;
            } else {
                match (&plain_spawn, &mir_bb.terminator) {
                    (Some(ps), Some(Terminator::Spawn { future, resume, .. })) => {
                        self.lower_spawn(SpawnSource::Closure(ps), future, *resume, unwind)?;
                    }
                    (_, Some(term)) => self.lower_terminator(bb_idx, term, unwind)?,
                    (_, None) => {
                        self.builder.ins().trap(ir::TrapCode::unwrap_user(1));
                    }
                }
            }
        }

        // 5. Seal all blocks once all CFG edges are emitted.
        self.builder.seal_all_blocks();
        Ok(())
    }

    fn set_mir_srcloc(&mut self, inline: Option<InlineScopeId>, span: Option<BcuSpan>) {
        if inline.is_none() && span.is_none() {
            self.builder.set_srcloc(ir::SourceLoc::default());
            return;
        }
        let key = MirSourceLoc { inline, span };
        let id = if let Some(&existing) = self.source_loc_map.get(&key) {
            existing
        } else {
            let idx = u32::try_from(self.source_locs.len()).expect("srcloc table fits u32");
            self.source_locs.push(key);
            self.source_loc_map.insert(key, idx);
            idx
        };
        self.builder.set_srcloc(ir::SourceLoc::new(id));
    }

    /// Emits a safepoint poll on `worker.stack_limit`, with a cold call into the
    /// runtime and an optional cooperative `baml_rt_yield()` (called directly from
    /// compiled code, so zero Rust frames on `BexTaskStack`).
    ///
    /// - [`SafepointSite::Prologue`]: `if fp < worker.stack_limit` (unsigned) ->
    ///   `baml_rt_safepoint_or_overflow`, which may throw `StackOverflow`.
    ///   Normally `stack_limit == 0` (or `task.stack_lo + 16 KiB` in Phase 2), so
    ///   `fp < stack_limit` is false.
    /// - [`SafepointSite::Backedge`]: `if stack_limit < 0` (signed) ->
    ///   `baml_rt_safepoint_poll`, which never throws.
    ///
    /// Poisoning `stack_limit = usize::MAX` trips both (bit 63 is set) without
    /// disturbing positive user-space stack limits.
    fn emit_safepoint(&mut self, site: SafepointSite) {
        let w = self.mutator();
        let limit = self.builder.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            w,
            off(OS_WORKER_STACK_LIMIT_OFFSET),
        );
        let tripped = match site {
            SafepointSite::Prologue => {
                let fp = self.builder.ins().get_frame_pointer(types::I64);
                self.builder.ins().icmp(IntCC::UnsignedLessThan, fp, limit)
            }
            SafepointSite::Backedge => {
                self.builder
                    .ins()
                    .icmp_imm_s(IntCC::SignedLessThan, limit, 0)
            }
        };

        let slow_bb = self.builder.create_block();
        let cont_bb = self.builder.create_block();
        self.builder.set_cold_block(slow_bb);
        self.builder.ins().brif(tripped, slow_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(slow_bb);
        let should_yield = match site {
            SafepointSite::Prologue => {
                self.call_rt_checked(|r| &r.safepoint_or_overflow, &[RtArg::Mutator], None)
            }
            SafepointSite::Backedge => self.call_rt(|r| &r.safepoint_poll, &[RtArg::Mutator]),
        };
        let do_yield = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, should_yield, 0);
        let yield_bb = self.builder.create_block();
        self.builder.set_cold_block(yield_bb);
        self.builder
            .ins()
            .brif(do_yield, yield_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(yield_bb);
        self.call_rt(|r| &r.yield_task, &[]);
        self.builder.ins().jump(cont_bb, &[]);

        self.builder.switch_to_block(cont_bb);
    }

    /// Resolves `edge` from MIR block `cur_bb` into a Cranelift destination block,
    /// returning an optional backedge safepoint trampoline `(tramp_bb, dest_bb)`
    /// that the caller must populate after emitting the branch/table.
    fn resolve_edge_target(
        &mut self,
        cur_bb: usize,
        edge: Edge,
    ) -> (ir::Block, Option<(ir::Block, ir::Block)>) {
        let target = match edge {
            Edge::Block(bb) => return (bb, None),
            Edge::Mir(target) => target.0,
        };
        let dest = self.blocks[target];
        if self
            .safepoints
            .backedge_poll_edges
            .contains(&(cur_bb, target))
        {
            let tramp_bb = self.builder.create_block();
            (tramp_bb, Some((tramp_bb, dest)))
        } else {
            (dest, None)
        }
    }

    /// Branches on `cond` from MIR block `cur_bb`. A loop backedge to a MIR
    /// block goes through a fresh trampoline block that polls for a safepoint
    /// first; trampolines are filled after the branch, `then` first.
    fn brif_edges(&mut self, cur_bb: usize, cond: ir::Value, then: Edge, otherwise: Edge) {
        let [(then_bb, then_tramp), (else_bb, else_tramp)] =
            [then, otherwise].map(|edge| self.resolve_edge_target(cur_bb, edge));
        self.builder.ins().brif(cond, then_bb, &[], else_bb, &[]);
        for (tramp_bb, dest) in [then_tramp, else_tramp].into_iter().flatten() {
            self.builder.switch_to_block(tramp_bb);
            self.emit_safepoint(SafepointSite::Backedge);
            self.builder.ins().jump(dest, &[]);
        }
    }

    /// Jumps to MIR block `target`, polling for a safepoint first when the edge
    /// is a loop backedge.
    fn jump_edge(&mut self, cur_bb: usize, target: BlockId) {
        if self
            .safepoints
            .backedge_poll_edges
            .contains(&(cur_bb, target.0))
        {
            self.emit_safepoint(SafepointSite::Backedge);
        }
        self.builder.ins().jump(self.blocks[target.0], &[]);
    }

    /// Validates an optional MIR unwind handler block, requiring [`Landing`]
    /// metadata so an exception can never be silently discarded (`NB-37`).
    fn validate_unwind(
        &self,
        raw_unwind: Option<BlockId>,
    ) -> Result<Option<ValidUnwindTarget>, UnsupportedMir> {
        raw_unwind
            .map(|block| {
                let landing = self.body.block(block).landing.ok_or_else(|| {
                    self.unsupported(
                        "UnwindHandler",
                        format!(
                            "unwind handler block bb{} has no Landing metadata (would discard exception)",
                            block.0
                        ),
                    )
                })?;
                Ok(ValidUnwindTarget { block, landing })
            })
            .transpose()
    }

    /// Emits a check for `worker.header.has_exception != 0`. On exception,
    /// routes to `unwind_block` (loading `thrown_value` & `thrown_context` into
    /// its landing locals and clearing the exception flag) or returns early.
    fn emit_exception_check(&mut self, unwind_block: Option<ValidUnwindTarget>) {
        let mem = MemFlagsData::trusted();
        let exc_off = off(OS_WORKER_HAS_EXCEPTION_OFFSET);
        let m = self.mutator();
        let has_exc = self.builder.ins().load(types::I64, mem, m, exc_off);
        let is_exc = self.builder.ins().icmp_imm_s(IntCC::NotEqual, has_exc, 0);

        let exc_bb = self.builder.create_block();
        let cont_bb = self.builder.create_block();
        self.builder.set_cold_block(exc_bb);
        self.builder.ins().brif(is_exc, exc_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(exc_bb);
        self.emit_unwind_transfer(unwind_block);

        self.builder.switch_to_block(cont_bb);
    }

    /// Synchronizes `task.shielded_depth` upon entering a basic block with `want_shielded`.
    fn emit_sync_shielded_state(&mut self, want_shielded: bool) {
        let Some(svar) = self.shielded_var else {
            return;
        };
        let cur = self.builder.use_var(svar);
        let want_imm = i64::from(want_shielded);
        let needs_toggle = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, cur, want_imm);
        let toggle_bb = self.builder.create_block();
        let cont_bb = self.builder.create_block();
        self.builder
            .ins()
            .brif(needs_toggle, toggle_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(toggle_bb);
        let target: fn(&RuntimeFuncs) -> &Rt<ret::Void> = if want_shielded {
            |r| &r.shield_enter
        } else {
            |r| &r.shield_exit
        };
        self.call_rt(target, &[RtArg::Mutator]);
        let new_val = self.builder.ins().iconst(types::I8, want_imm);
        self.builder.def_var(svar, new_val);
        self.builder.ins().jump(cont_bb, &[]);

        self.builder.switch_to_block(cont_bb);
    }

    /// Releases any `+1` `task.shielded_depth` held by this frame and restores
    /// the caller's `worker.ext.handling_ctx`, before returning or unwinding out
    /// of the function.
    fn emit_frame_exit(&mut self) {
        self.emit_sync_shielded_state(false);
        self.emit_sync_handling_ctx(None);
    }

    /// Synchronizes `worker.ext.handling_ctx` for a basic block's lexical `handling` scope.
    fn emit_sync_handling_ctx(&mut self, handling: Option<BlockId>) {
        let Some(saved_var) = self.saved_handling_ctx_var else {
            return;
        };
        let desired = match handling.and_then(|h| self.body.block(h).landing) {
            Some(landing) => self.read_local_boxed(landing.context_local),
            None => self.use_gc_var(saved_var),
        };
        self.no_safepoint(|ns| {
            let m = ns.mutator();
            ns.store_value_at(m, off(OS_WORKER_HANDLING_CTX_OFFSET), desired);
        });
    }

    /// Transfers control on a known active exception to `unwind_block` or returns.
    fn emit_unwind_transfer(&mut self, unwind_block: Option<ValidUnwindTarget>) {
        if let Some(handler) = unwind_block {
            let (err_val, ctx_val) = self.no_safepoint(|ns| {
                let m = ns.mutator();
                let err_val = ns.load_value_at(m, off(OS_WORKER_THROWN_VALUE_OFFSET));
                let ctx_val = ns.load_value_at(m, off(OS_WORKER_THROWN_CONTEXT_OFFSET));
                (err_val, ctx_val)
            });
            self.write_local_boxed(handler.landing.error_local, err_val);
            self.write_local_boxed(handler.landing.context_local, ctx_val);
            // Clear pending exception on worker before entering catch handler.
            let null = self.null_val();
            let target_bb = self.blocks[handler.block.0];
            self.no_safepoint(|ns| {
                let mem = MemFlagsData::trusted();
                let m = ns.mutator();
                ns.store_value_at(m, off(OS_WORKER_THROWN_VALUE_OFFSET), null);
                ns.store_value_at(m, off(OS_WORKER_THROWN_CONTEXT_OFFSET), null);
                let zero = ns.ins().iconst(types::I64, 0);
                ns.ins()
                    .store(mem, zero, m, off(OS_WORKER_HAS_EXCEPTION_OFFSET));
                ns.ins().jump(target_bb, &[]);
            });
        } else {
            self.emit_frame_exit();
            let words = match self.spec.ret_abi.scalar() {
                None => vec![self.builder.ins().iconst(types::I64, 0); 2],
                Some(s) => vec![s.zero(self.builder)],
            };
            self.builder.ins().return_(&words);
        }
    }

    fn lower_statement(
        &mut self,
        kind: &StatementKind,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        match kind {
            StatementKind::Assign { destination, value } => {
                let val = self.lower_rvalue(value, Some(destination), unwind)?;
                self.write_place_val(destination, val, unwind)?;
            }
            StatementKind::FreshCell { local, carry_value } => {
                let init_val = if *carry_value {
                    self.load_cell_value(CellId::Local(*local))?
                } else {
                    self.null_val()
                };
                let cell = self.call_rt(|r| &r.alloc_cell, &[RtArg::Mutator, RtArg::Val(init_val)]);
                self.write_local_boxed(*local, cell);
            }
            StatementKind::StoreGlobal { global, value } => {
                let val = self.lower_operand(value, unwind)?;
                let sharing = self.access.of_unknown();
                if let Some(scion) = &self.symbols.scion {
                    let slot_idx = self.load_scion_u32_slot(scion.global_slot_slots[global]);
                    self.no_safepoint(|ns| {
                        let byte_off = ns.ins().imul_imm_s(slot_idx, imm(VALUE_SIZE));
                        let globals_ptr = ns.globals_ptr();
                        let addr = ns.ins().iadd(globals_ptr, byte_off);
                        ns.store_value_global(addr, 0, val, sharing);
                    });
                } else {
                    let slot_off = off(global.as_usize() * VALUE_SIZE);
                    self.no_safepoint(|ns| {
                        let globals_ptr = ns.globals_ptr();
                        ns.store_value_global(globals_ptr, slot_off, val, sharing);
                    });
                }
            }
            StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                value,
                ..
            } => {
                let recv = self.lower_operand(receiver, unwind)?;
                let val = self.lower_operand(value, unwind)?;
                let iface_ptr = self.load_meta_ptr(MetaTable::Interface, iface.name);
                let iface_args =
                    self.eval_ty_templates(&iface.generics, "StatementKind::VirtualFieldStore")?;
                let fidx = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(*field_index));
                self.call_rt_checked(
                    |r| &r.virtual_field_set,
                    &[
                        RtArg::Mutator,
                        RtArg::Val(recv),
                        RtArg::Raw(iface_ptr),
                        RtArg::ValSliceWithLen(&iface_args),
                        RtArg::Raw(fidx),
                        RtArg::Val(val),
                    ],
                    unwind,
                );
            }
            StatementKind::Intrinsic {
                op: IntrinsicOp::Log(_),
                args,
            } => {
                if let Some(first) = args.first() {
                    let val = self.lower_operand(first, unwind)?;
                    self.call_rt_checked(
                        |r| &r.eprintln,
                        &[RtArg::Mutator, RtArg::Val(val)],
                        unwind,
                    );
                }
            }
            StatementKind::Intrinsic {
                op: IntrinsicOp::BindType { slot, .. },
                args,
            } => {
                let Some(first) = args.first() else {
                    return Err(
                        self.unsupported("IntrinsicOp::BindType", "BindType missing type operand")
                    );
                };
                let slot_idx = *slot as usize;
                if slot_idx >= self.type_arg_vars.len() {
                    return Err(self.unsupported(
                        "IntrinsicOp::BindType",
                        format!(
                            "BindType slot {slot_idx} out of bounds for frame type_arity {}",
                            self.type_arg_vars.len()
                        ),
                    ));
                }
                let tval = self.lower_operand(first, unwind)?;
                self.def_gc_var(self.type_arg_vars[slot_idx], tval);
            }
            StatementKind::Intrinsic {
                op: IntrinsicOp::KeepAlive,
                args,
            } => {
                for arg in args {
                    let val = self.lower_operand(arg, unwind)?;
                    gc_guard::emit_keep_alive(self.builder, val);
                }
            }
            // Trace hooks are no-ops in AOT native mode.
            StatementKind::Drop(_)
            | StatementKind::Nop
            | StatementKind::Intrinsic {
                op: IntrinsicOp::ApplyTraceHook | IntrinsicOp::BuiltinTraceHook(_),
                ..
            } => {}
        }
        Ok(())
    }

    fn lower_operand(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => self.read_place(place, unwind),
            Operand::Constant(c) => self.lower_constant(c),
        }
    }

    fn lower_operand_val(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        match op {
            Operand::Constant(Constant::Int(n)) => {
                Ok(LoweredVal::Int(self.builder.ins().iconst(types::I64, *n)))
            }
            Operand::Constant(Constant::Float(f)) => {
                Ok(LoweredVal::Float(self.builder.ins().f64const(*f)))
            }
            Operand::Constant(Constant::Bool(b)) => Ok(LoweredVal::Bool(
                self.builder.ins().iconst(types::I8, i64::from(*b)),
            )),
            _ => self.local_or_boxed(op, unwind),
        }
    }

    fn eval_operand_i64(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            Operand::Constant(Constant::Int(n)) => Ok(self.builder.ins().iconst(types::I64, *n)),
            _ => {
                let v = self.local_or_boxed(op, unwind)?;
                Ok(self.lowered_i64(v))
            }
        }
    }

    fn eval_operand_f64(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            Operand::Constant(Constant::Float(f)) => Ok(self.builder.ins().f64const(*f)),
            _ => {
                let v = self.local_or_boxed(op, unwind)?;
                Ok(self.lowered_f64(v))
            }
        }
    }

    /// The truthiness of `op` as an `I8`.
    fn eval_operand_bool_i8(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let truthy = match op {
            Operand::Constant(Constant::Bool(b)) => *b,
            Operand::Constant(Constant::Int(n)) => *n != 0,
            Operand::Constant(Constant::Float(f)) => *f != 0.0,
            Operand::Constant(Constant::Null | Constant::OmittedArg) => false,
            _ => {
                let v = self.local_or_boxed(op, unwind)?;
                return Ok(self.truthy_i8(v, op));
            }
        };
        Ok(self.builder.ins().iconst(types::I8, i64::from(truthy)))
    }

    /// The truthiness of `v` (the value of `operand`) as an `I8`.
    fn truthy_i8(&mut self, v: LoweredVal, operand: &Operand) -> ir::Value {
        match v {
            LoweredVal::Int(n) | LoweredVal::Bool(n) => {
                self.builder.ins().icmp_imm_s(IntCC::NotEqual, n, 0)
            }
            LoweredVal::Float(f) => {
                let z = self.builder.ins().f64const(0.0);
                self.builder.ins().fcmp(FloatCC::NotEqual, f, z)
            }
            // Static type fast paths for known scalars (1 instruction, zero branching).
            LoweredVal::Boxed(val) => match operand {
                Operand::Copy(place) | Operand::Move(place) => match self.static_place_ty(place) {
                    Some(RuntimeTy::Bool | RuntimeTy::Int) => {
                        let n = self.unpack_known_scalar(val);
                        self.truthy_i8(LoweredVal::Int(n), operand)
                    }
                    Some(RuntimeTy::Float) => {
                        let f = self.lowered_f64(v);
                        self.truthy_i8(LoweredVal::Float(f), operand)
                    }
                    _ => self.lower_is_truthy_i8(val),
                },
                Operand::Constant(_) => self.lower_is_truthy_i8(val),
            },
        }
    }

    fn lower_constant(&mut self, c: &Constant) -> Result<GcVal, UnsupportedMir> {
        match c {
            Constant::Null => Ok(self.null_val()),
            Constant::OmittedArg => Ok(self.omitted_val()),
            Constant::Bool(b) => {
                let v = self.builder.ins().iconst(types::I64, i64::from(*b));
                Ok(self.scalar_val(ScalarAbi::Bool, v))
            }
            Constant::Int(n) => {
                let v = self.builder.ins().iconst(types::I64, *n);
                Ok(self.scalar_val(ScalarAbi::Int, v))
            }
            Constant::Float(f) => {
                #[allow(clippy::cast_possible_wrap)]
                let bits = self.builder.ins().iconst(types::I64, f.to_bits() as i64);
                let h = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(TruncatedTypeTag::FLOAT.raw()));
                Ok(self.pack_val(h, bits))
            }
            Constant::String(s) => Ok(self.load_string_val(s)),
            Constant::EnumVariant { enum_ref, index } => {
                let ptr = self.load_variant_ptr(*enum_ref, *index);
                if let Some(scion) = &self.symbols.scion {
                    let raw_tag = self.load_scion_u64_slot(scion.type_tag_slots[enum_ref]);
                    let hdr = self.emit_truncate_nominal_tag(raw_tag, TAG_TRUNC_ENUM, false);
                    Ok(self.pack_val(hdr, ptr))
                } else {
                    let tag = truncate_enum_tag(TypeTag::from_raw(nominal_type_tag(*enum_ref)));
                    Ok(self.ptr_val(tag.raw(), ptr))
                }
            }
            Constant::Function(fid) => {
                let ptr = self.raw_func_ptr(*fid, "Constant::Function")?;
                Ok(self.func_val(ptr, &[]))
            }
            Constant::GenericFunction {
                func: fid,
                type_args,
            } => {
                let ptr = self.raw_func_ptr(*fid, "Constant::GenericFunction")?;
                let ta_vals: Vec<GcVal> = type_args
                    .iter()
                    .map(|ty| {
                        let tptr = self.load_type_ptr(&template_to_type_key(ty.as_ty_template()));
                        self.ptr_val(TAG_OBJ_TYPE.raw(), tptr)
                    })
                    .collect();
                Ok(self.func_val(ptr, &ta_vals))
            }
            Constant::GlobalItem(gid) => {
                let sharing = self.access.of_unknown();
                if let Some(scion) = &self.symbols.scion {
                    let slot_idx = self.load_scion_u32_slot(scion.global_slot_slots[gid]);
                    Ok(self.no_safepoint(|ns| {
                        let byte_off = ns.ins().imul_imm_s(slot_idx, imm(VALUE_SIZE));
                        let globals_ptr = ns.globals_ptr();
                        let addr = ns.ins().iadd(globals_ptr, byte_off);
                        ns.load_value(addr, 0, sharing)
                    }))
                } else {
                    let slot_off = off(gid.as_usize() * VALUE_SIZE);
                    Ok(self.no_safepoint(|ns| {
                        let globals_ptr = ns.globals_ptr();
                        ns.load_value(globals_ptr, slot_off, sharing)
                    }))
                }
            }
            Constant::GlobalInitializer(_) => Err(self.unsupported(
                "Constant::GlobalInitializer",
                "not usable as a runtime value",
            )),
            Constant::Bigint(bi) => {
                if let Ok(n_i64) = i64::try_from(bi) {
                    let imm = self.builder.ins().iconst(types::I64, n_i64);
                    Ok(self.call_rt(|r| &r.bigint_from_i64, &[RtArg::Mutator, RtArg::Raw(imm)]))
                } else {
                    let le_bytes = bi.to_signed_bytes_le();
                    let idx = self.reach.raw_bytes.index(&le_bytes);
                    let data_ptr = self.data_addr(self.symbols.raw_bytes_data[idx]);
                    let len_v = self.builder.ins().iconst(types::I64, imm(le_bytes.len()));
                    Ok(self.call_rt(
                        |r| &r.bigint_from_le_bytes,
                        &[RtArg::Mutator, RtArg::Raw(data_ptr), RtArg::Raw(len_v)],
                    ))
                }
            }
        }
    }

    /// Runs `f` on the address of field `field` of the object at place `base`:
    /// an `InstanceObject` slot (after its type arguments) or a `TupleObject` slot.
    fn with_field_addr<R>(
        &mut self,
        base: &Place,
        field: usize,
        unwind: Option<ValidUnwindTarget>,
        f: impl FnOnce(&mut NoSafepoint<'a, '_>, ir::Value) -> R,
    ) -> Result<R, UnsupportedMir> {
        let base_val = self.read_place(base, unwind)?;
        let tuple_off = imm(TUPLE_DATA_OFFSET + field * TUPLE_SLOT_SIZE + TUPLE_SLOT_VALUE_OFFSET);
        // Fast path: if static MIR type tells us the exact class or tuple, avoid dynamic dispatch.
        let static_off = match self.static_place_ty(base) {
            Some(RuntimeTy::Class(cid, _)) => match &self.program.type_def(*cid).1.decl {
                LocalTypeDecl::Class(cls) => {
                    let slot = (cls.generic_param_count as usize) + field;
                    Some(imm(INSTANCE_SLOTS_OFFSET + slot * VALUE_SIZE))
                }
                _ => None,
            },
            Some(RuntimeTy::Tuple(_)) => Some(tuple_off),
            _ => None,
        };
        let off = match static_off {
            Some(off) => self.builder.ins().iconst(types::I64, off),
            // General path: inspect ObjectHeader::layout at runtime. If `Instance`, add `instance.type_args`.
            None => self.no_safepoint(|ns| {
                let (hdr, ptr) = ns.unpack_val(base_val);
                let is_inst = ns.emit_is_object_with_layout(hdr, ptr, ObjectLayout::Instance);
                ns.emit_if(
                    is_inst,
                    false,
                    types::I64,
                    |ns| {
                        let mem = MemFlagsData::trusted();
                        let gcount16 =
                            ns.ins()
                                .load(types::I16, mem, ptr, off(INSTANCE_TYPE_ARGS_OFFSET));
                        let gcount = ns.ins().uextend(types::I64, gcount16);
                        let slot = ns.ins().iadd_imm_s(gcount, imm(field));
                        let slot_bytes = ns.ins().imul_imm_s(slot, imm(VALUE_SIZE));
                        ns.ins().iadd_imm_s(slot_bytes, imm(INSTANCE_SLOTS_OFFSET))
                    },
                    |ns| ns.ins().iconst(types::I64, tuple_off),
                )
            }),
        };
        Ok(self.no_safepoint(|ns| {
            let (_, base_ptr) = ns.unpack_val(base_val);
            let field_addr = ns.ins().iadd(base_ptr, off);
            f(ns, field_addr)
        }))
    }

    fn static_place_ty(&self, place: &Place) -> Option<&'a RuntimeTy> {
        match place {
            Place::Local(l) if !self.body.locals[l.0].is_captured => {
                Some(&self.body.locals[l.0].ty)
            }
            Place::Deref(CellId::Local(l)) => Some(&self.body.locals[l.0].ty),
            Place::Deref(CellId::Capture(idx)) => self.body.captures.get(*idx)?.as_ref(),
            Place::Field { base, field } => {
                if let Some(RuntimeTy::Class(cid, _)) = self.static_place_ty(base)
                    && let LocalTypeDecl::Class(cls) = &self.program.type_def(*cid).1.decl
                {
                    return cls.fields.get(*field).map(|f| &f.ty);
                }
                None
            }
            _ => None,
        }
    }

    /// The header of every value a slot of static type `ty` can hold, if there is
    /// only one. Class fields and array elements are invariant, so such a slot
    /// never holds a value of another type.
    fn slot_header(&self, ty: Option<&RuntimeTy>) -> Option<u64> {
        let tag = match ty? {
            RuntimeTy::Int => TruncatedTypeTag::INT,
            RuntimeTy::Float => TruncatedTypeTag::FLOAT,
            RuntimeTy::Bool => TruncatedTypeTag::BOOL,
            RuntimeTy::String => TAG_OBJ_STRING,
            RuntimeTy::List(_) => TAG_OBJ_ARRAY,
            RuntimeTy::Map { .. } => TAG_OBJ_MAP,
            // The tags of a dynamic package's classes are assigned when it loads.
            RuntimeTy::Class(cid, _) if self.symbols.scion.is_none() => {
                return match &self.program.type_def(*cid).1.decl {
                    LocalTypeDecl::Class(cls) => Some(instance_value_header(*cid, cls.is_panic)),
                    _ => None,
                };
            }
            _ => return None,
        };
        Some(u64::from(tag.raw()))
    }

    /// Whether the storage of an array of static element type `elem` is packed,
    /// unless it was made where that type was not known. `None` if `elem` does not
    /// say.
    fn likely_packed(&self, elem: Option<&RuntimeTy>) -> Option<bool> {
        match elem? {
            RuntimeTy::TypeVar(_) => None,
            RuntimeTy::Union(members) => Some(match &**members {
                [elem, RuntimeTy::Null] | [RuntimeTy::Null, elem] => self
                    .slot_header(Some(elem))
                    .is_some_and(|h| h > u64::from(TruncatedTypeTag::OMITTED.raw())),
                _ => false,
            }),
            elem => Some(self.slot_header(Some(elem)).is_some()),
        }
    }

    fn static_operand_ty(&self, op: &Operand) -> Option<&'a RuntimeTy> {
        static STR_TY: RuntimeTy = RuntimeTy::String;
        static INT_TY: RuntimeTy = RuntimeTy::Int;
        static BOOL_TY: RuntimeTy = RuntimeTy::Bool;
        match op {
            Operand::Copy(p) | Operand::Move(p) => self.static_place_ty(p),
            Operand::Constant(Constant::String(_)) => Some(&STR_TY),
            Operand::Constant(Constant::Int(_)) => Some(&INT_TY),
            Operand::Constant(Constant::Bool(_)) => Some(&BOOL_TY),
            Operand::Constant(_) => None,
        }
    }

    /// Runs `f` on the object pointer of `cell` (`access` names the use in errors).
    fn with_cell_ptr<R>(
        &mut self,
        cell: CellId,
        access: &str,
        f: impl FnOnce(&mut NoSafepoint<'a, '_>, ir::Value) -> R,
    ) -> Result<R, UnsupportedMir> {
        enum Src {
            Boxed(GcVal),
            Capture(GcVal, i32),
        }
        let src = match cell {
            CellId::Local(l) => Src::Boxed(self.read_local_boxed(l)),
            CellId::Capture(idx) => {
                let cvar = self.closure_var.ok_or_else(|| {
                    self.unsupported(
                        "CellId::Capture",
                        format!("capture cell {access} in non-closure function"),
                    )
                })?;
                let clo_val = self.use_gc_var(cvar);
                let slot = CLOSURE_CAPTURES_OFFSET + (self.spec.type_arity + idx) * WORD_SIZE;
                Src::Capture(clo_val, off(slot))
            }
        };
        Ok(self.no_safepoint(|ns| {
            let ptr = match src {
                Src::Boxed(cell_val) => ns.unpack_val(cell_val).1,
                Src::Capture(clo_val, cap_off) => {
                    let clo_ptr = ns.unpack_val(clo_val).1;
                    ns.ins()
                        .load(types::I64, MemFlagsData::trusted(), clo_ptr, cap_off)
                }
            };
            f(ns, ptr)
        }))
    }

    fn load_cell_value(&mut self, cell: CellId) -> Result<GcVal, UnsupportedMir> {
        let sharing = self.access.of_unknown();
        self.with_cell_ptr(cell, "read", |ns, ptr| {
            ns.load_value(ptr, off(CELL_VALUE_OFFSET), sharing)
        })
    }

    fn store_cell_value(&mut self, cell: CellId, val: GcVal) -> Result<(), UnsupportedMir> {
        let sharing = self.access.of_unknown();
        self.with_cell_ptr(cell, "write", |ns, ptr| {
            ns.store_value(ptr, off(CELL_VALUE_OFFSET), val, sharing);
        })
    }

    fn read_place(
        &mut self,
        place: &Place,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        match place {
            Place::Local(l) => Ok(self.read_local_boxed(*l)),
            Place::Capture(idx) => self.with_cell_ptr(CellId::Capture(*idx), "read", |ns, ptr| {
                let h = ns.ins().iconst(types::I64, i64::from(TAG_OBJ_CELL.raw()));
                ns.pack_val(h, ptr)
            }),
            Place::Deref(cell) => self.load_cell_value(*cell),
            Place::Field { base, field } => {
                let sharing = self.access.of(base);
                let header = self.slot_header(self.static_place_ty(place));
                self.with_field_addr(base, *field, unwind, |ns, addr| {
                    ns.load_slot_value(addr, header, sharing)
                })
            }
            Place::Index { base, index, kind } => {
                let base_val = self.read_place(base, unwind)?;
                match kind {
                    IndexKind::Array => {
                        let idx_i64 = self.read_local_val(*index);
                        let idx_i64 = self.lowered_i64(idx_i64);
                        Ok(self.emit_array_get_fast(base, base_val, idx_i64, unwind))
                    }
                    IndexKind::Map => {
                        let idx_val = self.read_local_boxed(*index);
                        if patterns::is_prim_map_access(
                            self.static_place_ty(base),
                            self.static_place_ty(&Place::Local(*index)),
                        ) {
                            Ok(self.call_rt_checked(
                                |r| &r.map_get_prim,
                                &[RtArg::Mutator, RtArg::Val(base_val), RtArg::Val(idx_val)],
                                unwind,
                            ))
                        } else {
                            Ok(self.call_rt_checked(
                                |r| &r.map_get,
                                &[RtArg::Mutator, RtArg::Val(base_val), RtArg::Val(idx_val)],
                                unwind,
                            ))
                        }
                    }
                }
            }
        }
    }

    /// Inline wait-free fast path for `arr[idx]` on `ObjectLayout::Array` with
    /// non-negative in-bounds `idx`: checks `ObjectHeader::layout == Array`,
    /// snapshots `(len, storage_ptr)`,
    /// checks `idx < len` (unsigned), and loads `storage.data[idx]` atomically.
    ///
    /// Negative indices, OOB errors, `uint8array`, and any other layout fall
    /// back to the cold `baml_rt_array_get` helper.
    fn emit_array_get_fast(
        &mut self,
        base: &Place,
        base_val: GcVal,
        idx_i64: ir::Value,
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        const _: () = assert!(VALUE_SIZE == 16);

        let elem_ty = match self.static_place_ty(base) {
            Some(RuntimeTy::List(elem)) => Some(&**elem),
            _ => None,
        };
        let known_list = elem_ty.is_some();
        let header = self.slot_header(elem_ty);
        let likely_packed = self.likely_packed(elem_ty);
        let sharing = self.access.of(base);
        let (slow_bb, merge_bb, merge_val) = self.no_safepoint(|ns| {
            let (ah, ap) = ns.unpack_val(base_val);
            let is_array = if known_list {
                ns.layout_is(ap, ObjectLayout::Array)
            } else {
                ns.emit_is_object_with_layout(ah, ap, ObjectLayout::Array)
            };

            let bounds_bb = ns.create_block();
            let load_bb = ns.create_block();
            let slow_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.set_cold_block(slow_bb);
            let merge_val = ns.append_gc_block_param(merge_bb);

            ns.ins().brif(is_array, bounds_bb, &[], slow_bb, &[]);

            ns.switch_to_block(bounds_bb);
            let (len_u64, storage_ptr) = ns.snapshot_array(ap, sharing);
            let in_bounds = ns.ins().icmp(IntCC::UnsignedLessThan, idx_i64, len_u64);
            ns.ins().brif(in_bounds, load_bb, &[], slow_bb, &[]);

            // Fast wait-free element load (zero locks, zero calls, zero safepoints).
            ns.switch_to_block(load_bb);
            let fast_val = ns.load_array_elem(storage_ptr, idx_i64, header, likely_packed, sharing);
            ns.ins().jump(merge_bb, &[fast_val.as_block_arg()]);

            (slow_bb, merge_bb, merge_val)
        });

        // Cold fallback: negative indices, OOB panics, `uint8array`, non-array layouts.
        self.builder.switch_to_block(slow_bb);
        let slow_val = self.call_rt_checked(
            |r| &r.array_get,
            &[RtArg::Mutator, RtArg::Val(base_val), RtArg::Raw(idx_i64)],
            unwind,
        );
        self.builder
            .ins()
            .jump(merge_bb, &[slow_val.as_block_arg()]);

        self.builder.switch_to_block(merge_bb);
        merge_val
    }

    /// Inline wait-free lowering for `PureHeapOp::ArrayAt` (`heap.array_at(arr, idx)`):
    /// snapshots a consistent `(len, storage_ptr)`, resolves
    /// negative indices against that same `len`, and returns `storage.data[resolved]` or
    /// `Value::NULL` on out-of-bounds (`NB-127`).
    fn emit_array_at_fast(
        &mut self,
        arr_val: GcVal,
        idx_i64: ir::Value,
        sharing: Sharing,
    ) -> GcVal {
        const _: () = assert!(VALUE_SIZE == 16);

        let null_val = self.null_val();
        self.no_safepoint(|ns| {
            let (ah, ap) = ns.unpack_val(arr_val);
            let is_array = ns.emit_is_object_with_layout(ah, ap, ObjectLayout::Array);

            let bounds_bb = ns.create_block();
            let load_bb = ns.create_block();
            let oob_bb = ns.create_block();
            let merge_bb = ns.create_block();
            let merge_val = ns.append_gc_block_param(merge_bb);

            ns.ins().brif(is_array, bounds_bb, &[], oob_bb, &[]);

            ns.switch_to_block(bounds_bb);
            let (len_u64, storage_ptr) = ns.snapshot_array(ap, sharing);

            // Resolve negative index against the same snapshotted `len_u64`.
            // For `idx < -len` (including `i64::MIN`), `idx + len` remains negative so
            // unsigned `< len_u64` is false.
            let is_neg = ns.ins().icmp_imm_s(IntCC::SignedLessThan, idx_i64, 0);
            let shifted = ns.ins().iadd(idx_i64, len_u64);
            let resolved = ns.ins().select(is_neg, shifted, idx_i64);
            let in_bounds = ns.ins().icmp(IntCC::UnsignedLessThan, resolved, len_u64);
            ns.ins().brif(in_bounds, load_bb, &[], oob_bb, &[]);

            ns.switch_to_block(load_bb);
            let fast_val = ns.load_array_elem(storage_ptr, resolved, None, None, sharing);
            ns.ins().jump(merge_bb, &[fast_val.as_block_arg()]);

            ns.switch_to_block(oob_bb);
            ns.ins().jump(merge_bb, &[null_val.as_block_arg()]);

            ns.switch_to_block(merge_bb);
            merge_val
        })
    }

    /// `arr.push(item)` on the array `arr` evaluates to, returning the new
    /// length. An array no other thread can reach takes the item in place
    /// while its storage has room, with no lock and no call; growing it, or
    /// any shared array, goes through the runtime, which releases a large
    /// storage a proven thread-local array outgrows.
    fn emit_array_push(
        &mut self,
        arr: &Operand,
        item: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let sharing = self.access.of_operand(arr);
        let proven_local = self.access.proven_local(arr);
        let elem_ty = match self.static_operand_ty(arr) {
            Some(RuntimeTy::List(elem)) => Some(&**elem),
            _ => None,
        };
        let known_list = elem_ty.is_some();
        let likely_packed = self.likely_packed(elem_ty);
        let scalar = matches!(
            elem_ty,
            Some(RuntimeTy::Int | RuntimeTy::Float | RuntimeTy::Bool)
        );
        let arr_val = self.lower_operand(arr, unwind)?;
        let item = self.lower_operand(item, unwind)?;
        if sharing == Sharing::Shared {
            return Ok(self.call_rt(
                |r| &r.array_push,
                &[RtArg::Mutator, RtArg::Val(arr_val), RtArg::Val(item)],
            ));
        }
        let (slow_bb, merge_bb) = self.no_safepoint(|ns| {
            let (ah, ap) = ns.unpack_val(arr_val);
            let is_array = if known_list {
                ns.layout_is(ap, ObjectLayout::Array)
            } else {
                ns.emit_is_object_with_layout(ah, ap, ObjectLayout::Array)
            };
            let room_bb = ns.create_block();
            let store_bb = ns.create_block();
            let slow_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.set_cold_block(slow_bb);
            ns.append_block_param(merge_bb, types::I64);
            ns.ins().brif(is_array, room_bb, &[], slow_bb, &[]);

            ns.switch_to_block(room_bb);
            let (len, storage) = ns.snapshot_array(ap, Sharing::Local);
            let cap = ns.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                storage,
                off(ARRAY_STORAGE_CAPACITY_OFFSET),
            );
            let has_room = ns.ins().icmp(IntCC::UnsignedLessThan, len, cap);
            ns.ins().brif(has_room, store_bb, &[], slow_bb, &[]);

            ns.switch_to_block(store_bb);
            let data = ns.ins().iadd_imm_s(storage, imm(ARRAY_STORAGE_DATA_OFFSET));
            let (packed_bb, slots_bb, _) = ns.branch_if_packed(storage, likely_packed);
            let stored_bb = ns.create_block();

            ns.switch_to_block(packed_bb);
            let byte_off = ns.ins().ishl_imm_u(len, 3);
            let addr = ns.ins().iadd(data, byte_off);
            let (_, pay) = ns.unpack_val(item);
            ns.ins().store(MemFlagsData::trusted(), pay, addr, 0);
            if !scalar {
                ns.emit_card_mark(addr);
            }
            ns.ins().jump(stored_bb, &[]);

            ns.switch_to_block(slots_bb);
            let byte_off = ns.ins().ishl_imm_u(len, 4);
            let slot = ns.ins().iadd(data, byte_off);
            ns.store_value(slot, 0, item, Sharing::Local);
            ns.ins().jump(stored_bb, &[]);

            ns.switch_to_block(stored_bb);
            let new_len = ns.ins().iadd_imm_s(len, 1);
            ns.ins()
                .store(MemFlagsData::trusted(), new_len, ap, off(ARRAY_LEN_OFFSET));
            ns.ins().jump(merge_bb, &[new_len.into()]);
            (slow_bb, merge_bb)
        });

        self.builder.switch_to_block(slow_bb);
        let args = [RtArg::Mutator, RtArg::Val(arr_val), RtArg::Val(item)];
        let slow_len = if proven_local {
            self.call_rt(|r| &r.array_push_local, &args)
        } else {
            self.call_rt(|r| &r.array_push, &args)
        };
        self.builder.ins().jump(merge_bb, &[slow_len.into()]);

        self.builder.switch_to_block(merge_bb);
        Ok(self.builder.block_params(merge_bb)[0])
    }

    /// Releases the large array storage each of `releases` names. A local
    /// that holds anything else, such as `NULL` or a small array, is skipped
    /// without a call.
    fn emit_releases(&mut self, releases: &[Release]) {
        for &release in releases {
            let value = self.read_local_boxed(release.local());
            let (release_bb, next_bb) = self.no_safepoint(|ns| {
                let (hdr, ptr) = ns.unpack_val(value);
                let release_bb = ns.create_block();
                let next_bb = ns.create_block();
                let worth_a_call = match release {
                    Release::FieldsOf(_) => {
                        ns.emit_is_object_with_layout(hdr, ptr, ObjectLayout::Instance)
                    }
                    Release::Array(_) => {
                        let is_array = ns.emit_is_object_with_layout(hdr, ptr, ObjectLayout::Array);
                        let size_bb = ns.create_block();
                        ns.ins().brif(is_array, size_bb, &[], next_bb, &[]);
                        ns.switch_to_block(size_bb);
                        let mem = MemFlagsData::trusted();
                        let storage = ns.ins().load(types::I64, mem, ptr, off(ARRAY_PTR_OFFSET));
                        let cap = ns.ins().load(
                            types::I64,
                            mem,
                            storage,
                            off(ARRAY_STORAGE_CAPACITY_OFFSET),
                        );
                        ns.ins().icmp_imm_s(
                            IntCC::UnsignedGreaterThanOrEqual,
                            cap,
                            imm(ARRAY_STORAGE_LARGE_MIN_CAPACITY),
                        )
                    }
                };
                ns.ins().brif(worth_a_call, release_bb, &[], next_bb, &[]);
                (release_bb, next_bb)
            });
            self.builder.switch_to_block(release_bb);
            let args = [RtArg::Mutator, RtArg::Val(value)];
            match release {
                Release::Array(_) => self.call_rt(|r| &r.array_release_local, &args),
                Release::FieldsOf(_) => self.call_rt(|r| &r.array_release_fields, &args),
            }
            self.builder.ins().jump(next_bb, &[]);
            self.builder.switch_to_block(next_bb);
        }
    }

    fn write_place_val(
        &mut self,
        place: &Place,
        val: LoweredVal,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        if let Place::Local(l) = place {
            self.write_local_val(*l, val);
            return Ok(());
        }
        let boxed = self.box_lowered_val(val);
        self.write_place(place, boxed, unwind)
    }

    fn write_place(
        &mut self,
        place: &Place,
        val: GcVal,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        match place {
            Place::Local(l) => {
                self.write_local_boxed(*l, val);
                Ok(())
            }
            Place::Capture(idx) => self.store_cell_value(CellId::Capture(*idx), val),
            Place::Deref(cell) => self.store_cell_value(*cell, val),
            Place::Field { base, field } => {
                let sharing = self.access.of(base);
                let scalar = matches!(
                    self.static_place_ty(place),
                    Some(RuntimeTy::Int | RuntimeTy::Float | RuntimeTy::Bool)
                );
                self.with_field_addr(base, *field, unwind, |ns, addr| {
                    if scalar {
                        ns.store_scalar_slot(addr, val);
                    } else {
                        ns.store_value(addr, 0, val, sharing);
                    }
                })
            }
            Place::Index { base, index, kind } => {
                let base_val = self.read_place(base, unwind)?;
                match kind {
                    IndexKind::Array => {
                        let idx_i64 = self.read_local_val(*index);
                        let idx_i64 = self.lowered_i64(idx_i64);
                        self.call_rt_checked(
                            |r| &r.array_set,
                            &[
                                RtArg::Mutator,
                                RtArg::Val(base_val),
                                RtArg::Raw(idx_i64),
                                RtArg::Val(val),
                            ],
                            unwind,
                        );
                        Ok(())
                    }
                    IndexKind::Map => {
                        let idx_val = self.read_local_boxed(*index);
                        if patterns::is_prim_map_access(
                            self.static_place_ty(base),
                            self.static_place_ty(&Place::Local(*index)),
                        ) {
                            let _ = self.call_rt_checked(
                                |r| &r.map_set_prim,
                                &[
                                    RtArg::Mutator,
                                    RtArg::Val(base_val),
                                    RtArg::Val(idx_val),
                                    RtArg::Val(val),
                                ],
                                unwind,
                            );
                        } else {
                            let _ = self.call_rt_checked(
                                |r| &r.map_set,
                                &[
                                    RtArg::Mutator,
                                    RtArg::Val(base_val),
                                    RtArg::Val(idx_val),
                                    RtArg::Val(val),
                                ],
                                unwind,
                            );
                        }
                        Ok(())
                    }
                }
            }
        }
    }

    /// Lowers `rvalue`: scalar results stay unboxed, everything else is a
    /// boxed `Value`.
    fn lower_rvalue(
        &mut self,
        rvalue: &Rvalue,
        dest_place: Option<&Place>,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        let boxed = match rvalue {
            Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) => {
                return self.lower_operand_val(op, unwind);
            }
            Rvalue::Take(Place::Local(l)) => return Ok(self.read_local_val(*l)),
            Rvalue::Take(place) => self.read_place(place, unwind)?,
            // Native backend does not yet run tracing hooks. Returning `null` matches the
            // exact VM disabled-tracing contract (`baml_compiler2_mir/src/lower.rs`:
            // `settings = trace_hook_settings(...); if settings == null { goto body }`);
            // throwing here would crash every traced function (`NB-35`).
            Rvalue::TraceHookSettings { .. } => self.null_val(),
            Rvalue::IsOmitted(place) => {
                let v = self.read_place(place, unwind)?;
                let is_om = self.no_safepoint(|ns| {
                    let (h, _) = ns.unpack_val(v);
                    ns.has_tag(h, TruncatedTypeTag::OMITTED)
                });
                return Ok(LoweredVal::Bool(is_om));
            }
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => return self.lower_binop(*op, *kind, left, right, unwind),
            Rvalue::UnaryOp { op, operand } => return self.lower_unary(*op, operand, unwind),
            Rvalue::Convert { from, to, operand } => match (from, to) {
                (OperandKind::Int, OperandKind::Float) => {
                    let pay = self.eval_operand_i64(operand, unwind)?;
                    let f = self.builder.ins().fcvt_from_sint(types::F64, pay);
                    return Ok(LoweredVal::Float(f));
                }
                (OperandKind::Int, OperandKind::Bigint) => {
                    let pay = self.eval_operand_i64(operand, unwind)?;
                    self.call_rt(|r| &r.bigint_from_i64, &[RtArg::Mutator, RtArg::Raw(pay)])
                }
                _ => {
                    self.lower_operand(operand, unwind)?;
                    return Err(self.unsupported(
                        "Rvalue::Convert",
                        format!("unsupported conversion {from} -> {to}"),
                    ));
                }
            },
            Rvalue::Discriminant(place) => {
                let val = self.read_place(place, unwind)?;
                let disc64 = self.no_safepoint(|ns| {
                    let (_, ptr) = ns.unpack_val(val);
                    let disc32 = ns.ins().load(
                        types::I32,
                        MemFlagsData::trusted(),
                        ptr,
                        off(ENUM_VARIANT_INDEX_OFFSET),
                    );
                    ns.ins().uextend(types::I64, disc32)
                });
                return Ok(LoweredVal::Int(disc64));
            }
            Rvalue::TypeTag(place) => {
                let val = self.read_place(place, unwind)?;
                return Ok(LoweredVal::Int(self.emit_type_tag_i64(val)));
            }
            Rvalue::IsTypeTag {
                operand,
                tag: target_tag,
            } => {
                let val = self.lower_operand(operand, unwind)?;
                if *target_tag == typetag::PANIC {
                    return Ok(LoweredVal::Bool(self.emit_is_panic_bool(val)));
                }
                let actual = self.emit_type_tag_i64(val);
                let eq = self
                    .builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, actual, *target_tag);
                return Ok(LoweredVal::Bool(eq));
            }
            Rvalue::IsType { operand, test } => {
                let val = self.lower_operand(operand, unwind)?;
                return Ok(LoweredVal::Bool(self.emit_type_test_bool(val, test)?));
            }
            Rvalue::Len(place) => {
                let val = self.read_place(place, unwind)?;
                return Ok(LoweredVal::Int(self.emit_len_i64(val)));
            }
            Rvalue::SatisfiesBound { ty, bound } => {
                let ty_val = self.lower_operand(ty, unwind)?;
                let bound_tmpl = TyTemplate::Interface(
                    bound.name,
                    bound.generics.clone(),
                    bound.associated_types.clone(),
                );
                let bound_val = self.eval_ty_template_val(&bound_tmpl, "Rvalue::SatisfiesBound")?;
                let res_b = self.call_rt(
                    |r| &r.satisfies_bound,
                    &[RtArg::Mutator, RtArg::Val(ty_val), RtArg::Val(bound_val)],
                );
                self.scalar_val(ScalarAbi::Bool, res_b)
            }
            Rvalue::ConcatStrings(operands) => {
                let vals = self.lower_operands(operands, unwind)?;
                let Some((&first, rest)) = vals.split_first() else {
                    let empty = self.builder.ins().iconst(types::I64, 0);
                    return Ok(LoweredVal::Boxed(self.call_rt(
                        |r| &r.alloc_string,
                        &[RtArg::Mutator, RtArg::Raw(empty), RtArg::Raw(empty)],
                    )));
                };
                rest.iter().fold(first, |acc, &rhs| {
                    self.call_rt(
                        |r| &r.string_concat,
                        &[RtArg::Mutator, RtArg::Val(acc), RtArg::Val(rhs)],
                    )
                })
            }
            Rvalue::Array(elem_ty, elems) => {
                let elem_ty_val = self.eval_ty_template_val(elem_ty, "Rvalue::Array")?;
                self.lower_array_literal(elem_ty_val, elems, unwind)?
            }
            Rvalue::Map(key_ty, val_ty, entries) => {
                let k_val = self.eval_ty_template_val(key_ty, "Rvalue::Map")?;
                let v_val = self.eval_ty_template_val(val_ty, "Rvalue::Map")?;
                let mut eval_entries = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    let kv = self.lower_operand(k, unwind)?;
                    let vv = self.lower_operand(v, unwind)?;
                    eval_entries.push((kv, vv));
                }
                let cap = self
                    .builder
                    .ins()
                    .iconst(types::I64, imm(eval_entries.len()));
                let map = self.call_rt(
                    |r| &r.alloc_map,
                    &[
                        RtArg::Mutator,
                        RtArg::Raw(cap),
                        RtArg::Payload(k_val),
                        RtArg::Payload(v_val),
                    ],
                );
                let prim_keys = matches!(
                    key_ty,
                    TyTemplate::String | TyTemplate::Int | TyTemplate::Bool
                );
                for (kv, vv) in eval_entries {
                    if prim_keys {
                        let _ = self.call_rt_checked(
                            |r| &r.map_set_prim,
                            &[
                                RtArg::Mutator,
                                RtArg::Val(map),
                                RtArg::Val(kv),
                                RtArg::Val(vv),
                            ],
                            unwind,
                        );
                    } else {
                        let _ = self.call_rt_checked(
                            |r| &r.map_set,
                            &[
                                RtArg::Mutator,
                                RtArg::Val(map),
                                RtArg::Val(kv),
                                RtArg::Val(vv),
                            ],
                            unwind,
                        );
                    }
                }
                map
            }
            Rvalue::Aggregate { kind, fields } => {
                self.lower_aggregate(kind, fields, dest_place, unwind)?
            }
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => self.lower_make_closure(*lambda_idx, captures, type_arg_templates, unwind)?,
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                const CONSTRUCT: &str = "Rvalue::MakeBoundMethod";
                let cfid_opt = self.reach.compiled_func_id(*func);
                let target_has_type_args =
                    cfid_opt.is_none_or(|cfid| self.reach.funcs[cfid.0 as usize].type_arity > 0);
                let raw_fn_ptr = self.raw_func_ptr(*func, CONSTRUCT)?;
                let recv = self.lower_operand(receiver, unwind)?;
                match frame {
                    baml_bcu::mir::BoundFrame::Explicit(ts) if !ts.is_empty() => {
                        let eval_tas = self.eval_ty_templates(ts, CONSTRUCT)?;
                        let use_recv = self.builder.ins().iconst(types::I8, 0);
                        self.call_rt(
                            |r| &r.alloc_bound_method_typed,
                            &[
                                RtArg::Mutator,
                                RtArg::Raw(raw_fn_ptr),
                                RtArg::Val(recv),
                                RtArg::ValSliceWithLen(&eval_tas),
                                RtArg::Raw(use_recv),
                            ],
                        )
                    }
                    baml_bcu::mir::BoundFrame::Receiver if target_has_type_args => {
                        let zero = self.builder.ins().iconst(types::I64, 0);
                        let use_recv = self.builder.ins().iconst(types::I8, 1);
                        self.call_rt(
                            |r| &r.alloc_bound_method_typed,
                            &[
                                RtArg::Mutator,
                                RtArg::Raw(raw_fn_ptr),
                                RtArg::Val(recv),
                                RtArg::Raw(zero),
                                RtArg::Raw(zero),
                                RtArg::Raw(use_recv),
                            ],
                        )
                    }
                    _ => {
                        if let Some(cfid) = cfid_opt
                            && let Some(&tramp_id) = self.symbols.trampolines.get(&cfid)
                        {
                            let tramp_fref = self.func_ref(tramp_id);
                            let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);
                            let layout_id = self.builder.ins().iconst(types::I64, 0);
                            self.call_rt(
                                |r| &r.alloc_bound_method,
                                &[
                                    RtArg::Mutator,
                                    RtArg::Raw(fn_ptr),
                                    RtArg::Raw(raw_fn_ptr),
                                    RtArg::Raw(layout_id),
                                    RtArg::Val(recv),
                                ],
                            )
                        } else {
                            // Imported host/dependency method in a grafted scion: read `entry`
                            // directly from `raw_fn_ptr`.
                            let zero = self.builder.ins().iconst(types::I64, 0);
                            let use_recv = self.builder.ins().iconst(types::I8, 0);
                            self.call_rt(
                                |r| &r.alloc_bound_method_typed,
                                &[
                                    RtArg::Mutator,
                                    RtArg::Raw(raw_fn_ptr),
                                    RtArg::Val(recv),
                                    RtArg::Raw(zero),
                                    RtArg::Raw(zero),
                                    RtArg::Raw(use_recv),
                                ],
                            )
                        }
                    }
                }
            }
            Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                ..
            } => {
                let recv = self.lower_operand(receiver, unwind)?;
                let iface_ptr = self.load_meta_ptr(MetaTable::Interface, iface.name);
                let iface_args =
                    self.eval_ty_templates(&iface.generics, "Rvalue::VirtualFieldAccess")?;
                let fidx = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(*field_index));
                self.call_rt_checked(
                    |r| &r.virtual_field_get,
                    &[
                        RtArg::Mutator,
                        RtArg::Val(recv),
                        RtArg::Raw(iface_ptr),
                        RtArg::ValSliceWithLen(&iface_args),
                        RtArg::Raw(fidx),
                    ],
                    unwind,
                )
            }
            Rvalue::LoadType { template: tmpl, .. } => {
                self.eval_ty_template_val(tmpl, "Rvalue::LoadType")?
            }
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => {
                const CONSTRUCT: &str = "Rvalue::MakeGenericFunction";
                let ptr = self.raw_func_ptr(*func, CONSTRUCT)?;
                let eval_tas = self.eval_ty_templates(type_arg_templates, CONSTRUCT)?;
                self.func_val(ptr, &eval_tas)
            }
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                let val = self.lower_operand(value, unwind)?;
                if type_arg_templates.is_empty() {
                    val
                } else {
                    let eval_tas = self.eval_ty_templates(
                        type_arg_templates,
                        "Rvalue::MakeGenericFunctionFromValue",
                    )?;
                    self.call_rt_checked(
                        |r| &r.specialize_callable,
                        &[
                            RtArg::Mutator,
                            RtArg::Val(val),
                            RtArg::ValSliceWithLen(&eval_tas),
                        ],
                        unwind,
                    )
                }
            }
            Rvalue::Uint8Array(bytes) => {
                let len = self.builder.ins().iconst(types::I64, imm(bytes.len()));
                let data_ptr = if bytes.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    let idx = self.reach.raw_bytes.index(bytes);
                    self.data_addr(self.symbols.raw_bytes_data[idx])
                };
                self.call_rt(
                    |r| &r.bytes_from_raw,
                    &[RtArg::Mutator, RtArg::Raw(data_ptr), RtArg::Raw(len)],
                )
            }
            Rvalue::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => {
                const CONSTRUCT: &str = "Rvalue::MakeVirtualBoundMethod";
                let recv = self.lower_operand(receiver, unwind)?;
                let (iface_ptr, midx, iface_args) =
                    self.virtual_method_ref(iface, method, CONSTRUCT)?;
                let eval_tas = self.eval_ty_templates(type_args, CONSTRUCT)?;
                self.call_rt_checked(
                    |r| &r.make_virtual_bound_method,
                    &[
                        RtArg::Mutator,
                        RtArg::Val(recv),
                        RtArg::Raw(iface_ptr),
                        RtArg::ValSliceWithLen(&iface_args),
                        RtArg::Raw(midx),
                        RtArg::ValSliceWithLen(&eval_tas),
                    ],
                    unwind,
                )
            }
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => {
                const CONSTRUCT: &str = "Rvalue::MakeVirtualFunction";
                let self_ty_val = self.eval_ty_template_val(self_ty, CONSTRUCT)?;
                let (iface_ptr, midx, iface_args) =
                    self.virtual_method_ref(iface, method, CONSTRUCT)?;
                let eval_tas = self.lower_operands(type_args, unwind)?;
                self.call_rt_checked(
                    |r| &r.make_virtual_func,
                    &[
                        RtArg::Mutator,
                        RtArg::Val(self_ty_val),
                        RtArg::Raw(iface_ptr),
                        RtArg::ValSliceWithLen(&iface_args),
                        RtArg::Raw(midx),
                        RtArg::ValSliceWithLen(&eval_tas),
                    ],
                    unwind,
                )
            }
            Rvalue::CurrentPackage => {
                let idx_val = if let Some(scion) = &self.symbols.scion {
                    self.load_scion_u32_slot(scion.own_package_id_slot)
                } else {
                    let (pkg_idx, _) = self.program.func(self.spec.key.root());
                    self.builder
                        .ins()
                        .iconst(types::I64, i64::from(pkg_idx.raw()))
                };
                self.call_rt_checked(
                    |r| &r.current_package,
                    &[RtArg::Mutator, RtArg::Raw(idx_val)],
                    unwind,
                )
            }
            Rvalue::Heap {
                op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
                args,
            } if args.len() == 2 => {
                let new_len = self.emit_array_push(&args[0], &args[1], unwind)?;
                self.scalar_val(ScalarAbi::Int, new_len)
            }
            Rvalue::Heap { op, args } => {
                let receiver = self.access.of_receiver(args);
                let eval_args = self.lower_operands(args, unwind)?;
                let check = if op.may_throw() {
                    ExcCheck::AfterBox
                } else {
                    ExcCheck::Never
                };
                let lowering = op.lowering();
                self.check_heap_args(op.name(), lowering, &eval_args)?;
                self.lower_heap_op(
                    lowering,
                    check,
                    &[],
                    &eval_args,
                    receiver,
                    dest_place,
                    unwind,
                )?
            }
        };
        Ok(LoweredVal::Boxed(boxed))
    }

    /// The interface metadata pointer, the method index (`I32`) and the
    /// interface's type arguments of `iface.method`.
    fn virtual_method_ref(
        &mut self,
        iface: &TyTemplateInterface,
        method: &str,
        construct: &str,
    ) -> Result<(ir::Value, ir::Value, Vec<GcVal>), UnsupportedMir> {
        let iface_ptr = self.load_meta_ptr(MetaTable::Interface, iface.name);
        let method_idx = self.resolve_interface_method_index(iface.name, method)?;
        let midx_val = self.builder.ins().iconst(types::I32, i64::from(method_idx));
        let iface_args = self.eval_ty_templates(&iface.generics, construct)?;
        Ok((iface_ptr, midx_val, iface_args))
    }

    fn lower_make_closure(
        &mut self,
        lambda_idx: usize,
        captures: &[Operand],
        type_arg_templates: &[TyTemplate],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        const CONSTRUCT: &str = "Rvalue::MakeClosure";
        let (root_fid, mut child_path) = match &self.spec.key {
            CompiledFuncKey::Lambda { root, path } => (*root, path.clone()),
            key => (key.root(), Vec::new()),
        };
        child_path.push(lambda_idx);
        let lam_cfid = self
            .reach
            .lambda_func_id(root_fid, &child_path)
            .ok_or_else(|| {
                self.unsupported(
                    CONSTRUCT,
                    format!("lambda {child_path:?} not found in reachable set"),
                )
            })?;
        let lam_spec = &self.reach.funcs[lam_cfid.0 as usize];
        let (arity, required) = (lam_spec.type_arity, lam_spec.required_incoming_type_args);
        let tramp_fref = self.func_ref(self.symbols.trampolines[&lam_cfid]);
        let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);

        let eval_caps = self.lower_operands(captures, unwind)?;

        // The closure binds the explicit type arguments, else the enclosing frame's.
        let bound = if arity == 0 {
            Vec::new()
        } else if !type_arg_templates.is_empty() {
            if type_arg_templates.len() < required {
                return Err(self.unsupported(
                    CONSTRUCT,
                    format!(
                        "closure expects at least {required} type argument(s), got {}",
                        type_arg_templates.len()
                    ),
                ));
            }
            let n = type_arg_templates.len().min(arity);
            self.eval_ty_templates(&type_arg_templates[..n], CONSTRUCT)?
        } else if self.type_arg_vars.len() >= required {
            let n = self.type_arg_vars.len().min(arity);
            (0..n)
                .map(|i| self.use_gc_var(self.type_arg_vars[i]))
                .collect()
        } else {
            return Err(self.unsupported(
                CONSTRUCT,
                format!(
                    "closure expects at least {required} type argument(s), but enclosing frame only has {}",
                    self.type_arg_vars.len()
                ),
            ));
        };
        let eval_type_args = self.pad_type_args(&bound, arity);

        let raw_fn_ptr = self
            .load_lambda_func_ptr(lam_cfid)
            .unwrap_or_else(|| self.builder.ins().iconst(types::I64, 0));
        let encoded_layout =
            i64::from(u16::try_from(bound.len()).unwrap_or(u16::MAX)) | (1i64 << 16);
        let layout_id = self.builder.ins().iconst(types::I64, encoded_layout);
        Ok(self.call_rt(
            |r| &r.alloc_closure,
            &[
                RtArg::Mutator,
                RtArg::Raw(fn_ptr),
                RtArg::Raw(raw_fn_ptr),
                RtArg::Raw(layout_id),
                RtArg::ValSliceWithLen(&eval_type_args),
                RtArg::ValSliceWithLen(&eval_caps),
            ],
        ))
    }

    /// An array literal of `elems`, with element type `elem_ty`.
    fn lower_array_literal(
        &mut self,
        elem_ty: GcVal,
        elems: &[Operand],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let eval_elems = self.lower_operands(elems, unwind)?;
        let cap = self.builder.ins().iconst(types::I64, imm(eval_elems.len()));
        let arr = self.call_rt(
            |r| &r.alloc_array,
            &[RtArg::Mutator, RtArg::Raw(cap), RtArg::Payload(elem_ty)],
        );
        for elem in eval_elems {
            let _ = self.call_rt(
                |r| &r.array_push,
                &[RtArg::Mutator, RtArg::Val(arr), RtArg::Val(elem)],
            );
        }
        Ok(arr)
    }

    fn eval_dest_list_elem_type_val(
        &mut self,
        dest_place: Option<&Place>,
        fallback_type_arg0: bool,
        context: &'static str,
    ) -> Result<GcVal, UnsupportedMir> {
        let type_param_names = crate::reach::type_param_names(self.spec.key.resolve(self.program));
        let fallback = if fallback_type_arg0 && !self.type_arg_vars.is_empty() {
            TyTemplate::TypeArgRef(0)
        } else {
            TyTemplate::Unknown
        };
        let tmpl = dest_place
            .and_then(|p| crate::reach::dest_list_elem_template(self.body, p, type_param_names))
            .unwrap_or(fallback);
        self.eval_ty_template_val(&tmpl, context)
    }

    fn lower_aggregate(
        &mut self,
        kind: &AggregateKind,
        fields: &[Operand],
        dest_place: Option<&Place>,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        match kind {
            AggregateKind::Class {
                class,
                type_arg_templates,
                finalizable,
            } => {
                let eval_type_args =
                    self.eval_ty_templates(type_arg_templates, "AggregateKind::Class")?;
                let eval_fields = self.lower_operands(fields, unwind)?;

                let (generic_count, field_count, has_cleanup, is_panic) =
                    match &self.program.type_def(*class).1.decl {
                        LocalTypeDecl::Class(cls) => (
                            cls.generic_param_count as usize,
                            cls.fields.len(),
                            cls.cleanup.is_some(),
                            cls.is_panic,
                        ),
                        _ => (0, eval_fields.len(), false, false),
                    };

                if eval_fields.len() > field_count {
                    return Err(self.unsupported(
                        "AggregateKind::Class",
                        format!(
                            "field count mismatch: got {} field values for class with {field_count} declared fields",
                            eval_fields.len()
                        ),
                    ));
                }

                let slot_count = generic_count + field_count;
                let alloc_size = instance_alloc_size(slot_count);
                let class_ptr = self.load_meta_ptr(MetaTable::Class, *class);

                // Finalizable instances (or classes with cleanup hooks), oversized
                // instances (`alloc_size > LARGE_OBJECT_THRESHOLD`, which allocate in LOS),
                // and `RuntimeProfile::Checked` go through `baml_rt_alloc_instance`
                // and MUST initialize every slot through the card-table write
                // barrier (`store_value_atomic`). Only the inline TLAB nursery
                // bump-allocation path produces a `FreshNurseryPtr` witness
                // permitted to use unbarriered `store_fresh_nursery_slot` (`NB-06`).
                let (inst_val, fresh) = if *finalizable
                    || has_cleanup
                    || alloc_size > LARGE_OBJECT_THRESHOLD
                    || self.profile == RuntimeProfile::Checked
                {
                    let val = self.call_rt(
                        |r| &r.alloc_instance,
                        &[RtArg::Mutator, RtArg::Raw(class_ptr)],
                    );
                    (val, None)
                } else {
                    // Inline bump-allocation fast path -> `baml_anchor_alloc` slow path.
                    // Compute `rem = limit_ptr - cur_ptr` and check `rem >= alloc_size`
                    // (unsigned) to prevent pointer-addition overflow wrap-around.
                    let mem = MemFlagsData::trusted();
                    let m = self.mutator();
                    let cur_ptr = self.builder.ins().load(
                        types::I64,
                        mem,
                        m,
                        off(OS_WORKER_ALLOCATION_CURSOR_OFFSET),
                    );
                    let limit_ptr = self.builder.ins().load(
                        types::I64,
                        mem,
                        m,
                        off(OS_WORKER_ALLOCATION_LIMIT_OFFSET),
                    );
                    let alloc_sz_val = self.builder.ins().iconst(types::I64, imm(alloc_size));
                    let rem = self.builder.ins().isub(limit_ptr, cur_ptr);
                    let fits = self.builder.ins().icmp(
                        IntCC::UnsignedGreaterThanOrEqual,
                        rem,
                        alloc_sz_val,
                    );

                    let fast_bb = self.builder.create_block();
                    let slow_bb = self.builder.create_block();
                    let done_bb = self.builder.create_block();
                    self.builder.set_cold_block(slow_bb);
                    self.builder.append_block_param(done_bb, types::I64);

                    self.builder.ins().brif(fits, fast_bb, &[], slow_bb, &[]);

                    self.builder.switch_to_block(fast_bb);
                    let next_ptr = self.builder.ins().iadd(cur_ptr, alloc_sz_val);
                    self.builder.ins().store(
                        mem,
                        next_ptr,
                        m,
                        off(OS_WORKER_ALLOCATION_CURSOR_OFFSET),
                    );
                    self.builder.ins().jump(done_bb, &[cur_ptr.into()]);

                    self.builder.switch_to_block(slow_bb);
                    let slow_ptr =
                        self.call_rt(|r| &r.alloc, &[RtArg::Mutator, RtArg::Raw(alloc_sz_val)]);
                    self.builder.ins().jump(done_bb, &[slow_ptr.into()]);

                    self.builder.switch_to_block(done_bb);
                    let raw_ptr = self.builder.block_params(done_bb)[0];

                    // Initialize 32-byte `InstanceObject` prefix:
                    // +0..+2: ObjectHeader(Instance, empty)
                    // +2..+4: type_args (u16)
                    // +4..+6: fields (u16)
                    // +6..+8: 0 (pad)
                    // +8..+16: type_tag (u64)
                    // +16..+24: class (ThinPtr<ClassObject>)
                    // +24..+32: identity_id (AtomicU32 = 0) + pad
                    let type_args_u16 =
                        u16::try_from(generic_count).expect("generic_count fits u16");
                    let fields_u16 = u16::try_from(field_count).expect("field_count fits u16");
                    let word0 = u64::from(ObjectLayout::Instance as u8)
                        | (u64::from(type_args_u16) << 16)
                        | (u64::from(fields_u16) << 32);
                    #[allow(clippy::cast_possible_wrap)]
                    let word0_val = self.builder.ins().iconst(types::I64, word0 as i64);
                    self.builder.ins().store(mem, word0_val, raw_ptr, 0);
                    let (type_tag_val, h) = if let Some(scion) = &self.symbols.scion {
                        let raw_tag = self.load_scion_u64_slot(scion.type_tag_slots[class]);
                        let hdr =
                            self.emit_truncate_nominal_tag(raw_tag, TAG_TRUNC_CLASS, is_panic);
                        (raw_tag, hdr)
                    } else {
                        #[allow(clippy::cast_possible_wrap)]
                        let t = self
                            .builder
                            .ins()
                            .iconst(types::I64, nominal_type_tag(*class) as i64);
                        #[allow(clippy::cast_possible_wrap)]
                        let vh = self
                            .builder
                            .ins()
                            .iconst(types::I64, instance_value_header(*class, is_panic) as i64);
                        (t, vh)
                    };
                    self.builder.ins().store(
                        mem,
                        type_tag_val,
                        raw_ptr,
                        off(INSTANCE_TYPE_TAG_OFFSET),
                    );
                    self.builder
                        .ins()
                        .store(mem, class_ptr, raw_ptr, off(INSTANCE_CLASS_OFFSET));
                    let zero_id = self.builder.ins().iconst(types::I64, 0);
                    self.builder.ins().store(
                        mem,
                        zero_id,
                        raw_ptr,
                        off(INSTANCE_IDENTITY_ID_OFFSET),
                    );

                    (self.pack_val(h, raw_ptr), Some(FreshNurseryPtr(raw_ptr)))
                };

                // Write `[generics ++ fields]` into ALL `slot_count` instance slots
                // (explicitly zero-initializing any unwritten trailing slots to `Value::NULL`
                // so Cheney GC never reads uninitialized memory).
                let null = self.null_val();
                self.no_safepoint(|ns| {
                    // The fresh witness, or else the pointer to store through the barrier.
                    let base = fresh.ok_or_else(|| ns.unpack_val(inst_val).1);
                    let slots = (0..generic_count)
                        .map(|gi| eval_type_args.get(gi).copied().unwrap_or(null))
                        .chain(
                            (0..field_count).map(|fi| eval_fields.get(fi).copied().unwrap_or(null)),
                        );
                    for (slot_idx, slot_val) in slots.enumerate() {
                        let off = off(INSTANCE_SLOTS_OFFSET + slot_idx * VALUE_SIZE);
                        match base {
                            Ok(fresh) => ns.store_fresh_nursery_slot(fresh, off, slot_val),
                            Err(ptr) => ns.store_value_atomic(ptr, off, slot_val),
                        }
                    }
                });

                Ok(inst_val)
            }
            AggregateKind::Tuple { element_templates } => {
                let eval_elems = self.lower_operands(fields, unwind)?;
                let eval_tys = (0..fields.len())
                    .map(|i| {
                        let tmpl = element_templates.get(i).unwrap_or(&TyTemplate::Unknown);
                        self.eval_ty_template_val(tmpl, "AggregateKind::Tuple")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let len_val = self.builder.ins().iconst(types::I64, imm(eval_elems.len()));
                Ok(self.call_rt(
                    |r| &r.alloc_tuple,
                    &[
                        RtArg::Mutator,
                        RtArg::ValSlice(&eval_elems),
                        RtArg::ValSlice(&eval_tys),
                        RtArg::Raw(len_val),
                    ],
                ))
            }
            AggregateKind::Array => {
                let elem_ty_val =
                    self.eval_dest_list_elem_type_val(dest_place, false, "AggregateKind::Array")?;
                self.lower_array_literal(elem_ty_val, fields, unwind)
            }
        }
    }

    fn lower_binop(
        &mut self,
        op: BinOp,
        kind: OperandKind,
        left: &Operand,
        right: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        match kind {
            OperandKind::Int => {
                let l = self.eval_operand_i64(left, unwind)?;
                if matches!(op, BinOp::Shl | BinOp::Shr)
                    && let Operand::Constant(Constant::Int(k)) = right
                    && (0..64).contains(k)
                {
                    let res = if op == BinOp::Shl {
                        self.builder.ins().ishl_imm_s(l, *k)
                    } else {
                        self.builder.ins().sshr_imm_s(l, *k)
                    };
                    return Ok(LoweredVal::Int(res));
                }
                let r = self.eval_operand_i64(right, unwind)?;
                let res = match op {
                    BinOp::Add => self.builder.ins().iadd(l, r),
                    BinOp::Sub => self.builder.ins().isub(l, r),
                    BinOp::Mul => self.builder.ins().imul(l, r),
                    BinOp::BitAnd => self.builder.ins().band(l, r),
                    BinOp::BitOr => self.builder.ins().bor(l, r),
                    BinOp::BitXor => self.builder.ins().bxor(l, r),
                    BinOp::Shl | BinOp::Shr => {
                        // Match `baml_type::int::{shl, shr}`:
                        // - Negative shift count raises a runtime panic.
                        // - `shl(_, >= 64) == 0`.
                        // - `shr(x, >= 64) == if x < 0 { -1 } else { 0 }` (i.e. `x >> 63`).
                        let is_neg = self.builder.ins().icmp_imm_s(IntCC::SignedLessThan, r, 0);
                        self.emit_trap_if(is_neg, RtTrap::NegativeBitShift, r, unwind);
                        let in_range =
                            self.builder
                                .ins()
                                .icmp_imm_u(IntCC::UnsignedLessThan, r, 64);
                        let shl = op == BinOp::Shl;
                        self.no_safepoint(|ns| {
                            ns.emit_if(
                                in_range,
                                false,
                                types::I64,
                                |ns| {
                                    if shl {
                                        ns.ins().ishl(l, r)
                                    } else {
                                        ns.ins().sshr(l, r)
                                    }
                                },
                                |ns| {
                                    if shl {
                                        ns.ins().iconst(types::I64, 0)
                                    } else {
                                        ns.ins().sshr_imm_s(l, 63)
                                    }
                                },
                            )
                        })
                    }
                    BinOp::Div | BinOp::Mod => {
                        let is_zero = self.builder.ins().icmp_imm_s(IntCC::Equal, r, 0);
                        self.emit_trap_if(is_zero, RtTrap::DivisionByZero, l, unwind);
                        // Guard against `i64::MIN / -1` trapping on x86_64.
                        let is_min = self.builder.ins().icmp_imm_s(IntCC::Equal, l, i64::MIN);
                        let is_neg1 = self.builder.ins().icmp_imm_s(IntCC::Equal, r, -1);
                        let is_ovf = self.builder.ins().band(is_min, is_neg1);
                        let div = op == BinOp::Div;
                        self.no_safepoint(|ns| {
                            ns.emit_if(
                                is_ovf,
                                true,
                                types::I64,
                                |ns| ns.ins().iconst(types::I64, if div { i64::MIN } else { 0 }),
                                |ns| {
                                    if div {
                                        ns.ins().sdiv(l, r)
                                    } else {
                                        ns.ins().srem(l, r)
                                    }
                                },
                            )
                        })
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let cmp = self.builder.ins().icmp(int_cc(op), l, r);
                        return Ok(LoweredVal::Bool(cmp));
                    }
                };
                Ok(LoweredVal::Int(res))
            }
            OperandKind::Float => {
                let l = self.eval_operand_f64(left, unwind)?;
                let r = self.eval_operand_f64(right, unwind)?;
                match op {
                    BinOp::Add => Ok(LoweredVal::Float(self.builder.ins().fadd(l, r))),
                    BinOp::Sub => Ok(LoweredVal::Float(self.builder.ins().fsub(l, r))),
                    BinOp::Mul => Ok(LoweredVal::Float(self.builder.ins().fmul(l, r))),
                    BinOp::Div => Ok(LoweredVal::Float(self.builder.ins().fdiv(l, r))),
                    BinOp::Mod => {
                        let rem = self.call_rt(|r| &r.fmod, &[RtArg::Raw(l), RtArg::Raw(r)]);
                        Ok(LoweredVal::Float(rem))
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        // BAML float comparison is reflexive (`NaN == NaN`) and
                        // total with `NaN` ordered above every number
                        // (`-inf < ... < +inf < NaN`), while `-0.0 == 0.0`.
                        let b = &mut *self.builder;
                        let l_nan = b.ins().fcmp(FloatCC::Unordered, l, l);
                        let r_nan = b.ins().fcmp(FloatCC::Unordered, r, r);
                        let cmp = match op {
                            BinOp::Eq => {
                                let eq = b.ins().fcmp(FloatCC::Equal, l, r);
                                let both_nan = b.ins().band(l_nan, r_nan);
                                b.ins().bor(eq, both_nan)
                            }
                            BinOp::Ne => {
                                let ne = b.ins().fcmp(FloatCC::NotEqual, l, r);
                                let both_nan = b.ins().band(l_nan, r_nan);
                                let one = b.ins().iconst(types::I8, 1);
                                let not_both_nan = b.ins().bxor(both_nan, one);
                                b.ins().band(ne, not_both_nan)
                            }
                            BinOp::Lt => {
                                let lt = b.ins().fcmp(FloatCC::LessThan, l, r);
                                let one = b.ins().iconst(types::I8, 1);
                                let not_l_nan = b.ins().bxor(l_nan, one);
                                let non_nan_lt_nan = b.ins().band(not_l_nan, r_nan);
                                b.ins().bor(lt, non_nan_lt_nan)
                            }
                            BinOp::Le => {
                                let le = b.ins().fcmp(FloatCC::LessThanOrEqual, l, r);
                                b.ins().bor(le, r_nan)
                            }
                            BinOp::Gt => {
                                let gt = b.ins().fcmp(FloatCC::GreaterThan, l, r);
                                let one = b.ins().iconst(types::I8, 1);
                                let not_r_nan = b.ins().bxor(r_nan, one);
                                let nan_gt_non_nan = b.ins().band(l_nan, not_r_nan);
                                b.ins().bor(gt, nan_gt_non_nan)
                            }
                            _ => {
                                let ge = b.ins().fcmp(FloatCC::GreaterThanOrEqual, l, r);
                                b.ins().bor(ge, l_nan)
                            }
                        };
                        Ok(LoweredVal::Bool(cmp))
                    }
                    _ => Err(self.unsupported("BinaryOp(Float)", format!("{op:?}"))),
                }
            }
            OperandKind::Bool => {
                let lb = self.eval_operand_bool_i8(left, unwind)?;
                let rb = self.eval_operand_bool_i8(right, unwind)?;
                let cmp = match op {
                    BinOp::Eq | BinOp::Ne => self.builder.ins().icmp(int_cc(op), lb, rb),
                    _ => return Err(self.unsupported("BinaryOp(Bool)", format!("{op:?}"))),
                };
                Ok(LoweredVal::Bool(cmp))
            }
            OperandKind::String => {
                let lv = self.lower_operand(left, unwind)?;
                let rv = self.lower_operand(right, unwind)?;
                let args = [RtArg::Val(lv), RtArg::Val(rv)];
                let cmp = match op {
                    BinOp::Add => {
                        return Ok(LoweredVal::Boxed(self.call_rt(
                            |r| &r.string_concat,
                            &[RtArg::Mutator, RtArg::Val(lv), RtArg::Val(rv)],
                        )));
                    }
                    BinOp::Eq => self.call_rt(|r| &r.string_eq, &args),
                    BinOp::Ne => {
                        let eq = self.call_rt(|r| &r.string_eq, &args);
                        self.builder.ins().icmp_imm_s(IntCC::Equal, eq, 0)
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let ord = self.call_rt(|r| &r.string_cmp, &args);
                        self.builder.ins().icmp_imm_s(int_cc(op), ord, 0)
                    }
                    _ => return Err(self.unsupported("BinaryOp(String)", format!("{op:?}"))),
                };
                Ok(LoweredVal::Bool(cmp))
            }
            OperandKind::Bigint => {
                let lv = self.lower_operand(left, unwind)?;
                let rv = self.lower_operand(right, unwind)?;
                let op_tag = match op {
                    BinOp::Add => BigintOp::Add,
                    BinOp::Sub => BigintOp::Sub,
                    BinOp::Mul => BigintOp::Mul,
                    BinOp::Div => BigintOp::Div,
                    BinOp::Mod => BigintOp::Mod,
                    BinOp::BitAnd => BigintOp::BitAnd,
                    BinOp::BitOr => BigintOp::BitOr,
                    BinOp::BitXor => BigintOp::BitXor,
                    BinOp::Shl => BigintOp::Shl,
                    BinOp::Shr => BigintOp::Shr,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let ord =
                            self.call_rt(|r| &r.bigint_cmp, &[RtArg::Val(lv), RtArg::Val(rv)]);
                        let cmp = self.builder.ins().icmp_imm_s(int_cc(op), ord, 0);
                        return Ok(LoweredVal::Bool(cmp));
                    }
                };
                let op_i32 = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(op_tag as u8));
                let res = self.call_rt(
                    |r| &r.bigint_binop,
                    &[
                        RtArg::Mutator,
                        RtArg::Raw(op_i32),
                        RtArg::Val(lv),
                        RtArg::Val(rv),
                    ],
                );
                // Only division and shifts can raise.
                if matches!(
                    op_tag,
                    BigintOp::Div | BigintOp::Mod | BigintOp::Shl | BigintOp::Shr
                ) {
                    self.emit_exception_check(unwind);
                }
                Ok(LoweredVal::Boxed(res))
            }
        }
    }

    /// Traps with `trap(arg0, 0)` in a cold block when `cond` holds.
    fn emit_trap_if(
        &mut self,
        cond: ir::Value,
        trap: RtTrap,
        arg0: ir::Value,
        unwind: Option<ValidUnwindTarget>,
    ) {
        let trap_bb = self.builder.create_block();
        let cont_bb = self.builder.create_block();
        self.builder.set_cold_block(trap_bb);
        self.builder.ins().brif(cond, trap_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(trap_bb);
        let zero = self.builder.ins().iconst(types::I64, 0);
        let code = self.builder.ins().iconst(types::I8, i64::from(trap as u8));
        self.call_rt(
            |r| &r.trap,
            &[
                RtArg::Mutator,
                RtArg::Raw(code),
                RtArg::Raw(arg0),
                RtArg::Raw(zero),
            ],
        );
        self.emit_unwind_transfer(unwind);

        self.builder.switch_to_block(cont_bb);
    }

    /// The truthiness of a boxed `Value` of unknown type as an `I8`.
    fn lower_is_truthy_i8(&mut self, val: GcVal) -> ir::Value {
        // General path: inline immediate scalar checks (`null`, `omitted`, `bool`, `int`,
        // `float`) and delegate object layouts (strings, arrays, maps, bytes, bigints,
        // cells, instances, etc.) to leaf non-allocating `baml_rt_is_truthy`.
        let (obj_bb, merge_bb) = self.no_safepoint(|ns| {
            let (h, p) = ns.unpack_val(val);
            let tid = ns.type_id(h);

            let falsy_bb = ns.create_block();
            let chk_scalar_bb = ns.create_block();
            let scalar_bb = ns.create_block();
            let chk_float_bb = ns.create_block();
            let float_bb = ns.create_block();
            let obj_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.append_block_param(merge_bb, types::I8);

            let is_null = ns.tid_is(tid, TruncatedTypeTag::NULL);
            let is_omitted = ns.tid_is(tid, TruncatedTypeTag::OMITTED);
            let is_falsy_imm = ns.ins().bor(is_null, is_omitted);
            ns.ins()
                .brif(is_falsy_imm, falsy_bb, &[], chk_scalar_bb, &[]);

            ns.switch_to_block(falsy_bb);
            let false_b = ns.ins().iconst(types::I8, 0);
            ns.ins().jump(merge_bb, &[false_b.into()]);

            ns.switch_to_block(chk_scalar_bb);
            let is_bool = ns.tid_is(tid, TruncatedTypeTag::BOOL);
            let is_int = ns.tid_is(tid, TruncatedTypeTag::INT);
            let is_scalar = ns.ins().bor(is_bool, is_int);
            ns.ins().brif(is_scalar, scalar_bb, &[], chk_float_bb, &[]);

            ns.switch_to_block(scalar_bb);
            let pay_nz = ns.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
            ns.ins().jump(merge_bb, &[pay_nz.into()]);

            ns.switch_to_block(chk_float_bb);
            let is_float = ns.tid_is(tid, TruncatedTypeTag::FLOAT);
            ns.ins().brif(is_float, float_bb, &[], obj_bb, &[]);

            ns.switch_to_block(float_bb);
            let f = ns.ins().bitcast(types::F64, MemFlagsData::new(), p);
            let fzero = ns.ins().f64const(0.0);
            let f_nz = ns.ins().fcmp(FloatCC::NotEqual, f, fzero);
            ns.ins().jump(merge_bb, &[f_nz.into()]);

            (obj_bb, merge_bb)
        });

        self.builder.switch_to_block(obj_bb);
        let obj_t = self.call_rt(|r| &r.is_truthy, &[RtArg::Val(val)]);
        self.builder.ins().jump(merge_bb, &[obj_t.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        operand: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        match op {
            UnaryOp::Not | UnaryOp::Truthy => {
                let t = self.eval_operand_bool_i8(operand, unwind)?;
                if op == UnaryOp::Truthy {
                    return Ok(LoweredVal::Bool(t));
                }
                Ok(LoweredVal::Bool(self.builder.ins().bxor_imm_u(t, 1)))
            }
            UnaryOp::Neg(OperandKind::Int)
            | UnaryOp::IntClz
            | UnaryOp::IntCtz
            | UnaryOp::IntPopcnt => {
                let p = self.eval_operand_i64(operand, unwind)?;
                let ins = self.builder.ins();
                Ok(LoweredVal::Int(match op {
                    UnaryOp::IntClz => ins.clz(p),
                    UnaryOp::IntCtz => ins.ctz(p),
                    UnaryOp::IntPopcnt => ins.popcnt(p),
                    _ => ins.ineg(p),
                }))
            }
            UnaryOp::Neg(OperandKind::Float)
            | UnaryOp::FloatAbs
            | UnaryOp::FloatSqrt
            | UnaryOp::FloatFloor
            | UnaryOp::FloatCeil
            | UnaryOp::FloatTrunc => {
                let f = self.eval_operand_f64(operand, unwind)?;
                let ins = self.builder.ins();
                Ok(LoweredVal::Float(match op {
                    UnaryOp::FloatAbs => ins.fabs(f),
                    UnaryOp::FloatSqrt => ins.sqrt(f),
                    UnaryOp::FloatFloor => ins.floor(f),
                    UnaryOp::FloatCeil => ins.ceil(f),
                    UnaryOp::FloatTrunc => ins.trunc(f),
                    _ => ins.fneg(f),
                }))
            }
            UnaryOp::FloatTruncToInt => {
                let f = self.eval_operand_f64(operand, unwind)?;
                Ok(LoweredVal::Int(
                    self.builder.ins().fcvt_to_sint_sat(types::I64, f),
                ))
            }
            UnaryOp::Neg(OperandKind::Bigint) => {
                let v = self.lower_operand(operand, unwind)?;
                Ok(LoweredVal::Boxed(self.call_rt(
                    |r| &r.bigint_neg,
                    &[RtArg::Mutator, RtArg::Val(v)],
                )))
            }
            UnaryOp::Neg(other) => Err(self.unsupported("UnaryOp::Neg", format!("{other}"))),
        }
    }

    /// Computes the `baml_type::typetag::*` `i64` tag of any runtime `Value`.
    fn emit_type_tag_i64(&mut self, val: GcVal) -> ir::Value {
        const _: () = assert!(INSTANCE_TYPE_TAG_OFFSET == RUST_INSTANCE_TYPE_TAG_OFFSET);

        self.no_safepoint(|ns| {
            let (hdr, ptr) = ns.unpack_val(val);
            let tid = ns.type_id(hdr);

            let is_obj = ns.ins().icmp_imm_s(
                IntCC::UnsignedGreaterThan,
                tid,
                i64::from(TruncatedTypeTag::OMITTED.raw()),
            );

            let obj_bb = ns.create_block();
            let imm_bb = ns.create_block();
            let inst_bb = ns.create_block();
            let other_obj_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.append_block_param(merge_bb, types::I64);

            ns.ins().brif(is_obj, obj_bb, &[], imm_bb, &[]);

            // Immediate scalar (`<= TAG_OMITTED`): map `TruncatedTypeTag` -> `typetag::*`.
            ns.switch_to_block(imm_bb);
            let imm_res = ns.select_typetag(
                tid,
                [
                    (TruncatedTypeTag::NULL, typetag::NULL),
                    (TruncatedTypeTag::BOOL, typetag::BOOL),
                    (TruncatedTypeTag::INT, typetag::INT),
                    (TruncatedTypeTag::FLOAT, typetag::FLOAT),
                ]
                .map(|(rt_tag, mir_tag)| (i64::from(rt_tag.raw()), mir_tag)),
            );
            ns.ins().jump(merge_bb, &[imm_res.into()]);

            // Heap object: inspect `ObjectHeader::layout` at `[ptr + 0]`.
            ns.switch_to_block(obj_bb);
            let mem = MemFlagsData::trusted();
            let layout = ns
                .ins()
                .load(types::I8, mem, ptr, off(OBJECT_HEADER_LAYOUT_OFFSET));
            let is_inst = ns.ins().icmp_imm_s(
                IntCC::Equal,
                layout,
                i64::from(ObjectLayout::Instance as u8),
            );
            let is_rust_inst = ns.ins().icmp_imm_s(
                IntCC::Equal,
                layout,
                i64::from(ObjectLayout::RustInstance as u8),
            );
            let is_inst_like = ns.ins().bor(is_inst, is_rust_inst);
            ns.ins().brif(is_inst_like, inst_bb, &[], other_obj_bb, &[]);

            // Instance / RustInstance: read `type_tag` directly at offset +8 (zero class deref).
            ns.switch_to_block(inst_bb);
            let raw_tag = ns
                .ins()
                .load(types::I64, mem, ptr, off(INSTANCE_TYPE_TAG_OFFSET));
            let is_anon = ns.ins().icmp_imm_s(IntCC::Equal, raw_tag, 0);
            let unknown_tag = ns.ins().iconst(types::I64, typetag::UNKNOWN);
            let cls_tag = ns.ins().select(is_anon, unknown_tag, raw_tag);
            ns.ins().jump(merge_bb, &[cls_tag.into()]);

            // Other heap objects: map `ObjectLayout` -> `baml_type::typetag::*`.
            ns.switch_to_block(other_obj_bb);
            let res = ns.select_typetag(
                layout,
                [
                    (ObjectLayout::String, typetag::STRING),
                    (ObjectLayout::SmallString, typetag::STRING),
                    (ObjectLayout::StringSlice, typetag::STRING),
                    (ObjectLayout::EnumVariant, typetag::ENUM),
                    (ObjectLayout::Array, typetag::LIST),
                    (ObjectLayout::Map, typetag::MAP),
                    (ObjectLayout::Closure, typetag::FUNCTION),
                    (ObjectLayout::BoundMethod, typetag::FUNCTION),
                    (ObjectLayout::RawFunction, typetag::FUNCTION),
                    (ObjectLayout::RealizedFunction, typetag::FUNCTION),
                    (ObjectLayout::HostClosure, typetag::FUNCTION),
                    (ObjectLayout::Future, typetag::FUTURE),
                    (ObjectLayout::Type, typetag::TYPE),
                    (ObjectLayout::Bytes, typetag::UINT8ARRAY),
                    (ObjectLayout::BigInt, typetag::BIGINT),
                    (ObjectLayout::Tuple, typetag::TUPLE),
                ]
                .map(|(obj_layout, mir_tag)| (i64::from(obj_layout as u8), mir_tag)),
            );
            ns.ins().jump(merge_bb, &[res.into()]);

            ns.switch_to_block(merge_bb);
            ns.block_params(merge_bb)[0]
        })
    }

    fn emit_is_panic_bool(&mut self, val: GcVal) -> ir::Value {
        self.no_safepoint(|ns| {
            let (hdr, _) = ns.unpack_val(val);
            #[allow(clippy::cast_possible_wrap)]
            let masked = ns.ins().band_imm_u(hdr, PANIC_BIT as i64);
            ns.ins().icmp_imm_s(IntCC::NotEqual, masked, 0)
        })
    }

    /// Materializes a [`TyTemplate`] into a runtime `Value` (`tag::TYPE`).
    ///
    /// Resolves direct `TyTemplate::TypeArgRef(slot)` from the current frame's
    /// `type_arg_vars[slot]` and static ground templates from `__baml_types_table`.
    fn eval_ty_template_val(
        &mut self,
        tmpl: &TyTemplate,
        construct: &str,
    ) -> Result<GcVal, UnsupportedMir> {
        if let TyTemplate::TypeArgRef(slot) = tmpl {
            let idx = *slot as usize;
            let Some(&var) = self.type_arg_vars.get(idx) else {
                return Err(self.unsupported(
                    construct,
                    format!(
                        "TypeArgRef({idx}) out of bounds for frame type_arity {}",
                        self.type_arg_vars.len()
                    ),
                ));
            };
            return Ok(self.use_gc_var(var));
        }
        let frame_tas: Vec<GcVal> = if tmpl.is_fully_concrete() {
            Vec::new()
        } else {
            (0..self.type_arg_vars.len())
                .map(|i| self.use_gc_var(self.type_arg_vars[i]))
                .collect()
        };
        Ok(self.eval_compound_ty_template(tmpl, &frame_tas))
    }

    /// The type that `tmpl`, from the signature of a callee, stands for in a
    /// call with `type_args`.
    fn eval_callee_ty_template(&mut self, tmpl: &TyTemplate, type_args: &[GcVal]) -> GcVal {
        if let TyTemplate::TypeArgRef(slot) = tmpl {
            return type_args[*slot as usize];
        }
        self.eval_compound_ty_template(tmpl, type_args)
    }

    fn eval_compound_ty_template(&mut self, tmpl: &TyTemplate, frame_tas: &[GcVal]) -> GcVal {
        let key = template_to_type_key(tmpl);
        if !tmpl.is_fully_concrete() {
            let ty_idx = self.reach.static_types.index(&key);
            let idx_v = if let Some(scion) = &self.symbols.scion {
                self.load_scion_u32_slot(scion.type_index_slots[ty_idx])
            } else {
                self.builder
                    .ins()
                    .iconst(types::I64, i64::try_from(ty_idx).expect("ty_idx fits i64"))
            };
            return self.call_rt(
                |r| &r.eval_type_template,
                &[
                    RtArg::Mutator,
                    RtArg::Raw(idx_v),
                    RtArg::ValSliceWithLen(frame_tas),
                ],
            );
        }
        let ptr = self.load_type_ptr(&key);
        self.ptr_val(TAG_OBJ_TYPE.raw(), ptr)
    }

    fn emit_type_test_bool(
        &mut self,
        val: GcVal,
        test: &TypeTest,
    ) -> Result<ir::Value, UnsupportedMir> {
        // Inline immediate primitive & trivial type tests (1-2 instructions, zero
        // `baml_rt_is_type` call and zero `___baml_types_table` load); all nominal,
        // union, container, and interface tests remain single-source-of-truth in Rust.
        if let TypeTest::Template(tmpl) = test {
            let tag = match tmpl {
                TyTemplate::Unknown | TyTemplate::Never => {
                    let always = matches!(tmpl, TyTemplate::Unknown);
                    return Ok(self.builder.ins().iconst(types::I8, i64::from(always)));
                }
                TyTemplate::Null => Some(TruncatedTypeTag::NULL),
                TyTemplate::Bool => Some(TruncatedTypeTag::BOOL),
                TyTemplate::Int => Some(TruncatedTypeTag::INT),
                TyTemplate::Float => Some(TruncatedTypeTag::FLOAT),
                _ => None,
            };
            if let Some(tag) = tag {
                return Ok(self.no_safepoint(|ns| {
                    let (vh, _) = ns.unpack_val(val);
                    ns.has_tag(vh, tag)
                }));
            }
        }
        // A value is of the literal type `"s"` exactly when it is a string
        // equal to `s` (literal types are equal by value; the runtime's test
        // realizes the value's string as a literal type and compares the two).
        // `baml_rt_string_eq` answers that without allocating, and false for
        // a value that is not a string.
        if let TypeTest::Template(TyTemplate::Literal(Literal::String(s), _)) = test {
            let lit = self.load_string_val(s);
            return Ok(self.call_rt(|r| &r.string_eq, &[RtArg::Val(val), RtArg::Val(lit)]));
        }
        let ty_arg = match test {
            TypeTest::Class { class, args } => {
                if self.symbols.scion.is_some() {
                    let tmpl = TyTemplate::Class(*class, args.clone().into_boxed_slice());
                    let ty_val = self.eval_ty_template_val(&tmpl, "TypeTest::Class")?;
                    return Ok(self.call_rt(
                        |r| &r.is_type,
                        &[RtArg::Mutator, RtArg::Val(val), RtArg::Payload(ty_val)],
                    ));
                }
                let head = self.emit_nominal_tag_bool(
                    val,
                    truncate_class_tag(TypeTag::from_raw(nominal_type_tag(*class))),
                );
                if args.is_empty() {
                    return Ok(head);
                }
                // Only an instance of the class goes on to have its type
                // arguments evaluated and compared by the runtime, which
                // checks the class first too.
                let args_bb = self.builder.create_block();
                let merge_bb = self.builder.create_block();
                self.builder.append_block_param(merge_bb, types::I8);
                let no = self.builder.ins().iconst(types::I8, 0);
                self.builder
                    .ins()
                    .brif(head, args_bb, &[], merge_bb, &[no.into()]);
                self.builder.switch_to_block(args_bb);
                if let (Some(is_rust_cls), Some(fast_ids)) = (
                    class_type_args_layout(self.program, *class, args.len()),
                    fast_template_canonical_ids(args),
                ) {
                    // Inline O(1) `TypeObject::canonical_id` comparison for every
                    // concrete non-generic nominal/primitive generic argument —
                    // zero `baml_rt_is_type` call on the hot path. Guard slot
                    // count and non-null type-arg slot pointers before loading
                    // `TypeObject::canonical_id`, and defer canonical ID 0 (no
                    // fast ID, e.g. equivalent union like `int | 1`) to the
                    // runtime `baml_rt_is_type` fallback.
                    let arity = fast_ids.len();
                    let fallback_bb = self.builder.create_block();
                    let count_ok = self.no_safepoint(|ns| {
                        let (_, inst_ptr) = ns.unpack_val(val);
                        ns.emit_instance_type_arg_count_ge(inst_ptr, is_rust_cls, arity)
                    });
                    let mut next_bb = self.builder.create_block();
                    self.builder
                        .ins()
                        .brif(count_ok, next_bb, &[], merge_bb, &[no.into()]);
                    for (slot_idx, &expected_id) in fast_ids.iter().enumerate() {
                        self.builder.switch_to_block(next_bb);
                        let (ta_ptr, slot_ok) = self.no_safepoint(|ns| {
                            let (_, inst_ptr) = ns.unpack_val(val);
                            ns.load_checked_instance_type_arg_ptr(inst_ptr, is_rust_cls, slot_idx)
                        });
                        let load_bb = self.builder.create_block();
                        self.builder
                            .ins()
                            .brif(slot_ok, load_bb, &[], merge_bb, &[no.into()]);
                        self.builder.switch_to_block(load_bb);
                        let (actual_id, is_zero) = self.no_safepoint(|ns| {
                            let actual_id = ns.ins().load(
                                types::I64,
                                MemFlagsData::trusted(),
                                ta_ptr,
                                off(TYPE_OBJECT_CANONICAL_ID_OFFSET),
                            );
                            let is_zero = ns.ins().icmp_imm_s(IntCC::Equal, actual_id, 0);
                            (actual_id, is_zero)
                        });
                        let cmp_bb = self.builder.create_block();
                        self.builder
                            .ins()
                            .brif(is_zero, fallback_bb, &[], cmp_bb, &[]);
                        self.builder.switch_to_block(cmp_bb);
                        let eq_i =
                            self.builder
                                .ins()
                                .icmp_imm_s(IntCC::Equal, actual_id, expected_id);
                        if slot_idx + 1 == arity {
                            self.builder.ins().jump(merge_bb, &[eq_i.into()]);
                        } else {
                            next_bb = self.builder.create_block();
                            self.builder
                                .ins()
                                .brif(eq_i, next_bb, &[], merge_bb, &[no.into()]);
                        }
                    }
                    self.builder.switch_to_block(fallback_bb);
                    let tmpl = TyTemplate::Class(*class, args.clone().into_boxed_slice());
                    let ty_val = self.eval_ty_template_val(&tmpl, "TypeTest::Class")?;
                    let matched = self.call_rt(
                        |r| &r.is_type,
                        &[RtArg::Mutator, RtArg::Val(val), RtArg::Payload(ty_val)],
                    );
                    self.builder.ins().jump(merge_bb, &[matched.into()]);
                } else {
                    let tmpl = TyTemplate::Class(*class, args.clone().into_boxed_slice());
                    let ty_val = self.eval_ty_template_val(&tmpl, "TypeTest::Class")?;
                    let matched = self.call_rt(
                        |r| &r.is_type,
                        &[RtArg::Mutator, RtArg::Val(val), RtArg::Payload(ty_val)],
                    );
                    self.builder.ins().jump(merge_bb, &[matched.into()]);
                }
                self.builder.switch_to_block(merge_bb);
                return Ok(self.builder.block_params(merge_bb)[0]);
            }
            TypeTest::Enum(id) => {
                if self.symbols.scion.is_some() {
                    let tmpl = TyTemplate::Enum(*id);
                    let ty_val = self.eval_ty_template_val(&tmpl, "TypeTest::Enum")?;
                    return Ok(self.call_rt(
                        |r| &r.is_type,
                        &[RtArg::Mutator, RtArg::Val(val), RtArg::Payload(ty_val)],
                    ));
                }
                return Ok(self.emit_nominal_tag_bool(
                    val,
                    truncate_enum_tag(TypeTag::from_raw(nominal_type_tag(*id))),
                ));
            }
            TypeTest::Template(tmpl) => {
                let ty_val = self.eval_ty_template_val(tmpl, "TypeTest::Template")?;
                RtArg::Payload(ty_val)
            }
        };
        Ok(self.call_rt(|r| &r.is_type, &[RtArg::Mutator, RtArg::Val(val), ty_arg]))
    }

    /// Whether `val`'s header carries the nominal tag of the class or enum
    /// `id`: one compare, no load. The runtime's `matches_class_head` accepts
    /// an instance whose class is `id`'s or whose type tag is `id`'s tag, and
    /// `matches_enum_head` the same for a variant and its enum. This is the
    /// same answer:
    /// - Every class, enum and variant is made with `nominal_type_tag(id)`
    ///   (`rodata`), which is not 0, fits in 32 bits and belongs to `id`
    ///   alone; the runtime allocators copy the class's tag into the
    ///   instance, inline allocation writes it.
    /// - A value's header tag of an instance or variant is set from that tag
    ///   (`instance_value_header`, `instance_to_value`,
    ///   `rust_instance_to_value`, `enum_variant_to_value`, the inline
    ///   enum-variant constant); a collection rewrites only the payload.
    /// - Every other value's tag is below `typetag::CLASS_BASE`.
    fn emit_nominal_tag_bool(&mut self, val: GcVal, tag: TruncatedTypeTag) -> ir::Value {
        self.no_safepoint(|ns| {
            let (hdr, _) = ns.unpack_val(val);
            ns.has_tag(hdr, tag)
        })
    }

    /// The length of an array, map, tuple or bytes object (inline loads) or of a
    /// string (`baml_rt_string_len`).
    fn emit_len_i64(&mut self, val: GcVal) -> ir::Value {
        const LEN_FIELDS: [(ObjectLayout, usize, ir::Type); 4] = [
            (ObjectLayout::Array, ARRAY_LEN_OFFSET, types::I64),
            (ObjectLayout::Map, MAP_LEN_OFFSET, types::I32),
            (ObjectLayout::Tuple, TUPLE_LEN_OFFSET, types::I32),
            (ObjectLayout::Bytes, BYTES_LEN_OFFSET, types::I64),
        ];
        let (str_bb, merge_bb) = self.no_safepoint(|ns| {
            let (_hdr, ptr) = ns.unpack_val(val);
            let mem = MemFlagsData::trusted();
            let layout = ns
                .ins()
                .load(types::I8, mem, ptr, off(OBJECT_HEADER_LAYOUT_OFFSET));

            // `[load_0, check_1, load_1, check_2, ...]`: each check tests the
            // next layout and falls through to the string case.
            let bbs: Vec<ir::Block> = (1..2 * LEN_FIELDS.len())
                .map(|_| ns.create_block())
                .collect();
            let str_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.append_block_param(merge_bb, types::I64);

            for (i, &(kind, len_off, ty)) in LEN_FIELDS.iter().enumerate() {
                if i > 0 {
                    ns.switch_to_block(bbs[2 * i - 1]);
                }
                let is_kind = ns
                    .ins()
                    .icmp_imm_s(IntCC::Equal, layout, i64::from(kind as u8));
                let next_bb = bbs.get(2 * i + 1).copied().unwrap_or(str_bb);
                ns.ins().brif(is_kind, bbs[2 * i], &[], next_bb, &[]);

                ns.switch_to_block(bbs[2 * i]);
                let mut len = ns.ins().load(ty, mem, ptr, off(len_off));
                if ty != types::I64 {
                    len = ns.ins().uextend(types::I64, len);
                }
                ns.ins().jump(merge_bb, &[len.into()]);
            }
            (str_bb, merge_bb)
        });

        self.builder.switch_to_block(str_bb);
        let slen = self.call_rt(|r| &r.string_len, &[RtArg::Val(val)]);
        self.builder.ins().jump(merge_bb, &[slen.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    /// Detects chains of parameterized `TypeTest::Class` checks testing the same
    /// `(scrutinee, class_id)` across distinct concrete type arguments at a
    /// single generic slot (e.g. `Id<T1> | Id<T2> | ...`), collapsing each chain
    /// into one outer class-tag check + one `TypeObject::canonical_id` load +
    /// one `br_table` / binary search.
    fn detect_type_arg_switch_chains(
        &self,
        local_mention_counts: &mut Option<Vec<usize>>,
    ) -> (FxHashMap<usize, TypeArgSwitchChain>, Vec<bool>) {
        let mut chains: FxHashMap<usize, TypeArgSwitchChain> = FxHashMap::default();
        let n_blocks = self.body.blocks.len();
        if self.symbols.scion.is_some() || n_blocks < 4 {
            return (chains, Vec::new());
        }

        // Fast pre-check: only build predecessor/mention tables if the body
        // contains at least one parameterized `TypeTest::Class` test.
        let has_candidate = self.body.blocks.iter().any(|bb| match &bb.terminator {
            Some(Terminator::NarrowBind {
                test: TypeTest::Class { args, .. },
                ..
            }) => !args.is_empty(),
            Some(Terminator::Branch { .. }) => bb
                .statements
                .iter()
                .rev()
                .find(|st| !matches!(st.kind, StatementKind::Nop))
                .is_some_and(|st| {
                    matches!(
                        &st.kind,
                        StatementKind::Assign {
                            value: Rvalue::IsType {
                                test: TypeTest::Class { args, .. },
                                ..
                            },
                            ..
                        } if !args.is_empty()
                    )
                }),
            _ => false,
        });
        if !has_candidate {
            return (chains, Vec::new());
        }

        let counts = local_mention_counts
            .get_or_insert_with(|| patterns::count_all_local_non_drop_mentions(self.body));

        let mut pred_count = vec![0usize; n_blocks];
        let mut skipped = vec![false; n_blocks];
        for bb in &self.body.blocks {
            if let Some(term) = &bb.terminator {
                for succ in term.successors() {
                    if succ.0 < n_blocks {
                        pred_count[succ.0] += 1;
                    }
                }
            }
            if let Some(uw) = bb.unwind
                && uw.0 < n_blocks
            {
                pred_count[uw.0] += 1;
            }
        }

        let entry_id = self.body.entry.0;
        for head_idx in 0..n_blocks {
            if skipped[head_idx] {
                continue;
            }
            let Some(step0) =
                extract_type_arg_step(self.program, self.body, head_idx, counts, false)
            else {
                continue;
            };
            // Preserve planned backedge safepoint polls: do not absorb the head's
            // failure edge if it carries a backedge poll.
            if self
                .safepoints
                .backedge_poll_edges
                .contains(&(head_idx, step0.else_block.0))
            {
                continue;
            }
            let head_bb = &self.body.blocks[head_idx];
            let arity = step0.canon_ids.len();
            let mut vary_slot = if arity == 1 { Some(0) } else { None };
            let mut raw_arms = vec![(
                step0.canon_ids.clone(),
                step0.arg_templates.clone(),
                step0.then_block,
                step0.narrow_dest,
            )];
            let mut subsumed: Vec<usize> = Vec::new();
            let mut in_chain: FxHashSet<usize> = FxHashSet::default();
            in_chain.insert(head_idx);

            let mut cur_next = step0.else_block;
            while cur_next.0 < n_blocks
                && cur_next.0 != entry_id
                && pred_count[cur_next.0] == 1
                && !skipped[cur_next.0]
                && !chains.contains_key(&cur_next.0)
                && !in_chain.contains(&cur_next.0)
            {
                let next_bb = &self.body.blocks[cur_next.0];
                if next_bb.shielded != head_bb.shielded || next_bb.handling != head_bb.handling {
                    break;
                }
                let Some(step) =
                    extract_type_arg_step(self.program, self.body, cur_next.0, counts, true)
                else {
                    break;
                };
                if step.scrut_local != step0.scrut_local
                    || step.class_id != step0.class_id
                    || step.canon_ids.len() != arity
                    || step.then_block.0 == cur_next.0
                    || self
                        .safepoints
                        .backedge_poll_edges
                        .contains(&(cur_next.0, step.then_block.0))
                    || self
                        .safepoints
                        .backedge_poll_edges
                        .contains(&(cur_next.0, step.else_block.0))
                {
                    break;
                }
                let mut diff_slot = vary_slot;
                let mut ok_slot = true;
                for slot_idx in 0..arity {
                    if step.canon_ids[slot_idx] != step0.canon_ids[slot_idx] {
                        match diff_slot {
                            None => diff_slot = Some(slot_idx),
                            Some(prev) if prev == slot_idx => {}
                            Some(_) => {
                                ok_slot = false;
                                break;
                            }
                        }
                    }
                }
                if !ok_slot {
                    break;
                }
                vary_slot = diff_slot;
                in_chain.insert(cur_next.0);
                subsumed.push(cur_next.0);
                raw_arms.push((
                    step.canon_ids,
                    step.arg_templates,
                    step.then_block,
                    step.narrow_dest,
                ));
                cur_next = step.else_block;
            }

            if raw_arms.len() >= 3 {
                let resolved_vary = vary_slot.unwrap_or(0);
                let fixed_slots: Vec<(usize, i64)> = (0..arity)
                    .filter(|&slot| slot != resolved_vary)
                    .map(|slot| (slot, step0.canon_ids[slot]))
                    .collect();
                let mut seen_keys: FxHashSet<i64> = FxHashSet::default();
                let mut arms: Vec<TypeArgSwitchArm> = Vec::with_capacity(raw_arms.len());
                for (cids, arg_templates, then_block, narrow_dest) in raw_arms {
                    let canon_id = cids[resolved_vary];
                    if seen_keys.insert(canon_id) {
                        arms.push(TypeArgSwitchArm {
                            canon_id,
                            arg_templates,
                            then_block,
                            narrow_dest,
                        });
                    }
                }
                for sid in subsumed {
                    skipped[sid] = true;
                }
                chains.insert(
                    head_idx,
                    TypeArgSwitchChain {
                        scrut_local: step0.scrut_local,
                        class_id: step0.class_id,
                        is_rust_class: step0.is_rust_class,
                        arity,
                        vary_slot: resolved_vary,
                        fixed_slots,
                        head_skip_stmt: step0.skip_stmt,
                        arms,
                        otherwise_block: cur_next,
                    },
                );
            }
        }

        (chains, skipped)
    }

    fn lower_type_arg_switch_chain(
        &mut self,
        cur_bb: usize,
        chain: &TypeArgSwitchChain,
    ) -> Result<(), UnsupportedMir> {
        let src_val = self.read_local_boxed(chain.scrut_local);
        let head_ok = self.emit_nominal_tag_bool(
            src_val,
            truncate_class_tag(TypeTag::from_raw(nominal_type_tag(chain.class_id))),
        );
        let check_count_bb = self.builder.create_block();
        self.brif_edges(
            cur_bb,
            head_ok,
            Edge::Block(check_count_bb),
            Edge::Mir(chain.otherwise_block),
        );

        let fallback_bb = self.builder.create_block();

        self.builder.switch_to_block(check_count_bb);
        let count_ok = self.no_safepoint(|ns| {
            let (_, inst_ptr) = ns.unpack_val(src_val);
            ns.emit_instance_type_arg_count_ge(inst_ptr, chain.is_rust_class, chain.arity)
        });
        let check_ta_bb = self.builder.create_block();
        self.brif_edges(
            cur_bb,
            count_ok,
            Edge::Block(check_ta_bb),
            Edge::Mir(chain.otherwise_block),
        );

        self.builder.switch_to_block(check_ta_bb);
        for &(slot_idx, expected_id) in &chain.fixed_slots {
            let (f_ptr, f_slot_ok) = self.no_safepoint(|ns| {
                let (_, inst_ptr) = ns.unpack_val(src_val);
                ns.load_checked_instance_type_arg_ptr(inst_ptr, chain.is_rust_class, slot_idx)
            });
            let load_fixed_bb = self.builder.create_block();
            self.brif_edges(
                cur_bb,
                f_slot_ok,
                Edge::Block(load_fixed_bb),
                Edge::Mir(chain.otherwise_block),
            );
            self.builder.switch_to_block(load_fixed_bb);
            let (f_id, f_is_zero) = self.no_safepoint(|ns| {
                let f_id = ns.ins().load(
                    types::I64,
                    MemFlagsData::trusted(),
                    f_ptr,
                    off(TYPE_OBJECT_CANONICAL_ID_OFFSET),
                );
                let f_is_zero = ns.ins().icmp_imm_s(IntCC::Equal, f_id, 0);
                (f_id, f_is_zero)
            });
            let cmp_fixed_bb = self.builder.create_block();
            self.builder
                .ins()
                .brif(f_is_zero, fallback_bb, &[], cmp_fixed_bb, &[]);
            self.builder.switch_to_block(cmp_fixed_bb);
            let f_eq = self
                .builder
                .ins()
                .icmp_imm_s(IntCC::Equal, f_id, expected_id);
            let next_fixed_bb = self.builder.create_block();
            self.brif_edges(
                cur_bb,
                f_eq,
                Edge::Block(next_fixed_bb),
                Edge::Mir(chain.otherwise_block),
            );
            self.builder.switch_to_block(next_fixed_bb);
        }

        let (ta_ptr, vary_slot_ok) = self.no_safepoint(|ns| {
            let (_, inst_ptr) = ns.unpack_val(src_val);
            ns.load_checked_instance_type_arg_ptr(inst_ptr, chain.is_rust_class, chain.vary_slot)
        });
        let load_vary_bb = self.builder.create_block();
        self.brif_edges(
            cur_bb,
            vary_slot_ok,
            Edge::Block(load_vary_bb),
            Edge::Mir(chain.otherwise_block),
        );
        self.builder.switch_to_block(load_vary_bb);

        let (canon_id, vary_is_zero) = self.no_safepoint(|ns| {
            let canon_id = ns.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                ta_ptr,
                off(TYPE_OBJECT_CANONICAL_ID_OFFSET),
            );
            let vary_is_zero = ns.ins().icmp_imm_s(IntCC::Equal, canon_id, 0);
            (canon_id, vary_is_zero)
        });
        let switch_bb = self.builder.create_block();
        self.builder
            .ins()
            .brif(vary_is_zero, fallback_bb, &[], switch_bb, &[]);
        self.builder.switch_to_block(switch_bb);

        let mut switch_entries: Vec<(i64, Edge)> = Vec::with_capacity(chain.arms.len());
        let mut arm_edges: Vec<Edge> = Vec::with_capacity(chain.arms.len());
        let mut bind_blocks: Vec<(ir::Block, Local, BlockId)> = Vec::new();
        for arm in &chain.arms {
            let edge = if let Some(dest) = arm.narrow_dest {
                let bind_bb = self.builder.create_block();
                bind_blocks.push((bind_bb, dest, arm.then_block));
                Edge::Block(bind_bb)
            } else {
                Edge::Mir(arm.then_block)
            };
            arm_edges.push(edge);
            switch_entries.push((arm.canon_id, edge));
        }

        self.emit_i64_switch_edges(cur_bb, canon_id, switch_entries, chain.otherwise_block);

        // Cold fallback when a runtime type-arg slot has `canonical_id == 0`
        // (e.g. an unnormalized equivalent union like `int | 1` or `true | false`):
        // check arms in order via `baml_rt_is_type`.
        self.builder.switch_to_block(fallback_bb);
        for (arm, &target_edge) in chain.arms.iter().zip(&arm_edges) {
            let tmpl = TyTemplate::Class(chain.class_id, arm.arg_templates.clone());
            let ty_val = self.eval_ty_template_val(&tmpl, "TypeArgSwitchChain fallback")?;
            let scrut_val = self.read_local_boxed(chain.scrut_local);
            let matched = self.call_rt(
                |r| &r.is_type,
                &[
                    RtArg::Mutator,
                    RtArg::Val(scrut_val),
                    RtArg::Payload(ty_val),
                ],
            );
            let next_fb = self.builder.create_block();
            self.brif_edges(cur_bb, matched, target_edge, Edge::Block(next_fb));
            self.builder.switch_to_block(next_fb);
        }
        self.jump_edge(cur_bb, chain.otherwise_block);

        for (bind_bb, dest, then_bb) in bind_blocks {
            self.builder.switch_to_block(bind_bb);
            // Reload from the rooted local slot because `bind_bb` is reachable
            // from both the safepoint-free fast path and the `call_rt` fallback.
            let fresh_val = self.read_local_boxed(chain.scrut_local);
            self.write_local_boxed(dest, fresh_val);
            self.jump_edge(cur_bb, then_bb);
        }
        Ok(())
    }

    /// Lowers `Terminator::Switch` using:
    /// - Runtime tag comparison chain for dynamic scions with `SwitchKey::Class` arms
    ///   (whose type tags are patched at load time),
    /// - Fast linear `icmp_imm_s` chain for `< 6` unique static arms,
    /// - Cranelift `br_table` jump table for dense static ranges (`span` in `6..=512`,
    ///   density `>= 33%`),
    /// - O(log N) balanced binary search tree for sparse static switches (`>= 6` arms).
    fn lower_switch_terminator(
        &mut self,
        cur_bb: usize,
        discriminant: &Operand,
        arms: &[(SwitchKey, BlockId)],
        otherwise: BlockId,
        block_unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        let disc_i64 = self.eval_operand_i64(discriminant, block_unwind)?;

        // Dynamic scions load class type tags from runtime patch slots, so class
        // switches cannot use compile-time constant tables.
        if self.symbols.scion.is_some()
            && arms.iter().any(|(k, _)| matches!(k, SwitchKey::Class(_)))
        {
            for &(key, target_bb) in arms {
                let eq = match key {
                    SwitchKey::Int(n) => self.builder.ins().icmp_imm_s(IntCC::Equal, disc_i64, n),
                    SwitchKey::Class(tid) => {
                        let scion = self.symbols.scion.as_ref().expect("checked is_some");
                        let tag = self.load_scion_u64_slot(scion.type_tag_slots[&tid]);
                        self.builder.ins().icmp(IntCC::Equal, disc_i64, tag)
                    }
                };
                let next_bb = self.builder.create_block();
                self.brif_edges(cur_bb, eq, Edge::Mir(target_bb), Edge::Block(next_bb));
                self.builder.switch_to_block(next_bb);
            }
            self.jump_edge(cur_bb, otherwise);
            return Ok(());
        }

        let mut seen: FxHashSet<i64> = FxHashSet::default();
        let mut entries: Vec<(i64, Edge)> = Vec::with_capacity(arms.len());
        for &(key, target_bb) in arms {
            let key_i64 = match key {
                SwitchKey::Int(n) => n,
                SwitchKey::Class(tid) => typetag::CLASS_BASE + i64::from(tid.raw()),
            };
            if seen.insert(key_i64) {
                entries.push((key_i64, Edge::Mir(target_bb)));
            }
        }

        self.emit_i64_switch_edges(cur_bb, disc_i64, entries, otherwise);
        Ok(())
    }

    fn emit_i64_switch_edges(
        &mut self,
        cur_bb: usize,
        disc_i64: ir::Value,
        mut entries: Vec<(i64, Edge)>,
        otherwise: BlockId,
    ) {
        // Small switches (< 6 arms): fast linear icmp chain.
        if entries.len() < 6 {
            for &(key_i64, target_edge) in &entries {
                let eq = self
                    .builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, disc_i64, key_i64);
                let next_bb = self.builder.create_block();
                self.brif_edges(cur_bb, eq, target_edge, Edge::Block(next_bb));
                self.builder.switch_to_block(next_bb);
            }
            self.jump_edge(cur_bb, otherwise);
            return;
        }

        entries.sort_unstable_by_key(|&(k, _)| k);
        let min_val = entries[0].0;
        let max_val = entries[entries.len() - 1].0;
        let span_i128 = i128::from(max_val) - i128::from(min_val) + 1;

        // Dense range (>= 33% density, span in [6, 512]): Cranelift `br_table` jump table.
        if (6..=512).contains(&span_i128) && (entries.len() * 3) as i128 >= span_i128 {
            let span = usize::try_from(span_i128).expect("span in 6..=512");
            let mut resolved: FxHashMap<BlockId, ir::Block> = FxHashMap::default();
            let mut trampolines: Vec<(ir::Block, ir::Block)> = Vec::new();
            let mut resolve_edge = |this: &mut Self, edge: Edge| -> ir::Block {
                match edge {
                    Edge::Block(bb) => bb,
                    Edge::Mir(target) => {
                        if let Some(&bb) = resolved.get(&target) {
                            return bb;
                        }
                        let (clif_bb, tramp) = this.resolve_edge_target(cur_bb, Edge::Mir(target));
                        resolved.insert(target, clif_bb);
                        if let Some(t) = tramp {
                            trampolines.push(t);
                        }
                        clif_bb
                    }
                }
            };

            let default_clif_bb = resolve_edge(self, Edge::Mir(otherwise));
            let diff_i64 = if min_val == 0 {
                disc_i64
            } else {
                let min_c = self.builder.ins().iconst(types::I64, min_val);
                self.builder.ins().isub(disc_i64, min_c)
            };
            let in_range = self.builder.ins().icmp_imm_s(
                IntCC::UnsignedLessThan,
                diff_i64,
                i64::try_from(span).expect("span <= 512"),
            );
            let jt_bb = self.builder.create_block();
            self.builder
                .ins()
                .brif(in_range, jt_bb, &[], default_clif_bb, &[]);

            self.builder.switch_to_block(jt_bb);
            let idx_i32 = self.builder.ins().ireduce(types::I32, diff_i64);
            let mut target_blocks = vec![default_clif_bb; span];
            for &(key_i64, target_edge) in &entries {
                let slot = usize::try_from(i128::from(key_i64) - i128::from(min_val))
                    .expect("slot within span");
                target_blocks[slot] = resolve_edge(self, target_edge);
            }
            let def_call =
                BlockCall::new(default_clif_bb, [], &mut self.builder.func.dfg.value_lists);
            let tgt_calls: Vec<BlockCall> = target_blocks
                .into_iter()
                .map(|bb| BlockCall::new(bb, [], &mut self.builder.func.dfg.value_lists))
                .collect();
            let jt = self
                .builder
                .create_jump_table(JumpTableData::new(def_call, &tgt_calls));
            self.builder.ins().br_table(idx_i32, jt);

            for (tramp_bb, dest_bb) in trampolines {
                self.builder.switch_to_block(tramp_bb);
                self.emit_safepoint(SafepointSite::Backedge);
                self.builder.ins().jump(dest_bb, &[]);
            }
            return;
        }

        // Sparse range (>= 6 arms): O(log N) balanced binary search tree.
        self.emit_switch_bsearch(cur_bb, disc_i64, &entries, otherwise);
    }

    fn emit_switch_bsearch(
        &mut self,
        cur_bb: usize,
        disc_i64: ir::Value,
        sorted: &[(i64, Edge)],
        otherwise: BlockId,
    ) {
        if sorted.len() <= 3 {
            for &(key_i64, target_edge) in sorted {
                let eq = self
                    .builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, disc_i64, key_i64);
                let next_bb = self.builder.create_block();
                self.brif_edges(cur_bb, eq, target_edge, Edge::Block(next_bb));
                self.builder.switch_to_block(next_bb);
            }
            self.jump_edge(cur_bb, otherwise);
            return;
        }

        let mid = sorted.len() / 2;
        let (mid_key, mid_target) = sorted[mid];
        let is_eq = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, disc_i64, mid_key);
        let not_eq_bb = self.builder.create_block();
        self.brif_edges(cur_bb, is_eq, mid_target, Edge::Block(not_eq_bb));

        self.builder.switch_to_block(not_eq_bb);
        let is_lt = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::SignedLessThan, disc_i64, mid_key);
        let left_bb = self.builder.create_block();
        let right_bb = self.builder.create_block();
        self.builder.ins().brif(is_lt, left_bb, &[], right_bb, &[]);

        self.builder.switch_to_block(left_bb);
        self.emit_switch_bsearch(cur_bb, disc_i64, &sorted[..mid], otherwise);

        self.builder.switch_to_block(right_bb);
        self.emit_switch_bsearch(cur_bb, disc_i64, &sorted[mid + 1..], otherwise);
    }

    fn lower_terminator(
        &mut self,
        cur_bb: usize,
        term: &Terminator,
        block_unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        match term {
            Terminator::Goto { target } => {
                self.jump_edge(cur_bb, *target);
            }
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                let is_true = self.eval_operand_bool_i8(condition, block_unwind)?;
                let (then, otherwise) = (Edge::Mir(*then_block), Edge::Mir(*else_block));
                self.brif_edges(cur_bb, is_true, then, otherwise);
            }
            Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => {
                let src_val = self.lower_operand(source, block_unwind)?;
                let matched = self.emit_type_test_bool(src_val, test)?;
                let bind_bb = self.builder.create_block();
                self.brif_edges(
                    cur_bb,
                    matched,
                    Edge::Block(bind_bb),
                    Edge::Mir(*else_block),
                );

                self.builder.switch_to_block(bind_bb);
                self.write_local_boxed(*destination, src_val);
                self.jump_edge(cur_bb, *then_block);
            }
            Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                ..
            } => {
                self.lower_switch_terminator(cur_bb, discriminant, arms, *otherwise, block_unwind)?;
            }
            Terminator::Return => {
                self.emit_frame_exit();
                match self.spec.ret_abi {
                    CallValAbi::Boxed => {
                        let ret_val = self.read_local_boxed(Local(0));
                        self.no_safepoint(|ns| {
                            let (rh, rp) = ns.unpack_val(ret_val);
                            ns.ins().return_(&[rh, rp]);
                        });
                    }
                    CallValAbi::Int => {
                        let ret = self.read_local_val(Local(0));
                        let rp = self.lowered_i64(ret);
                        self.builder.ins().return_(&[rp]);
                    }
                    CallValAbi::Float => {
                        let ret = self.read_local_val(Local(0));
                        let f = self.lowered_f64(ret);
                        self.builder.ins().return_(&[f]);
                    }
                    CallValAbi::Bool => {
                        let b = self.read_local_bool_i8(Local(0));
                        self.builder.ins().return_(&[b]);
                    }
                }
            }
            Terminator::Unreachable => {
                if self.body.blocks[cur_bb].statements.is_empty() {
                    self.builder.set_cold_block(self.blocks[cur_bb]);
                }
                let code = self
                    .builder
                    .ins()
                    .iconst(types::I8, i64::from(RtTrap::Unreachable as u8));
                let zero = self.builder.ins().iconst(types::I64, 0);
                self.call_rt(
                    |r| &r.trap,
                    &[
                        RtArg::Mutator,
                        RtArg::Raw(code),
                        RtArg::Raw(zero),
                        RtArg::Raw(zero),
                    ],
                );
                self.emit_unwind_transfer(block_unwind);
            }
            Terminator::Throw { value } => {
                let val = self.lower_operand(value, block_unwind)?;
                self.call_rt(|r| &r.throw, &[RtArg::Mutator, RtArg::Val(val)]);
                self.emit_unwind_transfer(block_unwind);
            }
            Terminator::Rethrow { value, context } => {
                let val = self.lower_operand(value, block_unwind)?;
                let ctx = self.lower_operand(context, block_unwind)?;
                self.call_rt(
                    |r| &r.rethrow,
                    &[RtArg::Mutator, RtArg::Val(val), RtArg::Val(ctx)],
                );
                self.emit_unwind_transfer(block_unwind);
            }
            Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
            } => {
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let (type_arg_ops, value_arg_ops) = split_call_args(args, *has_trace, *ntypeargs);
                let tail_ctx = eff_unwind.is_none().then_some((destination, *target));

                let maybe_res = match callee {
                    Operand::Constant(
                        Constant::GenericFunction { func: fid, .. }
                        | Constant::Function(fid)
                        | Constant::GlobalInitializer(fid),
                    ) => {
                        let type_vals = match callee {
                            Operand::Constant(Constant::GenericFunction { type_args, .. })
                                if type_arg_ops.is_empty() && !type_args.is_empty() =>
                            {
                                let mut vals = Vec::with_capacity(type_args.len());
                                for ta in type_args {
                                    let key = template_to_type_key(ta.as_ty_template());
                                    let tptr = self.load_type_ptr(&key);
                                    vals.push(self.ptr_val(TAG_OBJ_TYPE.raw(), tptr));
                                }
                                vals
                            }
                            _ => self.lower_operands(type_arg_ops, eff_unwind)?,
                        };
                        self.lower_direct_call(
                            *fid,
                            &type_vals,
                            DirectArgs::Operands(value_arg_ops),
                            eff_unwind,
                            tail_ctx,
                        )?
                    }
                    other => {
                        let type_vals = self.lower_operands(type_arg_ops, eff_unwind)?;
                        let callee_val = self.lower_operand(other, eff_unwind)?;
                        Some(LoweredVal::Boxed(self.lower_indirect_call(
                            callee_val,
                            &type_vals,
                            value_arg_ops,
                            eff_unwind,
                        )?))
                    }
                };
                if let Some(res) = maybe_res {
                    self.write_place_val(destination, res, eff_unwind)?;
                    self.builder.ins().jump(self.blocks[target.0], &[]);
                }
            }
            Terminator::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind,
                ..
            } => {
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let (_, value_arg_ops) = split_call_args(args, *has_trace, 0);
                let callee_val = self.lower_operand(callee, eff_unwind)?;
                let res = if layout.0.iter().any(Option::is_some) {
                    self.lower_indirect_call_with_layout(
                        callee_val,
                        value_arg_ops,
                        layout,
                        eff_unwind,
                    )?
                } else {
                    self.lower_indirect_call(callee_val, &[], value_arg_ops, eff_unwind)?
                };
                self.write_place(destination, res, eff_unwind)?;
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::VirtualCall {
                has_trace,
                layout,
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                unwind,
                ..
            } => {
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let (type_arg_ops, value_arg_ops) = split_call_args(args, *has_trace, *ntypeargs);

                let eval_type_args = self.lower_operands(type_arg_ops, eff_unwind)?;

                let eval_iface_args =
                    self.eval_ty_templates(&iface.generics, "Terminator::VirtualCall")?;

                let eval_args = self.lower_operands(value_arg_ops, eff_unwind)?;

                let method_idx = self.resolve_interface_method_index(iface.name, method)?;
                let recv = *eval_args.get(*self_arg).ok_or_else(|| {
                    self.unsupported(
                        "Terminator::VirtualCall",
                        format!(
                            "self_arg {self_arg} out of bounds for {} args",
                            eval_args.len()
                        ),
                    )
                })?;

                let res = if layout.0.iter().any(Option::is_some) {
                    self.lower_virtual_call_with_layout(
                        *self_arg,
                        &eval_args,
                        &eval_type_args,
                        &eval_iface_args,
                        iface.name,
                        method_idx,
                        layout,
                        eff_unwind,
                    )
                } else {
                    // Inline zero-Rust-frame dispatch for reachable nominal class
                    // implementors (essential for `baml.io.Read`/`baml.io.Write`
                    // on `File`/`TcpStream` so async I/O parks with zero Rust frames
                    // on `task.stack` and builtin impl methods dispatch directly).
                    // Precomputed and capped in `CompiledSymbols::nominal_cases_cache`.
                    let nominal_cases: &[(TypeDefId, FuncId)] = if *self_arg == 0
                        && eval_type_args.is_empty()
                        && self.symbols.scion.is_none()
                    {
                        let key = (
                            iface.name,
                            iface.generics.to_vec().into_boxed_slice(),
                            method.clone(),
                        );
                        self.symbols
                            .nominal_cases_cache
                            .get(&key)
                            .map_or(&[], Vec::as_slice)
                    } else {
                        &[]
                    };

                    if !nominal_cases.is_empty() {
                        let merge_bb = self.builder.create_block();
                        let merge_res = self.append_gc_block_param(merge_bb);
                        let fallback_bb = self.builder.create_block();

                        let inst_cls = self.no_safepoint(|ns| {
                            let check_cls_bb = ns.create_block();
                            let (rh0, rp0) = ns.unpack_val(recv);
                            let is_inst =
                                ns.emit_is_object_with_layout(rh0, rp0, ObjectLayout::Instance);
                            ns.ins().brif(is_inst, check_cls_bb, &[], fallback_bb, &[]);

                            ns.switch_to_block(check_cls_bb);
                            ns.ins().load(
                                types::I64,
                                MemFlagsData::trusted(),
                                rp0,
                                off(INSTANCE_CLASS_OFFSET),
                            )
                        });

                        for &(cid, tfid) in nominal_cases {
                            let target_cls = self.load_meta_ptr(MetaTable::Class, cid);
                            let matched =
                                self.builder.ins().icmp(IntCC::Equal, inst_cls, target_cls);
                            let hit_bb = self.builder.create_block();
                            let next_bb = self.builder.create_block();
                            self.builder.ins().brif(matched, hit_bb, &[], next_bb, &[]);

                            self.builder.switch_to_block(hit_bb);
                            let Some(LoweredVal::Boxed(hit_val)) = self.lower_direct_call(
                                tfid,
                                &[],
                                DirectArgs::Boxed(&eval_args),
                                eff_unwind,
                                None,
                            )?
                            else {
                                unreachable!(
                                    "a non-tail call with boxed arguments returns a boxed value"
                                )
                            };
                            self.builder.ins().jump(merge_bb, &[hit_val.as_block_arg()]);

                            self.builder.switch_to_block(next_bb);
                        }
                        self.builder.ins().jump(fallback_bb, &[]);

                        self.builder.switch_to_block(fallback_bb);
                        let fb_res = self.lower_virtual_call_resolve_and_invoke(
                            recv,
                            &eval_args,
                            &eval_type_args,
                            &eval_iface_args,
                            iface.name,
                            method_idx,
                            eff_unwind,
                        );
                        self.builder.ins().jump(merge_bb, &[fb_res.as_block_arg()]);

                        self.builder.switch_to_block(merge_bb);
                        merge_res
                    } else {
                        self.lower_virtual_call_resolve_and_invoke(
                            recv,
                            &eval_args,
                            &eval_type_args,
                            &eval_iface_args,
                            iface.name,
                            method_idx,
                            eff_unwind,
                        )
                    }
                };
                self.write_place(destination, res, eff_unwind)?;
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::Spawn {
                plan,
                future,
                resume,
            } => self.lower_spawn(SpawnSource::Plan(plan), future, *resume, block_unwind)?,
            Terminator::Await {
                future,
                destination,
                target,
                unwind,
            } => {
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let fut_val = self.read_place(future, eff_unwind)?;

                // Inline fast path: acquire-load `future.state` and compare directly
                // against `FUTURE_READY` (1). Pending futures (0 or aligned waiter
                // pointers), `FUTURE_ERROR` (2), and `FUTURE_CANCELLED` (3) all take
                // the cold `baml_rt_await_slow` path (which sets `FUTURE_FLAG_OBSERVED`).
                let (slow_bb, merge_bb, merge_res) = self.no_safepoint(|ns| {
                    let (_, fp) = ns.unpack_val(fut_val);
                    let state_addr = ns.ins().iadd_imm_s(fp, imm(FUTURE_STATE_OFFSET));
                    let raw_state =
                        ns.ins()
                            .atomic_load(types::I64, MemFlagsData::trusted(), state_addr);
                    let is_ready = ns
                        .ins()
                        .icmp_imm_s(IntCC::Equal, raw_state, imm(FUTURE_READY));

                    let fast_bb = ns.create_block();
                    let slow_bb = ns.create_block();
                    let merge_bb = ns.create_block();
                    ns.set_cold_block(slow_bb);
                    let merge_res = ns.append_gc_block_param(merge_bb);

                    ns.ins().brif(is_ready, fast_bb, &[], slow_bb, &[]);

                    // Fast path: load `future.value` via relaxed 128-bit atomic load.
                    ns.switch_to_block(fast_bb);
                    let fast_val = ns.load_value_atomic(fp, off(FUTURE_VALUE_OFFSET));
                    ns.ins().jump(merge_bb, &[fast_val.as_block_arg()]);

                    (slow_bb, merge_bb, merge_res)
                });

                // Cold slow path: call naked `baml_rt_await_slow(fh, fp, shielded_flag)`.
                self.builder.switch_to_block(slow_bb);
                let shielded = self.shielded_flag();
                let slow_val = self.call_rt_checked(
                    |r| &r.await_slow,
                    &[RtArg::Val(fut_val), RtArg::Raw(shielded)],
                    eff_unwind,
                );
                self.builder
                    .ins()
                    .jump(merge_bb, &[slow_val.as_block_arg()]);

                self.builder.switch_to_block(merge_bb);
                self.write_place(destination, merge_res, eff_unwind)?;
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind,
            } => {
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                // Non-resumable fast paths for primitive-keyed map HeapCalls.
                if args.len() >= 2
                    && patterns::is_prim_map_access(
                        self.static_operand_ty(&args[0]),
                        self.static_operand_ty(&args[1]),
                    )
                {
                    match op {
                        CallHeapOp::Fallible(FallibleHeapOp::MapHas) => {
                            let mv = self.lower_operand(&args[0], eff_unwind)?;
                            let kv = self.lower_operand(&args[1], eff_unwind)?;
                            let raw = self.call_rt(
                                |r| &r.map_has_prim,
                                &[RtArg::Mutator, RtArg::Val(mv), RtArg::Val(kv)],
                            );
                            let b = self.builder.ins().icmp_imm_s(IntCC::NotEqual, raw, 0);
                            self.write_place_val(destination, LoweredVal::Bool(b), eff_unwind)?;
                            self.jump_edge(cur_bb, *target);
                            return Ok(());
                        }
                        CallHeapOp::Fallible(FallibleHeapOp::MapIndex) => {
                            let mv = self.lower_operand(&args[0], eff_unwind)?;
                            let kv = self.lower_operand(&args[1], eff_unwind)?;
                            let r = self.call_rt_checked(
                                |r| &r.map_get_prim,
                                &[RtArg::Mutator, RtArg::Val(mv), RtArg::Val(kv)],
                                eff_unwind,
                            );
                            self.write_place(destination, r, eff_unwind)?;
                            self.jump_edge(cur_bb, *target);
                            return Ok(());
                        }
                        CallHeapOp::Fallible(FallibleHeapOp::MapSet) if args.len() >= 3 => {
                            let mv = self.lower_operand(&args[0], eff_unwind)?;
                            let kv = self.lower_operand(&args[1], eff_unwind)?;
                            let vv = self.lower_operand(&args[2], eff_unwind)?;
                            let r = self.call_rt_checked(
                                |r| &r.map_set_prim,
                                &[
                                    RtArg::Mutator,
                                    RtArg::Val(mv),
                                    RtArg::Val(kv),
                                    RtArg::Val(vv),
                                ],
                                eff_unwind,
                            );
                            self.write_place(destination, r, eff_unwind)?;
                            self.jump_edge(cur_bb, *target);
                            return Ok(());
                        }
                        _ => {}
                    }
                }
                let receiver = self.access.of_receiver(args);
                let type_arg_vals = self.lower_operands(type_args, eff_unwind)?;
                let eval_args = self.lower_operands(args, eff_unwind)?;
                // A fallible op's result is boxed before the check; a suspending
                // op checks first.
                let check = match op {
                    CallHeapOp::Fallible(_) => ExcCheck::AfterBox,
                    CallHeapOp::Suspend(_) => ExcCheck::BeforeBox,
                };
                let lowering = op.lowering();
                self.check_heap_args(op.name(), lowering, &eval_args)?;
                let result = self.lower_heap_op(
                    lowering,
                    check,
                    &type_arg_vals,
                    &eval_args,
                    receiver,
                    None,
                    eff_unwind,
                )?;
                self.write_place(destination, result, eff_unwind)?;
                self.jump_edge(cur_bb, *target);
            }
        }
        Ok(())
    }

    /// Resolves `baml.spawn.Plan`'s class and generic parameter count and the
    /// field indices of `[body, semaphores, cancel_tokens, root, os_thread, name]`.
    fn plan_layout(&self) -> Result<(TypeDefId, usize, [usize; 6]), UnsupportedMir> {
        patterns::plan_layout(self.program, self.reach).ok_or_else(|| {
            self.unsupported(
                "Terminator::Spawn",
                "`baml.spawn.Plan` class definition or required fields not found in linked program",
            )
        })
    }

    /// Lowers a `spawn`: a [`SpawnSource::Plan`] via `baml_rt_spawn_plan_direct`,
    /// or a modifier-free `spawn { body }` directly via
    /// `baml_rt_spawn_closure_typed` (zero `Plan` allocation, zero `SwitchFrame`
    /// context switch).
    fn lower_spawn(
        &mut self,
        source: SpawnSource<'_>,
        future: &Place,
        resume: BlockId,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        let fut_val = match source {
            SpawnSource::Plan(plan) => {
                let plan_val = self.lower_operand(plan, unwind)?;
                let (_, generics, fields) = self.plan_layout()?;
                let packed_slots = patterns::pack_plan_slots(generics, fields);
                let packed_val = self
                    .builder
                    .ins()
                    .iconst(types::I64, packed_slots.cast_signed());
                self.call_rt_checked(
                    |r| &r.spawn_plan_direct,
                    &[RtArg::Mutator, RtArg::Val(plan_val), RtArg::Raw(packed_val)],
                    unwind,
                )
            }
            SpawnSource::Closure(ps) => {
                let body_val = self.lower_operand(&ps.body_operand, unwind)?;
                let ty_val = match &ps.future_ty_template {
                    Some(tmpl) => self.eval_ty_template_val(tmpl, "Terminator::Spawn")?,
                    None => self.null_val(),
                };
                self.call_rt_checked(
                    |r| &r.spawn_closure,
                    &[RtArg::Mutator, RtArg::Val(body_val), RtArg::Val(ty_val)],
                    unwind,
                )
            }
        };
        self.write_place(future, fut_val, unwind)?;
        self.builder.ins().jump(self.blocks[resume.0], &[]);
        Ok(())
    }

    fn resolve_interface_method_index(
        &self,
        iface_id: TypeDefId,
        method: &str,
    ) -> Result<u32, UnsupportedMir> {
        patterns::resolve_interface_method_index(self.program, iface_id, method).ok_or_else(|| {
            let (_, td) = self.program.type_def(iface_id);
            self.unsupported(
                "Terminator::VirtualCall",
                format!(
                    "method `{method}` not found on interface `{}` (TypeDefId({}))",
                    td.name,
                    iface_id.raw()
                ),
            )
        })
    }

    /// Returns `true` when a direct bytecode call in `Terminator::Call` can be
    /// lowered to Cranelift `return_call` (true tail position, matching return
    /// ABI, no unwind handler, and zero incoming-args frame resize so GC stack
    /// walking's `fp + 2 * WORD_SIZE == caller_sp` invariant holds).
    fn is_eligible_tail_call(
        &self,
        callee_spec: &CompiledFuncSpec,
        destination: &Place,
        target: BlockId,
        eff_unwind: Option<ValidUnwindTarget>,
    ) -> bool {
        if self.spec.id != callee_spec.id
            && !(self.spec.fits_in_tail_call_regs() && callee_spec.fits_in_tail_call_regs())
        {
            return false;
        }
        patterns::is_tail_position_call(
            self.body,
            self.spec,
            callee_spec,
            destination,
            target,
            TailCallFrame {
                has_unwind_handler: eff_unwind.is_some(),
                tracks_shield_state: self.shielded_var.is_some(),
                saves_handling_context: self.saved_handling_ctx_var.is_some(),
            },
        )
    }

    fn unknown_type_val(&mut self) -> GcVal {
        let up = self.load_type_ptr(&TypeKey::Unknown);
        self.ptr_val(TAG_OBJ_TYPE.raw(), up)
    }

    /// Enforces that every incoming type parameter required by the callee is
    /// explicitly supplied at the call boundary (`NB-25` / `NB-100`), then
    /// returns the callee's `type_arity` type arguments. Trailing `BindType`
    /// local type slots (`>= required_incoming`) are padded with
    /// `TypeKey::Unknown` and overwritten inside the callee; extra trailing MIR
    /// type arguments beyond `type_arity` are ignored.
    fn padded_type_args(
        &mut self,
        construct: &str,
        callee_name: &str,
        required_incoming: usize,
        type_arity: usize,
        provided: &[GcVal],
    ) -> Result<Vec<GcVal>, UnsupportedMir> {
        if provided.len() < required_incoming {
            return Err(self.unsupported(
                construct,
                format!(
                    "call to `{callee_name}` passed {} type argument(s), expected at least {required_incoming}",
                    provided.len()
                ),
            ));
        }
        Ok(self.pad_type_args(provided, type_arity))
    }

    /// The first `type_arity` of `provided`, padded with one shared `Unknown`.
    fn pad_type_args(&mut self, provided: &[GcVal], type_arity: usize) -> Vec<GcVal> {
        let mut unknown_ty: Option<GcVal> = None;
        (0..type_arity)
            .map(|ti| {
                provided
                    .get(ti)
                    .copied()
                    .unwrap_or_else(|| *unknown_ty.get_or_insert_with(|| self.unknown_type_val()))
            })
            .collect()
    }

    fn lower_operands(
        &mut self,
        ops: &[Operand],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<Vec<GcVal>, UnsupportedMir> {
        ops.iter()
            .map(|op| self.lower_operand(op, unwind))
            .collect()
    }

    fn eval_ty_templates(
        &mut self,
        tmpls: &[TyTemplate],
        construct: &str,
    ) -> Result<Vec<GcVal>, UnsupportedMir> {
        tmpls
            .iter()
            .map(|tmpl| self.eval_ty_template_val(tmpl, construct))
            .collect()
    }

    /// Lowers a direct call to `fid`. Bytecode callees take unboxed scalar
    /// arguments and return values in native registers; with
    /// [`DirectArgs::Boxed`] the result is boxed before the exception check.
    /// Returns `Ok(None)` if lowered via `return_call` (which terminates the
    /// current block).
    fn lower_direct_call(
        &mut self,
        fid: FuncId,
        type_arg_vals: &[GcVal],
        args: DirectArgs<'_>,
        unwind: Option<ValidUnwindTarget>,
        tail_ctx: Option<(&Place, BlockId)>,
    ) -> Result<Option<LoweredVal>, UnsupportedMir> {
        if let Some(entry_slot) = self.symbols.scion_foreign_func_entry(fid) {
            let eval_args = match args {
                DirectArgs::Operands(ops) => self.lower_operands(ops, unwind)?,
                DirectArgs::Boxed(vals) => vals.to_vec(),
            };
            let tramp_ptr = self.load_scion_u64_slot(entry_slot);
            let ret_val = self.call_trampoline(
                tramp_ptr,
                Argv::Vals(&eval_args),
                TypeArgv::BoundOr(None, type_arg_vals),
            );
            self.emit_exception_check(unwind);
            return Ok(Some(LoweredVal::Boxed(ret_val)));
        }
        if let MirFunctionKind::Builtin { .. } = self.program.func(fid).1.body.kind {
            let eval_args = match args {
                DirectArgs::Operands(ops) => self.lower_operands(ops, unwind)?,
                DirectArgs::Boxed(vals) => vals.to_vec(),
            };
            let val = self.lower_builtin_call(fid, type_arg_vals, &eval_args, unwind)?;
            return Ok(Some(LoweredVal::Boxed(val)));
        }
        // Inline trivial single-op `baml.*` stdlib wrappers directly at the call site.
        if let DirectArgs::Operands(ops) = args
            && let Some(method) = patterns::classify_stdlib_inline_method(self.program, fid)
        {
            match (method, ops) {
                (
                    StdlibInlineMethod::ArrayLength
                    | StdlibInlineMethod::MapLength
                    | StdlibInlineMethod::Uint8ArrayLength,
                    [a],
                ) => {
                    let v = self.lower_operand(a, unwind)?;
                    return Ok(Some(LoweredVal::Int(self.emit_len_i64(v))));
                }
                (StdlibInlineMethod::StringLength, [s]) => {
                    let v = self.lower_operand(s, unwind)?;
                    let r = self.call_rt(|r| &r.string_len, &[RtArg::Val(v)]);
                    return Ok(Some(LoweredVal::Int(r)));
                }
                (StdlibInlineMethod::ArrayPush, [a, item]) => {
                    let new_len = self.emit_array_push(a, item, unwind)?;
                    return Ok(Some(LoweredVal::Int(new_len)));
                }
                (StdlibInlineMethod::ArrayAt, [a, idx]) => {
                    let sharing = self.access.of_operand(a);
                    let arr = self.lower_operand(a, unwind)?;
                    let i = self.lower_operand_val(idx, unwind)?;
                    let i = self.lowered_i64(i);
                    return Ok(Some(LoweredVal::Boxed(
                        self.emit_array_at_fast(arr, i, sharing),
                    )));
                }
                (StdlibInlineMethod::MapHas, [m, k])
                    if patterns::is_prim_map_access(
                        self.static_operand_ty(m),
                        self.static_operand_ty(k),
                    ) =>
                {
                    let mv = self.lower_operand(m, unwind)?;
                    let kv = self.lower_operand(k, unwind)?;
                    let raw = self.call_rt(
                        |r| &r.map_has_prim,
                        &[RtArg::Mutator, RtArg::Val(mv), RtArg::Val(kv)],
                    );
                    let b = self.builder.ins().icmp_imm_s(IntCC::NotEqual, raw, 0);
                    return Ok(Some(LoweredVal::Bool(b)));
                }
                (StdlibInlineMethod::MapIndex, [m, k])
                    if patterns::is_prim_map_access(
                        self.static_operand_ty(m),
                        self.static_operand_ty(k),
                    ) =>
                {
                    let mv = self.lower_operand(m, unwind)?;
                    let kv = self.lower_operand(k, unwind)?;
                    let r = self.call_rt_checked(
                        |r| &r.map_get_prim,
                        &[RtArg::Mutator, RtArg::Val(mv), RtArg::Val(kv)],
                        unwind,
                    );
                    return Ok(Some(LoweredVal::Boxed(r)));
                }
                (StdlibInlineMethod::MapSet, [m, k, v])
                    if patterns::is_prim_map_access(
                        self.static_operand_ty(m),
                        self.static_operand_ty(k),
                    ) =>
                {
                    let mv = self.lower_operand(m, unwind)?;
                    let kv = self.lower_operand(k, unwind)?;
                    let vv = self.lower_operand(v, unwind)?;
                    let r = self.call_rt_checked(
                        |r| &r.map_set_prim,
                        &[
                            RtArg::Mutator,
                            RtArg::Val(mv),
                            RtArg::Val(kv),
                            RtArg::Val(vv),
                        ],
                        unwind,
                    );
                    return Ok(Some(LoweredVal::Boxed(r)));
                }
                _ => {}
            }
        }
        let cfid = self.reach.compiled_func_id(fid).ok_or_else(|| {
            self.unsupported(
                "Terminator::Call",
                format!("callee FuncId({}) missing from reachable set", fid.raw()),
            )
        })?;
        let reach = self.reach;
        let callee = &reach.funcs[cfid.as_usize()];
        let omitted_unboxed = |this: &Self, i: usize| {
            this.unsupported(
                "Terminator::Call",
                format!(
                    "omitted argument {i} for unboxed parameter of `{}`",
                    callee.display_name
                ),
            )
        };
        let rt_args = match args {
            // Evaluate ALL value operands FIRST while `type_arg_vals` and earlier
            // boxed arguments remain `GcVal`s tracked in Cranelift GC stack maps.
            DirectArgs::Operands(ops) => {
                let mut vals = Vec::with_capacity(callee.arity());
                let mut omitted: Option<GcVal> = None;
                for (i, &abi) in callee.param_abis.iter().enumerate() {
                    vals.push(match (abi, ops.get(i)) {
                        (CallValAbi::Boxed, None) => {
                            RtArg::Val(*omitted.get_or_insert_with(|| self.omitted_val()))
                        }
                        (_, None) => return Err(omitted_unboxed(self, i)),
                        (CallValAbi::Boxed, Some(op)) => {
                            RtArg::Val(self.lower_operand(op, unwind)?)
                        }
                        (CallValAbi::Int, Some(op)) => {
                            RtArg::Raw(self.eval_operand_i64(op, unwind)?)
                        }
                        (CallValAbi::Float, Some(op)) => {
                            RtArg::Raw(self.eval_operand_f64(op, unwind)?)
                        }
                        (CallValAbi::Bool, Some(op)) => {
                            RtArg::Raw(self.eval_operand_bool_i8(op, unwind)?)
                        }
                    });
                }
                let mut rt_args = self.internal_call_header(callee, type_arg_vals)?;
                rt_args.extend(vals);
                rt_args
            }
            DirectArgs::Boxed(vals) => {
                let mut rt_args = self.internal_call_header(callee, type_arg_vals)?;
                let omitted = self.omitted_val();
                for (i, &abi) in callee.param_abis.iter().enumerate() {
                    rt_args.push(match (abi.scalar(), vals.get(i)) {
                        (None, av) => RtArg::Val(av.copied().unwrap_or(omitted)),
                        (Some(_), None) => return Err(omitted_unboxed(self, i)),
                        (Some(s), Some(&av)) => {
                            let pay = self.unpack_known_scalar(av);
                            RtArg::Raw(s.unbox_payload(self.builder, pay))
                        }
                    });
                }
                rt_args
            }
        };
        let cl_id = self.symbols.internal_func_id(cfid);
        let is_tail = tail_ctx
            .is_some_and(|(dest, target)| self.is_eligible_tail_call(callee, dest, target, unwind));
        let call = self.call_baml(cl_id, &rt_args, is_tail);
        if is_tail {
            return Ok(None);
        }
        let results = self.builder.inst_results(call).to_vec();
        let mut res = self.abi_val(callee.ret_abi, &results);
        if let DirectArgs::Boxed(_) = args {
            res = LoweredVal::Boxed(self.box_lowered_val(res));
        }
        if callee.can_throw {
            self.emit_exception_check(unwind);
        }
        Ok(Some(res))
    }

    /// The closure-environment and type-argument prefix of an internal call.
    fn internal_call_header(
        &mut self,
        callee: &CompiledFuncSpec,
        type_arg_vals: &[GcVal],
    ) -> Result<Vec<RtArg<'static>>, UnsupportedMir> {
        let mut rt_args = Vec::with_capacity(
            usize::from(callee.is_closure()) + callee.type_arity + callee.arity(),
        );
        if callee.is_closure() {
            let zero = self.builder.ins().iconst(types::I64, 0);
            rt_args.push(RtArg::Raw(zero));
        }
        if callee.type_arity > 0 {
            let targs = self.padded_type_args(
                "DirectCallTypeArgs",
                &callee.display_name,
                callee.required_incoming_type_args,
                callee.type_arity,
                type_arg_vals,
            )?;
            rt_args.extend(targs.into_iter().map(RtArg::Val));
        }
        Ok(rt_args)
    }

    /// Lowers a direct call to the builtin `fid` with already-evaluated `eval_args`.
    fn lower_builtin_call(
        &mut self,
        fid: FuncId,
        type_arg_vals: &[GcVal],
        eval_args: &[GcVal],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let reach = self.reach;
        let key = || &self.program.func(fid).1.key;
        match &reach.builtins[&fid] {
            BuiltinCallee::NativeIntrinsic => {
                self.lower_reflect_call_any(type_arg_vals, eval_args, unwind)
            }
            BuiltinCallee::ReflectRenderCause => {
                let val = *eval_args.first().ok_or_else(|| {
                    self.unsupported("reflect._render_cause", "missing `value` argument")
                })?;
                Ok(self.call_rt_checked(
                    |r| &r.value_to_string,
                    &[RtArg::Mutator, RtArg::Val(val)],
                    unwind,
                ))
            }
            BuiltinCallee::Rust(spec) => {
                self.lower_bep092_rust_call(spec, type_arg_vals, eval_args, unwind)
            }
            BuiltinCallee::UnmappedRust => Err(self.unsupported(
                "Bep092RustCall",
                format!(
                    "BEP-092 rust function FuncId({}) has unsupported key `{:?}`",
                    fid.raw(),
                    key()
                ),
            )),
            // Reach registers no panic-message blob for an empty native key.
            BuiltinCallee::Unimplemented(sym) if reach.raw_bytes.get(sym.as_bytes()).is_none() => {
                Err(self.unsupported(
                    "BuiltinCall",
                    format!(
                        "unregistered builtin panic symbol for FuncId({}) (`{:?}`)",
                        fid.raw(),
                        key()
                    ),
                ))
            }
            BuiltinCallee::Unimplemented(sym) => {
                Ok(self.emit_unimplemented_native_stdlib(sym, unwind))
            }
        }
    }

    /// Lowers `reflect.call_any<R, E>(f, args)` via our scheduler-safe 3-step sequence
    /// (ZERO Rust frames on `BexTaskStack` while `f` executes, so `spawn`/`await`/`sleep`/GC
    /// and `E` exception unwinding all work natively!):
    /// 1. `baml_rt_call_any_prepare(m, f, args, &prepared) -> trampoline_ptr`
    /// 2. Direct Cranelift `call_indirect(trampoline_sig, trampoline_ptr, &[m, argv_ptr, argc, &out_ret, ta_ptr, nta])`
    /// 3. `baml_rt_call_any_check_ret(m, out_ret, expected_R)`
    fn lower_reflect_call_any(
        &mut self,
        type_arg_vals: &[GcVal],
        eval_args: &[GcVal],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let f_val = *eval_args
            .first()
            .ok_or_else(|| self.unsupported("reflect.call_any", "missing callee argument `f`"))?;
        let args_val = *eval_args
            .get(1)
            .ok_or_else(|| self.unsupported("reflect.call_any", "missing `args` map argument"))?;
        let expected_r = type_arg_vals
            .first()
            .copied()
            .unwrap_or_else(|| self.unknown_type_val());

        let ret_val = self.prepare_and_call_trampoline(
            |r| &r.call_any_prepare,
            &[RtArg::Mutator, RtArg::Val(f_val), RtArg::Val(args_val)],
            unwind,
        );

        self.call_rt(
            |r| &r.call_any_check_ret,
            &[RtArg::Mutator, RtArg::Val(ret_val), RtArg::Val(expected_r)],
        );
        self.emit_exception_check(unwind);

        Ok(ret_val)
    }

    /// Runs `prepare` (`baml_rt_call_any_prepare` or `baml_rt_call_value_prepare`) and calls
    /// the trampoline it returns. The prepared argument slices are owned by the worker and
    /// not GC-traced, so nothing that can allocate or suspend may go between the two calls.
    fn prepare_and_call_trampoline(
        &mut self,
        prepare: fn(&RuntimeFuncs) -> &Rt<ret::Prepared>,
        prepare_args: &[RtArg<'_>],
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        let (trampoline_ptr, slot) = self.call_rt_checked(prepare, prepare_args, unwind);
        let slot_addr = self.builder.ins().stack_addr(types::I64, slot, 0);
        let [argv_ptr, argc, ta_ptr, nta] = [
            PREPARED_CALL_ARGS_ARGS_OFFSET,
            PREPARED_CALL_ARGS_ARG_COUNT_OFFSET,
            PREPARED_CALL_ARGS_TYPE_ARGS_OFFSET,
            PREPARED_CALL_ARGS_TYPE_ARG_COUNT_OFFSET,
        ]
        .map(|o| {
            self.builder
                .ins()
                .load(types::I64, MemFlagsData::trusted(), slot_addr, off(o))
        });
        let ret_val = self.call_trampoline(
            trampoline_ptr,
            Argv::Raw(argv_ptr, argc),
            TypeArgv::Raw(ta_ptr, nta),
        );
        self.emit_exception_check(unwind);
        ret_val
    }

    /// Reads the `(type_args, type_arg_count)` bound into `callee_val` right before calling it.
    fn bound_type_args(
        &mut self,
        callee_val: GcVal,
        len_addr: ir::Value,
    ) -> (ir::Value, ir::Value) {
        let ptr = self.call_rt(
            |r| &r.callable_type_args,
            &[RtArg::Mutator, RtArg::Val(callee_val), RtArg::Raw(len_addr)],
        );
        let len = self
            .builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), len_addr, 0);
        (ptr, len)
    }

    /// Resolves a virtual method's `TrampolineFn` pointer AND unified leading
    /// `frame_type_args` via synchronous `baml_rt_virtual_resolve`, appends the
    /// call's method-level `eval_type_args`, and invokes the 6-arg `TrampolineFn`
    /// directly via `call_indirect` so ZERO Rust frames sit on `BexTaskStack`
    /// when the target method suspends or migrates across `OSWorker`s.
    ///
    /// All `I128` argument and type-argument SSA values stay live across
    /// `baml_rt_virtual_resolve` (GC-rooted via Cranelift stack maps), and
    /// `baml_rt_virtual_resolve` roots `iface_type_args` before any `TypeObject`
    /// allocation. Zero allocations occur between `baml_rt_virtual_resolve`
    /// returning and the target function rooting its parameters.
    #[allow(clippy::too_many_arguments)]
    fn lower_virtual_call_resolve_and_invoke(
        &mut self,
        recv: GcVal,
        eval_args: &[GcVal],
        eval_type_args: &[GcVal],
        eval_iface_args: &[GcVal],
        iface_id: TypeDefId,
        method_idx: u32,
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        // Size `type_buf_slot` tightly from the interface's actual max
        // `frame_type_args` across its default method (if any) and all
        // reachable implementors — 0 stack bytes for non-generic interfaces
        // with no default method (`NB-42`).
        let mut max_frame_type_args = 0usize;
        if let LocalTypeDecl::Interface(idecl) = &self.program.type_def(iface_id).1.decl
            && let Some(m) = idecl.methods.get(method_idx as usize)
        {
            let has_default = m.default.is_some() || idecl.structural_default.is_some();
            if has_default {
                max_frame_type_args = max_frame_type_args.max(1 + eval_iface_args.len());
            }
        }
        if let Some(rule_indices) = self.reach.interface_rules.get(&iface_id) {
            for &ri in rule_indices {
                let rule = &self.program.impl_rules[ri].1;
                max_frame_type_args = max_frame_type_args.max(rule.generic_arity);
            }
        }
        if self.symbols.scion.is_some() || self.reach.has_runtime_compile() {
            max_frame_type_args = max_frame_type_args.max(16);
        }

        let iface_ptr = self.load_meta_ptr(MetaTable::Interface, iface_id);
        let midx_val = self.builder.ins().iconst(types::I32, i64::from(method_idx));

        let total_type_buf_slots = max_frame_type_args + eval_type_args.len();
        let (type_buf_base, cap_val, n_frame_addr) = if total_type_buf_slots == 0 {
            let zero = self.builder.ins().iconst(types::I64, 0);
            (zero, zero, zero)
        } else if max_frame_type_args == 0 {
            let type_buf_slot = self.value_array_slot(eval_type_args.len());
            let base = self.builder.ins().stack_addr(types::I64, type_buf_slot, 0);
            let zero = self.builder.ins().iconst(types::I64, 0);
            (base, zero, zero)
        } else {
            let type_buf_slot = self.value_array_slot(total_type_buf_slots);
            let base = self.builder.ins().stack_addr(types::I64, type_buf_slot, 0);
            let cap = self
                .builder
                .ins()
                .iconst(types::I64, imm(max_frame_type_args));
            let n_frame_slot = explicit_slot(self.builder, WORD_SIZE, 3);
            let n_frame_ptr = self.builder.ins().stack_addr(types::I64, n_frame_slot, 0);
            (base, cap, n_frame_ptr)
        };

        let fn_ptr = self.call_rt_checked(
            |r| &r.virtual_resolve,
            &[
                RtArg::Mutator,
                RtArg::Val(recv),
                RtArg::Raw(iface_ptr),
                RtArg::ValSliceWithLen(eval_iface_args),
                RtArg::Raw(midx_val),
                RtArg::Raw(type_buf_base),
                RtArg::Raw(cap_val),
                RtArg::Raw(n_frame_addr),
            ],
            unwind,
        );

        let total_ntypeargs = if max_frame_type_args == 0 {
            self.no_safepoint(|ns| {
                for (i, &tv) in eval_type_args.iter().enumerate() {
                    ns.store_value_at(type_buf_base, off(i * VALUE_SIZE), tv);
                }
            });
            self.builder
                .ins()
                .iconst(types::I64, imm(eval_type_args.len()))
        } else {
            let n_frame =
                self.builder
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), n_frame_addr, 0);
            if eval_type_args.is_empty() {
                n_frame
            } else {
                self.no_safepoint(|ns| {
                    let frame_bytes = ns.ins().imul_imm_s(n_frame, imm(VALUE_SIZE));
                    let method_base = ns.ins().iadd(type_buf_base, frame_bytes);
                    for (i, &tv) in eval_type_args.iter().enumerate() {
                        ns.store_value_at(method_base, off(i * VALUE_SIZE), tv);
                    }
                    ns.ins().iadd_imm_s(n_frame, imm(eval_type_args.len()))
                })
            }
        };

        // Pass `eval_args` in their original positional order matching the
        // callee's declared signature (`NB-47`: `Self` need not be parameter 0).
        let res = self.call_trampoline(
            fn_ptr,
            Argv::Vals(eval_args),
            TypeArgv::Raw(type_buf_base, total_ntypeargs),
        );
        self.emit_exception_check(unwind);
        res
    }

    /// Lowers a `Terminator::VirtualCall` carrying named/optional slots in
    /// `layout` via `baml_rt_virtual_call_prepare` + scheduler-safe `call_indirect`.
    #[allow(clippy::too_many_arguments)]
    fn lower_virtual_call_with_layout(
        &mut self,
        self_arg: usize,
        eval_args: &[GcVal],
        eval_type_args: &[GcVal],
        eval_iface_args: &[GcVal],
        iface_id: TypeDefId,
        method_idx: u32,
        layout: &baml_type::CallLayout,
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        let iface_ptr = self.load_meta_ptr(MetaTable::Interface, iface_id);
        let midx_val = self.builder.ins().iconst(types::I32, i64::from(method_idx));
        let self_arg_val = self.builder.ins().iconst(types::I64, imm(self_arg));

        let encoded = crate::reach::encode_call_layout(layout);
        let blob_idx = self.reach.raw_bytes.index(&encoded);
        let layout_ptr = self.data_addr(self.symbols.raw_bytes_data[blob_idx]);
        let layout_len = self.builder.ins().iconst(types::I64, imm(encoded.len()));

        self.prepare_and_call_trampoline(
            |r| &r.virtual_call_prepare,
            &[
                RtArg::Mutator,
                RtArg::Raw(iface_ptr),
                RtArg::ValSliceWithLen(eval_iface_args),
                RtArg::Raw(midx_val),
                RtArg::Raw(self_arg_val),
                RtArg::ValSliceWithLen(eval_type_args),
                RtArg::ValSliceWithLen(eval_args),
                RtArg::Raw(layout_ptr),
                RtArg::Raw(layout_len),
            ],
            unwind,
        )
    }

    /// Lowers an indirect `Terminator::CallValue` carrying named/optional slots in
    /// `layout` via `baml_rt_call_value_prepare` + scheduler-safe `call_indirect`.
    fn lower_indirect_call_with_layout(
        &mut self,
        callee_val: GcVal,
        value_arg_ops: &[Operand],
        layout: &baml_type::CallLayout,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let eval_args = self.lower_operands(value_arg_ops, unwind)?;

        let encoded = crate::reach::encode_call_layout(layout);
        let blob_idx = self.reach.raw_bytes.index(&encoded);
        let layout_ptr = self.data_addr(self.symbols.raw_bytes_data[blob_idx]);
        let layout_len = self.builder.ins().iconst(types::I64, imm(encoded.len()));

        Ok(self.prepare_and_call_trampoline(
            |r| &r.call_value_prepare,
            &[
                RtArg::Mutator,
                RtArg::Val(callee_val),
                RtArg::ValSliceWithLen(&eval_args),
                RtArg::Raw(layout_ptr),
                RtArg::Raw(layout_len),
            ],
            unwind,
        ))
    }

    fn lower_indirect_call(
        &mut self,
        callee_val: GcVal,
        type_arg_vals: &[GcVal],
        value_arg_ops: &[Operand],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let eval_args = self.lower_operands(value_arg_ops, unwind)?;

        let nta_slot = explicit_slot(self.builder, 8, 3);
        let nta_addr = self.builder.ins().stack_addr(types::I64, nta_slot, 0);

        let done_bb = self.builder.create_block();
        let done_res = self.append_gc_block_param(done_bb);

        let (clo_bb, bm_bb, raw_bb) = self.no_safepoint(|ns| {
            let (_, cp) = ns.unpack_val(callee_val);
            let layout = ns.ins().load(
                types::I8,
                MemFlagsData::trusted(),
                cp,
                off(OBJECT_HEADER_LAYOUT_OFFSET),
            );
            let clo_bb = ns.create_block();
            let bm_check_bb = ns.create_block();
            let bm_bb = ns.create_block();
            let raw_bb = ns.create_block();

            let is_clo =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, layout, i64::from(ObjectLayout::Closure as u8));
            ns.ins().brif(is_clo, clo_bb, &[], bm_check_bb, &[]);

            ns.switch_to_block(bm_check_bb);
            let is_bm = ns.ins().icmp_imm_s(
                IntCC::Equal,
                layout,
                i64::from(ObjectLayout::BoundMethod as u8),
            );
            ns.ins().brif(is_bm, bm_bb, &[], raw_bb, &[]);

            (clo_bb, bm_bb, raw_bb)
        });

        // CLOSURE: `args = [callee_val, eval_args...]`.
        // BOUND_METHOD: `args = [bm.receiver, eval_args...]` + bound `type_args`.
        // RAW_FUNCTION / REALIZED_FUNCTION: `args = [eval_args...]` + bound `type_args`.
        for (bb, entry_offset, recv, bound) in [
            (clo_bb, CLOSURE_ENTRY_OFFSET, Receiver::Callee, false),
            (bm_bb, BOUND_METHOD_ENTRY_OFFSET, Receiver::Bound, true),
            (raw_bb, RAW_FUNCTION_ENTRY_OFFSET, Receiver::None, true),
        ] {
            self.builder.switch_to_block(bb);
            let (recv, fn_ptr) = self.no_safepoint(|ns| {
                let (_, cp) = ns.unpack_val(callee_val);
                let recv = match recv {
                    Receiver::Callee => Some(callee_val),
                    Receiver::Bound => {
                        Some(ns.load_value_atomic(cp, off(BOUND_METHOD_RECEIVER_OFFSET)))
                    }
                    Receiver::None => None,
                };
                let fn_ptr =
                    ns.ins()
                        .load(types::I64, MemFlagsData::trusted(), cp, off(entry_offset));
                (recv, fn_ptr)
            });
            let bound = bound.then(|| self.bound_type_args(callee_val, nta_addr));
            let args = [recv.as_slice(), &eval_args].concat();
            let res = self.call_trampoline(
                fn_ptr,
                Argv::Vals(&args),
                TypeArgv::BoundOr(bound, type_arg_vals),
            );
            self.builder.ins().jump(done_bb, &[res.as_block_arg()]);
        }

        self.builder.switch_to_block(done_bb);
        self.emit_exception_check(unwind);
        Ok(done_res)
    }

    /// Emits a call to `baml_rt_unimplemented_native_stdlib(worker, name_ptr, name_len, out)`
    /// for core heap ops not yet backed by a dedicated `baml_rt_*` runtime symbol,
    /// and ALWAYS immediately checks & unwinds the raised panic.
    fn emit_unimplemented_native_stdlib(
        &mut self,
        op_name: &str,
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        let idx = self.reach.raw_bytes.index(op_name.as_bytes());
        let data_ptr = self.data_addr(self.symbols.raw_bytes_data[idx]);
        let len_v = self.builder.ins().iconst(types::I64, imm(op_name.len()));
        self.call_rt_checked(
            |r| &r.unimplemented_native_stdlib,
            &[RtArg::Mutator, RtArg::Raw(data_ptr), RtArg::Raw(len_v)],
            unwind,
        )
    }

    /// Rejects heap op `name` when it has fewer value arguments than its
    /// [`Lowering`] reads.
    fn check_heap_args(
        &self,
        name: &str,
        lowering: Lowering,
        args: &[GcVal],
    ) -> Result<(), UnsupportedMir> {
        let required = match lowering {
            Lowering::Rt { args, .. } => Opnd::required_args(args),
            Lowering::ArrayAtFast => 2,
            Lowering::ChannelTryRecv | Lowering::ChannelRecv => 1,
            Lowering::ChannelSend | Lowering::ChannelRecvTimeout => 3,
            Lowering::Unimplemented(_) => 0,
        };
        if args.len() < required {
            return Err(self.unsupported(
                format!("HeapOp({name})"),
                format!(
                    "expected at least {} argument(s), got {}",
                    args.len() + 1,
                    args.len()
                ),
            ));
        }
        Ok(())
    }

    /// Lowers a heap op from its [`Lowering`], checking for a pending exception
    /// where `check` says.
    #[allow(clippy::too_many_arguments)]
    fn lower_heap_op(
        &mut self,
        lowering: Lowering,
        check: ExcCheck,
        type_args: &[GcVal],
        args: &[GcVal],
        receiver: Sharing,
        dest_place: Option<&Place>,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let (rt, opnds) = match lowering {
            Lowering::Rt { rt, args, .. } => (rt, args),
            Lowering::ArrayAtFast => {
                let idx = self.unpack_known_scalar(args[1]);
                return Ok(self.emit_array_at_fast(args[0], idx, receiver));
            }
            Lowering::ChannelTryRecv => {
                return Ok(self.lower_channel_try_recv(args[0], unwind));
            }
            Lowering::ChannelSend => {
                return Ok(self.lower_channel_send(args[0], args[1], args[2], unwind));
            }
            Lowering::ChannelRecv => {
                return Ok(self.lower_channel_recv(args[0], None, unwind));
            }
            Lowering::ChannelRecvTimeout => {
                return Ok(self.lower_channel_recv(args[0], Some((args[1], args[2])), unwind));
            }
            Lowering::Unimplemented(name) => {
                return Ok(self.emit_unimplemented_native_stdlib(name, unwind));
            }
        };
        let mut rt_args = vec![RtArg::Mutator; opnds.len()];
        let mut consts: Vec<(i64, ir::Value)> = Vec::new();
        for phase in Opnd::PHASES {
            for (slot, &opnd) in rt_args.iter_mut().zip(opnds) {
                if opnd.phase() != phase {
                    continue;
                }
                *slot = match opnd {
                    Opnd::M => RtArg::Mutator,
                    Opnd::V(i) => RtArg::Val(args[i]),
                    Opnd::I(i) => RtArg::Raw(self.unpack_known_scalar(args[i])),
                    Opnd::IOr0(i) => RtArg::Raw(match args.get(i) {
                        Some(&a) => self.unpack_known_scalar(a),
                        None => self.builder.ins().iconst(types::I64, 0),
                    }),
                    Opnd::VOr0(i) => RtArg::Val(match args.get(i) {
                        Some(&a) => a,
                        None => {
                            let z = self.builder.ins().iconst(types::I64, 0);
                            self.scalar_val(ScalarAbi::Int, z)
                        }
                    }),
                    Opnd::TypeArg | Opnd::LateTypeArg => match type_args.first() {
                        Some(&ta) => RtArg::Payload(ta),
                        None => RtArg::Raw(self.load_type_ptr(&TypeKey::Unknown)),
                    },
                    Opnd::Class(ty) => RtArg::Raw(
                        self.load_optional_meta_ptr(MetaTable::Class, self.reach.lang.named(ty)),
                    ),
                    Opnd::Enum(ty) => RtArg::Raw(
                        self.load_optional_meta_ptr(MetaTable::Enum, self.reach.lang.named(ty)),
                    ),
                    Opnd::OrderingEnum => RtArg::Raw(self.load_optional_meta_ptr(
                        MetaTable::Enum,
                        self.reach.lang.well_known(WellKnownType::OrderingEnum),
                    )),
                    Opnd::Iface(ty, _) => {
                        RtArg::Raw(self.load_optional_meta_ptr(
                            MetaTable::Interface,
                            self.reach.lang.named(ty),
                        ))
                    }
                    Opnd::DefaultHasher => RtArg::Raw(self.load_optional_meta_ptr(
                        MetaTable::Interface,
                        self.reach.lang.named(NamedType::Hasher),
                    )),
                    Opnd::BinaryOps => {
                        let slot = explicit_slot(self.builder, 80, 3);
                        let table = self.builder.ins().stack_addr(types::I64, slot, 0);
                        for (i, (ty, _)) in BINARY_OPS.into_iter().enumerate() {
                            let ptr = self.load_optional_meta_ptr(
                                MetaTable::Interface,
                                self.reach.lang.named(ty),
                            );
                            let offset = off(i * 8);
                            self.builder
                                .ins()
                                .store(MemFlagsData::trusted(), ptr, table, offset);
                        }
                        RtArg::Raw(table)
                    }
                    Opnd::DestListElemTy => RtArg::Payload(self.eval_dest_list_elem_type_val(
                        dest_place,
                        true,
                        "AllocHeapOp::ArrayFilled",
                    )?),
                    Opnd::K(_) | Opnd::Shielded => {
                        let k = match opnd {
                            Opnd::K(k) => k,
                            _ => i64::from(self.current_block_shielded),
                        };
                        let v = match consts.iter().find(|(c, _)| *c == k) {
                            Some(&(_, v)) => v,
                            None => {
                                let v = self.builder.ins().iconst(types::I64, k);
                                consts.push((k, v));
                                v
                            }
                        };
                        RtArg::Raw(v)
                    }
                };
            }
        }

        let spec = self.symbols.runtime.get(rt);
        let called = self.call_rt_spec(spec, &rt_args);
        if spec.ret == RtRet::Resumable {
            self.emit_exception_check(unwind);
        }
        if check == ExcCheck::BeforeBox {
            self.emit_exception_check(unwind);
        }
        let val = self.box_called(called);
        if check == ExcCheck::AfterBox {
            self.emit_exception_check(unwind);
        }
        Ok(val)
    }

    /// Cold helper raising `ChannelClosed`, `ChannelEmpty`, or `baml.errors.Timeout`
    /// so the receive hot path stays zero-allocation with zero payload-type collision.
    fn emit_channel_throw_recv_err(
        &mut self,
        status: ir::Value,
        err_ty: Option<NamedType>,
        duration: Option<GcVal>,
        unwind: Option<ValidUnwindTarget>,
    ) {
        let closed_cls = self.load_optional_meta_ptr(
            MetaTable::Class,
            self.reach.lang.named(NamedType::ChannelClosed),
        );
        let err_cls = match err_ty {
            Some(ty) => self.load_optional_meta_ptr(MetaTable::Class, self.reach.lang.named(ty)),
            None => self.builder.ins().iconst(types::I64, 0),
        };
        let dur_val = duration.unwrap_or_else(|| self.null_val());
        self.call_rt_checked(
            |r| &r.channel_throw_recv_err,
            &[
                RtArg::Mutator,
                RtArg::Raw(status),
                RtArg::Raw(closed_cls),
                RtArg::Raw(err_cls),
                RtArg::Val(dur_val),
            ],
            unwind,
        );
    }

    /// Lowers non-blocking `channel_try_recv(ch)` returning `T` directly on success
    /// or throwing `ChannelEmpty` / `ChannelClosed` on the cold error path.
    fn lower_channel_try_recv(&mut self, ch: GcVal, unwind: Option<ValidUnwindTarget>) -> GcVal {
        let out_slot = explicit_slot(self.builder, VALUE_SIZE, 4);
        let out_ptr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let status = self.call_rt(
            |r| &r.channel_try_recv_fast,
            &[RtArg::Mutator, RtArg::Val(ch), RtArg::Raw(out_ptr)],
        );
        let fast_val = self.no_safepoint(|ns| ns.load_value_at(out_ptr, 0));

        let err_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.set_cold_block(err_bb);
        let merge_res = self.append_gc_block_param(merge_bb);

        let is_ok = self.builder.ins().icmp_imm_s(IntCC::Equal, status, 0);
        self.builder
            .ins()
            .brif(is_ok, merge_bb, &[fast_val.as_block_arg()], err_bb, &[]);

        self.builder.switch_to_block(err_bb);
        self.builder.seal_block(err_bb);
        self.emit_channel_throw_recv_err(status, Some(NamedType::ChannelEmpty), None, unwind);
        let null_res = self.null_val();
        self.builder
            .ins()
            .jump(merge_bb, &[null_res.as_block_arg()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.seal_block(merge_bb);
        merge_res
    }

    /// Emits `park_bb` for both `channel_send` (`send_val = Some(v)`) and
    /// `channel_recv*` (`send_val = None`), routing targets without green-thread
    /// stack switching cleanly to `baml_rt_channel_wait_unsupported`.
    #[allow(clippy::too_many_arguments)]
    fn emit_channel_park_block(
        &mut self,
        ch: GcVal,
        send_val: Option<GcVal>,
        deadline: ir::Value,
        unwind: Option<ValidUnwindTarget>,
        park_bb: ir::Block,
        merge_bb: ir::Block,
        recv_err_bb: Option<ir::Block>,
    ) {
        self.builder.switch_to_block(park_bb);
        self.builder.seal_block(park_bb);
        if !self.symbols.supports_stack_switch {
            self.call_rt_checked(|r| &r.channel_wait_unsupported, &[RtArg::Mutator], unwind);
            let null_res = self.null_val();
            self.builder
                .ins()
                .jump(merge_bb, &[null_res.as_block_arg()]);
            return;
        }
        let is_send = i64::from(send_val.is_some());
        let arg_val = send_val.unwrap_or_else(|| self.null_val());
        let flags_val = is_send | (i64::from(self.current_block_shielded) << 1);
        let flags_imm = self.builder.ins().iconst(types::I64, flags_val);
        let slow_res = self.call_rt_checked(
            |r| &r.channel_wait,
            &[
                RtArg::Val(arg_val),
                RtArg::Payload(ch),
                RtArg::Raw(flags_imm),
                RtArg::Raw(deadline),
            ],
            unwind,
        );
        if let Some(err_bb) = recv_err_bb {
            let wait_status = self.call_rt(|r| &r.channel_last_status, &[RtArg::Mutator]);
            let wait_ok = self.builder.ins().icmp_imm_s(IntCC::Equal, wait_status, 0);
            self.builder.ins().brif(
                wait_ok,
                merge_bb,
                &[slow_res.as_block_arg()],
                err_bb,
                &[ir::BlockArg::Value(wait_status)],
            );
        } else {
            self.builder
                .ins()
                .jump(merge_bb, &[slow_res.as_block_arg()]);
        }
    }

    /// Lowers suspending `channel_send(ch, val, timeout_ns)` with a zero-switch fast
    /// path and cold `PARK_OP_CHANNEL_WAIT` slow path.
    fn lower_channel_send(
        &mut self,
        ch: GcVal,
        v: GcVal,
        timeout_ns: GcVal,
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        let slow_bb = self.builder.create_block();
        let park_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.set_cold_block(slow_bb);
        self.builder.set_cold_block(park_bb);
        let merge_res = self.append_gc_block_param(merge_bb);

        let fast_status = self.call_rt(
            |r| &r.channel_try_send_fast,
            &[RtArg::Mutator, RtArg::Val(ch), RtArg::Val(v)],
        );
        let fast_val = self.scalar_val(ScalarAbi::Int, fast_status);
        let would_block = self.builder.ins().icmp_imm_s(IntCC::Equal, fast_status, 1);
        self.builder.ins().brif(
            would_block,
            slow_bb,
            &[],
            merge_bb,
            &[fast_val.as_block_arg()],
        );

        self.builder.switch_to_block(slow_bb);
        self.builder.seal_block(slow_bb);
        let deadline = self.call_rt(|r| &r.channel_deadline_ns, &[RtArg::Val(timeout_ns)]);
        let is_non_pos = self.builder.ins().icmp_imm_s(IntCC::Equal, deadline, 0);
        self.builder.ins().brif(
            is_non_pos,
            merge_bb,
            &[fast_val.as_block_arg()],
            park_bb,
            &[],
        );

        self.emit_channel_park_block(ch, Some(v), deadline, unwind, park_bb, merge_bb, None);

        self.builder.switch_to_block(merge_bb);
        self.builder.seal_block(merge_bb);
        merge_res
    }

    /// Lowers suspending `channel_recv(ch)` (`timeout = None`) and
    /// `channel_recv_timeout(ch, timeout_ns, duration)` (`timeout = Some(...)`).
    fn lower_channel_recv(
        &mut self,
        ch: GcVal,
        timeout: Option<(GcVal, GcVal)>,
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        let not_ok_bb = self.builder.create_block();
        let slow_bb = self.builder.create_block();
        let park_bb = self.builder.create_block();
        let err_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.set_cold_block(not_ok_bb);
        self.builder.set_cold_block(slow_bb);
        self.builder.set_cold_block(park_bb);
        self.builder.set_cold_block(err_bb);
        let err_status_param = self.builder.append_block_param(err_bb, types::I64);
        let merge_res = self.append_gc_block_param(merge_bb);

        let out_slot = explicit_slot(self.builder, VALUE_SIZE, 4);
        let out_ptr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let fast_status = self.call_rt(
            |r| &r.channel_try_recv_fast,
            &[RtArg::Mutator, RtArg::Val(ch), RtArg::Raw(out_ptr)],
        );
        let fast_val = self.no_safepoint(|ns| ns.load_value_at(out_ptr, 0));

        let is_ok = self.builder.ins().icmp_imm_s(IntCC::Equal, fast_status, 0);
        self.builder
            .ins()
            .brif(is_ok, merge_bb, &[fast_val.as_block_arg()], not_ok_bb, &[]);

        self.builder.switch_to_block(not_ok_bb);
        self.builder.seal_block(not_ok_bb);
        let is_closed = self.builder.ins().icmp_imm_s(IntCC::Equal, fast_status, 2);
        self.builder.ins().brif(
            is_closed,
            err_bb,
            &[ir::BlockArg::Value(fast_status)],
            slow_bb,
            &[],
        );

        self.builder.switch_to_block(slow_bb);
        self.builder.seal_block(slow_bb);
        let deadline = if let Some((timeout_ns, _)) = timeout {
            let dl = self.call_rt(|r| &r.channel_deadline_ns, &[RtArg::Val(timeout_ns)]);
            let is_non_pos = self.builder.ins().icmp_imm_s(IntCC::Equal, dl, 0);
            self.builder.ins().brif(
                is_non_pos,
                err_bb,
                &[ir::BlockArg::Value(fast_status)],
                park_bb,
                &[],
            );
            dl
        } else {
            let inf = self.builder.ins().iconst(types::I64, -1);
            self.builder.ins().jump(park_bb, &[]);
            inf
        };

        self.emit_channel_park_block(ch, None, deadline, unwind, park_bb, merge_bb, Some(err_bb));

        self.builder.switch_to_block(err_bb);
        self.builder.seal_block(err_bb);
        let (err_ty, dur) = match timeout {
            Some((_, d)) => (Some(NamedType::Timeout), Some(d)),
            None => (None, None),
        };
        self.emit_channel_throw_recv_err(err_status_param, err_ty, dur, unwind);
        let null_res = self.null_val();
        self.builder
            .ins()
            .jump(merge_bb, &[null_res.as_block_arg()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.seal_block(merge_bb);
        merge_res
    }

    /// Lowers a direct call to a BEP-092 `rust function` (bare scalar C ABI,
    /// marshaled `(ctx, argv, out)` sync / `//rust:allow_object_writes` ABI, or direct-poll
    /// `(ctx, argv) -> *mut c_void` `//rust:async` ABI).
    fn lower_bep092_rust_call(
        &mut self,
        spec: &Bep092RustFnSpec,
        type_arg_vals: &[GcVal],
        eval_args: &[GcVal],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let rt = &self.symbols.bep092_rust_funcs[&spec.fid];
        let (type_arity, return_type) = match &spec.abi {
            RustCallAbi::BareScalar {
                params,
                catch_unwind,
                ..
            } => {
                let mut rt_args = Vec::with_capacity(params.len() + usize::from(*catch_unwind));
                if *catch_unwind {
                    rt_args.push(RtArg::Mutator);
                }
                for (i, &kind) in params.iter().enumerate() {
                    let av = eval_args.get(i).copied().ok_or_else(|| {
                        self.unsupported(
                            "Bep092RustCall",
                            format!(
                                "missing argument {i} for bare-scalar rust fn `{}`",
                                spec.symbol_name
                            ),
                        )
                    })?;
                    let pay = self.unpack_known_scalar(av);
                    rt_args.push(RtArg::Raw(kind.unbox_payload(self.builder, pay)));
                }
                let called = self.call_rt_spec(rt, &rt_args);
                let res = self.box_called(called);
                if *catch_unwind {
                    self.emit_exception_check(unwind);
                }
                return Ok(res);
            }
            RustCallAbi::MarshaledSync {
                type_arity,
                return_type,
            }
            | RustCallAbi::Async {
                type_arity,
                return_type,
            } => (*type_arity, return_type.as_ref()),
        };
        // `argv` is `[args..., type_args..., return_type?]`, spilled right
        // before the call.
        let targs = self.padded_type_args(
            "Bep092TypeArgs",
            &spec.symbol_name,
            type_arity,
            type_arity,
            type_arg_vals,
        )?;
        let return_type = return_type.map(|ty| self.eval_callee_ty_template(ty, &targs));
        let argv = [eval_args, &targs, return_type.as_slice()].concat();
        let args = [RtArg::Mutator, RtArg::ValSlice(&argv)];
        if let RustCallAbi::MarshaledSync { .. } = spec.abi {
            let called = self.call_rt_spec(rt, &args);
            let res = self.box_called(called);
            self.emit_exception_check(unwind);
            return Ok(res);
        }
        let Called::Val(LoweredVal::Int(op_ptr)) = self.call_rt_spec(rt, &args) else {
            unreachable!("an async rust function returns its operation pointer")
        };
        self.emit_exception_check(unwind);

        // Optimistic immediate-completion fast path: if the start shim completed
        // synchronously (e.g., ready non-blocking `TcpStream._write_some` or
        // keep-alive `TcpStream._read`), it writes the result to
        // `worker.ext.async_fast_result` and returns null `op_ptr`, bypassing
        // `baml_rt_async_await` and `SwitchFrame` entirely!
        let fast_blk = self.builder.create_block();
        let slow_blk = self.builder.create_block();
        let done_blk = self.builder.create_block();
        let done_res = self.append_gc_block_param(done_blk);

        self.builder
            .ins()
            .brif(op_ptr, slow_blk, &[], fast_blk, &[]);

        self.builder.switch_to_block(fast_blk);
        self.builder.seal_block(fast_blk);
        let null_val = self.null_val();
        let fast_off = off(OS_WORKER_ASYNC_FAST_RESULT_OFFSET);
        let fast_val = self.no_safepoint(|ns| {
            let w = ns.mutator();
            let fv = ns.load_value_at(w, fast_off);
            ns.store_value_at(w, fast_off, null_val);
            fv
        });
        self.builder
            .ins()
            .jump(done_blk, &[fast_val.as_block_arg()]);

        self.builder.switch_to_block(slow_blk);
        self.builder.seal_block(slow_blk);
        // Single stack-safe naked call: immediately switches to `OSWorker.scheduler_sp`
        // (8 MiB OS stack) BEFORE polling the Rust `Future` so `BexTaskStack` stays
        // 100% free of Rust frames and re-polls directly on `scheduler_sp` across wakeups!
        let shielded = self.shielded_flag();
        let res_val = self.call_rt_checked(
            |r| {
                r.async_await
                    .as_ref()
                    .expect("async_await declared when an async rust function is reachable")
            },
            &[RtArg::Raw(op_ptr), RtArg::Raw(shielded)],
            unwind,
        );
        self.builder.ins().jump(done_blk, &[res_val.as_block_arg()]);

        self.builder.switch_to_block(done_blk);
        self.builder.seal_block(done_blk);
        Ok(done_res)
    }
}

/// What a `Terminator::Spawn` spawns.
#[derive(Clone, Copy)]
enum SpawnSource<'p> {
    Plan(&'p Operand),
    Closure(&'p PlainSpawnMatch),
}

// ============================================================================
// Parameterized-Class Union Switch Helpers (`TypeObject::canonical_id`)
// ============================================================================

/// One arm of a collapsed same-class generic-arg switch (`C<T_0> | C<T_1> | ...`).
struct TypeArgSwitchArm {
    canon_id: i64,
    arg_templates: Box<[TyTemplate]>,
    then_block: BlockId,
    narrow_dest: Option<Local>,
}

/// Collapsed chain of `TypeTest::Class` checks testing the same
/// `(scrut_local, class_id)` across distinct concrete type arguments at
/// `vary_slot`.
struct TypeArgSwitchChain {
    scrut_local: Local,
    class_id: TypeDefId,
    is_rust_class: bool,
    arity: usize,
    vary_slot: usize,
    fixed_slots: Vec<(usize, i64)>,
    head_skip_stmt: Option<usize>,
    arms: Vec<TypeArgSwitchArm>,
    otherwise_block: BlockId,
}

struct TypeArgStep {
    scrut_local: Local,
    class_id: TypeDefId,
    is_rust_class: bool,
    canon_ids: Vec<i64>,
    arg_templates: Box<[TyTemplate]>,
    then_block: BlockId,
    else_block: BlockId,
    narrow_dest: Option<Local>,
    skip_stmt: Option<usize>,
}

impl NoSafepoint<'_, '_> {
    /// Returns an `I8` boolean indicating whether `inst_ptr` carries at least
    /// `arity` inline type-argument slots.
    fn emit_instance_type_arg_count_ge(
        &mut self,
        inst_ptr: ir::Value,
        is_rust_class: bool,
        arity: usize,
    ) -> ir::Value {
        let count_off = if is_rust_class {
            RUST_INSTANCE_TYPE_ARGS_OFFSET
        } else {
            INSTANCE_TYPE_ARGS_OFFSET
        };
        let count16 = self.ins().load(
            types::I16,
            MemFlagsData::trusted(),
            inst_ptr,
            off(count_off),
        );
        let count64 = self.ins().uextend(types::I64, count16);
        self.ins()
            .icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, count64, imm(arity))
    }

    /// Loads type-argument slot `slot_idx` from `inst_ptr` along with an `I8`
    /// validity flag confirming the slot holds a non-null `TypeObject` pointer
    /// (and `TAG_OBJ_TYPE` header for boxed BAML instance slots).
    fn load_checked_instance_type_arg_ptr(
        &mut self,
        inst_ptr: ir::Value,
        is_rust_class: bool,
        slot_idx: usize,
    ) -> (ir::Value, ir::Value) {
        if is_rust_class {
            let ptr = self.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                inst_ptr,
                off(RUST_INSTANCE_SLOTS_OFFSET + slot_idx * WORD_SIZE),
            );
            let non_null = self.ins().icmp_imm_s(IntCC::NotEqual, ptr, 0);
            (ptr, non_null)
        } else {
            let slot_base = INSTANCE_SLOTS_OFFSET + slot_idx * VALUE_SIZE;
            let hdr = self.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                inst_ptr,
                off(slot_base + VALUE_HEADER_OFFSET),
            );
            let ptr = self.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                inst_ptr,
                off(slot_base + VALUE_PAYLOAD_OFFSET),
            );
            let is_ty = self
                .ins()
                .icmp_imm_s(IntCC::Equal, hdr, i64::from(TAG_OBJ_TYPE.raw()));
            let non_null = self.ins().icmp_imm_s(IntCC::NotEqual, ptr, 0);
            let ok = self.ins().band(is_ty, non_null);
            (ptr, ok)
        }
    }
}

/// Maps a concrete non-generic nominal or primitive `TyTemplate` to its exact
/// runtime `TypeObject::canonical_id` (matching `bex2_heap_types::fast_type_canonical_id`).
fn fast_template_canonical_id(tmpl: &TyTemplate) -> Option<i64> {
    let raw: u64 = match tmpl {
        TyTemplate::Null => TYPE_CANONICAL_ID_NULL,
        TyTemplate::Bool => TYPE_CANONICAL_ID_BOOL,
        TyTemplate::Int => TYPE_CANONICAL_ID_INT,
        TyTemplate::Float => TYPE_CANONICAL_ID_FLOAT,
        TyTemplate::String => TYPE_CANONICAL_ID_STRING,
        TyTemplate::Uint8Array => TYPE_CANONICAL_ID_UINT8ARRAY,
        TyTemplate::Bigint => TYPE_CANONICAL_ID_BIGINT,
        TyTemplate::Type => TYPE_CANONICAL_ID_TYPE,
        TyTemplate::Class(head, args) if args.is_empty() => {
            let tag = nominal_type_tag(*head);
            if tag >= TYPE_CANONICAL_ID_NOMINAL_MIN {
                tag
            } else {
                return None;
            }
        }
        TyTemplate::Enum(head) => {
            let tag = nominal_type_tag(*head);
            if tag >= TYPE_CANONICAL_ID_NOMINAL_MIN {
                tag
            } else {
                return None;
            }
        }
        _ => return None,
    };
    i64::try_from(raw).ok()
}

fn fast_template_canonical_ids(args: &[TyTemplate]) -> Option<Vec<i64>> {
    if args.is_empty() {
        return None;
    }
    args.iter().map(fast_template_canonical_id).collect()
}

/// Returns `Some(false)` for a standard BAML `InstanceObject`, `Some(true)` for
/// a BEP-092 `RustInstanceObject`, or `None` if `class_id` is not eligible for
/// direct inline type-arg slot loading with `expected_arity`.
fn class_type_args_layout(
    program: &LinkedMirProgram,
    class_id: TypeDefId,
    expected_arity: usize,
) -> Option<bool> {
    if expected_arity == 0 {
        return None;
    }
    match &program.type_def(class_id).1.decl {
        LocalTypeDecl::Class(cd) => {
            if u32::try_from(expected_arity).ok() != Some(cd.generic_param_count)
                || cd.rust_type__vm_only.is_some()
                || cd.media.is_some()
            {
                None
            } else {
                Some(cd.rust.is_some())
            }
        }
        _ => None,
    }
}

fn operand_local_id(op: &Operand) -> Option<Local> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => Some(*l),
        _ => None,
    }
}

/// Extract a single parameterized `TypeTest::Class` dispatch step from `bb_idx`.
/// When `require_pure_continuation` is `true`, no unrelated statements may
/// precede the type test in `bb_idx` so the block can be safely subsumed.
fn extract_type_arg_step(
    program: &LinkedMirProgram,
    body: &MirFunctionBody,
    bb_idx: usize,
    mention_counts: &[usize],
    require_pure_continuation: bool,
) -> Option<TypeArgStep> {
    let bb = &body.blocks[bb_idx];
    let term = bb.terminator.as_ref()?;
    match term {
        Terminator::NarrowBind {
            source,
            test: TypeTest::Class { class, args },
            destination,
            then_block,
            else_block,
        } => {
            if require_pure_continuation
                && bb
                    .statements
                    .iter()
                    .any(|st| !matches!(st.kind, StatementKind::Nop))
            {
                return None;
            }
            let scrut_local = operand_local_id(source)?;
            let is_rust_class = class_type_args_layout(program, *class, args.len())?;
            let canon_ids = fast_template_canonical_ids(args)?;
            Some(TypeArgStep {
                scrut_local,
                class_id: *class,
                is_rust_class,
                canon_ids,
                arg_templates: args.clone().into_boxed_slice(),
                then_block: *then_block,
                else_block: *else_block,
                narrow_dest: Some(*destination),
                skip_stmt: None,
            })
        }
        Terminator::Branch {
            condition,
            then_block,
            else_block,
        } => {
            let cond_loc = operand_local_id(condition)?;
            if mention_counts.get(cond_loc.0).copied().unwrap_or(0) != 2 {
                return None;
            }
            let mut last_idx: Option<usize> = None;
            let mut non_nop = 0usize;
            for (si, st) in bb.statements.iter().enumerate() {
                if !matches!(st.kind, StatementKind::Nop) {
                    last_idx = Some(si);
                    non_nop += 1;
                }
            }
            let last_idx = last_idx?;
            if require_pure_continuation && non_nop != 1 {
                return None;
            }
            match &bb.statements[last_idx].kind {
                StatementKind::Assign {
                    destination: Place::Local(dst),
                    value:
                        Rvalue::IsType {
                            operand,
                            test: TypeTest::Class { class, args },
                        },
                } if *dst == cond_loc => {
                    let scrut_local = operand_local_id(operand)?;
                    if scrut_local == cond_loc {
                        return None;
                    }
                    let is_rust_class = class_type_args_layout(program, *class, args.len())?;
                    let canon_ids = fast_template_canonical_ids(args)?;
                    Some(TypeArgStep {
                        scrut_local,
                        class_id: *class,
                        is_rust_class,
                        canon_ids,
                        arg_templates: args.clone().into_boxed_slice(),
                        then_block: *then_block,
                        else_block: *else_block,
                        narrow_dest: None,
                        skip_stmt: Some(last_idx),
                    })
                }
                _ => None,
            }
        }
        _ => None,
    }
}
