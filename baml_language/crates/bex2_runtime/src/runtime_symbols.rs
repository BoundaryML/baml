//! Where each runtime symbol that a scion's code may refer to lives in memory.
//!
//! Code compiled into an executable reaches these through the system linker.
//! Code in a scion cannot: it refers to each by a [`RuntimeSymbol`], and
//! [`runtime_symbol_address`] resolves it when the scion is grafted.

use bex2_abi::{CRoutine, RuntimeFunctionId, RuntimeSymbol};
#[allow(clippy::wildcard_imports)]
use bex2_scheduler::*;

#[allow(clippy::wildcard_imports)]
use crate::{
    alloc_abi::*,
    native_abi::*,
    ops::*,
    owned_value::*,
    reflect::{callable::*, package::*},
    resumable::*,
    slot_ref::*,
};

pub fn runtime_symbol_address(symbol: RuntimeSymbol) -> usize {
    match symbol {
        RuntimeSymbol::Function(function) => runtime_function_address(function),
        RuntimeSymbol::CRoutine(routine) => c_routine_address(routine),
    }
}

#[allow(clippy::too_many_lines)]
fn runtime_function_address(id: RuntimeFunctionId) -> usize {
    let ptr: *const () = match id {
        RuntimeFunctionId::YieldTask => baml_rt_yield as *const (),
        #[cfg(stackless)]
        RuntimeFunctionId::StackSuspend => bex2_scheduler::baml_rt_stack_suspend as *const (),
        #[cfg(not(stackless))]
        RuntimeFunctionId::StackSuspend => {
            unreachable!("baml_rt_stack_suspend is only available on stackless targets")
        }
        RuntimeFunctionId::AwaitSlow => baml_rt_await_slow as *const (),
        RuntimeFunctionId::AwaitAny => baml_rt_await_any as *const (),
        RuntimeFunctionId::Sleep => baml_rt_sleep as *const (),
        RuntimeFunctionId::CollectGarbage => baml_rt_collect_garbage as *const (),
        RuntimeFunctionId::SemaphoreWaitPermit => baml_rt_semaphore_wait_permit as *const (),
        RuntimeFunctionId::ChannelWait => baml_rt_channel_wait as *const (),
        RuntimeFunctionId::MutexWait => baml_rt_mutex_wait as *const (),
        RuntimeFunctionId::UnimplementedNativeStdlib => {
            baml_rt_unimplemented_native_stdlib as *const ()
        }
        RuntimeFunctionId::AsyncAwait => baml_rt_async_await as *const (),

        RuntimeFunctionId::InitStaticMetadata => baml_rt_init_static_metadata as *const (),
        RuntimeFunctionId::RegisterFnSymbols => baml_rt_register_fn_symbols as *const (),
        RuntimeFunctionId::RegisterDebugInfo => baml_rt_register_debug_info as *const (),
        RuntimeFunctionId::Alloc => baml_rt_alloc as *const (),
        RuntimeFunctionId::AllocInstance => baml_rt_alloc_instance as *const (),
        RuntimeFunctionId::AllocString => baml_rt_alloc_string as *const (),
        RuntimeFunctionId::AllocArray => baml_rt_alloc_array as *const (),
        RuntimeFunctionId::AllocMap => baml_rt_alloc_map as *const (),
        RuntimeFunctionId::AllocTuple => baml_rt_alloc_tuple as *const (),
        RuntimeFunctionId::AllocClosure => baml_rt_alloc_closure as *const (),
        RuntimeFunctionId::AllocCell => baml_rt_alloc_cell as *const (),
        RuntimeFunctionId::AllocBoundMethod => baml_rt_alloc_bound_method as *const (),

        RuntimeFunctionId::SafepointOrOverflow => baml_rt_safepoint_or_overflow as *const (),
        RuntimeFunctionId::SafepointPoll => baml_rt_safepoint_poll as *const (),
        RuntimeFunctionId::DriverResume => baml_rt_driver_resume as *const (),

        RuntimeFunctionId::StringConcat => baml_rt_string_concat as *const (),
        RuntimeFunctionId::StringConcatMany => baml_rt_string_concat_many as *const (),
        RuntimeFunctionId::StringLen => baml_rt_string_len as *const (),
        RuntimeFunctionId::StringByteLen => baml_rt_string_byte_len as *const (),
        RuntimeFunctionId::StringSlice => baml_rt_string_slice as *const (),
        RuntimeFunctionId::StringChars => baml_rt_string_chars as *const (),
        RuntimeFunctionId::StringEq => baml_rt_string_eq as *const (),
        RuntimeFunctionId::StringCmp => baml_rt_string_cmp as *const (),
        RuntimeFunctionId::StringToUtf8 => baml_rt_string_to_utf8 as *const (),
        RuntimeFunctionId::StringFromUtf8 => baml_rt_string_from_utf8 as *const (),
        RuntimeFunctionId::ValueToString => baml_rt_value_to_string_start as *const (),
        RuntimeFunctionId::ValueToStringDefault => {
            baml_rt_value_to_string_default_start as *const ()
        }
        RuntimeFunctionId::StackTraceToString => baml_rt_stack_trace_to_string as *const (),
        RuntimeFunctionId::ErrorContextToString => {
            baml_rt_error_context_to_string_start as *const ()
        }

        RuntimeFunctionId::BytesFromRaw => baml_rt_bytes_from_raw as *const (),
        RuntimeFunctionId::BytesZeroes => baml_rt_bytes_zeroes as *const (),
        RuntimeFunctionId::BytesConcat => baml_rt_bytes_concat as *const (),
        RuntimeFunctionId::BytesSlice => baml_rt_bytes_slice as *const (),
        RuntimeFunctionId::BytesToStringLossy => baml_rt_bytes_to_string_lossy as *const (),
        RuntimeFunctionId::BytesSort => baml_rt_bytes_sort as *const (),
        RuntimeFunctionId::BytesTakeAll => baml_rt_bytes_take_all as *const (),

        RuntimeFunctionId::ArrayGet => baml_rt_array_get as *const (),
        RuntimeFunctionId::ArraySet => baml_rt_array_set as *const (),
        RuntimeFunctionId::ArrayPush => baml_rt_array_push as *const (),
        RuntimeFunctionId::ArrayPushLocal => baml_rt_array_push_local as *const (),
        RuntimeFunctionId::ArrayReleaseLocal => baml_rt_array_release_local as *const (),
        RuntimeFunctionId::ArrayReleaseFields => baml_rt_array_release_fields as *const (),
        RuntimeFunctionId::TaskReport => baml_rt_task_report as *const (),
        RuntimeFunctionId::TaskStack => baml_rt_task_stack as *const (),
        RuntimeFunctionId::ArrayPop => baml_rt_array_pop as *const (),
        RuntimeFunctionId::ArrayClear => baml_rt_array_clear as *const (),
        RuntimeFunctionId::ArraySlice => baml_rt_array_slice as *const (),
        RuntimeFunctionId::ArrayJoin => baml_rt_array_join_start as *const (),
        RuntimeFunctionId::ArrayReverse => baml_rt_array_reverse as *const (),
        RuntimeFunctionId::ArrayReverseInPlace => baml_rt_array_reverse_in_place as *const (),
        RuntimeFunctionId::ArrayConcat => baml_rt_array_concat as *const (),
        RuntimeFunctionId::ArrayFilled => baml_rt_array_filled as *const (),
        RuntimeFunctionId::ArrayWithCapacity => baml_rt_array_with_capacity as *const (),
        RuntimeFunctionId::ArrayIsPrimitive => baml_rt_array_is_primitive as *const (),
        RuntimeFunctionId::DropBegin => baml_rt_drop_begin as *const (),
        RuntimeFunctionId::MarkBorrowed => baml_rt_mark_borrowed as *const (),
        RuntimeFunctionId::ClearBorrowed => baml_rt_clear_borrowed as *const (),
        RuntimeFunctionId::IsOwned => baml_rt_is_owned as *const (),
        RuntimeFunctionId::FieldIsOwned => baml_rt_field_is_owned as *const (),
        RuntimeFunctionId::DropFinish => baml_rt_drop_finish as *const (),
        RuntimeFunctionId::AssertNotDropped => baml_rt_assert_not_dropped as *const (),
        RuntimeFunctionId::ClosureMarkDropThunk => baml_rt_closure_mark_drop_thunk as *const (),
        RuntimeFunctionId::ClosureTakeDropThunk => baml_rt_closure_take_drop_thunk as *const (),
        RuntimeFunctionId::DropStep => baml_rt_drop_step as *const (),
        RuntimeFunctionId::HasPendingDrops => baml_rt_has_pending_drops as *const (),
        RuntimeFunctionId::PopPendingDrop => baml_rt_pop_pending_drop as *const (),
        RuntimeFunctionId::ArrayPrimitiveSort => baml_rt_array_primitive_sort as *const (),
        RuntimeFunctionId::ArrayRemoveAt => baml_rt_array_remove_at as *const (),
        RuntimeFunctionId::ArrayInsert => baml_rt_array_insert as *const (),
        RuntimeFunctionId::ArraySplice => baml_rt_array_splice as *const (),

        RuntimeFunctionId::MapHas => baml_rt_map_has_start as *const (),
        RuntimeFunctionId::MapHasPrim => baml_rt_map_has_prim as *const (),
        RuntimeFunctionId::MapGetOrNull => baml_rt_map_get_or_null_start as *const (),
        RuntimeFunctionId::MapGet => baml_rt_map_get_start as *const (),
        RuntimeFunctionId::MapGetPrim => baml_rt_map_get_prim as *const (),
        RuntimeFunctionId::MapSet => baml_rt_map_set_start as *const (),
        RuntimeFunctionId::MapSetPrim => baml_rt_map_set_prim as *const (),
        RuntimeFunctionId::MapRemove => baml_rt_map_remove_start as *const (),
        RuntimeFunctionId::MapClear => baml_rt_map_clear as *const (),
        RuntimeFunctionId::MapEntries => baml_rt_map_entries as *const (),
        RuntimeFunctionId::MapEntryAt => baml_rt_map_entry_at as *const (),
        RuntimeFunctionId::MapGetOrInsert => baml_rt_map_get_or_insert_start as *const (),

        RuntimeFunctionId::ValueEq => baml_rt_value_eq_start as *const (),
        RuntimeFunctionId::CompareStructuralDefault => {
            baml_rt_compare_structural_default_start as *const ()
        }
        RuntimeFunctionId::HashStructuralDefault => {
            baml_rt_hash_structural_default_start as *const ()
        }
        RuntimeFunctionId::DispatchBinaryOp => baml_rt_dispatch_binary_op_start as *const (),
        RuntimeFunctionId::DeepCopy => baml_rt_deep_copy as *const (),
        RuntimeFunctionId::IsTruthy => baml_rt_is_truthy as *const (),
        RuntimeFunctionId::IsType => baml_rt_is_type as *const (),
        RuntimeFunctionId::EvalTypeTemplate => baml_rt_eval_type_template as *const (),
        RuntimeFunctionId::CurrentPackage => baml_rt_current_package as *const (),
        RuntimeFunctionId::CallDynamicPrepare => baml_rt_call_dynamic_prepare as *const (),
        RuntimeFunctionId::CallDynamicPositionalPrepare => {
            baml_rt_call_dynamic_positional_prepare as *const ()
        }
        RuntimeFunctionId::CallValuePrepare => baml_rt_call_value_prepare as *const (),
        RuntimeFunctionId::VirtualCallPrepare => baml_rt_virtual_call_prepare as *const (),
        RuntimeFunctionId::CallAnyCheckRet => baml_rt_call_any_check_ret as *const (),
        RuntimeFunctionId::AllocRealizedFunc => baml_rt_alloc_realized_func as *const (),
        RuntimeFunctionId::CallableTypeArgs => baml_rt_callable_type_args as *const (),
        RuntimeFunctionId::MakeVirtualFunc => baml_rt_make_virtual_func as *const (),
        RuntimeFunctionId::MakeVirtualBoundMethod => baml_rt_make_virtual_bound_method as *const (),
        RuntimeFunctionId::AllocBoundMethodTyped => baml_rt_alloc_bound_method_typed as *const (),
        RuntimeFunctionId::SpecializeCallable => baml_rt_specialize_callable as *const (),
        RuntimeFunctionId::SatisfiesBound => baml_rt_satisfies_bound as *const (),
        RuntimeFunctionId::VirtualResolve => baml_rt_virtual_resolve as *const (),
        RuntimeFunctionId::VirtualFieldGet => baml_rt_virtual_field_get as *const (),
        RuntimeFunctionId::VirtualFieldSet => baml_rt_virtual_field_set as *const (),

        RuntimeFunctionId::Throw => baml_rt_throw as *const (),
        RuntimeFunctionId::Rethrow => baml_rt_rethrow as *const (),
        RuntimeFunctionId::PreserveErrorContext => baml_rt_preserve_error_context as *const (),
        RuntimeFunctionId::Trap => baml_rt_trap as *const (),
        RuntimeFunctionId::LogEmit => baml_rt_log_emit_start as *const (),

        RuntimeFunctionId::Fmod => baml_rt_fmod as *const (),

        RuntimeFunctionId::JsonParse => baml_rt_json_parse_start as *const (),
        RuntimeFunctionId::JsonTo => baml_rt_json_to_start as *const (),
        RuntimeFunctionId::JsonStringify => baml_rt_json_stringify_start as *const (),
        RuntimeFunctionId::JsonFrom => baml_rt_json_from_start as *const (),

        RuntimeFunctionId::BigintFromI64 => baml_rt_bigint_from_i64 as *const (),
        RuntimeFunctionId::BigintFromLeBytes => baml_rt_bigint_from_le_bytes as *const (),
        RuntimeFunctionId::BigintBinop => baml_rt_bigint_binop as *const (),
        RuntimeFunctionId::BigintCmp => baml_rt_bigint_cmp as *const (),
        RuntimeFunctionId::BigintNeg => baml_rt_bigint_neg as *const (),

        RuntimeFunctionId::ShieldEnter => baml_rt_shield_enter as *const (),
        RuntimeFunctionId::ShieldExit => baml_rt_shield_exit as *const (),

        RuntimeFunctionId::SpawnClosure => baml_rt_spawn_closure_typed as *const (),
        RuntimeFunctionId::SpawnPlanDirect => baml_rt_spawn_plan_direct as *const (),
        RuntimeFunctionId::GlobalSpawnClosure => baml_rt_global_spawn_closure_typed as *const (),
        RuntimeFunctionId::GlobalSpawnPlanDirect => baml_rt_global_spawn_plan_direct as *const (),

        RuntimeFunctionId::FutureCancel => baml_rt_future_cancel as *const (),
        RuntimeFunctionId::FutureState => baml_rt_future_state as *const (),
        RuntimeFunctionId::FutureId => baml_rt_future_id as *const (),
        RuntimeFunctionId::FutureFailedUnobserved => baml_rt_future_failed_unobserved as *const (),

        RuntimeFunctionId::CancelTokenNew => baml_rt_cancel_token_new as *const (),
        RuntimeFunctionId::CancelTokenAny => baml_rt_cancel_token_any as *const (),
        RuntimeFunctionId::CancelTokenCancel => baml_rt_cancel_token_cancel as *const (),
        RuntimeFunctionId::CancelTokenIsCancelled => baml_rt_cancel_token_is_cancelled as *const (),

        RuntimeFunctionId::SemaphoreNew => baml_rt_semaphore_new as *const (),
        RuntimeFunctionId::SemaphoreCapacity => baml_rt_semaphore_capacity as *const (),
        RuntimeFunctionId::SemaphoreActiveCount => baml_rt_semaphore_active_count as *const (),
        RuntimeFunctionId::SemaphoreQueuedCount => baml_rt_semaphore_queued_count as *const (),
        RuntimeFunctionId::SemaphoreAdmit => baml_rt_semaphore_admit_permit as *const (),
        RuntimeFunctionId::SemaphoreAdmitted => baml_rt_semaphore_admitted as *const (),
        RuntimeFunctionId::PermitRelease => baml_rt_permit_release as *const (),

        RuntimeFunctionId::ChannelNew => baml_rt_channel_new as *const (),
        RuntimeFunctionId::ChannelClone => baml_rt_channel_clone as *const (),
        RuntimeFunctionId::ChannelTrySendFast => baml_rt_channel_try_send_fast as *const (),
        RuntimeFunctionId::ChannelTryRecvFast => baml_rt_channel_try_recv_fast as *const (),
        RuntimeFunctionId::ChannelClose => baml_rt_channel_close as *const (),
        RuntimeFunctionId::ChannelSenderInc => baml_rt_channel_sender_inc as *const (),
        RuntimeFunctionId::ChannelSenderDec => baml_rt_channel_sender_dec as *const (),
        RuntimeFunctionId::ChannelIsClosed => baml_rt_channel_is_closed as *const (),
        RuntimeFunctionId::ChannelLen => baml_rt_channel_len as *const (),
        RuntimeFunctionId::ChannelCapacity => baml_rt_channel_capacity as *const (),
        RuntimeFunctionId::ChannelDeadlineNs => baml_rt_channel_deadline_ns as *const (),
        RuntimeFunctionId::ChannelLastStatus => baml_rt_channel_last_status as *const (),
        RuntimeFunctionId::ChannelThrowRecvErr => baml_rt_channel_throw_recv_err as *const (),
        RuntimeFunctionId::ChannelWaitUnsupported => baml_rt_channel_wait_unsupported as *const (),

        RuntimeFunctionId::TaskIdCurrent => baml_rt_task_id_current as *const (),
        RuntimeFunctionId::TaskIdEq => baml_rt_task_id_eq as *const (),
        RuntimeFunctionId::TaskIdHash => baml_rt_task_id_hash as *const (),
        RuntimeFunctionId::TaskIdToString => baml_rt_task_id_to_string as *const (),

        RuntimeFunctionId::OsThreadSpawn => baml_rt_os_thread_baml_spawn as *const (),
        RuntimeFunctionId::OsThreadMain => baml_rt_os_thread_baml_main as *const (),
        RuntimeFunctionId::OsThreadIsCurrent => baml_rt_os_thread_baml_is_current as *const (),
        RuntimeFunctionId::OsThreadEq => baml_rt_os_thread_baml_eq as *const (),
        RuntimeFunctionId::OsThreadHash => baml_rt_os_thread_baml_hash as *const (),

        RuntimeFunctionId::SlotRefNewCell => baml_rt_slot_ref_new_cell as *const (),
        RuntimeFunctionId::SlotRefNewField => baml_rt_slot_ref_new_field as *const (),
        RuntimeFunctionId::SlotRefNewArrayElem => baml_rt_slot_ref_new_array_elem as *const (),
        RuntimeFunctionId::SlotRefNewMapEntry => baml_rt_slot_ref_new_map_entry as *const (),
        RuntimeFunctionId::SlotRefNewMutex => baml_rt_slot_ref_new_mutex as *const (),
        RuntimeFunctionId::SlotRefLoad => baml_rt_slot_ref_load as *const (),
        RuntimeFunctionId::SlotRefStore => baml_rt_slot_ref_store as *const (),

        RuntimeFunctionId::MutexNew => baml_rt_mutex_new as *const (),
        RuntimeFunctionId::MutexClone => baml_rt_mutex_clone as *const (),
        RuntimeFunctionId::MutexTryLockFast => baml_rt_mutex_try_lock_fast as *const (),
        RuntimeFunctionId::MutexLock => baml_rt_mutex_lock as *const (),
        RuntimeFunctionId::MutexUnlock => baml_rt_mutex_unlock as *const (),

        #[cfg(not(stackless))]
        RuntimeFunctionId::RtMain => crate::cli_entry::baml_rt_main as *const (),
        #[cfg(stackless)]
        RuntimeFunctionId::RtMain => {
            unreachable!("baml_rt_main is not available on stackless targets")
        }
    };
    ptr.addr()
}

#[cfg(not(target_arch = "wasm32"))]
fn c_routine_address(routine: CRoutine) -> usize {
    let ptr: *const () = match routine {
        CRoutine::Memcmp => c::memcmp as *const (),
        CRoutine::Memcpy => c::memcpy as *const (),
        CRoutine::Memmove => c::memmove as *const (),
        CRoutine::Memset => c::memset as *const (),
        CRoutine::Ceil => c::ceil as *const (),
        CRoutine::Ceilf => c::ceilf as *const (),
        CRoutine::Floor => c::floor as *const (),
        CRoutine::Floorf => c::floorf as *const (),
        CRoutine::Fma => c::fma as *const (),
        CRoutine::Fmaf => c::fmaf as *const (),
        CRoutine::Nearbyint => c::nearbyint as *const (),
        CRoutine::Nearbyintf => c::nearbyintf as *const (),
        CRoutine::Trunc => c::trunc as *const (),
        CRoutine::Truncf => c::truncf as *const (),
    };
    ptr.addr()
}

#[cfg(target_arch = "wasm32")]
fn c_routine_address(routine: CRoutine) -> usize {
    unreachable!("WASM scions do not resolve native C routines ({routine:?})")
}

/// The C library's routines. Declared here because `libc` is not a dependency
/// on every target and does not declare every math helper.
#[cfg(not(target_arch = "wasm32"))]
mod c {
    use std::ffi::{c_int, c_void};

    unsafe extern "C" {
        pub(super) fn memcmp(a: *const c_void, b: *const c_void, len: usize) -> c_int;
        pub(super) fn memcpy(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void;
        pub(super) fn memmove(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void;
        pub(super) fn memset(to: *mut c_void, byte: c_int, len: usize) -> *mut c_void;
        pub(super) fn ceil(x: f64) -> f64;
        pub(super) fn ceilf(x: f32) -> f32;
        pub(super) fn floor(x: f64) -> f64;
        pub(super) fn floorf(x: f32) -> f32;
        pub(super) fn fma(x: f64, y: f64, z: f64) -> f64;
        pub(super) fn fmaf(x: f32, y: f32, z: f32) -> f32;
        pub(super) fn nearbyint(x: f64) -> f64;
        pub(super) fn nearbyintf(x: f32) -> f32;
        pub(super) fn trunc(x: f64) -> f64;
        pub(super) fn truncf(x: f32) -> f32;
    }
}

#[cfg(test)]
mod tests {
    use bex2_abi::{CRoutine, RuntimeFunctionId, RuntimeSymbol, runtime_imports::RUNTIME_IMPORTS};

    use super::runtime_symbol_address;

    #[test]
    fn every_runtime_symbol_resolves_to_its_function() {
        let function = |name| RuntimeSymbol::Function(RuntimeFunctionId::from_name(name).unwrap());
        assert_eq!(
            runtime_symbol_address(function("baml_rt_alloc")),
            (crate::alloc_abi::baml_rt_alloc as *const ()).addr()
        );
        assert_eq!(
            runtime_symbol_address(function("baml_rt_yield")),
            (bex2_scheduler::baml_rt_yield as *const ()).addr()
        );
        for imp in RUNTIME_IMPORTS {
            let other_model = if cfg!(stackless) {
                RuntimeFunctionId::RtMain
            } else {
                RuntimeFunctionId::StackSuspend
            };
            if imp.id == other_model {
                continue;
            }
            assert_ne!(
                runtime_symbol_address(RuntimeSymbol::Function(imp.id)),
                0,
                "runtime symbol {} resolved to null",
                imp.symbol
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        for &routine in CRoutine::ALL {
            assert_ne!(
                runtime_symbol_address(RuntimeSymbol::CRoutine(routine)),
                0,
                "C routine {routine:?} resolved to null"
            );
        }
    }
}
