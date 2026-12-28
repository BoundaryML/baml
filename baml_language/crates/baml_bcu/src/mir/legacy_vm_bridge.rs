//! DELETE THIS ENTIRE FILE WHEN `bex_vm` IS REMOVED.
//!
//! Isolated legacy `bex_vm` bridge for [`InlineHeapOp`] and [`CallHeapOp`].
//!
//! Kept in its own file so deleting `bex_vm` later is simply deleting this module.
//! Every match is exhaustive, so adding a new op to [`super::heap_op`] causes a
//! compile error here until wired.

use super::{
    AllocHeapOp, BuiltinKind, CallHeapOp, FallibleHeapOp, InPlaceMutAllocHeapOp, InPlaceMutHeapOp,
    InlineHeapOp, PureHeapOp, SuspendHeapOp,
};

/// Map an [`InlineHeapOp`] to its legacy `bex_vm` `(BuiltinKind, native_key)`,
/// or `None` for native-`bex2`-only ops that have no legacy VM implementation.
pub const fn inline_op_legacy_vm_builtin(op: InlineHeapOp) -> Option<(BuiltinKind, &'static str)> {
    Some(match op {
        InlineHeapOp::Pure(sub) => match sub {
            PureHeapOp::StringLen => (BuiltinKind::Vm, "baml.String.length"),
            PureHeapOp::StringByteLen => (BuiltinKind::Vm, "baml.String.byte_length"),
            PureHeapOp::ArrayIsPrimitive => (BuiltinKind::Vm, "baml._is_primitive_array"),
            PureHeapOp::ArrayAt => (BuiltinKind::Vm, "baml.Array.at"),
            PureHeapOp::FutureState => (BuiltinKind::Vm, "baml.future.Future.state"),
            PureHeapOp::FutureId => (BuiltinKind::Vm, "baml.future.Future._id"),
            PureHeapOp::CancelTokenIsCancelled => {
                (BuiltinKind::Vm, "baml.spawn.CancelToken.is_cancelled")
            }
            PureHeapOp::SemaphoreCapacity => (BuiltinKind::Vm, "baml.sync.Semaphore.capacity"),
            PureHeapOp::SemaphoreActiveCount => {
                (BuiltinKind::Vm, "baml.sync.Semaphore.active_count")
            }
            PureHeapOp::SemaphoreQueuedCount => {
                (BuiltinKind::Vm, "baml.sync.Semaphore.queued_count")
            }
            PureHeapOp::SyncAdmitted => (BuiltinKind::Vm, "baml.sync._admitted"),
            PureHeapOp::ChannelIsClosed
            | PureHeapOp::ChannelLen
            | PureHeapOp::ChannelCapacity
            | PureHeapOp::TaskIdEq
            | PureHeapOp::OsThreadIsCurrent
            | PureHeapOp::OsThreadEq => return None,
        },
        InlineHeapOp::Alloc(sub) => match sub {
            AllocHeapOp::StringChars => (BuiltinKind::Vm, "baml.String.chars"),
            AllocHeapOp::StringSlice => (BuiltinKind::Vm, "baml.String.slice"),
            AllocHeapOp::StringReplaceAll => (BuiltinKind::Vm, "baml.String._replace_all_literal"),
            AllocHeapOp::StringToUtf8 => (BuiltinKind::Vm, "baml.String.to_utf8"),
            AllocHeapOp::ArrayConcat => (BuiltinKind::Vm, "baml.Array.concat"),
            AllocHeapOp::ArrayReverse => (BuiltinKind::Vm, "baml.Array.reverse"),
            AllocHeapOp::ArraySlice => (BuiltinKind::Vm, "baml.Array.slice"),
            AllocHeapOp::ArrayFilled => (BuiltinKind::Vm, "baml.Array.filled"),
            AllocHeapOp::MapEntries => (BuiltinKind::Vm, "baml.Map._entries"),
            AllocHeapOp::MapEntryAt => (BuiltinKind::Vm, "baml.Map._entry_at"),
            AllocHeapOp::BytesConcat => (BuiltinKind::Vm, "baml.Uint8Array.concat"),
            AllocHeapOp::BytesSlice => (BuiltinKind::Vm, "baml.Uint8Array.slice"),
            AllocHeapOp::BytesToString => (BuiltinKind::Vm, "baml.Uint8Array._to_string_impl"),
            AllocHeapOp::CancelTokenNew => (BuiltinKind::Vm, "baml.spawn.CancelToken.new"),
            AllocHeapOp::CancelTokenAny => (BuiltinKind::Vm, "baml.spawn.CancelToken.any"),
            AllocHeapOp::SyncHeld => (BuiltinKind::Vm, "baml.sync._held"),
            AllocHeapOp::DeepCopy => (BuiltinKind::Vm, "baml.deep_copy"),
            AllocHeapOp::ChannelNew
            | AllocHeapOp::TaskIdCurrent
            | AllocHeapOp::TaskIdHash
            | AllocHeapOp::TaskIdToString
            | AllocHeapOp::OsThreadHash => return None,
        },
        InlineHeapOp::InPlaceMut(sub) => match sub {
            InPlaceMutHeapOp::ArrayPop => (BuiltinKind::Vm, "baml.Array.pop"),
            InPlaceMutHeapOp::ArrayClear => (BuiltinKind::Vm, "baml.Array.clear"),
            InPlaceMutHeapOp::ArrayRemoveAt => (BuiltinKind::Vm, "baml.Array.remove_at"),
            InPlaceMutHeapOp::MapClear => (BuiltinKind::Vm, "baml.Map.clear"),
            InPlaceMutHeapOp::BytesSort => (BuiltinKind::Vm, "baml.Uint8Array.sort"),
            InPlaceMutHeapOp::FutureCancel => (BuiltinKind::Vm, "baml.future.Future.cancel"),
            InPlaceMutHeapOp::CancelTokenCancel => {
                (BuiltinKind::Vm, "baml.spawn.CancelToken.cancel")
            }
            InPlaceMutHeapOp::PermitRelease => (BuiltinKind::Vm, "baml.sync.Permit.release"),
            InPlaceMutHeapOp::SyncExit => (BuiltinKind::Vm, "baml.sync._exit"),
            InPlaceMutHeapOp::ChannelClose | InPlaceMutHeapOp::ChannelTrySend => return None,
            InPlaceMutHeapOp::CleanupBegin => (BuiltinKind::Vm, "baml._cleanup_begin"),
            InPlaceMutHeapOp::PreserveErrorContext => (
                BuiltinKind::Vm,
                "baml.errors.UnknownError._preserve_context",
            ),
        },
        InlineHeapOp::InPlaceMutAlloc(sub) => match sub {
            InPlaceMutAllocHeapOp::ArrayPush => (BuiltinKind::Vm, "baml.Array.push"),
            InPlaceMutAllocHeapOp::SyncEnter => (BuiltinKind::Vm, "baml.sync._enter"),
            InPlaceMutAllocHeapOp::SemaphoreAdmit => {
                (BuiltinKind::Vm, "baml.sync.Semaphore._admit")
            }
        },
    })
}

/// Map a [`CallHeapOp`] to its legacy `bex_vm` `(BuiltinKind, native_key)`,
/// or `None` for native-`bex2`-only ops that have no legacy VM implementation.
pub const fn call_op_legacy_vm_builtin(op: CallHeapOp) -> Option<(BuiltinKind, &'static str)> {
    Some(match op {
        CallHeapOp::Fallible(sub) => match sub {
            FallibleHeapOp::ChannelTryRecv
            | FallibleHeapOp::OsThreadSpawn
            | FallibleHeapOp::OsThreadMain => return None,
            FallibleHeapOp::StringFromUtf8 => (BuiltinKind::Vm, "baml.String.from_utf8"),
            FallibleHeapOp::ArrayInsert => (BuiltinKind::Vm, "baml.Array.insert"),
            FallibleHeapOp::ArraySplice => (BuiltinKind::Vm, "baml.Array.splice"),
            FallibleHeapOp::ArrayJoin => (BuiltinKind::Vm, "baml.Array.join"),
            FallibleHeapOp::ArrayPrimitiveSort => (BuiltinKind::Vm, "baml._rust_sort"),
            FallibleHeapOp::MapHas => (BuiltinKind::Vm, "baml.Map.has"),
            FallibleHeapOp::MapGet => (BuiltinKind::Vm, "baml.Map.get"),
            FallibleHeapOp::MapIndex => (BuiltinKind::Vm, "baml.Map.index"),
            FallibleHeapOp::MapSet => (BuiltinKind::Vm, "baml.Map.set"),
            FallibleHeapOp::MapDelete => (BuiltinKind::Vm, "baml.Map.delete"),
            FallibleHeapOp::MapGetOrInsert => (BuiltinKind::Vm, "baml.Map.get_or_insert"),
            FallibleHeapOp::BytesZeroes => (BuiltinKind::Vm, "baml.Uint8Array.zeroes"),
            FallibleHeapOp::JsonDecode => (BuiltinKind::Vm, "baml.json._decode"),
            FallibleHeapOp::JsonStringify => (BuiltinKind::Vm, "baml.json._stringify"),
            FallibleHeapOp::JsonFrom => (BuiltinKind::Vm, "baml.json._from"),
            FallibleHeapOp::JsonTo => (BuiltinKind::Vm, "baml.json._to"),
            FallibleHeapOp::ToJsonDefault => (BuiltinKind::Vm, "baml._to_json_default"),
            FallibleHeapOp::FromJsonStructuralDefault => {
                (BuiltinKind::Vm, "baml._from_json_structural_default")
            }
            FallibleHeapOp::SemaphoreNew => (BuiltinKind::Vm, "baml.sync.Semaphore.new"),
            FallibleHeapOp::ToStringDefault => (BuiltinKind::Vm, "baml._to_string_default"),
            FallibleHeapOp::ToStringPrimitive => (BuiltinKind::Vm, "baml._to_string_primitive"),
            FallibleHeapOp::EqualsStructuralDefault => {
                (BuiltinKind::Vm, "baml._equals_structural_default")
            }
            FallibleHeapOp::CompareStructuralDefault => {
                (BuiltinKind::Vm, "baml._compare_structural_default")
            }
            FallibleHeapOp::HashStructuralDefault => {
                (BuiltinKind::Vm, "baml._hash_structural_default")
            }
            FallibleHeapOp::StackTraceToString => {
                (BuiltinKind::Vm, "baml.errors.StackTrace._to_string_impl")
            }
            FallibleHeapOp::ErrorContextToString => {
                (BuiltinKind::Vm, "baml.errors.Context._to_string_impl")
            }
            FallibleHeapOp::EqualsEquals => (BuiltinKind::Vm, "baml.ops.equals_equals"),
            FallibleHeapOp::DispatchBinaryOp => (BuiltinKind::Vm, "baml.ops.__dispatch_binary"),
        },
        CallHeapOp::Suspend(sub) => match sub {
            SuspendHeapOp::TaskReport => (BuiltinKind::Io, "baml.future._task_report"),
            SuspendHeapOp::TaskStack => (BuiltinKind::Io, "baml.future._task_stack"),
            SuspendHeapOp::AwaitAny => (BuiltinKind::Vm, "baml.future.__await_any"),
            SuspendHeapOp::SyncWait => (BuiltinKind::Io, "baml.sync._wait"),
            SuspendHeapOp::SyncWaitPermit => (BuiltinKind::Io, "baml.sync._wait_permit"),
            SuspendHeapOp::ChannelSend
            | SuspendHeapOp::ChannelRecv
            | SuspendHeapOp::ChannelRecvTimeout => return None,
            SuspendHeapOp::SysSleep => (BuiltinKind::Io, "baml.sys._sleep"),
            SuspendHeapOp::SysCollectGarbage => (BuiltinKind::Io, "baml.sys.collect_garbage"),
            SuspendHeapOp::CallHostValue => (BuiltinKind::Io, "baml.host._call_host_value"),
        },
    })
}
