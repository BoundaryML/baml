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
//      subsystem op?                                -> Use `rust function` (BEP-092 / `//rust:gc`).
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
/// helper `field(operands) -> result`, or a special case.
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
                StringLen = string_len(s) escape READS => [string_len(V(0)) -> Int];
                StringByteLen = string_byte_len(s) escape READS => [string_byte_len(V(0)) -> Int];
                ArrayIsPrimitive = array_is_primitive(arr) => [array_is_primitive(V(0)) -> Bool];
                ArrayAt = array_at(arr, idx) escape ELEMENT => [array_at_fast];
                FutureState = future_state(fut) => [future_state(M, Enum(FutureState), V(0)) -> Out];
                FutureId = future_id(fut) => [future_id(V(0)) -> Int];
                CancelTokenIsCancelled = cancel_token_is_cancelled(tok) => [cancel_token_is_cancelled(V(0)) -> Bool];
                SemaphoreCapacity = semaphore_capacity(sem) => [semaphore_capacity(V(0)) -> Int];
                SemaphoreActiveCount = semaphore_active_count(sem) => [semaphore_active_count(V(0)) -> Int];
                SemaphoreQueuedCount = semaphore_queued_count(sem) => [semaphore_queued_count(V(0)) -> Int];
                SyncAdmitted = sync_admitted(permit) => [semaphore_admitted(V(0)) -> Bool];
            }
            /// Read-only on inputs, allocates on the GC heap, never throws on its own.
            ///
            /// May trigger GC (and thus `baml.Cleanup` hooks if the program defines any).
            Alloc(AllocHeapOp) {
                StringChars = string_chars(s) escape FRESH => [string_chars(M, V(0)) -> Out];
                StringSlice = string_slice(s, start, end) escape FRESH => [string_slice(M, V(0), I(1), I(2)) -> Out];
                StringToUtf8 = string_to_utf8(s) escape FRESH => [string_to_utf8(M, V(0)) -> Out];
                ArrayConcat = array_concat(arr, other) escape CONCAT => [array_concat(M, V(0), V(1)) -> Out];
                ArrayReverse = array_reverse(arr) escape FRESH => [array_reverse(M, V(0)) -> Out];
                ArraySlice = array_slice(arr, start, end) escape FRESH => [array_slice(M, V(0), I(1), I(2)) -> Out];
                ArrayFilled = array_filled(len, value) => [array_filled(M, I(0), V(1), DestListElemTy) -> Out];
                MapEntries = map_entries(map) => [map_entries(M, V(0)) -> Out];
                MapEntryAt = map_entry_at(map, idx) => [map_entry_at(M, V(0), I(1)) -> Out];
                BytesConcat = bytes_concat(bytes, other) escape CONCAT => [bytes_concat(M, V(0), V(1)) -> Out];
                BytesSlice = bytes_slice(bytes, start, end) escape FRESH => [bytes_slice(M, V(0), I(1), I(2)) -> Out];
                BytesToString = bytes_to_string(bytes) escape FRESH => [bytes_to_string_lossy(M, V(0)) -> Out];
                CancelTokenNew = cancel_token_new() => [cancel_token_new(M, Class(CancelToken)) -> Out];
                CancelTokenAny = cancel_token_any(tokens) => [cancel_token_any(M, Class(CancelToken), V(0)) -> Out];
                SyncHeld = sync_held(key) => [sync_held(M, V(0)) -> Out];
                DeepCopy = deep_copy(val) => [deep_copy(M, V(0)) -> Out];
            }
            /// In-place mutation, zero GC allocation, infallible.
            ///
            /// Has observable side effects (cannot be eliminated or reordered), but never
            /// allocates or throws.
            InPlaceMut(InPlaceMutHeapOp) {
                ArrayPop = array_pop(arr) escape ELEMENT => [array_pop(M, V(0)) -> Out];
                ArrayClear = array_clear(arr) escape READS => [array_clear(M, V(0)) -> Void];
                ArrayRemoveAt = array_remove_at(arr, idx) escape ELEMENT => [array_remove_at(M, V(0), I(1)) -> Out];
                MapClear = map_clear(map) escape READS => [map_clear(M, V(0)) -> Void];
                BytesSort = bytes_sort(bytes) escape READS => [bytes_sort(M, V(0)) -> Void];
                FutureCancel = future_cancel(fut) => [future_cancel(M, V(0)) -> Bool];
                CancelTokenCancel = cancel_token_cancel(tok) => [cancel_token_cancel(M, V(0)) -> Int];
                PermitRelease = permit_release(permit) => [permit_release(M, V(0)) -> Void];
                SyncExit = sync_exit(key) => [sync_exit(M, V(0)) -> Void];
                CleanupBegin = cleanup_begin(obj) => [cleanup_begin(V(0)) -> Bool];
                PreserveErrorContext = preserve_error_context(err, ctx) => [preserve_error_context(M, V(0), V(1)) -> Void];
            }
            /// In-place mutation that may also allocate on the GC heap; never throws on its own.
            ///
            /// Has observable side effects and may trigger GC (and thus `baml.Cleanup` hooks).
            InPlaceMutAlloc(InPlaceMutAllocHeapOp) {
                ArrayPush = array_push(arr, item) escape STORES_ARG1 => [array_push(M, V(0), V(1)) -> Int];
                SyncEnter = sync_enter(key) => [sync_enter(M, V(0)) -> Out];
                SemaphoreAdmit = semaphore_admit(sem) => [semaphore_admit(M, Class(Permit), V(0)) -> Out];
            }
        }
        /// Fallible or suspending heap operation required to live in [`super::Terminator::HeapCall`].
        CallHeapOp {
            /// Fallible heap/runtime operation that may throw, panic, or invoke user BAML callbacks.
            ///
            /// Never suspends on the scheduler. Always lives in [`super::Terminator::HeapCall`].
            Fallible(FallibleHeapOp) {
                StringFromUtf8 = string_from_utf8(bytes) => [string_from_utf8(M, V(0)) -> Out];
                ArrayInsert = array_insert(arr, item, idx) escape STORES_ARG1 => [array_insert(M, V(0), V(1), I(2)) -> Int];
                ArraySplice = array_splice(arr, start, count, replace) => [array_splice(M, V(0), I(1), I(2), V(3)) -> Void];
                ArrayJoin = array_join(arr, sep) escape LEAKS_CONTENTS => [array_join(M, V(0), V(1)) -> Resumable];
                ArrayPrimitiveSort = array_primitive_sort(arr) => [array_primitive_sort(M, V(0)) -> Out];
                MapHas = map_has(map, key) escape KEY_LOOKUP => [map_has(M, V(0), V(1)) -> Resumable];
                MapGet = map_get(map, key) escape KEY_ELEMENT => [map_get_or_null(M, V(0), V(1)) -> Resumable];
                MapIndex = map_index(map, key) escape KEY_ELEMENT => [map_get(M, V(0), V(1)) -> Resumable];
                MapSet = map_set(map, key, value) escape KEY_STORE => [map_set(M, V(0), V(1), V(2)) -> Resumable];
                MapDelete = map_delete(map, key) escape KEY_ELEMENT => [map_remove(M, V(0), V(1)) -> Resumable];
                MapGetOrInsert = map_get_or_insert(map, key, default) escape KEY_STORE => [map_get_or_insert(M, V(0), V(1), V(2)) -> Resumable];
                BytesZeroes = bytes_zeroes(size) => [bytes_zeroes(M, I(0)) -> Out];
                JsonDecode = json_decode<T>(input, opts) => [json_parse(M, V(0), IOr0(1), TypeArg) -> Resumable + JsonErrors];
                JsonStringify = json_stringify(val, indent, non_finite, opts) => [json_stringify(M, V(0), IOr0(1), VOr0(2), IOr0(3)) -> Resumable + JsonErrors];
                JsonFrom = json_from(val, opts, target) => [json_from(M, V(0), IOr0(1), IOr0(2), K(0)) -> Resumable + JsonErrors];
                JsonTo = json_to<T>(val, opts) => [json_to(M, V(0), IOr0(1), TypeArg, K(0)) -> Resumable + JsonErrors];
                ToJsonDefault = to_json_default(val) => [json_from(M, V(0), K(0), K(0), K(1)) -> Resumable + JsonErrors];
                FromJsonStructuralDefault = from_json_structural_default<T>(val) => [json_to(M, V(0), K(0), LateTypeArg, K(1)) -> Resumable + JsonErrors];
                SemaphoreNew = semaphore_new(capacity) => [semaphore_new(M, Class(Semaphore), I(0)) -> Out];
                ToStringDefault = to_string_default(val) => [value_to_string_default(M, V(0)) -> Resumable];
                ToStringPrimitive = to_string_primitive(val) => [value_to_string(M, V(0)) -> Resumable];
                EqualsStructuralDefault = equals_structural_default(lhs, rhs) => [value_eq(M, V(0), V(1)) -> Resumable];
                CompareStructuralDefault = compare_structural_default(lhs, rhs) => [compare_structural_default(M, OrderingEnum, Iface(Compare, "cmp"), V(0), V(1)) -> Resumable];
                HashStructuralDefault = hash_structural_default(val, hasher) => [hash_structural_default(M, DefaultHasher, Iface(Equals, "hash"), V(0), V(1)) -> Resumable];
                StackTraceToString = stack_trace_to_string(trace) => [stack_trace_to_string(M, V(0)) -> Out];
                ErrorContextToString = error_context_to_string(ctx) => [error_context_to_string(M, V(0)) -> Resumable];
                EqualsEquals = equals_equals(lhs, rhs) => [value_eq(M, V(0), V(1)) -> Resumable];
                DispatchBinaryOp = dispatch_binary_op(op_tag, lhs, rhs) => [dispatch_binary_op(M, BinaryOps, I(0), V(1), V(2)) -> Resumable];
            }
            /// Suspending heap/scheduler operation that may yield the current task.
            ///
            /// May also throw or observe cancellation. Always lives in [`super::Terminator::HeapCall`].
            Suspend(SuspendHeapOp) {
                TaskReport = task_report(fut) => [task_report(M) -> Void];
                TaskStack = task_stack(fut) => [task_stack(M) -> Void];
                AwaitAny = await_any(futures) => [await_any(V(0), Shielded) -> Pair];
                SyncWait = sync_wait(ticket) => [sync_atomic_wait(V(0), Shielded) -> Pair];
                SyncWaitPermit = sync_wait_permit(permit) => [semaphore_wait_permit(V(0), Shielded) -> Pair];
                SysSleep = sys_sleep(ms) => [sleep(V(0), Shielded) -> Pair];
                SysCollectGarbage = sys_collect_garbage() => [collect_garbage(Shielded) -> Void];
                CallHostValue = call_host_value(handle, args) => [unimplemented];
            }
        }
    } };
}

macro_rules! define_heap_ops {
    (@escape) => { None };
    (@escape $effect:ident) => { Some(escape::$effect) };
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

/// The escape effects the table names.
mod escape {
    use super::{HeapEscapeEffect, HeapEscapeReturn};

    const fn effect(
        keeps: &'static [usize],
        returns: HeapEscapeReturn,
        compares_keys: bool,
        leaks_contents: bool,
    ) -> HeapEscapeEffect {
        HeapEscapeEffect {
            keeps,
            returns,
            compares_keys,
            leaks_contents,
        }
    }

    pub(super) const READS: HeapEscapeEffect = effect(&[], HeapEscapeReturn::Nothing, false, false);
    pub(super) const FRESH: HeapEscapeEffect =
        effect(&[], HeapEscapeReturn::Fresh(&[]), false, false);
    pub(super) const CONCAT: HeapEscapeEffect =
        effect(&[], HeapEscapeReturn::Fresh(&[1]), false, false);
    pub(super) const ELEMENT: HeapEscapeEffect =
        effect(&[], HeapEscapeReturn::Element, false, false);
    pub(super) const STORES_ARG1: HeapEscapeEffect =
        effect(&[1], HeapEscapeReturn::Nothing, false, false);
    pub(super) const LEAKS_CONTENTS: HeapEscapeEffect =
        effect(&[], HeapEscapeReturn::Nothing, false, true);
    pub(super) const KEY_LOOKUP: HeapEscapeEffect =
        effect(&[], HeapEscapeReturn::Nothing, true, false);
    pub(super) const KEY_ELEMENT: HeapEscapeEffect =
        effect(&[], HeapEscapeReturn::Element, true, false);
    pub(super) const KEY_STORE: HeapEscapeEffect =
        effect(&[1, 2], HeapEscapeReturn::Element, true, false);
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
