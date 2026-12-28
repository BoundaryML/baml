//! Typed MIR heap/runtime operations, partitioned by effect and CFG capability.
//!
//! Two disjoint MIR wrappers make invalid placements unrepresentable:
//! - [`InlineHeapOp`] — ONLY valid inside [`super::Rvalue::Heap`]. Statically
//!   cannot throw directly and cannot suspend. Sub-partitioned into:
//!   - [`PureHeapOp`] — read-only, zero GC allocation, infallible.
//!   - [`AllocHeapOp`] — read-only on inputs, allocates on GC heap, never throws on its own.
//!   - [`InPlaceMutHeapOp`] — mutates existing state in place, zero GC allocation, infallible.
//!   - [`InPlaceMutAllocHeapOp`] — mutates existing state in place and may GC-allocate, infallible.
//! - [`CallHeapOp`] — ONLY valid inside [`super::Terminator::HeapCall`]
//!   (`do_not_use_heap_call` in MIR text), which always carries `target` and
//!   `unwind` CFG edges. Sub-partitioned into:
//!   - [`FallibleHeapOp`] — may throw/panic or invoke BAML callbacks; never suspends.
//!   - [`SuspendHeapOp`] — may suspend/yield the task on the scheduler (and may throw/cancel).
//!
//! This module is 100% pure MIR — zero `bex_vm` strings or legacy builtin keys.
//! The temporary `bex_vm` bridge lives in [`super::legacy_vm_bridge`].

use std::fmt;

use borsh::{BorshDeserialize, BorshSerialize};

// ============================================================================
// Single-source-of-truth declarative op table
// ============================================================================
//
// BEFORE ADDING A NEW HEAP OP, CHECK `baml_builtins2/STDLIB_RUBRIC.md`:
//
//   1. Can it be pure BAML?                         -> Write pure BAML, not a HeapOp.
//   2. Is it a pure 1-instruction scalar CPU op?    -> Add a MIR `UnaryOp` / `BinOp` instead.
//   3. Is it OS/IO, libm/bigint math, a codec/parser, or a `reflect.*`/`trace.*`/`sap.*`
//      subsystem op?                                -> Use `rust function` (BEP-092 / `//rust:allow_object_writes`).
//   4. Is it a hot, infallible raw-layout op?       -> `InlineHeapOp` (`pure`/`alloc`/`in_place_mut`/`in_place_mut_alloc`).
//   5. Does it need capabilities BEP-092 cannot express (generic `<T>`, arbitrary `Value`,
//      GC write barriers, callback re-entry)?       -> `fallible` (`FallibleHeapOp`, capability boundary — NOT a speed win).
//   6. Is it a core Tokio-free scheduler yield?     -> `suspend` (`SuspendHeapOp` + `//baml:trust_me_bro(suspend)`).

/// The heap-op table, handed to `$callback` (an X-macro): this module builds
/// the tier enums from it and `baml_cranelift` builds its lowering from it.
///
/// Each wrapper (`InlineHeapOp`, `CallHeapOp`) lists its tiers; each row is
/// `Variant = mir_name<type_params>(params) [escape EFFECT] => [lowering];`.
/// Variant order within a tier is the Borsh discriminant. The `[lowering]`
/// column is interpreted only by `baml_cranelift::heap_ops`: a `baml_rt_*`
/// helper `field(operands)` (whose `runtime_funcs!` row declares what it
/// returns), or a special case.
#[doc(hidden)]
#[macro_export]
macro_rules! heap_op_table {
    ($callback:ident) => { $callback! {
        /// Non-throwing, non-suspending heap operation permitted inside [`super::Rvalue::Heap`].
        InlineHeapOp {
            /// Read-only, zero-allocation, infallible heap operation.
            ///
            /// Statically never allocates, never mutates, and never throws (even when
            /// the program defines `baml.Cleanup` hooks).
            Pure(PureHeapOp) {
                StringLen = string_len(s) escape READS => [string_len(V(0))];
                StringByteLen = string_byte_len(s) escape READS => [string_byte_len(V(0))];
                ArrayIsPrimitive = array_is_primitive(arr) => [array_is_primitive(V(0))];
                ArrayAt = array_at(arr, idx) escape ELEMENT => [array_at_fast];
                FutureState = future_state(fut) => [future_state(M, Enum(FutureState), V(0))];
                FutureId = future_id(fut) => [future_id(V(0))];
                CancelTokenIsCancelled = cancel_token_is_cancelled(tok) => [cancel_token_is_cancelled(V(0))];
                SemaphoreCapacity = semaphore_capacity(sem) => [semaphore_capacity(V(0))];
                SemaphoreActiveCount = semaphore_active_count(sem) => [semaphore_active_count(V(0))];
                SemaphoreQueuedCount = semaphore_queued_count(sem) => [semaphore_queued_count(V(0))];
                SyncAdmitted = sync_admitted(permit) => [semaphore_admitted(V(0))];
                ChannelIsClosed = channel_is_closed(ch) => [channel_is_closed(V(0))];
                ChannelLen = channel_len(ch) => [channel_len(V(0))];
                ChannelCapacity = channel_capacity(ch) => [channel_capacity(V(0))];
                TaskIdEq = task_id_eq(lhs, rhs) => [task_id_eq(V(0), V(1))];
                OsThreadIsCurrent = os_thread_is_current(thread) => [os_thread_is_current(V(0))];
                OsThreadEq = os_thread_eq(lhs, rhs) => [os_thread_eq(V(0), V(1))];
            }
            /// Read-only on inputs, allocates on the GC heap, never throws on its own.
            ///
            /// May trigger GC (and thus `baml.Cleanup` hooks if the program defines any).
            Alloc(AllocHeapOp) {
                StringChars = string_chars(s) escape FRESH_LEAF => [string_chars(M, V(0))];
                StringSlice = string_slice(s, start, end) escape FRESH_LEAF => [string_slice(M, V(0), I(1), I(2))];
                StringToUtf8 = string_to_utf8(s) escape FRESH_LEAF => [string_to_utf8(M, V(0))];
                ArrayConcat = array_concat(arr, other) escape CONCAT => [array_concat(M, V(0), V(1))];
                ArrayReverse = array_reverse(arr) escape FRESH => [array_reverse(M, V(0))];
                ArraySlice = array_slice(arr, start, end) escape FRESH => [array_slice(M, V(0), I(1), I(2))];
                ArrayFilled = array_filled(len, value) => [array_filled(M, I(0), V(1), DestListElemTy)];
                MapEntries = map_entries(map) => [map_entries(M, V(0))];
                MapEntryAt = map_entry_at(map, idx) => [map_entry_at(M, V(0), I(1))];
                BytesConcat = bytes_concat(bytes, other) escape CONCAT => [bytes_concat(M, V(0), V(1))];
                BytesSlice = bytes_slice(bytes, start, end) escape FRESH => [bytes_slice(M, V(0), I(1), I(2))];
                BytesToString = bytes_to_string(bytes) escape FRESH_LEAF => [bytes_to_string_lossy(M, V(0))];
                CancelTokenNew = cancel_token_new() => [cancel_token_new(M, Class(CancelToken))];
                CancelTokenAny = cancel_token_any(tokens) => [cancel_token_any(M, Class(CancelToken), V(0))];
                SyncHeld = sync_held(key) => [sync_held(M, V(0))];
                ChannelNew = channel_new(capacity, elem_ty) => [channel_new(M, Class(Channel), I(0), V(1))];
                TaskIdCurrent = task_id_current() => [task_id_current(M, Class(TaskId))];
                TaskIdHash = task_id_hash(id) => [task_id_hash(M, V(0))];
                TaskIdToString = task_id_to_string(id) => [task_id_to_string(M, V(0))];
                DeepCopy = deep_copy(val) => [deep_copy(M, V(0))];
                OsThreadHash = os_thread_hash(thread) => [os_thread_hash(M, V(0))];
            }
            /// In-place mutation, zero GC allocation, infallible.
            ///
            /// Has observable side effects (cannot be eliminated or reordered), but never
            /// allocates or throws.
            InPlaceMut(InPlaceMutHeapOp) {
                ArrayPop = array_pop(arr) escape ELEMENT => [array_pop(M, V(0))];
                ArrayClear = array_clear(arr) escape READS => [array_clear(M, V(0))];
                ArrayRemoveAt = array_remove_at(arr, idx) escape ELEMENT => [array_remove_at(M, V(0), I(1))];
                MapClear = map_clear(map) escape READS => [map_clear(M, V(0))];
                BytesSort = bytes_sort(bytes) escape READS => [bytes_sort(M, V(0))];
                FutureCancel = future_cancel(fut) => [future_cancel(M, V(0))];
                CancelTokenCancel = cancel_token_cancel(tok) => [cancel_token_cancel(M, V(0))];
                PermitRelease = permit_release(permit) => [permit_release(M, V(0))];
                SyncExit = sync_exit(key) => [sync_exit(M, V(0))];
                ChannelClose = channel_close(ch) => [channel_close(M, V(0))];
                ChannelTrySend = channel_try_send(ch, val) => [channel_try_send_fast(M, V(0), V(1))];
                CleanupBegin = cleanup_begin(obj) => [cleanup_begin(V(0))];
                PreserveErrorContext = preserve_error_context(err, ctx) => [preserve_error_context(M, V(0), V(1))];
            }
            /// In-place mutation that may also allocate on the GC heap; never throws on its own.
            ///
            /// Has observable side effects and may trigger GC (and thus `baml.Cleanup` hooks).
            InPlaceMutAlloc(InPlaceMutAllocHeapOp) {
                ArrayPush = array_push(arr, item) escape STORES_ARG1 => [array_push(M, V(0), V(1))];
                SyncEnter = sync_enter(key) => [sync_enter(M, V(0))];
                SemaphoreAdmit = semaphore_admit(sem) => [semaphore_admit(M, Class(Permit), V(0))];
            }
        }
        /// Fallible or suspending heap operation required to live in [`super::Terminator::HeapCall`].
        CallHeapOp {
            /// Fallible heap/runtime operation that may throw, panic, or invoke user BAML callbacks.
            ///
            /// Never suspends on the scheduler. Always lives in [`super::Terminator::HeapCall`].
            Fallible(FallibleHeapOp) {
                ChannelTryRecv = channel_try_recv(ch) => [channel_try_recv];
                StringFromUtf8 = string_from_utf8(bytes) escape FRESH_LEAF => [string_from_utf8(M, V(0))];
                ArrayInsert = array_insert(arr, item, idx) escape STORES_ARG1 => [array_insert(M, V(0), V(1), I(2))];
                ArraySplice = array_splice(arr, start, count, replace) => [array_splice(M, V(0), I(1), I(2), V(3))];
                ArrayJoin = array_join(arr, sep) escape LEAKS_CONTENTS_FRESH_LEAF => [array_join(M, V(0), V(1))];
                ArrayPrimitiveSort = array_primitive_sort(arr) => [array_primitive_sort(M, V(0))];
                MapHas = map_has(map, key) escape KEY_LOOKUP => [map_has(M, V(0), V(1))];
                MapGet = map_get(map, key) escape KEY_ELEMENT => [map_get_or_null(M, V(0), V(1))];
                MapIndex = map_index(map, key) escape KEY_ELEMENT => [map_get(M, V(0), V(1))];
                MapSet = map_set(map, key, value) escape KEY_STORE => [map_set(M, V(0), V(1), V(2))];
                MapDelete = map_delete(map, key) escape KEY_ELEMENT => [map_remove(M, V(0), V(1))];
                MapGetOrInsert = map_get_or_insert(map, key, default) escape KEY_STORE => [map_get_or_insert(M, V(0), V(1), V(2))];
                BytesZeroes = bytes_zeroes(size) => [bytes_zeroes(M, I(0))];
                JsonDecode = json_decode<T>(input, opts) => [json_parse(M, V(0), IOr0(1), TypeArg) + JsonErrors];
                JsonStringify = json_stringify(val, indent, non_finite, opts) => [json_stringify(M, V(0), IOr0(1), VOr0(2), IOr0(3)) + JsonErrors];
                JsonFrom = json_from(val, opts, target) => [json_from(M, V(0), IOr0(1), IOr0(2), K(0)) + JsonErrors];
                JsonTo = json_to<T>(val, opts) => [json_to(M, V(0), IOr0(1), TypeArg, K(0)) + JsonErrors];
                ToJsonDefault = to_json_default(val) => [json_from(M, V(0), K(0), K(0), K(1)) + JsonErrors];
                FromJsonStructuralDefault = from_json_structural_default<T>(val) => [json_to(M, V(0), K(0), LateTypeArg, K(1)) + JsonErrors];
                SemaphoreNew = semaphore_new(capacity) => [semaphore_new(M, Class(Semaphore), I(0))];
                ToStringDefault = to_string_default(val) => [value_to_string_default(M, V(0))];
                ToStringPrimitive = to_string_primitive(val) => [value_to_string(M, V(0))];
                EqualsStructuralDefault = equals_structural_default(lhs, rhs) => [value_eq(M, V(0), V(1))];
                CompareStructuralDefault = compare_structural_default(lhs, rhs) => [compare_structural_default(M, OrderingEnum, Iface(Compare, "cmp"), V(0), V(1))];
                HashStructuralDefault = hash_structural_default(val, hasher) => [hash_structural_default(M, DefaultHasher, Iface(Equals, "hash"), V(0), V(1))];
                StackTraceToString = stack_trace_to_string(trace) => [stack_trace_to_string(M, V(0))];
                ErrorContextToString = error_context_to_string(ctx) => [error_context_to_string(M, V(0))];
                EqualsEquals = equals_equals(lhs, rhs) => [value_eq(M, V(0), V(1))];
                DispatchBinaryOp = dispatch_binary_op(op_tag, lhs, rhs) => [dispatch_binary_op(M, BinaryOps, I(0), V(1), V(2))];
                OsThreadSpawn = os_thread_spawn(name, stack_size) => [os_thread_spawn(M, Class(OsThread), V(0), V(1))];
                OsThreadMain = os_thread_main() => [os_thread_main(M, Class(OsThread))];
            }
            /// Suspending heap/scheduler operation that may yield the current task.
            ///
            /// May also throw or observe cancellation. Always lives in [`super::Terminator::HeapCall`].
            Suspend(SuspendHeapOp) {
                TaskReport = task_report(fut) => [task_report(M, I(0))];
                TaskStack = task_stack(fut) => [task_stack(M, I(0))];
                AwaitAny = await_any(futures) => [await_any(V(0), Shielded)];
                SyncWait = sync_wait(ticket) => [sync_atomic_wait(V(0), Shielded)];
                SyncWaitPermit = sync_wait_permit(permit) => [semaphore_wait_permit(V(0), Shielded)];
                ChannelSend = channel_send(ch, val, timeout_ns) => [channel_send];
                ChannelRecv = channel_recv(ch) => [channel_recv];
                ChannelRecvTimeout = channel_recv_timeout(ch, timeout_ns, duration) => [channel_recv_timeout];
                SysSleep = sys_sleep(ms) => [sleep(V(0), Shielded)];
                SysCollectGarbage = sys_collect_garbage() => [collect_garbage(Shielded)];
                CallHostValue = call_host_value(handle, args) => [unimplemented];
            }
        }
    } };
}

macro_rules! define_heap_ops {
    (@escape) => { None };
    (@escape $effect:ident) => { Some(HeapEscapeEffect::$effect) };
    ($(
        $(#[$wmeta:meta])*
        $wrapper:ident {$(
            $(#[$tmeta:meta])*
            $tier:ident($tenum:ident) {$(
                $variant:ident = $mir_name:ident $(< $($tparam:ident),+ >)? ( $($param:ident),* )
                    $(escape $effect:ident)? => $lowering:tt;
            )*}
        )*}
    )*) => {$(
        $(
            $(#[$tmeta])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
            pub enum $tenum {
                $( $variant, )*
            }

            impl $tenum {
                /// Every variant of this effect tier, in declaration order.
                pub const ALL: &'static [Self] = &[$( Self::$variant, )*];

                /// Canonical MIR text identifier (e.g. `"string_len"`).
                pub const fn name(self) -> &'static str {
                    match self {
                        $( Self::$variant => stringify!($mir_name), )*
                    }
                }

                /// 1-to-1 inverse of [`Self::name`].
                pub fn from_name(name: &str) -> Option<Self> {
                    Some(match name {
                        $( stringify!($mir_name) => Self::$variant, )*
                        _ => return None,
                    })
                }

                /// Declared type-parameter names (empty when non-generic).
                pub const fn type_params(self) -> &'static [&'static str] {
                    match self {
                        $( Self::$variant => &[ $($( stringify!($tparam), )+)? ], )*
                    }
                }

                /// Declared value-parameter names (used for arity checks and diagnostics).
                pub const fn params(self) -> &'static [&'static str] {
                    match self {
                        $( Self::$variant => &[ $( stringify!($param), )* ], )*
                    }
                }

                /// Points-to / thread-locality escape effect for MIR optimization passes.
                ///
                /// Returns `None` for opaque ops (conservatively treated as escaping).
                pub const fn escape_effect(self) -> Option<HeapEscapeEffect> {
                    match self {
                        $( Self::$variant => define_heap_ops!(@escape $($effect)?), )*
                    }
                }
            }
        )*

        $(#[$wmeta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
        pub enum $wrapper {
            $( $tier($tenum), )*
        }

        impl $wrapper {
            /// Canonical MIR text identifier (e.g. `"string_len"`).
            pub const fn name(self) -> &'static str {
                match self {
                    $( Self::$tier(op) => op.name(), )*
                }
            }

            /// 1-to-1 inverse of [`Self::name`].
            pub fn from_name(name: &str) -> Option<Self> {
                $( if let Some(op) = $tenum::from_name(name) {
                    return Some(Self::$tier(op));
                } )*
                None
            }

            /// Declared type-parameter names.
            pub const fn type_params(self) -> &'static [&'static str] {
                match self {
                    $( Self::$tier(op) => op.type_params(), )*
                }
            }

            /// Declared value-parameter names.
            pub const fn params(self) -> &'static [&'static str] {
                match self {
                    $( Self::$tier(op) => op.params(), )*
                }
            }

            /// Points-to / thread-locality escape effect for MIR optimization passes.
            ///
            /// Returns `None` for opaque ops (conservatively treated as escaping).
            pub const fn escape_effect(self) -> Option<HeapEscapeEffect> {
                match self {
                    $( Self::$tier(op) => op.escape_effect(), )*
                }
            }

            /// Iterate over every variant, tier by tier.
            pub fn all() -> impl Iterator<Item = Self> {
                let mut all = Vec::new();
                $( all.extend($tenum::ALL.iter().copied().map(Self::$tier)); )*
                all.into_iter()
            }
        }
    )*
        heap_op_arity_and_display!($($($tenum)* $wrapper)*);
    };
}

macro_rules! heap_op_arity_and_display {
    ($($ty:ident)*) => {$(
        impl $ty {
            /// Required number of `<type_args>`.
            pub const fn type_arity(self) -> usize {
                self.type_params().len()
            }

            /// Required number of value `(args)`.
            pub const fn value_arity(self) -> usize {
                self.params().len()
            }
        }

        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }
    )*};
}

heap_op_table!(define_heap_ops);

impl InlineHeapOp {
    /// True iff this op can allocate on the GC heap (and thus run `baml.Cleanup` hooks).
    pub const fn may_gc(self) -> bool {
        matches!(self, Self::Alloc(_) | Self::InPlaceMutAlloc(_))
    }

    /// True iff this op mutates existing heap or scheduler state in place.
    pub const fn has_side_effects(self) -> bool {
        matches!(self, Self::InPlaceMut(_) | Self::InPlaceMutAlloc(_))
    }

    /// True iff this op can raise despite being inline: `deep_copy` panics when a
    /// copied map key cannot be rehashed.
    pub const fn may_throw(self) -> bool {
        matches!(self, Self::Alloc(AllocHeapOp::DeepCopy))
    }
}

impl CallHeapOp {
    /// True iff this op may suspend/yield the current task on the scheduler.
    pub const fn may_suspend(self) -> bool {
        matches!(self, Self::Suspend(_))
    }
}

// ============================================================================
// Shared Steensgaard escape-analysis effect descriptors
// ============================================================================

/// What a heap op's return value aliases in Steensgaard thread-locality analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeapEscapeReturn {
    /// Returns a primitive/void value carrying no heap alias.
    Nothing,
    /// Returns an element/entry from `args[0]`'s contents.
    Element,
    /// Returns a fresh leaf object (such as a string or array of primitives)
    /// whose contents do not alias any argument.
    FreshLeaf,
    /// Returns a fresh container holding `args[0]`'s contents plus the contents
    /// of each extra container argument index listed here.
    Fresh(&'static [usize]),
}

/// Points-to / thread-locality effect of a modeled heap op (argument 0 is receiver).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapEscapeEffect {
    /// Argument indices whose values are stored into `args[0]`'s contents.
    pub keeps: &'static [usize],
    /// Aliasing relationship of the return value.
    pub returns: HeapEscapeReturn,
    /// Whether this op may invoke user `Hash`/`Equals` on keys (`args[1]`).
    pub compares_keys: bool,
    /// Whether this op may invoke user callbacks on `args[0]`'s elements.
    pub leaks_contents: bool,
}

impl HeapEscapeEffect {
    const fn new(
        keeps: &'static [usize],
        returns: HeapEscapeReturn,
        compares_keys: bool,
        leaks_contents: bool,
    ) -> Self {
        Self {
            keeps,
            returns,
            compares_keys,
            leaks_contents,
        }
    }

    /// Only reads its arguments.
    pub const READS: Self = Self::new(&[], HeapEscapeReturn::Nothing, false, false);
    /// Returns a fresh leaf object that aliases none of its arguments.
    pub const FRESH_LEAF: Self = Self::new(&[], HeapEscapeReturn::FreshLeaf, false, false);
    /// Returns a fresh container of the receiver's elements.
    pub const FRESH: Self = Self::new(&[], HeapEscapeReturn::Fresh(&[]), false, false);
    /// Returns a fresh container of the receiver's and `args[1]`'s elements.
    pub const CONCAT: Self = Self::new(&[], HeapEscapeReturn::Fresh(&[1]), false, false);
    /// Returns an element of the receiver.
    pub const ELEMENT: Self = Self::new(&[], HeapEscapeReturn::Element, false, false);
    /// Stores `args[1]` into the receiver.
    pub const STORES_ARG1: Self = Self::new(&[1], HeapEscapeReturn::Nothing, false, false);
    /// Hands the receiver's elements to user code.
    pub const LEAKS_CONTENTS: Self = Self::new(&[], HeapEscapeReturn::Nothing, false, true);
    /// Hands the receiver's elements to user code and returns a fresh leaf object.
    pub const LEAKS_CONTENTS_FRESH_LEAF: Self =
        Self::new(&[], HeapEscapeReturn::FreshLeaf, false, true);
    /// Looks a key up.
    pub const KEY_LOOKUP: Self = Self::new(&[], HeapEscapeReturn::Nothing, true, false);
    /// Returns the entry of a key.
    pub const KEY_ELEMENT: Self = Self::new(&[], HeapEscapeReturn::Element, true, false);
    /// Stores a key and a value, and returns an entry.
    pub const KEY_STORE: Self = Self::new(&[1, 2], HeapEscapeReturn::Element, true, false);
}

/// The escape effect of a builtin function, with its value arity (receiver
/// included).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinEscapeEffect {
    pub arity: usize,
    pub effect: HeapEscapeEffect,
}

const fn builtin(arity: usize, effect: HeapEscapeEffect) -> BuiltinEscapeEffect {
    BuiltinEscapeEffect { arity, effect }
}

/// Builtin escape effects by native key, with argument 0 the receiver, that
/// every escape analysis models. An unlisted builtin is opaque, which is
/// sound.
const BUILTIN_ESCAPE_EFFECTS: &[(&str, BuiltinEscapeEffect)] = &[
    ("baml.String.length", builtin(1, HeapEscapeEffect::READS)),
    (
        "baml.String.byte_length",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.to_lower_case",
        builtin(1, HeapEscapeEffect::FRESH_LEAF),
    ),
    (
        "baml.String.to_upper_case",
        builtin(1, HeapEscapeEffect::FRESH_LEAF),
    ),
    ("baml.String.trim", builtin(1, HeapEscapeEffect::FRESH_LEAF)),
    (
        "baml.String.trim_start",
        builtin(1, HeapEscapeEffect::FRESH_LEAF),
    ),
    (
        "baml.String.trim_end",
        builtin(1, HeapEscapeEffect::FRESH_LEAF),
    ),
    ("baml.String.includes", builtin(2, HeapEscapeEffect::READS)),
    (
        "baml.String.starts_with",
        builtin(2, HeapEscapeEffect::READS),
    ),
    ("baml.String.ends_with", builtin(2, HeapEscapeEffect::READS)),
    ("baml.String.index_of", builtin(2, HeapEscapeEffect::READS)),
    (
        "baml.String.last_index_of",
        builtin(2, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.code_point_at",
        builtin(2, HeapEscapeEffect::READS),
    ),
    (
        "baml.String._replace_literal",
        builtin(3, HeapEscapeEffect::FRESH_LEAF),
    ),
    (
        "baml.String._replace_all_literal",
        builtin(3, HeapEscapeEffect::FRESH_LEAF),
    ),
    (
        "baml.String.is_numeric",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_alphabetic",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_alphanumeric",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_uppercase",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_lowercase",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_whitespace",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_control",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_graphic",
        builtin(1, HeapEscapeEffect::READS),
    ),
    ("baml.String.is_ascii", builtin(1, HeapEscapeEffect::READS)),
    (
        "baml.String.is_ascii_numeric",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_ascii_alphabetic",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_ascii_alphanumeric",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_ascii_uppercase",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_ascii_lowercase",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_ascii_whitespace",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_ascii_control",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_ascii_graphic",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.is_ascii_hex",
        builtin(1, HeapEscapeEffect::READS),
    ),
    (
        "baml.String.from_code_points",
        builtin(1, HeapEscapeEffect::FRESH_LEAF),
    ),
    ("baml.Array.length", builtin(1, HeapEscapeEffect::READS)),
    ("baml.Array.at", builtin(2, HeapEscapeEffect::ELEMENT)),
    ("baml.Array.push", builtin(2, HeapEscapeEffect::STORES_ARG1)),
    ("baml.Array.pop", builtin(1, HeapEscapeEffect::ELEMENT)),
    (
        "baml.Array.remove_at",
        builtin(2, HeapEscapeEffect::ELEMENT),
    ),
    ("baml.Array.concat", builtin(2, HeapEscapeEffect::CONCAT)),
    ("baml.Array.reverse", builtin(1, HeapEscapeEffect::FRESH)),
    ("baml.Array.slice", builtin(3, HeapEscapeEffect::FRESH)),
    ("baml.Array.clear", builtin(1, HeapEscapeEffect::READS)),
    ("baml.Array.shift", builtin(1, HeapEscapeEffect::ELEMENT)),
    (
        "baml.Array.unshift",
        builtin(2, HeapEscapeEffect::STORES_ARG1),
    ),
    (
        "baml.Array.insert",
        builtin(3, HeapEscapeEffect::STORES_ARG1),
    ),
    ("baml.Map.length", builtin(1, HeapEscapeEffect::READS)),
    ("baml.Map.has", builtin(2, HeapEscapeEffect::KEY_LOOKUP)),
    ("baml.Map.set", builtin(3, HeapEscapeEffect::KEY_STORE)),
    ("baml.Map.get", builtin(2, HeapEscapeEffect::KEY_ELEMENT)),
    ("baml.Map.index", builtin(2, HeapEscapeEffect::KEY_ELEMENT)),
    ("baml.Map.delete", builtin(2, HeapEscapeEffect::KEY_ELEMENT)),
    (
        "baml.Map.get_or_insert",
        builtin(3, HeapEscapeEffect::KEY_STORE),
    ),
    ("baml.Map.clear", builtin(1, HeapEscapeEffect::READS)),
    (
        "baml.String.split",
        builtin(2, HeapEscapeEffect::FRESH_LEAF),
    ),
    (
        "baml.String.chars",
        builtin(1, HeapEscapeEffect::FRESH_LEAF),
    ),
    (
        "baml.String.lines",
        builtin(1, HeapEscapeEffect::FRESH_LEAF),
    ),
    (
        "baml.String.to_utf8",
        builtin(1, HeapEscapeEffect::FRESH_LEAF),
    ),
    (
        "baml.String.to_code_points",
        builtin(1, HeapEscapeEffect::FRESH_LEAF),
    ),
    (
        "baml.Array.join",
        builtin(2, HeapEscapeEffect::LEAKS_CONTENTS_FRESH_LEAF),
    ),
];

/// The rows of the shared table, then `extra`, the rows only one analysis
/// models.
pub fn builtin_escape_effects(
    extra: &'static [(&'static str, BuiltinEscapeEffect)],
) -> impl Iterator<Item = &'static (&'static str, BuiltinEscapeEffect)> {
    BUILTIN_ESCAPE_EFFECTS.iter().chain(extra)
}

/// The escape effect of the builtin with `native_key`, in
/// [`builtin_escape_effects`]`(extra)`.
pub fn builtin_escape_effect(
    native_key: &str,
    extra: &'static [(&'static str, BuiltinEscapeEffect)],
) -> Option<&'static BuiltinEscapeEffect> {
    builtin_escape_effects(extra)
        .find(|(name, _)| *name == native_key)
        .map(|(_, effect)| effect)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn inline_and_call_heap_op_names_are_disjoint_and_round_trip() {
        let mut seen = HashSet::new();
        for op in InlineHeapOp::all() {
            assert!(
                seen.insert(op.name()),
                "duplicate HeapOp name `{}`",
                op.name()
            );
            assert_eq!(InlineHeapOp::from_name(op.name()), Some(op));
            assert_eq!(CallHeapOp::from_name(op.name()), None);
        }
        for op in CallHeapOp::all() {
            assert!(
                seen.insert(op.name()),
                "duplicate HeapOp name `{}`",
                op.name()
            );
            assert_eq!(CallHeapOp::from_name(op.name()), Some(op));
            assert_eq!(InlineHeapOp::from_name(op.name()), None);
        }
        assert_eq!(InlineHeapOp::from_name("nonexistent_op"), None);
        assert_eq!(CallHeapOp::from_name("nonexistent_op"), None);
    }

    #[test]
    fn structural_effect_predicates() {
        assert!(!InlineHeapOp::Pure(PureHeapOp::StringLen).may_gc());
        assert!(!InlineHeapOp::Pure(PureHeapOp::StringLen).has_side_effects());
        assert!(InlineHeapOp::Alloc(AllocHeapOp::CancelTokenNew).may_gc());
        assert!(!InlineHeapOp::Alloc(AllocHeapOp::CancelTokenNew).has_side_effects());
        assert!(!InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::ArrayClear).may_gc());
        assert!(InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::ArrayClear).has_side_effects());
        assert!(InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush).may_gc());
        assert!(InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush).has_side_effects());
        assert!(!CallHeapOp::Fallible(FallibleHeapOp::JsonDecode).may_suspend());
        assert!(CallHeapOp::Suspend(SuspendHeapOp::SysSleep).may_suspend());
    }

    #[test]
    fn json_param_names_are_stable() {
        for (op, params) in [
            (FallibleHeapOp::JsonDecode, &["input", "opts"][..]),
            (
                FallibleHeapOp::JsonStringify,
                &["val", "indent", "non_finite", "opts"],
            ),
            (FallibleHeapOp::JsonFrom, &["val", "opts", "target"]),
            (FallibleHeapOp::JsonTo, &["val", "opts"]),
        ] {
            assert_eq!(op.params(), params, "{op}");
        }
    }

    #[test]
    fn escape_effect_indices_within_arity() {
        let effects = InlineHeapOp::all()
            .map(|op| (op.name(), op.value_arity(), op.escape_effect()))
            .chain(CallHeapOp::all().map(|op| (op.name(), op.value_arity(), op.escape_effect())));
        for (name, arity, effect) in effects {
            let Some(effect) = effect else { continue };
            assert!(arity >= 1, "escape effect on zero-arg op `{name}`");
            let fresh = match effect.returns {
                HeapEscapeReturn::Fresh(sources) => sources,
                _ => &[],
            };
            for &idx in effect.keeps.iter().chain(fresh) {
                assert!(idx < arity, "escape index OOB on `{name}`");
            }
        }
    }
}
