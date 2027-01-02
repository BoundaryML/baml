//! Single source of truth for every `baml_rt_*` runtime helper called by
//! compiled AOT code (Cranelift and WebAssembly).
//!
//! Each entry carries:
//! - its [`RtImport`] variant and `snake_case` field name (used by `baml_bcu`'s
//!   `heap_op_table!` and `baml_cranelift`'s `RuntimeFuncs`),
//! - its exported C-ABI symbol name,
//! - backend-neutral parameter/result types ([`AbiType`]) and return convention
//!   ([`RtRet`]),
//! - its [`Effects`] (collects, throws, suspends, calls BAML) and calling route
//!   ([`RtKind`]),
//! - its [`Availability`] (`Always`, `NativeAsync`, `PackMain`, or `Stackless`).

/// Backend-neutral parameter and return types for `baml_rt_*` C-ABI helpers.
///
/// Native 64-bit backends lower `Ptr`, `Usize`, and `I64` to `i64`, and `Value`
/// to two `i64`s. Wasm32 lowers `Ptr` and `Usize` to `i32`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AbiType {
    Ptr,
    Usize,
    I64,
    I32,
    I8,
    F64,
    /// Boxed BAML `Value` passed by value as `(header: u64, payload: u64)`.
    Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RtKind {
    /// May allocate, GC, or call back into BAML (native wraps in an anchor stub).
    Anchored,
    /// Never GCs, suspends, or calls back: called directly, not a safepoint.
    Leaf,
    /// Scheduler suspension stub (`return_to_scheduler` on native, stackless park on wasm).
    Naked,
}

/// Return-shape convention of a runtime helper (`Out`, `Resumable`, and
/// `Prepared` also take a trailing out-pointer parameter in `params`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RtRet {
    Void,
    Int,
    Bool,
    WordBool,
    Float,
    /// Returns a `(header, payload)` `Value` pair (naked scheduler stubs).
    Pair,
    /// Writes a `Value` through the trailing `out: *mut Value` pointer.
    Out,
    /// Returns an `i8` step status and writes `*mut HookStepOut`.
    Resumable,
    /// Returns a `TrampolineFn` pointer and writes `*mut PreparedCallArgs`.
    Prepared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Effects(u8);

impl Effects {
    pub const NONE: Self = Self(0);
    pub const COLLECTS: Self = Self(1);
    pub const THROWS: Self = Self(1 << 1);
    pub const SUSPENDS: Self = Self(1 << 2);
    pub const CALLS_BAML: Self = Self(1 << 3);

    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn may_collect(self) -> bool {
        self.contains(Self::COLLECTS)
    }

    pub const fn may_throw(self) -> bool {
        self.contains(Self::THROWS)
    }

    pub const fn may_suspend(self) -> bool {
        self.contains(Self::SUSPENDS)
    }

    pub const fn calls_baml(self) -> bool {
        self.contains(Self::CALLS_BAML)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Availability {
    Always,
    NativeAsync,
    PackMain,
    /// Entry point of the stackless execution model; wasm only.
    Stackless,
}

#[derive(Debug, Clone, Copy)]
pub struct RuntimeImport {
    pub id: RtImport,
    pub field: &'static str,
    pub symbol: &'static str,
    pub kind: RtKind,
    pub ret: RtRet,
    pub params: &'static [AbiType],
    pub results: &'static [AbiType],
    pub effects: Effects,
    pub availability: Availability,
}

impl RtImport {
    pub const fn entry(self) -> &'static RuntimeImport {
        &RUNTIME_IMPORTS[self as usize]
    }

    pub const fn symbol(self) -> &'static str {
        self.entry().symbol
    }

    pub const fn effects(self) -> Effects {
        self.entry().effects
    }

    pub const fn ret(self) -> RtRet {
        self.entry().ret
    }
}

pub const GC: Effects = Effects::COLLECTS;
pub const GC_THROW: Effects = Effects::COLLECTS.with(Effects::THROWS);
pub const SUSPEND: Effects = Effects::COLLECTS.with(Effects::SUSPENDS);
pub const SUSPEND_THROW: Effects = SUSPEND.with(Effects::THROWS);
pub const RESUMABLE: Effects = GC_THROW.with(Effects::CALLS_BAML);
pub const ENTRY: Effects = RESUMABLE.with(Effects::SUSPENDS);
pub const NONE: Effects = Effects::NONE;

#[macro_export]
macro_rules! with_runtime_imports {
    ($mac:ident) => {
        $mac! {
            YieldTask / yield_task : Naked "baml_rt_yield" () -> () [Void], SUSPEND, Always;
            StackSuspend / stack_suspend : Naked "baml_rt_stack_suspend" () -> () [Void], SUSPEND_THROW, Stackless;
            AwaitSlow / await_slow : Naked "baml_rt_await_slow" (Value, Usize) -> (Value) [Pair], SUSPEND_THROW, Always;
            AwaitAny / await_any : Naked "baml_rt_await_any" (Value, Usize) -> (Value) [Pair], SUSPEND_THROW, Always;
            Sleep / sleep : Naked "baml_rt_sleep" (Value, Usize) -> (Value) [Pair], SUSPEND_THROW, Always;
            CollectGarbage / collect_garbage : Naked "baml_rt_collect_garbage" (Usize) -> () [Void], SUSPEND_THROW, Always;
            SemaphoreWaitPermit / semaphore_wait_permit : Naked "baml_rt_semaphore_wait_permit" (Value, Usize) -> (Value) [Pair], SUSPEND_THROW, Always;
            ChannelWait / channel_wait : Naked "baml_rt_channel_wait" (Value, Usize, Usize, I64) -> (Value) [Pair], SUSPEND_THROW, Always;
            MutexWait / mutex_wait : Naked "baml_rt_mutex_wait" (Value, Usize) -> (Value) [Pair], SUSPEND_THROW, Always;

            UnimplementedNativeStdlib / unimplemented_native_stdlib : Anchored "baml_rt_unimplemented_native_stdlib" (Ptr, Ptr, Usize, Ptr) -> () [Out], GC_THROW, Always;
            AsyncAwait / async_await : Naked "baml_rt_async_await" (Ptr, Usize) -> (Value) [Pair], SUSPEND_THROW, NativeAsync;

            InitStaticMetadata / init_static_metadata : Leaf "baml_rt_init_static_metadata" (Ptr, Ptr, Usize, Ptr, Usize, Ptr) -> () [Void], NONE, Always;
            RegisterFnSymbols / register_fn_symbols : Leaf "baml_rt_register_fn_symbols" (Ptr, Usize) -> () [Void], NONE, Always;
            RegisterDebugInfo / register_debug_info : Leaf "baml_rt_register_debug_info" (Ptr, Usize, Ptr, Usize) -> () [Void], NONE, Always;
            Alloc / alloc : Anchored "baml_rt_alloc" (Ptr, Usize) -> (Ptr) [Int], GC, Always;
            AllocInstance / alloc_instance : Anchored "baml_rt_alloc_instance" (Ptr, Ptr, Ptr) -> () [Out], GC, Always;
            AllocString / alloc_string : Anchored "baml_rt_alloc_string" (Ptr, Ptr, Usize, Ptr) -> () [Out], GC, Always;
            AllocArray / alloc_array : Anchored "baml_rt_alloc_array" (Ptr, Usize, Ptr, Ptr) -> () [Out], GC, Always;
            AllocMap / alloc_map : Anchored "baml_rt_alloc_map" (Ptr, Usize, Ptr, Ptr, Ptr) -> () [Out], GC, Always;
            AllocTuple / alloc_tuple : Anchored "baml_rt_alloc_tuple" (Ptr, Ptr, Ptr, Usize, Ptr) -> () [Out], GC, Always;
            AllocClosure / alloc_closure : Anchored "baml_rt_alloc_closure" (Ptr, Ptr, Ptr, I64, Ptr, Usize, Ptr, Usize, Ptr) -> () [Out], GC, Always;
            AllocCell / alloc_cell : Anchored "baml_rt_alloc_cell" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            AllocBoundMethod / alloc_bound_method : Anchored "baml_rt_alloc_bound_method" (Ptr, Ptr, Ptr, I64, Value, Ptr) -> () [Out], GC, Always;

            SafepointOrOverflow / safepoint_or_overflow : Anchored "baml_rt_safepoint_or_overflow" (Ptr) -> (I8) [Bool], GC_THROW, Always;
            SafepointPoll / safepoint_poll : Anchored "baml_rt_safepoint_poll" (Ptr) -> (I8) [Bool], GC, Always;
            DriverResume / driver_resume : Anchored "baml_rt_driver_resume" (Ptr, Value, Value, Value, Ptr) -> (I8) [Bool], RESUMABLE, Always;

            StringConcat / string_concat : Anchored "baml_rt_string_concat" (Ptr, Value, Value, Ptr) -> () [Out], GC, Always;
            StringConcatMany / string_concat_many : Anchored "baml_rt_string_concat_many" (Ptr, Ptr, Usize, Ptr) -> () [Out], GC, Always;
            StringLen / string_len : Leaf "baml_rt_string_len" (Value) -> (I64) [Int], NONE, Always;
            StringByteLen / string_byte_len : Leaf "baml_rt_string_byte_len" (Value) -> (I64) [Int], NONE, Always;
            StringSlice / string_slice : Anchored "baml_rt_string_slice" (Ptr, Value, I64, I64, Ptr) -> () [Out], GC, Always;
            StringChars / string_chars : Anchored "baml_rt_string_chars" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            StringEq / string_eq : Leaf "baml_rt_string_eq" (Value, Value) -> (I8) [Bool], NONE, Always;
            StringCmp / string_cmp : Leaf "baml_rt_string_cmp" (Value, Value) -> (I64) [Int], NONE, Always;
            StringToUtf8 / string_to_utf8 : Anchored "baml_rt_string_to_utf8" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            StringFromUtf8 / string_from_utf8 : Anchored "baml_rt_string_from_utf8" (Ptr, Value, Ptr) -> () [Out], GC_THROW, Always;
            ValueToString / value_to_string : Anchored "baml_rt_value_to_string_start" (Ptr, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            ValueToStringDefault / value_to_string_default : Anchored "baml_rt_value_to_string_default_start" (Ptr, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            StackTraceToString / stack_trace_to_string : Anchored "baml_rt_stack_trace_to_string" (Ptr, Value, Ptr) -> () [Out], GC_THROW, Always;
            ErrorContextToString / error_context_to_string : Anchored "baml_rt_error_context_to_string_start" (Ptr, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;

            BytesFromRaw / bytes_from_raw : Anchored "baml_rt_bytes_from_raw" (Ptr, Ptr, Usize, Ptr) -> () [Out], GC, Always;
            BytesZeroes / bytes_zeroes : Anchored "baml_rt_bytes_zeroes" (Ptr, I64, Ptr) -> () [Out], GC_THROW, Always;
            BytesConcat / bytes_concat : Anchored "baml_rt_bytes_concat" (Ptr, Value, Value, Ptr) -> () [Out], GC, Always;
            BytesSlice / bytes_slice : Anchored "baml_rt_bytes_slice" (Ptr, Value, I64, I64, Ptr) -> () [Out], GC, Always;
            BytesToStringLossy / bytes_to_string_lossy : Anchored "baml_rt_bytes_to_string_lossy" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            BytesSort / bytes_sort : Anchored "baml_rt_bytes_sort" (Ptr, Value) -> () [Void], GC, Always;
            BytesTakeAll / bytes_take_all : Anchored "baml_rt_bytes_take_all" (Ptr, Value, Ptr) -> () [Out], GC, Always;

            ArrayGet / array_get : Anchored "baml_rt_array_get" (Ptr, Value, I64, Ptr) -> () [Out], GC_THROW, Always;
            ArraySet / array_set : Anchored "baml_rt_array_set" (Ptr, Value, I64, Value) -> () [Void], GC_THROW, Always;
            ArrayPush / array_push : Anchored "baml_rt_array_push" (Ptr, Value, Value) -> (I64) [Int], GC, Always;
            ArrayPushLocal / array_push_local : Anchored "baml_rt_array_push_local" (Ptr, Value, Value) -> (I64) [Int], GC, Always;
            ArrayReleaseLocal / array_release_local : Anchored "baml_rt_array_release_local" (Ptr, Value) -> () [Void], NONE, Always;
            ArrayReleaseFields / array_release_fields : Anchored "baml_rt_array_release_fields" (Ptr, Value) -> () [Void], NONE, Always;
            TaskReport / task_report : Anchored "baml_rt_task_report" (Ptr, I64, Ptr) -> () [Out], GC_THROW, Always;
            TaskStack / task_stack : Anchored "baml_rt_task_stack" (Ptr, I64, Ptr) -> () [Out], GC_THROW, Always;
            ArrayPop / array_pop : Anchored "baml_rt_array_pop" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            ArrayClear / array_clear : Anchored "baml_rt_array_clear" (Ptr, Value) -> () [Void], GC, Always;
            ArraySlice / array_slice : Anchored "baml_rt_array_slice" (Ptr, Value, I64, I64, Ptr) -> () [Out], GC, Always;
            ArrayJoin / array_join : Anchored "baml_rt_array_join_start" (Ptr, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            ArrayReverse / array_reverse : Anchored "baml_rt_array_reverse" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            ArrayReverseInPlace / array_reverse_in_place : Anchored "baml_rt_array_reverse_in_place" (Ptr, Value) -> () [Void], GC, Always;
            ArrayConcat / array_concat : Anchored "baml_rt_array_concat" (Ptr, Value, Value, Ptr) -> () [Out], GC, Always;
            ArrayFilled / array_filled : Anchored "baml_rt_array_filled" (Ptr, I64, Value, Ptr, Ptr) -> () [Out], GC_THROW, Always;
            ArrayWithCapacity / array_with_capacity : Anchored "baml_rt_array_with_capacity" (Ptr, I64, Ptr, Ptr) -> () [Out], GC_THROW, Always;
            ArrayIsPrimitive / array_is_primitive : Leaf "baml_rt_array_is_primitive" (Value) -> (I64) [WordBool], NONE, Always;
            DropBegin / drop_begin : Leaf "baml_rt_drop_begin" (Value) -> (I64) [WordBool], NONE, Always;
            MarkBorrowed / mark_borrowed : Leaf "baml_rt_mark_borrowed" (Value, Ptr) -> () [Out], NONE, Always;
            ClearBorrowed / clear_borrowed : Leaf "baml_rt_clear_borrowed" (Value, Ptr) -> () [Out], NONE, Always;
            IsOwned / is_owned : Leaf "baml_rt_is_owned" (Value) -> (I64) [WordBool], NONE, Always;
            FieldIsOwned / field_is_owned : Leaf "baml_rt_field_is_owned" (Value, Value) -> (I64) [WordBool], NONE, Always;
            DropFinish / drop_finish : Leaf "baml_rt_drop_finish" (Value) -> () [Void], NONE, Always;
            AssertNotDropped / assert_not_dropped : Leaf "baml_rt_assert_not_dropped" (Value) -> () [Void], NONE, Always;
            ClosureMarkDropThunk / closure_mark_drop_thunk : Leaf "baml_rt_closure_mark_drop_thunk" (Value) -> () [Void], NONE, Always;
            ClosureTakeDropThunk / closure_take_drop_thunk : Leaf "baml_rt_closure_take_drop_thunk" (Value, Ptr) -> () [Out], NONE, Always;
            DropStep / drop_step : Anchored "baml_rt_drop_step" (Ptr, Value, Value, Ptr) -> () [Out], GC, Always;
            HasPendingDrops / has_pending_drops : Leaf "baml_rt_has_pending_drops" (Ptr) -> (I64) [WordBool], NONE, Always;
            PopPendingDrop / pop_pending_drop : Leaf "baml_rt_pop_pending_drop" (Ptr, Ptr) -> () [Out], NONE, Always;
            ArrayPrimitiveSort / array_primitive_sort : Anchored "baml_rt_array_primitive_sort" (Ptr, Value, Ptr) -> () [Out], GC_THROW, Always;
            ArrayRemoveAt / array_remove_at : Anchored "baml_rt_array_remove_at" (Ptr, Value, I64, Ptr) -> () [Out], GC, Always;
            ArrayInsert / array_insert : Anchored "baml_rt_array_insert" (Ptr, Value, Value, I64) -> (I64) [Int], GC_THROW, Always;
            ArraySplice / array_splice : Anchored "baml_rt_array_splice" (Ptr, Value, I64, I64, Value) -> () [Void], GC_THROW, Always;

            MapHas / map_has : Anchored "baml_rt_map_has_start" (Ptr, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            MapHasPrim / map_has_prim : Anchored "baml_rt_map_has_prim" (Ptr, Value, Value) -> (I64) [WordBool], GC, Always;
            MapGetOrNull / map_get_or_null : Anchored "baml_rt_map_get_or_null_start" (Ptr, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            MapGet / map_get : Anchored "baml_rt_map_get_start" (Ptr, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            MapGetPrim / map_get_prim : Anchored "baml_rt_map_get_prim" (Ptr, Value, Value, Ptr) -> () [Out], GC_THROW, Always;
            MapSet / map_set : Anchored "baml_rt_map_set_start" (Ptr, Value, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            MapSetPrim / map_set_prim : Anchored "baml_rt_map_set_prim" (Ptr, Value, Value, Value, Ptr) -> () [Out], GC_THROW, Always;
            MapRemove / map_remove : Anchored "baml_rt_map_remove_start" (Ptr, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            MapClear / map_clear : Anchored "baml_rt_map_clear" (Ptr, Value) -> () [Void], GC, Always;
            MapEntries / map_entries : Anchored "baml_rt_map_entries" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            MapEntryAt / map_entry_at : Anchored "baml_rt_map_entry_at" (Ptr, Value, I64, Ptr) -> () [Out], GC, Always;
            MapGetOrInsert / map_get_or_insert : Anchored "baml_rt_map_get_or_insert_start" (Ptr, Value, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;

            ValueEq / value_eq : Anchored "baml_rt_value_eq_start" (Ptr, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            CompareStructuralDefault / compare_structural_default : Anchored "baml_rt_compare_structural_default_start" (Ptr, Ptr, Ptr, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            HashStructuralDefault / hash_structural_default : Anchored "baml_rt_hash_structural_default_start" (Ptr, Ptr, Ptr, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            DispatchBinaryOp / dispatch_binary_op : Anchored "baml_rt_dispatch_binary_op_start" (Ptr, Ptr, I64, Value, Value, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            DeepCopy / deep_copy : Anchored "baml_rt_deep_copy" (Ptr, Value, Ptr) -> () [Out], GC_THROW, Always;
            IsTruthy / is_truthy : Leaf "baml_rt_is_truthy" (Value) -> (I8) [Bool], NONE, Always;
            IsType / is_type : Leaf "baml_rt_is_type" (Ptr, Value, Ptr) -> (I8) [Bool], NONE, Always;
            EvalTypeTemplate / eval_type_template : Anchored "baml_rt_eval_type_template" (Ptr, Usize, Ptr, Usize, Ptr) -> () [Out], GC, Always;
            CurrentPackage / current_package : Anchored "baml_rt_current_package" (Ptr, Usize, Ptr) -> () [Out], GC_THROW, Always;
            CallDynamicPrepare / call_dynamic_prepare : Anchored "baml_rt_call_dynamic_prepare" (Ptr, Value, Value, I8, Value, Ptr) -> (Ptr) [Prepared], GC_THROW, Always;
            CallDynamicPositionalPrepare / call_dynamic_positional_prepare : Anchored "baml_rt_call_dynamic_positional_prepare" (Ptr, Value, Value, Value, Ptr) -> (Ptr) [Prepared], GC_THROW, Always;
            CallValuePrepare / call_value_prepare : Anchored "baml_rt_call_value_prepare" (Ptr, Value, Ptr, Usize, Ptr, Usize, Ptr) -> (Ptr) [Prepared], GC_THROW, Always;
            VirtualCallPrepare / virtual_call_prepare : Anchored "baml_rt_virtual_call_prepare" (Ptr, Ptr, Ptr, Usize, I32, Usize, Ptr, Usize, Ptr, Usize, Ptr, Usize, Ptr) -> (Ptr) [Prepared], GC_THROW, Always;
            CallAnyCheckRet / call_any_check_ret : Anchored "baml_rt_call_any_check_ret" (Ptr, Value, Value) -> () [Void], GC_THROW, Always;
            AllocRealizedFunc / alloc_realized_func : Anchored "baml_rt_alloc_realized_func" (Ptr, Ptr, Ptr, Usize, Ptr) -> () [Out], GC, Always;
            CallableTypeArgs / callable_type_args : Leaf "baml_rt_callable_type_args" (Ptr, Value, Ptr) -> (Ptr) [Int], NONE, Always;
            MakeVirtualFunc / make_virtual_func : Anchored "baml_rt_make_virtual_func" (Ptr, Value, Ptr, Ptr, Usize, I32, Ptr, Usize, Ptr) -> () [Out], GC_THROW, Always;
            MakeVirtualBoundMethod / make_virtual_bound_method : Anchored "baml_rt_make_virtual_bound_method" (Ptr, Value, Ptr, Ptr, Usize, I32, Ptr, Usize, Ptr) -> () [Out], GC_THROW, Always;
            AllocBoundMethodTyped / alloc_bound_method_typed : Anchored "baml_rt_alloc_bound_method_typed" (Ptr, Ptr, Value, Ptr, Usize, I8, Ptr) -> () [Out], GC, Always;
            SpecializeCallable / specialize_callable : Anchored "baml_rt_specialize_callable" (Ptr, Value, Ptr, Usize, Ptr) -> () [Out], GC_THROW, Always;
            SatisfiesBound / satisfies_bound : Leaf "baml_rt_satisfies_bound" (Ptr, Value, Value) -> (I8) [Bool], NONE, Always;
            VirtualResolve / virtual_resolve : Anchored "baml_rt_virtual_resolve" (Ptr, Value, Ptr, Ptr, Usize, I32, Ptr, Usize, Ptr) -> (Ptr) [Int], GC_THROW, Always;
            VirtualFieldGet / virtual_field_get : Anchored "baml_rt_virtual_field_get" (Ptr, Value, Ptr, Ptr, Usize, I32, Ptr) -> () [Out], GC_THROW, Always;
            VirtualFieldSet / virtual_field_set : Anchored "baml_rt_virtual_field_set" (Ptr, Value, Ptr, Ptr, Usize, I32, Value) -> () [Void], GC_THROW, Always;

            Throw / throw : Anchored "baml_rt_throw" (Ptr, Value) -> () [Void], GC_THROW, Always;
            Rethrow / rethrow : Anchored "baml_rt_rethrow" (Ptr, Value, Value) -> () [Void], GC_THROW, Always;
            PreserveErrorContext / preserve_error_context : Leaf "baml_rt_preserve_error_context" (Ptr, Value, Value) -> () [Void], NONE, Always;
            Trap / trap : Anchored "baml_rt_trap" (Ptr, I8, I64, I64) -> () [Void], GC_THROW, Always;
            LogEmit / log_emit : Anchored "baml_rt_log_emit_start" (Ptr, Ptr, Usize, Ptr) -> (I8) [Resumable], RESUMABLE, Always;

            Fmod / fmod : Leaf "baml_rt_fmod" (F64, F64) -> (F64) [Float], NONE, Always;

            JsonParse / json_parse : Anchored "baml_rt_json_parse_start" (Ptr, Value, I64, Ptr, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            JsonTo / json_to : Anchored "baml_rt_json_to_start" (Ptr, Value, I64, Ptr, I64, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            JsonStringify / json_stringify : Anchored "baml_rt_json_stringify_start" (Ptr, Value, I64, Value, I64, Ptr) -> (I8) [Resumable], RESUMABLE, Always;
            JsonFrom / json_from : Anchored "baml_rt_json_from_start" (Ptr, Value, I64, I64, I64, Ptr) -> (I8) [Resumable], RESUMABLE, Always;

            BigintFromI64 / bigint_from_i64 : Anchored "baml_rt_bigint_from_i64" (Ptr, I64, Ptr) -> () [Out], GC, Always;
            BigintFromLeBytes / bigint_from_le_bytes : Anchored "baml_rt_bigint_from_le_bytes" (Ptr, Ptr, Usize, Ptr) -> () [Out], GC, Always;
            BigintBinop / bigint_binop : Anchored "baml_rt_bigint_binop" (Ptr, I32, Value, Value, Ptr) -> () [Out], GC_THROW, Always;
            BigintCmp / bigint_cmp : Leaf "baml_rt_bigint_cmp" (Value, Value) -> (I64) [Int], NONE, Always;
            BigintNeg / bigint_neg : Anchored "baml_rt_bigint_neg" (Ptr, Value, Ptr) -> () [Out], GC, Always;

            ShieldEnter / shield_enter : Leaf "baml_rt_shield_enter" (Ptr) -> () [Void], NONE, Always;
            ShieldExit / shield_exit : Leaf "baml_rt_shield_exit" (Ptr) -> () [Void], NONE, Always;

            SpawnClosure / spawn_closure : Anchored "baml_rt_spawn_closure_typed" (Ptr, Value, Value, Ptr) -> () [Out], GC_THROW, Always;
            SpawnPlanDirect / spawn_plan_direct : Anchored "baml_rt_spawn_plan_direct" (Ptr, Value, I64, Ptr) -> () [Out], GC_THROW, Always;
            GlobalSpawnClosure / global_spawn_closure : Anchored "baml_rt_global_spawn_closure_typed" (Ptr, Value, Value, Ptr) -> () [Out], GC_THROW, Always;
            GlobalSpawnPlanDirect / global_spawn_plan_direct : Anchored "baml_rt_global_spawn_plan_direct" (Ptr, Value, I64, Ptr) -> () [Out], GC_THROW, Always;

            FutureCancel / future_cancel : Leaf "baml_rt_future_cancel" (Ptr, Value) -> (I8) [Bool], NONE, Always;
            FutureState / future_state : Leaf "baml_rt_future_state" (Ptr, Ptr, Value, Ptr) -> () [Out], NONE, Always;
            FutureId / future_id : Leaf "baml_rt_future_id" (Value) -> (I64) [Int], NONE, Always;
            FutureFailedUnobserved / future_failed_unobserved : Leaf "baml_rt_future_failed_unobserved" (Value) -> (I8) [Bool], NONE, Always;

            CancelTokenNew / cancel_token_new : Anchored "baml_rt_cancel_token_new" (Ptr, Ptr, Ptr) -> () [Out], GC, Always;
            CancelTokenAny / cancel_token_any : Anchored "baml_rt_cancel_token_any" (Ptr, Ptr, Value, Ptr) -> () [Out], GC, Always;
            CancelTokenCancel / cancel_token_cancel : Leaf "baml_rt_cancel_token_cancel" (Ptr, Value) -> (I64) [Int], NONE, Always;
            CancelTokenIsCancelled / cancel_token_is_cancelled : Leaf "baml_rt_cancel_token_is_cancelled" (Value) -> (I8) [Bool], NONE, Always;

            SemaphoreNew / semaphore_new : Anchored "baml_rt_semaphore_new" (Ptr, Ptr, I64, Ptr) -> () [Out], GC_THROW, Always;
            SemaphoreCapacity / semaphore_capacity : Leaf "baml_rt_semaphore_capacity" (Value) -> (I64) [Int], NONE, Always;
            SemaphoreActiveCount / semaphore_active_count : Leaf "baml_rt_semaphore_active_count" (Value) -> (I64) [Int], NONE, Always;
            SemaphoreQueuedCount / semaphore_queued_count : Leaf "baml_rt_semaphore_queued_count" (Value) -> (I64) [Int], NONE, Always;
            SemaphoreAdmit / semaphore_admit : Anchored "baml_rt_semaphore_admit_permit" (Ptr, Ptr, Value, Ptr) -> () [Out], GC, Always;
            SemaphoreAdmitted / semaphore_admitted : Leaf "baml_rt_semaphore_admitted" (Value) -> (I8) [Bool], NONE, Always;
            PermitRelease / permit_release : Leaf "baml_rt_permit_release" (Ptr, Value) -> () [Void], NONE, Always;


            ChannelNew / channel_new : Anchored "baml_rt_channel_new" (Ptr, Ptr, I64, Value, Ptr) -> () [Out], GC_THROW, Always;
            ChannelClone / channel_clone : Anchored "baml_rt_channel_clone" (Ptr, Value, Ptr) -> () [Out], GC_THROW, Always;
            ChannelTrySendFast / channel_try_send_fast : Leaf "baml_rt_channel_try_send_fast" (Ptr, Value, Value) -> (I64) [Int], NONE, Always;
            ChannelTryRecvFast / channel_try_recv_fast : Leaf "baml_rt_channel_try_recv_fast" (Ptr, Value, Ptr) -> (I64) [Int], NONE, Always;
            ChannelClose / channel_close : Leaf "baml_rt_channel_close" (Ptr, Value) -> () [Void], NONE, Always;
            ChannelSenderInc / channel_sender_inc : Leaf "baml_rt_channel_sender_inc" (Value) -> () [Void], NONE, Always;
            ChannelSenderDec / channel_sender_dec : Leaf "baml_rt_channel_sender_dec" (Ptr, Value) -> () [Void], NONE, Always;
            ChannelIsClosed / channel_is_closed : Leaf "baml_rt_channel_is_closed" (Value) -> (I8) [Bool], NONE, Always;
            ChannelLen / channel_len : Leaf "baml_rt_channel_len" (Value) -> (I64) [Int], NONE, Always;
            ChannelCapacity / channel_capacity : Leaf "baml_rt_channel_capacity" (Value, Ptr) -> () [Out], NONE, Always;
            ChannelDeadlineNs / channel_deadline_ns : Leaf "baml_rt_channel_deadline_ns" (Value) -> (I64) [Int], NONE, Always;
            ChannelLastStatus / channel_last_status : Leaf "baml_rt_channel_last_status" (Ptr) -> (I64) [Int], NONE, Always;
            ChannelThrowRecvErr / channel_throw_recv_err : Anchored "baml_rt_channel_throw_recv_err" (Ptr, I64, Ptr, Ptr, Value) -> () [Void], GC_THROW, Always;
            ChannelWaitUnsupported / channel_wait_unsupported : Anchored "baml_rt_channel_wait_unsupported" (Ptr) -> () [Void], GC_THROW, Always;

            TaskIdCurrent / task_id_current : Anchored "baml_rt_task_id_current" (Ptr, Ptr, Ptr) -> () [Out], GC, Always;
            TaskIdEq / task_id_eq : Leaf "baml_rt_task_id_eq" (Value, Value) -> (I8) [Bool], NONE, Always;
            TaskIdHash / task_id_hash : Anchored "baml_rt_task_id_hash" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            TaskIdToString / task_id_to_string : Anchored "baml_rt_task_id_to_string" (Ptr, Value, Ptr) -> () [Out], GC, Always;

            OsThreadSpawn / os_thread_spawn : Anchored "baml_rt_os_thread_baml_spawn" (Ptr, Ptr, Value, Value, Ptr) -> () [Out], GC_THROW, Always;
            OsThreadMain / os_thread_main : Anchored "baml_rt_os_thread_baml_main" (Ptr, Ptr, Ptr) -> () [Out], GC_THROW, Always;
            OsThreadIsCurrent / os_thread_is_current : Leaf "baml_rt_os_thread_baml_is_current" (Value) -> (I8) [Bool], NONE, Always;
            OsThreadEq / os_thread_eq : Leaf "baml_rt_os_thread_baml_eq" (Value, Value) -> (I8) [Bool], NONE, Always;
            OsThreadHash / os_thread_hash : Anchored "baml_rt_os_thread_baml_hash" (Ptr, Value, Ptr) -> () [Out], GC, Always;

            SlotRefNewCell / slot_ref_new_cell : Anchored "baml_rt_slot_ref_new_cell" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            SlotRefNewField / slot_ref_new_field : Anchored "baml_rt_slot_ref_new_field" (Ptr, Value, I64, Ptr) -> () [Out], GC_THROW, Always;
            SlotRefNewArrayElem / slot_ref_new_array_elem : Anchored "baml_rt_slot_ref_new_array_elem" (Ptr, Value, I64, Ptr) -> () [Out], GC_THROW, Always;
            SlotRefNewMapEntry / slot_ref_new_map_entry : Anchored "baml_rt_slot_ref_new_map_entry" (Ptr, Value, Value, Ptr) -> () [Out], GC, Always;
            SlotRefNewMutex / slot_ref_new_mutex : Anchored "baml_rt_slot_ref_new_mutex" (Ptr, Value, Ptr) -> () [Out], GC, Always;
            SlotRefLoad / slot_ref_load : Anchored "baml_rt_slot_ref_load" (Ptr, Value, Ptr) -> () [Out], GC_THROW, Always;
            SlotRefStore / slot_ref_store : Anchored "baml_rt_slot_ref_store" (Ptr, Value, Value, Ptr) -> () [Out], GC_THROW, Always;

            MutexNew / mutex_new : Anchored "baml_rt_mutex_new" (Ptr, Ptr, Ptr, Value, Ptr) -> () [Out], GC, Always;
            MutexClone / mutex_clone : Anchored "baml_rt_mutex_clone" (Ptr, Value, Ptr) -> () [Out], GC_THROW, Always;
            MutexTryLockFast / mutex_try_lock_fast : Leaf "baml_rt_mutex_try_lock_fast" (Ptr, Value) -> (I64) [Int], NONE, Always;
            MutexLock / mutex_lock : Anchored "baml_rt_mutex_lock" (Ptr, Value, Usize) -> () [Void], SUSPEND_THROW, Always;
            MutexUnlock / mutex_unlock : Leaf "baml_rt_mutex_unlock" (Ptr, Value) -> () [Void], NONE, Always;

            RtMain / rt_main : Anchored "baml_rt_main" (I32, Ptr, Ptr, Ptr, Ptr, Ptr, Ptr, Usize) -> (I32) [Int], ENTRY, PackMain;
        }
    };
}

macro_rules! define_runtime_imports {
    ($(
        $variant:ident / $field:ident : $kind:ident $symbol:literal ( $($param:ident),* ) -> ( $($result:ident),* ) [$ret:ident],
            $effects:expr, $availability:ident;
    )*) => {
        /// Stable identifier of a runtime import. Discriminant equals index in
        /// [`RUNTIME_IMPORTS`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum RtImport {
            $( $variant, )*
        }

        pub const RUNTIME_IMPORTS: &[RuntimeImport] = &[
            $(
                RuntimeImport {
                    id: RtImport::$variant,
                    field: stringify!($field),
                    symbol: $symbol,
                    kind: RtKind::$kind,
                    ret: RtRet::$ret,
                    params: &[$(AbiType::$param),*],
                    results: &[$(AbiType::$result),*],
                    effects: $effects,
                    availability: Availability::$availability,
                },
            )*
        ];

        #[allow(non_upper_case_globals)]
        pub mod rt_field {
            use super::RtImport;
            $( pub const $field: RtImport = RtImport::$variant; )*
        }
    };
}

with_runtime_imports!(define_runtime_imports);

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
    fn symbols_and_fields_are_unique() {
        let mut syms = HashSet::new();
        let mut fields = HashSet::new();
        for imp in RUNTIME_IMPORTS {
            assert!(imp.symbol.starts_with("baml_rt_"), "{}", imp.symbol);
            assert!(syms.insert(imp.symbol), "duplicate symbol {}", imp.symbol);
            assert!(fields.insert(imp.field), "duplicate field {}", imp.field);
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
