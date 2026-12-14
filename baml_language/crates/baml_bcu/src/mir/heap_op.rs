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

macro_rules! define_heap_ops {
    (
        $(
            group $group:ident {
                $(
                    $tier:ident $variant:ident = $mir_name:ident $(< $($tparam:ident),+ >)? ( $($param:ident),* );
                )*
            }
        )*
    ) => {
        define_heap_ops!(@partition
            pure: []
            alloc: []
            in_place_mut: []
            in_place_mut_alloc: []
            fallible: []
            suspend: []
            rest: [
                $(
                    $(
                        ($tier, $variant, $mir_name, [ $($($tparam),+)? ], [ $($param),* ])
                    )*
                )*
            ]
        );
    };

    // Partition step: route each op into its effect bucket.
    (@partition
        pure: [$($p:tt)*]
        alloc: [$($a:tt)*]
        in_place_mut: [$($m:tt)*]
        in_place_mut_alloc: [$($ma:tt)*]
        fallible: [$($f:tt)*]
        suspend: [$($s:tt)*]
        rest: [(pure, $($entry:tt)*) $($rest:tt)*]
    ) => {
        define_heap_ops!(@partition
            pure: [$($p)* ($($entry)*)]
            alloc: [$($a)*]
            in_place_mut: [$($m)*]
            in_place_mut_alloc: [$($ma)*]
            fallible: [$($f)*]
            suspend: [$($s)*]
            rest: [$($rest)*]
        );
    };
    (@partition
        pure: [$($p:tt)*]
        alloc: [$($a:tt)*]
        in_place_mut: [$($m:tt)*]
        in_place_mut_alloc: [$($ma:tt)*]
        fallible: [$($f:tt)*]
        suspend: [$($s:tt)*]
        rest: [(alloc, $($entry:tt)*) $($rest:tt)*]
    ) => {
        define_heap_ops!(@partition
            pure: [$($p)*]
            alloc: [$($a)* ($($entry)*)]
            in_place_mut: [$($m)*]
            in_place_mut_alloc: [$($ma)*]
            fallible: [$($f)*]
            suspend: [$($s)*]
            rest: [$($rest)*]
        );
    };
    (@partition
        pure: [$($p:tt)*]
        alloc: [$($a:tt)*]
        in_place_mut: [$($m:tt)*]
        in_place_mut_alloc: [$($ma:tt)*]
        fallible: [$($f:tt)*]
        suspend: [$($s:tt)*]
        rest: [(in_place_mut, $($entry:tt)*) $($rest:tt)*]
    ) => {
        define_heap_ops!(@partition
            pure: [$($p)*]
            alloc: [$($a)*]
            in_place_mut: [$($m)* ($($entry)*)]
            in_place_mut_alloc: [$($ma)*]
            fallible: [$($f)*]
            suspend: [$($s)*]
            rest: [$($rest)*]
        );
    };
    (@partition
        pure: [$($p:tt)*]
        alloc: [$($a:tt)*]
        in_place_mut: [$($m:tt)*]
        in_place_mut_alloc: [$($ma:tt)*]
        fallible: [$($f:tt)*]
        suspend: [$($s:tt)*]
        rest: [(in_place_mut_alloc, $($entry:tt)*) $($rest:tt)*]
    ) => {
        define_heap_ops!(@partition
            pure: [$($p)*]
            alloc: [$($a)*]
            in_place_mut: [$($m)*]
            in_place_mut_alloc: [$($ma)* ($($entry)*)]
            fallible: [$($f)*]
            suspend: [$($s)*]
            rest: [$($rest)*]
        );
    };
    (@partition
        pure: [$($p:tt)*]
        alloc: [$($a:tt)*]
        in_place_mut: [$($m:tt)*]
        in_place_mut_alloc: [$($ma:tt)*]
        fallible: [$($f:tt)*]
        suspend: [$($s:tt)*]
        rest: [(fallible, $($entry:tt)*) $($rest:tt)*]
    ) => {
        define_heap_ops!(@partition
            pure: [$($p)*]
            alloc: [$($a)*]
            in_place_mut: [$($m)*]
            in_place_mut_alloc: [$($ma)*]
            fallible: [$($f)* ($($entry)*)]
            suspend: [$($s)*]
            rest: [$($rest)*]
        );
    };
    (@partition
        pure: [$($p:tt)*]
        alloc: [$($a:tt)*]
        in_place_mut: [$($m:tt)*]
        in_place_mut_alloc: [$($ma:tt)*]
        fallible: [$($f:tt)*]
        suspend: [$($s:tt)*]
        rest: [(suspend, $($entry:tt)*) $($rest:tt)*]
    ) => {
        define_heap_ops!(@partition
            pure: [$($p)*]
            alloc: [$($a)*]
            in_place_mut: [$($m)*]
            in_place_mut_alloc: [$($ma)*]
            fallible: [$($f)*]
            suspend: [$($s)* ($($entry)*)]
            rest: [$($rest)*]
        );
    };

    // Base case: emit the 6 typed effect enums.
    (@partition
        pure: [$($p:tt)*]
        alloc: [$($a:tt)*]
        in_place_mut: [$($m:tt)*]
        in_place_mut_alloc: [$($ma:tt)*]
        fallible: [$($f:tt)*]
        suspend: [$($s:tt)*]
        rest: []
    ) => {
        define_heap_ops!(@emit_inline_enum
            /// Read-only, zero-allocation, infallible heap operation.
            ///
            /// Statically never allocates, never mutates, and never throws (even when
            /// the program defines `baml.Cleanup` hooks).
            PureHeapOp, [$($p)*]
        );
        define_heap_ops!(@emit_inline_enum
            /// Read-only on inputs, allocates on the GC heap, never throws on its own.
            ///
            /// May trigger GC (and thus `baml.Cleanup` hooks if the program defines any).
            AllocHeapOp, [$($a)*]
        );
        define_heap_ops!(@emit_inline_enum
            /// In-place mutation, zero GC allocation, infallible.
            ///
            /// Has observable side effects (cannot be eliminated or reordered), but never
            /// allocates or throws.
            InPlaceMutHeapOp, [$($m)*]
        );
        define_heap_ops!(@emit_inline_enum
            /// In-place mutation that may also allocate on the GC heap; never throws on its own.
            ///
            /// Has observable side effects and may trigger GC (and thus `baml.Cleanup` hooks).
            InPlaceMutAllocHeapOp, [$($ma)*]
        );
        define_heap_ops!(@emit_call_enum
            /// Fallible heap/runtime operation that may throw, panic, or invoke user BAML callbacks.
            ///
            /// Never suspends on the scheduler. Always lives in [`super::Terminator::HeapCall`].
            FallibleHeapOp, [$($f)*]
        );
        define_heap_ops!(@emit_call_enum
            /// Suspending heap/scheduler operation that may yield the current task.
            ///
            /// May also throw or observe cancellation. Always lives in [`super::Terminator::HeapCall`].
            SuspendHeapOp, [$($s)*]
        );
    };

    (@emit_inline_enum
        $(#[$meta:meta])*
        $enum_name:ident,
        [ $( ($variant:ident, $mir_name:ident, [], [ $($param:ident),* ]) )* ]
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
        pub enum $enum_name {
            $( $variant, )*
        }

        impl $enum_name {
            /// Every variant of this effect tier, in declaration order.
            pub const ALL: &'static [Self] = &[
                $( Self::$variant, )*
            ];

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

            /// Declared value-parameter names (used for arity checks and diagnostics).
            pub const fn params(self) -> &'static [&'static str] {
                match self {
                    $( Self::$variant => &[ $( stringify!($param), )* ], )*
                }
            }

            /// Required number of value `(args)`.
            pub const fn value_arity(self) -> usize {
                self.params().len()
            }
        }

        impl fmt::Display for $enum_name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }
    };

    (@emit_call_enum
        $(#[$meta:meta])*
        $enum_name:ident,
        [ $( ($variant:ident, $mir_name:ident, [ $($tparam:ident),* ], [ $($param:ident),* ]) )* ]
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
        pub enum $enum_name {
            $( $variant, )*
        }

        impl $enum_name {
            /// Every variant of this effect tier, in declaration order.
            pub const ALL: &'static [Self] = &[
                $( Self::$variant, )*
            ];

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
                    $( Self::$variant => &[ $( stringify!($tparam), )* ], )*
                }
            }

            /// Declared value-parameter names (used for arity checks and diagnostics).
            pub const fn params(self) -> &'static [&'static str] {
                match self {
                    $( Self::$variant => &[ $( stringify!($param), )* ], )*
                }
            }

            /// Required number of `<type_args>`.
            pub const fn type_arity(self) -> usize {
                self.type_params().len()
            }

            /// Required number of value `(args)`.
            pub const fn value_arity(self) -> usize {
                self.params().len()
            }
        }

        impl fmt::Display for $enum_name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

define_heap_ops! {
    group String {
        pure     StringLen      = string_len(s);
        pure     StringByteLen  = string_byte_len(s);
        alloc    StringChars    = string_chars(s);
        alloc    StringSlice    = string_slice(s, start, end);
        alloc    StringToUtf8   = string_to_utf8(s);
        fallible StringFromUtf8 = string_from_utf8(bytes);
    }

    group Array {
        pure               ArrayIsPrimitive   = array_is_primitive(arr);
        pure               ArrayAt            = array_at(arr, idx);
        alloc              ArrayConcat        = array_concat(arr, other);
        alloc              ArrayReverse       = array_reverse(arr);
        alloc              ArraySlice         = array_slice(arr, start, end);
        alloc              ArrayFilled        = array_filled(len, value);
        in_place_mut       ArrayPop           = array_pop(arr);
        in_place_mut       ArrayClear         = array_clear(arr);
        in_place_mut       ArrayRemoveAt      = array_remove_at(arr, idx);
        in_place_mut_alloc ArrayPush          = array_push(arr, item);
        fallible           ArrayInsert        = array_insert(arr, item, idx);
        fallible           ArraySplice        = array_splice(arr, start, count, replace);
        fallible           ArrayJoin          = array_join(arr, sep);
        fallible           ArrayPrimitiveSort = array_primitive_sort(arr);
    }

    group Map {
        alloc        MapEntries     = map_entries(map);
        alloc        MapEntryAt     = map_entry_at(map, idx);
        in_place_mut MapClear       = map_clear(map);
        fallible     MapHas         = map_has(map, key);
        fallible     MapGet         = map_get(map, key);
        fallible     MapIndex       = map_index(map, key);
        fallible     MapSet         = map_set(map, key, value);
        fallible     MapDelete      = map_delete(map, key);
        fallible     MapGetOrInsert = map_get_or_insert(map, key, default);
    }

    group Bytes {
        alloc        BytesConcat   = bytes_concat(bytes, other);
        alloc        BytesSlice    = bytes_slice(bytes, start, end);
        alloc        BytesToString = bytes_to_string(bytes);
        in_place_mut BytesSort     = bytes_sort(bytes);
        fallible     BytesZeroes   = bytes_zeroes(size);
    }

    group Json {
        fallible JsonDecode                = json_decode<T>(input, opts);
        fallible JsonStringify             = json_stringify(val, indent, non_finite, opts);
        fallible JsonFrom                  = json_from(val, opts, target);
        fallible JsonTo                    = json_to<T>(val, opts);
        fallible ToJsonDefault             = to_json_default(val);
        fallible FromJsonStructuralDefault = from_json_structural_default<T>(val);
    }

    group Scheduler {
        pure               FutureState             = future_state(fut);
        pure               FutureId                = future_id(fut);
        pure               CancelTokenIsCancelled  = cancel_token_is_cancelled(tok);
        pure               SemaphoreCapacity       = semaphore_capacity(sem);
        pure               SemaphoreActiveCount    = semaphore_active_count(sem);
        pure               SemaphoreQueuedCount    = semaphore_queued_count(sem);
        pure               SyncAdmitted            = sync_admitted(permit);
        pure               ChannelIsClosed         = channel_is_closed(ch);
        pure               ChannelLen              = channel_len(ch);
        pure               ChannelCapacity         = channel_capacity(ch);
        pure               TaskIdEq                = task_id_eq(lhs, rhs);
        alloc              CancelTokenNew          = cancel_token_new();
        alloc              CancelTokenAny          = cancel_token_any(tokens);
        alloc              SyncHeld                = sync_held(key);
        alloc              ChannelNew              = channel_new(capacity, elem_ty);
        alloc              TaskIdCurrent           = task_id_current();
        alloc              TaskIdHash              = task_id_hash(id);
        alloc              TaskIdToString          = task_id_to_string(id);
        in_place_mut       FutureCancel            = future_cancel(fut);
        in_place_mut       CancelTokenCancel       = cancel_token_cancel(tok);
        in_place_mut       PermitRelease           = permit_release(permit);
        in_place_mut       SyncExit                = sync_exit(key);
        in_place_mut       ChannelClose            = channel_close(ch);
        in_place_mut       ChannelTrySend          = channel_try_send(ch, val);
        in_place_mut       ChannelTryRecv          = channel_try_recv(ch);
        in_place_mut       ChannelLastStatus       = channel_last_status();
        in_place_mut_alloc SyncEnter               = sync_enter(key);
        in_place_mut_alloc SemaphoreAdmit          = semaphore_admit(sem);
        fallible           SemaphoreNew            = semaphore_new(capacity);
        suspend            TaskReport              = task_report(fut);
        suspend            TaskStack               = task_stack(fut);
        suspend            AwaitAny                = await_any(futures);
        suspend            SyncWait                = sync_wait(ticket);
        suspend            SyncWaitPermit          = sync_wait_permit(permit);
        suspend            ChannelSend             = channel_send(ch, val, timeout_ns);
        suspend            ChannelRecv             = channel_recv(ch, timeout_ns);
    }

    group Runtime {
        alloc        DeepCopy                 = deep_copy(val);
        in_place_mut CleanupBegin             = cleanup_begin(obj);
        in_place_mut PreserveErrorContext     = preserve_error_context(err, ctx);
        fallible     ToStringDefault          = to_string_default(val);
        fallible     ToStringPrimitive        = to_string_primitive(val);
        fallible     EqualsStructuralDefault  = equals_structural_default(lhs, rhs);
        fallible     CompareStructuralDefault = compare_structural_default(lhs, rhs);
        fallible     HashStructuralDefault    = hash_structural_default(val, hasher);
        fallible     StackTraceToString       = stack_trace_to_string(trace);
        fallible     ErrorContextToString     = error_context_to_string(ctx);
        suspend      SysSleep                 = sys_sleep(ms);
        suspend      SysCollectGarbage        = sys_collect_garbage();
        suspend      CallHostValue            = call_host_value(handle, args);
    }

    group Ops {
        fallible EqualsEquals     = equals_equals(lhs, rhs);
        fallible DispatchBinaryOp = dispatch_binary_op(op_tag, lhs, rhs);
    }
}

// ============================================================================
// Disjoint MIR Wrappers: InlineHeapOp (Rvalue::Heap) vs CallHeapOp (Terminator::HeapCall)
// ============================================================================

/// Non-throwing, non-suspending heap operation permitted inside [`super::Rvalue::Heap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum InlineHeapOp {
    Pure(PureHeapOp),
    Alloc(AllocHeapOp),
    InPlaceMut(InPlaceMutHeapOp),
    InPlaceMutAlloc(InPlaceMutAllocHeapOp),
}

impl InlineHeapOp {
    /// Canonical MIR text identifier (e.g. `"string_len"`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pure(op) => op.name(),
            Self::Alloc(op) => op.name(),
            Self::InPlaceMut(op) => op.name(),
            Self::InPlaceMutAlloc(op) => op.name(),
        }
    }

    /// 1-to-1 inverse of [`Self::name`].
    pub fn from_name(name: &str) -> Option<Self> {
        if let Some(op) = PureHeapOp::from_name(name) {
            return Some(Self::Pure(op));
        }
        if let Some(op) = AllocHeapOp::from_name(name) {
            return Some(Self::Alloc(op));
        }
        if let Some(op) = InPlaceMutHeapOp::from_name(name) {
            return Some(Self::InPlaceMut(op));
        }
        if let Some(op) = InPlaceMutAllocHeapOp::from_name(name) {
            return Some(Self::InPlaceMutAlloc(op));
        }
        None
    }

    /// Declared value-parameter names.
    pub const fn params(self) -> &'static [&'static str] {
        match self {
            Self::Pure(op) => op.params(),
            Self::Alloc(op) => op.params(),
            Self::InPlaceMut(op) => op.params(),
            Self::InPlaceMutAlloc(op) => op.params(),
        }
    }

    /// Required number of value `(args)`.
    pub const fn value_arity(self) -> usize {
        self.params().len()
    }

    /// True iff this op can allocate on the GC heap (and thus run `baml.Cleanup` hooks).
    ///
    /// Purely structural on the outer variant — zero per-op table lookup.
    pub const fn may_gc(self) -> bool {
        matches!(self, Self::Alloc(_) | Self::InPlaceMutAlloc(_))
    }

    /// True iff this op mutates existing heap or scheduler state in place.
    ///
    /// Purely structural on the outer variant — zero per-op table lookup.
    pub const fn has_side_effects(self) -> bool {
        matches!(self, Self::InPlaceMut(_) | Self::InPlaceMutAlloc(_))
    }

    /// Points-to / thread-locality escape effect for MIR optimization passes.
    ///
    /// Returns `None` for opaque ops (conservatively treated as escaping).
    pub const fn escape_effect(self) -> Option<HeapEscapeEffect> {
        match self {
            Self::Pure(PureHeapOp::StringLen | PureHeapOp::StringByteLen)
            | Self::InPlaceMut(
                InPlaceMutHeapOp::ArrayClear
                | InPlaceMutHeapOp::MapClear
                | InPlaceMutHeapOp::BytesSort,
            ) => Some(HeapEscapeEffect {
                keeps: &[],
                returns: HeapEscapeReturn::Nothing,
                compares_keys: false,
                leaks_contents: false,
            }),
            Self::Alloc(
                AllocHeapOp::StringChars
                | AllocHeapOp::StringSlice
                | AllocHeapOp::StringToUtf8
                | AllocHeapOp::ArrayReverse
                | AllocHeapOp::ArraySlice
                | AllocHeapOp::BytesSlice
                | AllocHeapOp::BytesToString,
            ) => Some(HeapEscapeEffect {
                keeps: &[],
                returns: HeapEscapeReturn::Fresh(&[]),
                compares_keys: false,
                leaks_contents: false,
            }),
            Self::Alloc(AllocHeapOp::ArrayConcat | AllocHeapOp::BytesConcat) => {
                Some(HeapEscapeEffect {
                    keeps: &[],
                    returns: HeapEscapeReturn::Fresh(&[1]),
                    compares_keys: false,
                    leaks_contents: false,
                })
            }
            Self::Pure(PureHeapOp::ArrayAt)
            | Self::InPlaceMut(InPlaceMutHeapOp::ArrayPop | InPlaceMutHeapOp::ArrayRemoveAt) => {
                Some(HeapEscapeEffect {
                    keeps: &[],
                    returns: HeapEscapeReturn::Element,
                    compares_keys: false,
                    leaks_contents: false,
                })
            }
            Self::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush) => Some(HeapEscapeEffect {
                keeps: &[1],
                returns: HeapEscapeReturn::Nothing,
                compares_keys: false,
                leaks_contents: false,
            }),
            _ => None,
        }
    }

    /// Iterate over every `InlineHeapOp` variant.
    pub fn all() -> impl Iterator<Item = Self> {
        PureHeapOp::ALL
            .iter()
            .copied()
            .map(Self::Pure)
            .chain(AllocHeapOp::ALL.iter().copied().map(Self::Alloc))
            .chain(InPlaceMutHeapOp::ALL.iter().copied().map(Self::InPlaceMut))
            .chain(
                InPlaceMutAllocHeapOp::ALL
                    .iter()
                    .copied()
                    .map(Self::InPlaceMutAlloc),
            )
    }
}

impl fmt::Display for InlineHeapOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Fallible or suspending heap operation required to live in [`super::Terminator::HeapCall`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum CallHeapOp {
    Fallible(FallibleHeapOp),
    Suspend(SuspendHeapOp),
}

impl CallHeapOp {
    /// Canonical MIR text identifier (e.g. `"json_decode"`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fallible(op) => op.name(),
            Self::Suspend(op) => op.name(),
        }
    }

    /// 1-to-1 inverse of [`Self::name`].
    pub fn from_name(name: &str) -> Option<Self> {
        if let Some(op) = FallibleHeapOp::from_name(name) {
            return Some(Self::Fallible(op));
        }
        if let Some(op) = SuspendHeapOp::from_name(name) {
            return Some(Self::Suspend(op));
        }
        None
    }

    /// Declared type-parameter names.
    pub const fn type_params(self) -> &'static [&'static str] {
        match self {
            Self::Fallible(op) => op.type_params(),
            Self::Suspend(op) => op.type_params(),
        }
    }

    /// Declared value-parameter names.
    pub const fn params(self) -> &'static [&'static str] {
        match self {
            Self::Fallible(op) => op.params(),
            Self::Suspend(op) => op.params(),
        }
    }

    /// Required number of `<type_args>`.
    pub const fn type_arity(self) -> usize {
        self.type_params().len()
    }

    /// Required number of value `(args)`.
    pub const fn value_arity(self) -> usize {
        self.params().len()
    }

    /// True iff this op may suspend/yield the current task on the scheduler.
    ///
    /// Purely structural on the outer variant — zero per-op table lookup.
    pub const fn may_suspend(self) -> bool {
        matches!(self, Self::Suspend(_))
    }

    /// Points-to / thread-locality escape effect for MIR optimization passes.
    ///
    /// Returns `None` for opaque ops (conservatively treated as escaping).
    pub const fn escape_effect(self) -> Option<HeapEscapeEffect> {
        match self {
            Self::Fallible(FallibleHeapOp::ArrayInsert) => Some(HeapEscapeEffect {
                keeps: &[1],
                returns: HeapEscapeReturn::Nothing,
                compares_keys: false,
                leaks_contents: false,
            }),
            Self::Fallible(FallibleHeapOp::ArrayJoin) => Some(HeapEscapeEffect {
                keeps: &[],
                returns: HeapEscapeReturn::Nothing,
                compares_keys: false,
                leaks_contents: true,
            }),
            Self::Fallible(FallibleHeapOp::MapHas) => Some(HeapEscapeEffect {
                keeps: &[],
                returns: HeapEscapeReturn::Nothing,
                compares_keys: true,
                leaks_contents: false,
            }),
            Self::Fallible(
                FallibleHeapOp::MapGet | FallibleHeapOp::MapIndex | FallibleHeapOp::MapDelete,
            ) => Some(HeapEscapeEffect {
                keeps: &[],
                returns: HeapEscapeReturn::Element,
                compares_keys: true,
                leaks_contents: false,
            }),
            Self::Fallible(FallibleHeapOp::MapSet | FallibleHeapOp::MapGetOrInsert) => {
                Some(HeapEscapeEffect {
                    keeps: &[1, 2],
                    returns: HeapEscapeReturn::Element,
                    compares_keys: true,
                    leaks_contents: false,
                })
            }
            _ => None,
        }
    }

    /// Iterate over every `CallHeapOp` variant.
    pub fn all() -> impl Iterator<Item = Self> {
        FallibleHeapOp::ALL
            .iter()
            .copied()
            .map(Self::Fallible)
            .chain(SuspendHeapOp::ALL.iter().copied().map(Self::Suspend))
    }
}

impl fmt::Display for CallHeapOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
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
    fn escape_effect_indices_within_arity() {
        for op in InlineHeapOp::all() {
            if let Some(effect) = op.escape_effect() {
                assert!(
                    op.value_arity() >= 1,
                    "escape effect on zero-arg op `{}`",
                    op.name()
                );
                for &idx in effect.keeps {
                    assert!(idx < op.value_arity(), "keeps index OOB on `{}`", op.name());
                }
                if let HeapEscapeReturn::Fresh(sources) = effect.returns {
                    for &idx in sources {
                        assert!(
                            idx < op.value_arity(),
                            "fresh source index OOB on `{}`",
                            op.name()
                        );
                    }
                }
            }
        }
        for op in CallHeapOp::all() {
            if let Some(effect) = op.escape_effect() {
                assert!(
                    op.value_arity() >= 1,
                    "escape effect on zero-arg op `{}`",
                    op.name()
                );
                for &idx in effect.keeps {
                    assert!(idx < op.value_arity(), "keeps index OOB on `{}`", op.name());
                }
                if let HeapEscapeReturn::Fresh(sources) = effect.returns {
                    for &idx in sources {
                        assert!(
                            idx < op.value_arity(),
                            "fresh source index OOB on `{}`",
                            op.name()
                        );
                    }
                }
            }
        }
    }
}
