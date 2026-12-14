//! The runtime import table: every `baml_rt_*` function that compiled code
//! calls, with its signature and its effects.
//!
//! [`RUNTIME_IMPORTS`] is the single source of truth for both backends. Each
//! entry has a stable identifier ([`RtImport`]), the exported symbol name, the
//! parameter and result types in a backend-neutral vocabulary ([`AbiType`]),
//! and [`Effects`] flags that tell the backend what must happen around the
//! call:
//!
//! | Flag | Meaning | What the caller must do |
//! |---|---|---|
//! | [`Effects::COLLECTS`] | May allocate, run a collection, or otherwise move heap objects. | Make every live `Value` visible to the collector, and reload derived pointers after the call. |
//! | [`Effects::THROWS`] | May leave a pending exception on the worker. | Test `worker.has_exception` after the call and unwind if set. |
//! | [`Effects::SUSPENDS`] | May suspend the current task and resume it later. | Treat the call as a suspension point. |
//! | [`Effects::CALLS_BAML`] | A resumable `*_start` operation or `driver_resume`: returns an `i8` step status and may ask the caller to call a BAML function through the `HookStepOut` protocol. | Run the step loop; the BAML function it calls may itself suspend. |
//!
//! The table is ordered: the native backend declares imports in exactly this
//! order, which keeps its object files byte-for-byte stable.
//!
//! BEP-092 `rust function` entry points are not in this table. They are
//! per-program and described by [`crate::reach::Bep092CallAbi`].

/// Parameter and result types of runtime imports.
///
/// The types are backend-neutral. The native backend lowers `Ptr`, `Usize`,
/// and `I64` to `i64`, and `Value` to two `i64`s. A wasm32 backend lowers
/// `Ptr` and `Usize` to `i32`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AbiType {
    /// A data or function pointer (`*mut OSWorker`, `*mut Value`, `*const
    /// TypeObject`, a trampoline address, and so on).
    Ptr,
    /// A pointer-sized integer (`usize`): counts and indices that the runtime
    /// declares as `usize`.
    Usize,
    /// A 64-bit integer.
    I64,
    /// A 32-bit integer.
    I32,
    /// An 8-bit integer: a `bool`, a `u8` code, or a step status. The native
    /// backend zero-extends it across the C ABI.
    I8,
    /// A 64-bit float.
    F64,
    /// A BAML `Value` passed by value as its header word followed by its
    /// payload word. Each backend lowers the pair its own way.
    Value,
}

/// Effects of a runtime import. See the module documentation for what each
/// flag requires of the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Effects(u8);

impl Effects {
    /// No effects: the import never allocates, never throws, and never
    /// suspends.
    pub const NONE: Self = Self(0);
    /// May allocate or collect garbage.
    pub const COLLECTS: Self = Self(1);
    /// May leave a pending exception.
    pub const THROWS: Self = Self(1 << 1);
    /// May suspend the current task.
    pub const SUSPENDS: Self = Self(1 << 2);
    /// May call back into BAML through the resumable step protocol.
    pub const CALLS_BAML: Self = Self(1 << 3);

    /// Returns the union of `self` and `other`.
    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` if every flag in `other` is set in `self`.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// See [`Effects::COLLECTS`].
    pub const fn may_collect(self) -> bool {
        self.contains(Self::COLLECTS)
    }

    /// See [`Effects::THROWS`].
    pub const fn may_throw(self) -> bool {
        self.contains(Self::THROWS)
    }

    /// See [`Effects::SUSPENDS`].
    pub const fn may_suspend(self) -> bool {
        self.contains(Self::SUSPENDS)
    }

    /// See [`Effects::CALLS_BAML`].
    pub const fn calls_baml(self) -> bool {
        self.contains(Self::CALLS_BAML)
    }
}

/// When a backend declares an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Availability {
    /// Declared for every program.
    Always,
    /// Declared only when [`crate::reach::ReachableSet::needs_native_async`]
    /// is set (a reachable BEP-092 async `rust function`).
    NativeAsync,
    /// The process entry point of a packed native executable. Only the
    /// generated C `main` calls it; compiled BAML code never does.
    PackMain,
}

/// One runtime import.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeImport {
    /// Stable identifier. `RUNTIME_IMPORTS[id as usize].id == id`.
    pub id: RtImport,
    /// Exported symbol name in the runtime.
    pub symbol: &'static str,
    /// Parameter types in order.
    pub params: &'static [AbiType],
    /// Result types in order. Empty for `()`.
    pub results: &'static [AbiType],
    /// What the call may do.
    pub effects: Effects,
    /// When a backend declares the import.
    pub availability: Availability,
}

impl RuntimeImport {
    /// Returns `true` if compiled code must treat a call to this import as a
    /// safepoint: it may collect garbage or suspend the task.
    pub const fn is_safepoint(&self) -> bool {
        self.effects.may_collect() || self.effects.may_suspend()
    }

    /// Returns `true` if the import may collect garbage while a Rust frame is
    /// on the task's stack, without switching away from it. The native backend
    /// wraps exactly these imports in anchor stubs, which publish the caller's
    /// frame to the stack walker. Suspending imports are excluded: the native
    /// backend calls them directly so the scheduler switch happens immediately
    /// below the compiled frame.
    pub const fn collects_in_place(&self) -> bool {
        self.effects.may_collect() && !self.effects.may_suspend()
    }
}

impl RtImport {
    /// Returns this import's table entry.
    pub const fn entry(self) -> &'static RuntimeImport {
        &RUNTIME_IMPORTS[self as usize]
    }

    /// Returns this import's symbol name.
    pub const fn symbol(self) -> &'static str {
        self.entry().symbol
    }

    /// Returns this import's effects.
    pub const fn effects(self) -> Effects {
        self.entry().effects
    }
}

const GC: Effects = Effects::COLLECTS;
const GC_THROW: Effects = Effects::COLLECTS.with(Effects::THROWS);
const SUSPEND: Effects = Effects::COLLECTS.with(Effects::SUSPENDS);
const SUSPEND_THROW: Effects = SUSPEND.with(Effects::THROWS);
const RESUMABLE: Effects = GC_THROW.with(Effects::CALLS_BAML);
const ENTRY: Effects = RESUMABLE.with(Effects::SUSPENDS);
const NONE: Effects = Effects::NONE;

macro_rules! runtime_imports {
    ($(
        $(#[$meta:meta])*
        $variant:ident = $symbol:literal ( $($param:ident),* ) -> ( $($result:ident),* ),
            $effects:expr, $availability:ident;
    )*) => {
        /// Stable identifier of a runtime import. The discriminant is the
        /// entry's index in [`RUNTIME_IMPORTS`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum RtImport {
            $( $(#[$meta])* $variant, )*
        }

        /// Every runtime import, in declaration order.
        pub const RUNTIME_IMPORTS: &[RuntimeImport] = &[
            $(
                RuntimeImport {
                    id: RtImport::$variant,
                    symbol: $symbol,
                    params: &[$(AbiType::$param),*],
                    results: &[$(AbiType::$result),*],
                    effects: $effects,
                    availability: Availability::$availability,
                },
            )*
        ];
    };
}

runtime_imports! {
    // Scheduler suspension stubs. They switch to the scheduler stack, so they
    // take no worker argument; the trailing `Usize` is the caller's static
    // shielded flag.
    /// Yields to the scheduler (preemption).
    YieldTask = "baml_rt_yield" () -> (), SUSPEND, Always;
    /// Awaits a pending future: `(future, shielded) -> value`.
    AwaitSlow = "baml_rt_await_slow" (Value, Usize) -> (Value), SUSPEND_THROW, Always;
    /// Awaits the first of an array of futures.
    AwaitAny = "baml_rt_await_any" (Value, Usize) -> (Value), SUSPEND_THROW, Always;
    /// Sleeps for a duration value.
    Sleep = "baml_rt_sleep" (Value, Usize) -> (Value), SUSPEND_THROW, Always;
    /// Runs a full collection on the scheduler stack.
    CollectGarbage = "baml_rt_collect_garbage" (Usize) -> (), SUSPEND_THROW, Always;
    /// Waits on a `sync` atomic ticket.
    SyncAtomicWait = "baml_rt_sync_atomic_wait" (Value, Usize) -> (Value), SUSPEND_THROW, Always;
    /// Waits for a semaphore permit.
    SemaphoreWaitPermit = "baml_rt_semaphore_wait_permit" (Value, Usize) -> (Value),
        SUSPEND_THROW, Always;

    /// Raises `NotImplemented` for a builtin with no native implementation.
    UnimplementedNativeStdlib = "baml_rt_unimplemented_native_stdlib" (Ptr, Ptr, Usize, Ptr) -> (),
        GC_THROW, Always;
    /// Drives a BEP-092 async operation to completion: `(op, shielded) -> value`.
    AsyncAwait = "baml_rt_async_await" (Ptr, Usize) -> (Value), SUSPEND_THROW, NativeAsync;

    /// Builds the runtime's static objects from the metadata blob. Called once
    /// by `baml_program_init` before any BAML code runs; it roots its own
    /// allocations explicitly.
    InitStaticMetadata = "baml_rt_init_static_metadata" (Ptr, Ptr, Usize, Ptr, Usize, Ptr) -> (),
        NONE, Always;
    Alloc = "baml_rt_alloc" (Ptr, Usize) -> (Ptr), GC, Always;
    AllocInstance = "baml_rt_alloc_instance" (Ptr, Ptr, Ptr) -> (), GC, Always;
    AllocString = "baml_rt_alloc_string" (Ptr, Ptr, Usize, Ptr) -> (), GC, Always;
    AllocArray = "baml_rt_alloc_array" (Ptr, Usize, Ptr, Ptr) -> (), GC, Always;
    AllocMap = "baml_rt_alloc_map" (Ptr, Usize, Ptr, Ptr, Ptr) -> (), GC, Always;
    AllocTuple = "baml_rt_alloc_tuple" (Ptr, Ptr, Ptr, Usize, Ptr) -> (), GC, Always;
    AllocClosure = "baml_rt_alloc_closure" (Ptr, Ptr, Ptr, I64, Ptr, Usize, Ptr, Usize, Ptr) -> (),
        GC, Always;
    AllocCell = "baml_rt_alloc_cell" (Ptr, Value, Ptr) -> (), GC, Always;
    AllocBoundMethod = "baml_rt_alloc_bound_method" (Ptr, Ptr, Ptr, I64, Value, Ptr) -> (),
        GC, Always;
    /// Prologue slow path: returns nonzero when the task should yield; raises
    /// `StackOverflow` when the stack limit is really exceeded.
    SafepointOrOverflow = "baml_rt_safepoint_or_overflow" (Ptr) -> (I8), GC_THROW, Always;
    /// Back-edge slow path: returns nonzero when the task should yield.
    SafepointPoll = "baml_rt_safepoint_poll" (Ptr) -> (I8), GC, Always;
    /// Continues a resumable operation after the BAML function it requested
    /// returns: `(worker, state, roots, ret, step) -> status`.
    DriverResume = "baml_rt_driver_resume" (Ptr, Value, Value, Value, Ptr) -> (I8),
        RESUMABLE, Always;

    StringConcat = "baml_rt_string_concat" (Ptr, Value, Value, Ptr) -> (), GC, Always;
    StringLen = "baml_rt_string_len" (Value) -> (I64), NONE, Always;
    StringByteLen = "baml_rt_string_byte_len" (Value) -> (I64), NONE, Always;
    StringSlice = "baml_rt_string_slice" (Ptr, Value, I64, I64, Ptr) -> (), GC, Always;
    StringChars = "baml_rt_string_chars" (Ptr, Value, Ptr) -> (), GC, Always;
    StringEq = "baml_rt_string_eq" (Value, Value) -> (I8), NONE, Always;
    StringCmp = "baml_rt_string_cmp" (Value, Value) -> (I64), NONE, Always;
    StringToUtf8 = "baml_rt_string_to_utf8" (Ptr, Value, Ptr) -> (), GC, Always;
    StringFromUtf8 = "baml_rt_string_from_utf8" (Ptr, Value, Ptr) -> (), GC_THROW, Always;
    ValueToString = "baml_rt_value_to_string_start" (Ptr, Value, Ptr) -> (I8), RESUMABLE, Always;
    ValueToStringDefault = "baml_rt_value_to_string_default_start" (Ptr, Value, Ptr) -> (I8),
        RESUMABLE, Always;
    StackTraceToString = "baml_rt_stack_trace_to_string" (Ptr, Value, Ptr) -> (), GC_THROW, Always;
    ErrorContextToString = "baml_rt_error_context_to_string_start" (Ptr, Value, Ptr) -> (I8),
        RESUMABLE, Always;

    BytesFromRaw = "baml_rt_bytes_from_raw" (Ptr, Ptr, Usize, Ptr) -> (), GC, Always;
    BytesZeroes = "baml_rt_bytes_zeroes" (Ptr, I64, Ptr) -> (), GC_THROW, Always;
    BytesConcat = "baml_rt_bytes_concat" (Ptr, Value, Value, Ptr) -> (), GC, Always;
    BytesSlice = "baml_rt_bytes_slice" (Ptr, Value, I64, I64, Ptr) -> (), GC, Always;
    BytesToStringLossy = "baml_rt_bytes_to_string_lossy" (Ptr, Value, Ptr) -> (), GC, Always;
    BytesSort = "baml_rt_bytes_sort" (Ptr, Value) -> (), GC, Always;

    ArrayGet = "baml_rt_array_get" (Ptr, Value, I64, Ptr) -> (), GC_THROW, Always;
    ArraySet = "baml_rt_array_set" (Ptr, Value, I64, Value) -> (), GC_THROW, Always;
    ArrayPush = "baml_rt_array_push" (Ptr, Value, Value) -> (I64), GC, Always;
    TaskReport = "baml_rt_task_report" (Ptr) -> (), GC_THROW, Always;
    TaskStack = "baml_rt_task_stack" (Ptr) -> (), GC_THROW, Always;
    ArrayPop = "baml_rt_array_pop" (Ptr, Value, Ptr) -> (), GC, Always;
    ArrayClear = "baml_rt_array_clear" (Ptr, Value) -> (), GC, Always;
    ArraySlice = "baml_rt_array_slice" (Ptr, Value, I64, I64, Ptr) -> (), GC, Always;
    ArrayJoin = "baml_rt_array_join_start" (Ptr, Value, Value, Ptr) -> (I8), RESUMABLE, Always;
    ArrayReverse = "baml_rt_array_reverse" (Ptr, Value, Ptr) -> (), GC, Always;
    ArrayConcat = "baml_rt_array_concat" (Ptr, Value, Value, Ptr) -> (), GC, Always;
    ArrayFilled = "baml_rt_array_filled" (Ptr, I64, Value, Ptr, Ptr) -> (), GC, Always;
    ArrayIsPrimitive = "baml_rt_array_is_primitive" (Value) -> (I64), NONE, Always;
    CleanupBegin = "baml_rt_cleanup_begin" (Value) -> (I64), NONE, Always;
    ArrayPrimitiveSort = "baml_rt_array_primitive_sort" (Ptr, Value, Ptr) -> (), GC_THROW, Always;
    ArrayRemoveAt = "baml_rt_array_remove_at" (Ptr, Value, I64, Ptr) -> (), GC, Always;
    ArrayInsert = "baml_rt_array_insert" (Ptr, Value, Value, I64) -> (I64), GC_THROW, Always;
    ArraySplice = "baml_rt_array_splice" (Ptr, Value, I64, I64, Value) -> (), GC_THROW, Always;

    MapHas = "baml_rt_map_has_start" (Ptr, Value, Value, Ptr) -> (I8), RESUMABLE, Always;
    MapGetOrNull = "baml_rt_map_get_or_null_start" (Ptr, Value, Value, Ptr) -> (I8),
        RESUMABLE, Always;
    MapGet = "baml_rt_map_get_start" (Ptr, Value, Value, Ptr) -> (I8), RESUMABLE, Always;
    MapSet = "baml_rt_map_set_start" (Ptr, Value, Value, Value, Ptr) -> (I8), RESUMABLE, Always;
    MapRemove = "baml_rt_map_remove_start" (Ptr, Value, Value, Ptr) -> (I8), RESUMABLE, Always;
    MapClear = "baml_rt_map_clear" (Ptr, Value) -> (), GC, Always;
    MapEntries = "baml_rt_map_entries" (Ptr, Value, Ptr) -> (), GC, Always;
    MapEntryAt = "baml_rt_map_entry_at" (Ptr, Value, I64, Ptr) -> (), GC, Always;
    MapGetOrInsert = "baml_rt_map_get_or_insert_start" (Ptr, Value, Value, Value, Ptr) -> (I8),
        RESUMABLE, Always;

    ValueEq = "baml_rt_value_eq_start" (Ptr, Value, Value, Ptr) -> (I8), RESUMABLE, Always;
    CompareStructuralDefault = "baml_rt_compare_structural_default_start"
        (Ptr, Ptr, Ptr, Value, Value, Ptr) -> (I8), RESUMABLE, Always;
    HashStructuralDefault = "baml_rt_hash_structural_default_start"
        (Ptr, Ptr, Ptr, Value, Value, Ptr) -> (I8), RESUMABLE, Always;
    DispatchBinaryOp = "baml_rt_dispatch_binary_op_start" (Ptr, Ptr, I64, Value, Value, Ptr) -> (I8),
        RESUMABLE, Always;
    DeepCopy = "baml_rt_deep_copy" (Ptr, Value, Ptr) -> (), GC_THROW, Always;
    IsTruthy = "baml_rt_is_truthy" (Value) -> (I8), NONE, Always;
    IsType = "baml_rt_is_type" (Ptr, Value, Ptr) -> (I8), NONE, Always;
    EvalTypeTemplate = "baml_rt_eval_type_template" (Ptr, Usize, Ptr, Usize, Ptr) -> (), GC, Always;
    CurrentPackage = "baml_rt_current_package" (Ptr, Usize, Ptr) -> (), GC_THROW, Always;
    /// Returns the callee's trampoline address and writes the argument and
    /// type-argument arrays.
    CallAnyPrepare = "baml_rt_call_any_prepare" (Ptr, Value, Value, Ptr) -> (Ptr),
        GC_THROW, Always;
    /// As `CallAnyPrepare`, for an indirect call whose arguments are remapped
    /// by an encoded `CallLayout` (`reach::encode_call_layout`).
    CallValuePrepare = "baml_rt_call_value_prepare" (Ptr, Value, Ptr, Usize, Ptr, Usize, Ptr)
        -> (Ptr), GC_THROW, Always;
    CallAnyCheckRet = "baml_rt_call_any_check_ret" (Ptr, Value, Value) -> (), GC_THROW, Always;
    AllocRealizedFunc = "baml_rt_alloc_realized_func" (Ptr, Ptr, Ptr, Usize, Ptr) -> (), GC, Always;
    /// Returns the address of the callee's bound type arguments (in the
    /// worker's `call_args`) and writes their count.
    CallableTypeArgs = "baml_rt_callable_type_args" (Ptr, Value, Ptr) -> (Ptr), NONE, Always;
    MakeVirtualFunc = "baml_rt_make_virtual_func"
        (Ptr, Value, Ptr, Ptr, Usize, I32, Ptr, Usize, Ptr) -> (), GC_THROW, Always;
    MakeVirtualBoundMethod = "baml_rt_make_virtual_bound_method"
        (Ptr, Value, Ptr, Ptr, Usize, I32, Ptr, Usize, Ptr) -> (), GC_THROW, Always;
    AllocBoundMethodTyped = "baml_rt_alloc_bound_method_typed" (Ptr, Ptr, Value, Ptr, Usize, I8, Ptr)
        -> (), GC, Always;
    SpecializeCallable = "baml_rt_specialize_callable" (Ptr, Value, Ptr, Usize, Ptr) -> (),
        GC_THROW, Always;
    SatisfiesBound = "baml_rt_satisfies_bound" (Ptr, Value, Value) -> (I8), NONE, Always;
    /// Returns the method's trampoline address and writes its frame type
    /// arguments.
    VirtualResolve = "baml_rt_virtual_resolve"
        (Ptr, Value, Ptr, Ptr, Usize, I32, Ptr, Usize, Ptr) -> (Ptr), GC_THROW, Always;
    VirtualFieldGet = "baml_rt_virtual_field_get" (Ptr, Value, Ptr, I32, Ptr) -> (), GC_THROW, Always;
    VirtualFieldSet = "baml_rt_virtual_field_set" (Ptr, Value, Ptr, I32, Value) -> (),
        GC_THROW, Always;

    /// Always leaves a pending exception.
    Throw = "baml_rt_throw" (Ptr, Value) -> (), GC_THROW, Always;
    /// Always leaves a pending exception.
    Rethrow = "baml_rt_rethrow" (Ptr, Value, Value) -> (), GC_THROW, Always;
    PreserveErrorContext = "baml_rt_preserve_error_context" (Ptr, Value, Value) -> (), NONE, Always;
    /// Raises a runtime panic for a trap code (division by zero and similar);
    /// always leaves a pending exception.
    Trap = "baml_rt_trap" (Ptr, I8, I64, I64) -> (), GC_THROW, Always;

    Eprintln = "baml_rt_eprintln_start" (Ptr, Value, Ptr) -> (I8), RESUMABLE, Always;

    Fmod = "baml_rt_fmod" (F64, F64) -> (F64), NONE, Always;

    JsonParse = "baml_rt_json_parse_start" (Ptr, Value, I64, Ptr, Ptr) -> (I8), RESUMABLE, Always;
    JsonTo = "baml_rt_json_to_start" (Ptr, Value, I64, Ptr, I64, Ptr) -> (I8), RESUMABLE, Always;
    JsonStringify = "baml_rt_json_stringify_start" (Ptr, Value, I64, Value, I64, Ptr) -> (I8),
        RESUMABLE, Always;
    JsonFrom = "baml_rt_json_from_start" (Ptr, Value, I64, I64, I64, Ptr) -> (I8), RESUMABLE, Always;

    BigintFromI64 = "baml_rt_bigint_from_i64" (Ptr, I64, Ptr) -> (), GC, Always;
    BigintFromLeBytes = "baml_rt_bigint_from_le_bytes" (Ptr, Ptr, Usize, Ptr) -> (), GC, Always;
    /// Throws only for multiplication, division, remainder, and shifts; the
    /// backends test for an exception only after those operators.
    BigintBinop = "baml_rt_bigint_binop" (Ptr, I32, Value, Value, Ptr) -> (), GC_THROW, Always;
    BigintCmp = "baml_rt_bigint_cmp" (Value, Value) -> (I64), NONE, Always;
    BigintNeg = "baml_rt_bigint_neg" (Ptr, Value, Ptr) -> (), GC, Always;

    ShieldEnter = "baml_rt_shield_enter" (Ptr) -> (), NONE, Always;
    ShieldExit = "baml_rt_shield_exit" (Ptr) -> (), NONE, Always;

    SpawnClosure = "baml_rt_spawn_closure_typed" (Ptr, Value, Value, Ptr) -> (), GC_THROW, Always;
    /// The third argument packs four `u16` field indices into 64 bits.
    SpawnPlanDirect = "baml_rt_spawn_plan_direct" (Ptr, Value, I64, Ptr) -> (), GC_THROW, Always;

    FutureCancel = "baml_rt_future_cancel" (Ptr, Value) -> (I8), NONE, Always;
    FutureState = "baml_rt_future_state" (Ptr, Ptr, Value, Ptr) -> (), NONE, Always;
    FutureId = "baml_rt_future_id" (Value) -> (I64), NONE, Always;

    CancelTokenNew = "baml_rt_cancel_token_new" (Ptr, Ptr, Ptr) -> (), GC, Always;
    CancelTokenAny = "baml_rt_cancel_token_any" (Ptr, Ptr, Value, Ptr) -> (), GC, Always;
    CancelTokenCancel = "baml_rt_cancel_token_cancel" (Ptr, Value) -> (I64), NONE, Always;
    CancelTokenIsCancelled = "baml_rt_cancel_token_is_cancelled" (Value) -> (I8), NONE, Always;

    SemaphoreNew = "baml_rt_semaphore_new" (Ptr, Ptr, I64, Ptr) -> (), GC_THROW, Always;
    SemaphoreCapacity = "baml_rt_semaphore_capacity" (Value) -> (I64), NONE, Always;
    SemaphoreActiveCount = "baml_rt_semaphore_active_count" (Value) -> (I64), NONE, Always;
    SemaphoreQueuedCount = "baml_rt_semaphore_queued_count" (Value) -> (I64), NONE, Always;
    SemaphoreAdmit = "baml_rt_semaphore_admit_permit" (Ptr, Ptr, Value, Ptr) -> (), GC, Always;
    SemaphoreAdmitted = "baml_rt_semaphore_admitted" (Value) -> (I8), NONE, Always;
    PermitRelease = "baml_rt_permit_release" (Ptr, Value) -> (), NONE, Always;

    SyncHeld = "baml_rt_sync_held" (Ptr, Value, Ptr) -> (), GC, Always;
    SyncEnter = "baml_rt_sync_enter" (Ptr, Value, Ptr) -> (), GC, Always;
    SyncExit = "baml_rt_sync_exit" (Ptr, Value) -> (), NONE, Always;

    /// Process entry point of a packed executable: `(argc, argv,
    /// export_table, pack_dispatch, stack_maps, unwind_table, init_fn,
    /// global_count) -> exit code`. It runs the whole program, so it has every
    /// effect.
    RtMain = "baml_rt_main" (I32, Ptr, Ptr, Ptr, Ptr, Ptr, Ptr, Usize) -> (I32), ENTRY, PackMain;
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn ids_match_table_positions() {
        for (i, imp) in RUNTIME_IMPORTS.iter().enumerate() {
            assert_eq!(imp.id as usize, i, "{:?} is out of place", imp.id);
            assert_eq!(imp.id.entry().symbol, imp.symbol);
        }
    }

    #[test]
    fn symbols_are_unique_runtime_names() {
        let mut seen = HashSet::new();
        for imp in RUNTIME_IMPORTS {
            assert!(imp.symbol.starts_with("baml_rt_"), "{}", imp.symbol);
            assert!(seen.insert(imp.symbol), "duplicate symbol {}", imp.symbol);
        }
    }

    #[test]
    fn effect_classes_are_consistent() {
        for imp in RUNTIME_IMPORTS {
            let e = imp.effects;
            if e.may_suspend() {
                assert!(
                    e.may_collect(),
                    "{} suspends but does not collect",
                    imp.symbol
                );
            }
            if e.calls_baml() && imp.availability != Availability::PackMain {
                assert!(
                    e.may_collect() && e.may_throw(),
                    "{} calls BAML, which may collect and throw",
                    imp.symbol
                );
                assert_eq!(
                    imp.results,
                    &[AbiType::I8],
                    "{} uses the step protocol and returns a status",
                    imp.symbol
                );
            }
        }
    }
}
