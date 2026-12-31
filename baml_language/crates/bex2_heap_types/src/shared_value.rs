use std::{
    cell::UnsafeCell,
    ptr::{self, NonNull},
};

use crate::Value;

/// Provides synchronized access on a [`Value`].
/// Must never be accessed while aliasing with an unsynchronized `Value`
///
/// A slot is laid out as a `Value` is. What differs is how it is read and
/// written: [`get`](Self::get) and [`swap_unbarriered`](Self::swap_unbarriered)
/// are whole for every worker at once, and the unsynchronized ones are for a
/// slot that only one worker can reach.
///
/// How the two words are kept whole depends on the target: see
/// [`SLOT_SYNC`]. Either way a read may write the slot, so a slot is never in
/// read-only memory.
#[repr(transparent)]
pub struct SharedValue(UnsafeCell<Value>);
const _: () = assert!(::core::mem::size_of::<Value>() == ::core::mem::size_of::<SharedValue>());
const _: () = assert!(::core::mem::align_of::<Value>() == ::core::mem::align_of::<SharedValue>());

// SAFETY: every access to the two words goes through `slot`, which keeps them
// whole. What a value points at is the heap's to keep usable by every worker.
#[expect(unsafe_code)]
unsafe impl Send for SharedValue {}
// SAFETY: as above.
#[expect(unsafe_code)]
unsafe impl Sync for SharedValue {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlotSync {
    Atomic128,
    /// The [`BUSY`](crate::ValueHeaderFlags::BUSY) flag of the header is a
    /// lock on the two words: whoever reads or writes the header holds the
    /// flag while it touches the payload, readers included.
    BusyBit,
    /// Plain reads and writes: the target has one thread.
    SingleThread,
}

/// What this target uses. Compiled code that shares a slot with
/// [`SharedValue`] has to use the same: a worker that reads the sixteen bytes
/// as one unit does not look at the busy flag.
pub const SLOT_SYNC: SlotSync = slot::SYNC;

/// Whether an aligned 16-byte SSE move is one atomic access on this processor:
/// Intel and AMD guarantee it for every one that has AVX, whichever encoding
/// the instruction uses. Asked at run time, because programs are compiled for
/// processors without AVX, and `lock cmpxchg16b` costs 20 times as much.
///
/// Workers may disagree about the answer: where a move is atomic, it is also
/// atomic with respect to `lock cmpxchg16b`.
pub fn detect_slot_moves() -> bool {
    #[cfg(all(not(miri), target_arch = "x86_64"))]
    let atomic = slot::detect_moves();
    #[cfg(not(all(not(miri), target_arch = "x86_64")))]
    let atomic = false;
    atomic
}

impl SharedValue {
    pub const fn new(value: Value) -> Self {
        Self(UnsafeCell::new(value))
    }

    pub const fn get_mut(&mut self) -> &mut Value {
        self.0.get_mut()
    }

    pub const fn into_inner(self) -> Value {
        self.0.into_inner()
    }

    #[expect(unsafe_code)]
    pub const fn from_mut(value: &mut Value) -> &mut Self {
        // SAFETY: a slot is a transparent wrapper of a value, and the value
        // is borrowed for as long as the slot is.
        unsafe { &mut *ptr::from_mut(value).cast::<Self>() }
    }

    #[expect(unsafe_code)]
    pub const fn from_mut_slice(values: &mut [Value]) -> &mut [Self] {
        // SAFETY: as in `from_mut`, for each of them.
        unsafe { &mut *(ptr::from_mut(values) as *mut [Self]) }
    }

    /// The value at `value`, as a slot.
    ///
    /// # Safety
    ///
    /// For all of `'a`, `value` is a value that is allocated and that is read
    /// and written only as a slot is.
    #[expect(unsafe_code)]
    pub const unsafe fn from_ptr<'a>(value: NonNull<Value>) -> &'a Self {
        // SAFETY: a slot is a transparent wrapper of a value, and the rest is
        // the caller's contract.
        unsafe { value.cast::<Self>().as_ref() }
    }

    pub const fn as_ptr(&self) -> *mut Value {
        self.0.get()
    }

    /// Reads the slot with no synchronization.
    ///
    /// # Safety
    ///
    /// Nothing else is reading or writing the slot at the same time, with
    /// synchronization or without: a synchronized read may write the slot.
    /// This is so for a slot of an object that only one worker can reach.
    #[expect(unsafe_code)]
    pub const unsafe fn get_unsynchronized(&self) -> Value {
        // SAFETY: the caller's contract.
        unsafe { self.0.get().read() }
    }

    /// Writes the slot with no synchronization, and returns what it held.
    ///
    /// # Safety
    ///
    /// As for [`Self::get_unsynchronized`].
    #[expect(unsafe_code)]
    pub const unsafe fn swap_unsynchronized(&self, value: Value) -> Value {
        // SAFETY: the caller's contract.
        unsafe { self.0.get().replace(value) }
    }

    /// The slot as a value, to read with no synchronization.
    ///
    /// # Safety
    ///
    /// For as long as the reference is used, nothing writes the slot, and
    /// nothing reads it with synchronization.
    #[expect(unsafe_code)]
    pub const unsafe fn as_unsynchronized(&self) -> &Value {
        // SAFETY: the caller's contract.
        unsafe { &*self.0.get() }
    }

    /// Slots as values, to read with no synchronization.
    ///
    /// # Safety
    ///
    /// As for [`Self::as_unsynchronized`], for each of them.
    #[expect(unsafe_code)]
    pub const unsafe fn as_unsynchronized_slice(slots: &[Self]) -> &[Value] {
        // SAFETY: a slot is a transparent wrapper of a value, and the rest is
        // the caller's contract.
        unsafe { &*(ptr::from_ref(slots) as *const [Value]) }
    }

    #[expect(unsafe_code)]
    pub fn get(&self) -> Value {
        // SAFETY: the cell holds a value, which is two initialized words
        // aligned to sixteen bytes, and what the slot gives back is the two
        // words the slot was made with or one `swap` stored.
        unsafe { Value::from_words(slot::load(self.0.get().cast())) }
    }

    #[expect(unsafe_code)]
    pub fn get_relaxed(&self) -> Value {
        // SAFETY: as in `get`.
        unsafe { Value::from_words(slot::load_relaxed(self.0.get().cast())) }
    }

    /// Low-level, **unbarriered** tear-free atomic 128-bit swap.
    ///
    /// # Safety
    /// This method does **not** run the generational GC card-table write barrier.
    /// A swap into a GC-heap slot MUST dirty the slot's 512B card so Old→Young
    /// and LOS→Young edges are tracked. Call `swap_unbarriered` directly ONLY when:
    /// - implementing a write barrier that dirties the card immediately after,
    /// - writing an immediate non-object value, or
    /// - writing to a non-GC-heap slot (e.g. a stack/test `SharedValue`).
    #[expect(unsafe_code)]
    pub unsafe fn swap_unbarriered(&self, value: Value) -> Value {
        let new = value.to_words();
        debug_assert!(
            new[0] & Value::BUSY_WORD == 0,
            "a value outside a slot never has the busy flag"
        );
        // SAFETY: as in `get`.
        unsafe { Value::from_words(slot::swap(self.0.get().cast(), new)) }
    }

    /// Low-level, **unbarriered** tear-free, publication-safe 128-bit store.
    ///
    /// # Safety
    /// This method does **not** run the generational GC card-table write barrier.
    /// Mutations to GC-heap slots MUST go through `bex2_heap::Heap::store_slot`,
    /// `store_immediate`, or `init_nursery_slot` so Old→Young and LOS→Young edges
    /// dirty their 512B card. Call `store_pub_unbarriered` directly ONLY when:
    /// - implementing a write barrier that dirties the card immediately after,
    /// - writing an immediate non-object value, or
    /// - writing to a non-GC-heap slot (e.g. a stack/test `SharedValue`).
    #[expect(unsafe_code)]
    pub unsafe fn store_pub_unbarriered(&self, value: Value) {
        let new = value.to_words();
        debug_assert!(
            new[0] & Value::BUSY_WORD == 0,
            "a value outside a slot never has the busy flag"
        );
        // SAFETY: as in `get`.
        unsafe { slot::store_pub(self.0.get().cast(), new) }
    }

    /// Low-level, **unbarriered** tear-free atomic 128-bit compare-exchange.
    ///
    /// Atomically compares this slot against `expected`, replacing it with `new` if equal.
    ///
    /// # Safety
    /// This method does **not** run the generational GC card-table write barrier.
    /// A compare-exchange on a GC-heap slot MUST dirty the slot's 512B card so
    /// Old→Young and LOS→Young edges are tracked. Call
    /// `compare_exchange_unbarriered` directly ONLY when:
    /// - implementing a write barrier that dirties the card immediately after,
    /// - writing an immediate non-object value, or
    /// - writing to a non-GC-heap slot (e.g. a stack/test `SharedValue`).
    #[expect(unsafe_code)]
    pub unsafe fn compare_exchange_unbarriered(
        &self,
        expected: Value,
        new: Value,
    ) -> Result<Value, Value> {
        let exp = expected.to_words();
        let next = new.to_words();
        debug_assert!(
            next[0] & Value::BUSY_WORD == 0,
            "a value outside a slot never has the busy flag"
        );
        // SAFETY: as in `get`.
        match unsafe { slot::cas(self.0.get().cast(), exp, next) } {
            Ok(old) => Ok(unsafe { Value::from_words(old) }),
            Err(cur) => Err(unsafe { Value::from_words(cur) }),
        }
    }
}

/// Tear-free, relaxed 128-bit load from a 16-byte-aligned `u128`.
///
/// # Safety
///
/// `ptr` must be non-null, 16-byte aligned, and valid for reads (and writable
/// on targets using [`SlotSync::BusyBit`], where bit 63 of the low word must
/// remain clear).
#[inline]
#[expect(unsafe_code)]
pub unsafe fn atomic_load_u128_relaxed(ptr: *const u128) -> u128 {
    debug_assert!(!ptr.is_null(), "atomic_load_u128_relaxed: null pointer");
    debug_assert_eq!(
        (ptr as usize) % 16,
        0,
        "atomic_load_u128_relaxed: pointer {ptr:p} is not 16-byte aligned"
    );
    // SAFETY: caller's contract.
    let [lo, hi] = unsafe { slot::load_relaxed(ptr.cast()) };
    u128::from(lo) | (u128::from(hi) << 64)
}

/// Tear-free, publication-safe 128-bit store to a 16-byte-aligned `u128`.
///
/// # Safety
///
/// `ptr` must be non-null, 16-byte aligned, and valid for writes. On targets
/// using [`SlotSync::BusyBit`], bit 63 of the low word of `val` must be clear.
#[inline]
#[expect(
    unsafe_code,
    clippy::cast_possible_truncation,
    reason = "splitting a u128 into low/high u64 words"
)]
pub unsafe fn atomic_store_u128_pub(ptr: *mut u128, val: u128) {
    debug_assert!(!ptr.is_null(), "atomic_store_u128_pub: null pointer");
    debug_assert_eq!(
        (ptr as usize) % 16,
        0,
        "atomic_store_u128_pub: pointer {ptr:p} is not 16-byte aligned"
    );
    let words = [val as u64, (val >> 64) as u64];
    debug_assert!(
        SLOT_SYNC != SlotSync::BusyBit || words[0] & Value::BUSY_WORD == 0,
        "low word bit 63 is reserved on BusyBit targets"
    );
    // SAFETY: caller's contract.
    unsafe { slot::store_pub(ptr.cast(), words) }
}

/// The sixteen bytes as one unit, with the exclusive pair instructions every
/// aarch64 processor has. The standard library has no stable 128-bit atomic.
#[cfg(all(not(miri), target_arch = "aarch64"))]
#[expect(unsafe_code)]
mod slot {
    use std::arch::asm;

    use super::SlotSync;

    pub(super) const SYNC: SlotSync = SlotSync::Atomic128;

    /// # Safety
    ///
    /// `slot` is two initialized words, aligned to sixteen bytes, that
    /// nothing reads or writes but as one atomic unit.
    pub(super) unsafe fn load(slot: *mut [u64; 2]) -> [u64; 2] {
        let (header, payload): (u64, u64);
        // SAFETY: the caller's contract. Each `out` register is distinct from
        // every other operand, which the two instructions require.
        unsafe {
            asm!(
                "2:",
                "ldaxp {header}, {payload}, [{slot}]",
                // The load alone may be of two halves from different stores.
                // It is of one store exactly when storing the same pair back
                // succeeds.
                "stlxp {status:w}, {header}, {payload}, [{slot}]",
                "cbnz {status:w}, 2b",
                slot = in(reg) slot,
                header = out(reg) header,
                payload = out(reg) payload,
                status = out(reg) _,
                options(nostack, preserves_flags),
            );
        }
        [header, payload]
    }

    /// # Safety
    ///
    /// As for [`load`] (read-only is sufficient on `FEAT_LSE2` / Apple Silicon).
    pub(super) unsafe fn load_relaxed(slot: *const [u64; 2]) -> [u64; 2] {
        #[cfg(any(target_os = "macos", target_feature = "lse2"))]
        {
            let (header, payload): (u64, u64);
            // SAFETY: under FEAT_LSE2, a 16-byte-aligned `ldp` is single-copy atomic.
            unsafe {
                asm!(
                    "ldp {header}, {payload}, [{slot}]",
                    slot = in(reg) slot,
                    header = out(reg) header,
                    payload = out(reg) payload,
                    options(nostack, preserves_flags),
                );
            }
            [header, payload]
        }

        #[cfg(not(any(target_os = "macos", target_feature = "lse2")))]
        {
            // SAFETY: caller's contract.
            unsafe { load(slot.cast_mut()) }
        }
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn swap(slot: *mut [u64; 2], new: [u64; 2]) -> [u64; 2] {
        let (header, payload): (u64, u64);
        // SAFETY: as in `load`.
        unsafe {
            asm!(
                "2:",
                "ldaxp {header}, {payload}, [{slot}]",
                "stlxp {status:w}, {new_header}, {new_payload}, [{slot}]",
                "cbnz {status:w}, 2b",
                slot = in(reg) slot,
                new_header = in(reg) new[0],
                new_payload = in(reg) new[1],
                header = out(reg) header,
                payload = out(reg) payload,
                status = out(reg) _,
                options(nostack, preserves_flags),
            );
        }
        [header, payload]
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn store_pub(slot: *mut [u64; 2], new: [u64; 2]) {
        #[cfg(any(target_os = "macos", target_feature = "lse2"))]
        {
            // SAFETY: `dmb ishst` orders prior object-init stores before single-copy atomic `stp`.
            unsafe {
                asm!(
                    "dmb ishst",
                    "stp {lo}, {hi}, [{slot}]",
                    slot = in(reg) slot,
                    lo = in(reg) new[0],
                    hi = in(reg) new[1],
                    options(nostack, preserves_flags),
                );
            }
        }

        #[cfg(not(any(target_os = "macos", target_feature = "lse2")))]
        {
            // SAFETY: caller's contract.
            let _ = unsafe { swap(slot, new) };
        }
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn cas(
        slot: *mut [u64; 2],
        expected: [u64; 2],
        new: [u64; 2],
    ) -> Result<[u64; 2], [u64; 2]> {
        let (cur_lo, cur_hi): (u64, u64);
        // SAFETY: caller's contract; exclusive pair loop ensures non-torn
        // observation even on mismatch without FEAT_LSE2.
        unsafe {
            asm!(
                "2:",
                "ldaxp {cur_lo}, {cur_hi}, [{slot}]",
                "cmp {cur_lo}, {exp_lo}",
                "ccmp {cur_hi}, {exp_hi}, #0, eq",
                "csel {wr_lo}, {new_lo}, {cur_lo}, eq",
                "csel {wr_hi}, {new_hi}, {cur_hi}, eq",
                "stlxp {status:w}, {wr_lo}, {wr_hi}, [{slot}]",
                "cbnz {status:w}, 2b",
                slot = in(reg) slot,
                exp_lo = in(reg) expected[0],
                exp_hi = in(reg) expected[1],
                new_lo = in(reg) new[0],
                new_hi = in(reg) new[1],
                cur_lo = out(reg) cur_lo,
                cur_hi = out(reg) cur_hi,
                wr_lo = out(reg) _,
                wr_hi = out(reg) _,
                status = out(reg) _,
                options(nostack),
            );
        }
        let observed = [cur_lo, cur_hi];
        if observed == expected {
            Ok(observed)
        } else {
            Err(observed)
        }
    }
}

/// The sixteen bytes as one unit, with `lock cmpxchg16b`. Compiled
/// unconditionally on x86-64 using per-function `#[target_feature(enable = "cmpxchg16b")]`
/// so standard x86-64 builds never silently fall back to `SlotSync::BusyBit`
/// (which would disagree with Cranelift-compiled code). Runtime startup asserts
/// `is_x86_feature_detected!("cmpxchg16b")` so pre-2006 CPUs abort cleanly.
#[cfg(all(not(miri), target_arch = "x86_64"))]
#[expect(unsafe_code)]
mod slot {
    use std::{
        arch::{asm, is_x86_feature_detected, x86_64::__m128i},
        mem,
        sync::atomic::{AtomicBool, Ordering},
    };

    use super::SlotSync;

    pub(super) const SYNC: SlotSync = SlotSync::Atomic128;

    /// Raw 16-byte compare-exchange via inline `lock cmpxchg16b`.
    ///
    /// We use inline assembly rather than `std::arch::x86_64::cmpxchg16b`
    /// because the stdlib intrinsic delegates to `core::sync::atomic`, which
    /// emits an unresolved `__atomic_compare_exchange_16` libcall at
    /// `opt-level = 0` / without crate-wide `-C target-feature=+cmpxchg16b`.
    ///
    /// # Safety
    ///
    /// `slot` must be 16-byte aligned, writable, and valid for 16 bytes, and
    /// the host CPU must support `cmpxchg16b` (asserted at runtime startup).
    #[inline]
    #[target_feature(enable = "cmpxchg16b")]
    unsafe fn cmpxchg16b_raw(slot: *mut [u64; 2], expected: [u64; 2], new: [u64; 2]) -> [u64; 2] {
        let cur_lo: u64;
        let cur_hi: u64;
        // SAFETY: caller's contract. `rbx` cannot be named as an operand, so
        // `new[0]` comes in through `rsi`, is swapped into `rbx` for the
        // instruction, and `rbx` is restored before the block ends. Every
        // operand is a fixed register: LLVM may give a `reg` operand `rbx`,
        // and a slot pointer in `rbx` would be swapped for `new[0]` before
        // the instruction reads it.
        unsafe {
            asm!(
                "xchg rsi, rbx",
                "lock cmpxchg16b xmmword ptr [rdi]",
                "mov rbx, rsi",
                in("rdi") slot,
                inout("rsi") new[0] => _,
                in("rcx") new[1],
                inout("rax") expected[0] => cur_lo,
                inout("rdx") expected[1] => cur_hi,
                options(nostack),
            );
        }
        [cur_lo, cur_hi]
    }

    /// # Safety
    ///
    /// `slot` is two initialized words, aligned to sixteen bytes, that
    /// nothing reads or writes but as one atomic unit, and the host CPU
    /// supports `cmpxchg16b` (asserted at runtime startup).
    #[target_feature(enable = "cmpxchg16b")]
    pub(super) unsafe fn load(slot: *mut [u64; 2]) -> [u64; 2] {
        // The instruction always says what the slot held. Where that is the
        // zero it is compared with, it stores the same zero back.
        // SAFETY: the caller's contract, and `cmpxchg16b` is enabled on this fn.
        unsafe { cmpxchg16b_raw(slot, [0, 0], [0, 0]) }
    }

    /// Whether slots are read and written with `movdqa`. False until a slot is
    /// first used, which finds out: see [`super::detect_slot_moves`].
    static ATOMIC_MOVES: AtomicBool = AtomicBool::new(false);

    #[inline]
    fn atomic_moves() -> bool {
        #[cfg(test)]
        if super::tests::WITHOUT_AVX.get() {
            return false;
        }
        ATOMIC_MOVES.load(Ordering::Relaxed)
    }

    pub(super) fn detect_moves() -> bool {
        let atomic = is_x86_feature_detected!("avx");
        ATOMIC_MOVES.store(atomic, Ordering::Relaxed);
        atomic
    }

    /// # Safety
    ///
    /// As for [`load`].
    #[inline]
    pub(super) unsafe fn load_relaxed(slot: *const [u64; 2]) -> [u64; 2] {
        let value: __m128i;
        if atomic_moves() {
            // SAFETY: the caller's contract; atomic, as was just checked.
            unsafe {
                asm!(
                    "movdqa {value}, xmmword ptr [{slot}]",
                    slot = in(reg) slot,
                    value = out(xmm_reg) value,
                    options(nostack, preserves_flags, readonly),
                );
            }
        } else {
            // SAFETY: the caller's contract.
            value = unsafe { load_locked(slot.cast_mut()) };
        }
        // SAFETY: both are 16 bytes of integers.
        unsafe { mem::transmute::<__m128i, [u64; 2]>(value) }
    }

    /// [`load`], until AVX is detected or if there is none. Gives a vector, which is returned
    /// in a register: two words are returned in memory, and then callers keep
    /// the value in memory even where this is not called.
    #[cold]
    #[inline(never)]
    unsafe fn load_locked(slot: *mut [u64; 2]) -> __m128i {
        detect_moves();
        // SAFETY: the caller's contract; both are 16 bytes of integers.
        unsafe { mem::transmute::<[u64; 2], __m128i>(load(slot)) }
    }

    /// # Safety
    ///
    /// As for [`load`].
    #[target_feature(enable = "cmpxchg16b")]
    pub(super) unsafe fn swap(slot: *mut [u64; 2], new: [u64; 2]) -> [u64; 2] {
        let mut expected = [0, 0];
        loop {
            // SAFETY: as in `load`.
            let held = unsafe { cmpxchg16b_raw(slot, expected, new) };
            if held == expected {
                return held;
            }
            expected = held;
        }
    }

    /// # Safety
    ///
    /// As for [`load`].
    #[inline]
    pub(super) unsafe fn store_pub(slot: *mut [u64; 2], new: [u64; 2]) {
        // SAFETY: both are 16 bytes of integers.
        let value = unsafe { mem::transmute::<[u64; 2], __m128i>(new) };
        if atomic_moves() {
            // SAFETY: the caller's contract; atomic, as was just checked. No
            // store before this one is seen after it on x86.
            unsafe {
                asm!(
                    "movdqa xmmword ptr [{slot}], {value}",
                    slot = in(reg) slot,
                    value = in(xmm_reg) value,
                    options(nostack, preserves_flags),
                );
            }
        } else {
            // SAFETY: the caller's contract.
            unsafe { store_locked(slot, value) };
        }
    }

    /// [`swap`], until AVX is detected or if there is none.
    #[cold]
    #[inline(never)]
    unsafe fn store_locked(slot: *mut [u64; 2], new: __m128i) {
        detect_moves();
        // SAFETY: the caller's contract; both are 16 bytes of integers.
        let _ = unsafe { swap(slot, mem::transmute::<__m128i, [u64; 2]>(new)) };
    }

    /// # Safety
    ///
    /// As for [`load`].
    #[target_feature(enable = "cmpxchg16b")]
    pub(super) unsafe fn cas(
        slot: *mut [u64; 2],
        expected: [u64; 2],
        new: [u64; 2],
    ) -> Result<[u64; 2], [u64; 2]> {
        // SAFETY: caller's contract.
        let observed = unsafe { cmpxchg16b_raw(slot, expected, new) };
        if observed == expected {
            Ok(observed)
        } else {
            Err(observed)
        }
    }
}

/// One thread runs a wasm module built without `atomics`, so two plain words
/// are one unit.
#[cfg(all(not(miri), target_family = "wasm", not(target_feature = "atomics")))]
#[expect(unsafe_code)]
mod slot {
    use super::SlotSync;

    pub(super) const SYNC: SlotSync = SlotSync::SingleThread;

    pub(super) unsafe fn load(slot: *mut [u64; 2]) -> [u64; 2] {
        // SAFETY: the caller's contract.
        unsafe { slot.read() }
    }

    pub(super) unsafe fn load_relaxed(slot: *const [u64; 2]) -> [u64; 2] {
        // SAFETY: the caller's contract.
        unsafe { slot.read() }
    }

    pub(super) unsafe fn swap(slot: *mut [u64; 2], new: [u64; 2]) -> [u64; 2] {
        // SAFETY: the caller's contract.
        unsafe { slot.replace(new) }
    }

    pub(super) unsafe fn store_pub(slot: *mut [u64; 2], new: [u64; 2]) {
        // SAFETY: the caller's contract.
        unsafe { slot.write(new) };
    }

    pub(super) unsafe fn cas(
        slot: *mut [u64; 2],
        expected: [u64; 2],
        new: [u64; 2],
    ) -> Result<[u64; 2], [u64; 2]> {
        // SAFETY: the caller's contract.
        let observed = unsafe { slot.read() };
        if observed != expected {
            return Err(observed);
        }
        // SAFETY: the caller's contract.
        unsafe { slot.write(new) };
        Ok(observed)
    }
}

/// The busy flag: for a target with no 128-bit atomic instruction, and for
/// Miri, which does not run assembly.
#[cfg(any(
    miri,
    not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_family = "wasm", not(target_feature = "atomics"))
    ))
))]
#[expect(unsafe_code)]
mod slot {
    use std::{
        hint,
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::SlotSync;
    use crate::Value;

    pub(super) const SYNC: SlotSync = SlotSync::BusyBit;

    /// # Safety
    ///
    /// `slot` is two initialized words that nothing reads or writes but
    /// through this module.
    pub(super) unsafe fn load(slot: *mut [u64; 2]) -> [u64; 2] {
        // SAFETY: the caller's contract.
        let (header, payload) = unsafe { words(slot) };
        let held = lock(header);
        let value = [held, payload.load(Ordering::SeqCst)];
        header.store(held, Ordering::SeqCst);
        value
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn load_relaxed(slot: *const [u64; 2]) -> [u64; 2] {
        // SAFETY: under BusyBit, readers synchronize via the busy bit.
        unsafe { load(slot.cast_mut()) }
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn swap(slot: *mut [u64; 2], new: [u64; 2]) -> [u64; 2] {
        // SAFETY: the caller's contract.
        let (header, payload) = unsafe { words(slot) };
        let held = lock(header);
        let old = [held, payload.swap(new[1], Ordering::SeqCst)];
        // The release: the new header, which publishes the payload under it.
        // Never with the flag, whatever was passed: a slot stored with it is
        // one that no worker holds and none can take.
        header.store(new[0] & !Value::BUSY_WORD, Ordering::SeqCst);
        old
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn store_pub(slot: *mut [u64; 2], new: [u64; 2]) {
        // SAFETY: caller's contract.
        let _ = unsafe { swap(slot, new) };
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn cas(
        slot: *mut [u64; 2],
        expected: [u64; 2],
        new: [u64; 2],
    ) -> Result<[u64; 2], [u64; 2]> {
        // SAFETY: the caller's contract.
        let (header, payload) = unsafe { words(slot) };
        let held = lock(header);
        let observed = [held, payload.load(Ordering::SeqCst)];
        if observed == expected {
            payload.store(new[1], Ordering::SeqCst);
            header.store(new[0] & !Value::BUSY_WORD, Ordering::SeqCst);
            Ok(observed)
        } else {
            header.store(held, Ordering::SeqCst);
            Err(observed)
        }
    }

    /// The header word and the payload word.
    ///
    /// # Safety
    ///
    /// As for [`load`].
    const unsafe fn words<'a>(slot: *mut [u64; 2]) -> (&'a AtomicU64, &'a AtomicU64) {
        let header = slot.cast::<u64>();
        // SAFETY: the caller's contract: two initialized words at the
        // alignment of a word, read and written only through these atomics.
        unsafe {
            (
                AtomicU64::from_ptr(header),
                AtomicU64::from_ptr(header.add(1)),
            )
        }
    }

    #[allow(clippy::assertions_on_constants)]
    fn lock(header: &AtomicU64) -> u64 {
        loop {
            let old = header.fetch_or(Value::BUSY_WORD, Ordering::SeqCst);
            if old & Value::BUSY_WORD == 0 {
                return old;
            }
            // Wasm runs one worker that never preempts inside this module, so
            // a held flag there means a slot was left locked.
            debug_assert!(
                !cfg!(target_family = "wasm"),
                "SharedValue slot found busy on a single-worker target"
            );
            hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, thread};

    use super::{
        SLOT_SYNC, SharedValue, SlotSync, atomic_load_u128_relaxed, atomic_store_u128_pub,
    };
    use crate::Value;

    thread_local! {
        /// Makes this thread use slots as it would on an x86-64 processor
        /// without AVX.
        pub(super) static WITHOUT_AVX: Cell<bool> = const { Cell::new(false) };
    }

    #[test]
    fn slot_sync_is_atomic128_on_aarch64_and_x86_64() {
        #[cfg(all(not(miri), any(target_arch = "aarch64", target_arch = "x86_64")))]
        assert_eq!(SLOT_SYNC, SlotSync::Atomic128);
        #[cfg(miri)]
        assert_eq!(SLOT_SYNC, SlotSync::BusyBit);
    }

    #[expect(unsafe_code)]
    fn value(tag: u8) -> Value {
        let header = u64::from_ne_bytes([tag, 0, 0, 0, 0, 0, 0, 0]);
        // SAFETY: the tags used here are of immediates, whose payload is any
        // word.
        unsafe { Value::from_words([header, u64::from(tag) * 0x0101_0101_0101_0101]) }
    }

    fn tag_of(value: Value) -> u8 {
        let [header, payload] = value.to_words();
        let tag = header.to_ne_bytes()[0];
        assert_eq!(header, u64::from_ne_bytes([tag, 0, 0, 0, 0, 0, 0, 0]));
        assert_eq!(
            payload,
            u64::from(tag) * 0x0101_0101_0101_0101,
            "torn value"
        );
        tag
    }

    #[test]
    #[expect(unsafe_code)]
    fn swap_returns_what_was_held() {
        let slot = SharedValue::new(value(2));
        assert_eq!(tag_of(slot.get()), 2);
        // SAFETY: stack test slot holding immediate values, not a GC heap slot.
        assert_eq!(tag_of(unsafe { slot.swap_unbarriered(value(3)) }), 2);
        assert_eq!(tag_of(slot.get()), 3);
        // SAFETY: stack test slot holding immediate values, not a GC heap slot.
        assert_eq!(tag_of(unsafe { slot.swap_unbarriered(value(2)) }), 3);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_slot_that_one_worker_has_is_read_and_written_with_no_synchronization() {
        let slot = SharedValue::new(value(2));
        // SAFETY: here and below, nothing else has the slot.
        assert_eq!(tag_of(unsafe { slot.get_unsynchronized() }), 2);
        assert_eq!(tag_of(unsafe { slot.swap_unsynchronized(value(3)) }), 2);
        assert_eq!(tag_of(*unsafe { slot.as_unsynchronized() }), 3);
        assert_eq!(tag_of(slot.get()), 3);

        let mut values = [value(1), value(2)];
        let slots = SharedValue::from_mut_slice(&mut values);
        // SAFETY: stack test slot holding immediate values, not a GC heap slot.
        assert_eq!(tag_of(unsafe { slots[1].swap_unbarriered(value(3)) }), 2);
        let read = unsafe { SharedValue::as_unsynchronized_slice(slots) };
        assert_eq!([tag_of(read[0]), tag_of(read[1])], [1, 3]);
        *SharedValue::from_mut(&mut values[0]).get_mut() = value(2);
        assert_eq!(values.map(tag_of), [2, 3]);
    }

    #[test]
    #[expect(unsafe_code)]
    fn no_worker_sees_a_torn_value() {
        let slot = SharedValue::new(value(1));
        let rounds = if cfg!(miri) { 40 } else { 20_000 };
        thread::scope(|scope| {
            for writer in [2, 3] {
                let slot = &slot;
                scope.spawn(move || {
                    for _ in 0..rounds {
                        // SAFETY: stack test slot holding immediate values.
                        tag_of(unsafe { slot.swap_unbarriered(value(writer)) });
                    }
                });
            }
            for _ in 0..2 {
                scope.spawn(|| {
                    for _ in 0..rounds {
                        tag_of(slot.get());
                    }
                });
            }
        });
        assert!(matches!(tag_of(slot.get()), 2 | 3));
    }

    /// Compiled code uses `cmpxchg16b` on slots that the runtime, on a
    /// processor with AVX, reads and writes with `movdqa`.
    #[test]
    #[expect(unsafe_code)]
    fn no_worker_sees_a_torn_value_whichever_instructions_the_others_use() {
        let slot = SharedValue::new(value(1));
        let rounds = if cfg!(miri) { 40 } else { 20_000 };
        thread::scope(|scope| {
            for without_avx in [false, true] {
                let slot = &slot;
                scope.spawn(move || {
                    WITHOUT_AVX.set(without_avx);
                    for round in 0..rounds {
                        let new = value(2 + u8::from(round % 2 == 1));
                        // SAFETY: stack test slot holding immediate values.
                        unsafe {
                            if round % 3 == 0 {
                                tag_of(slot.swap_unbarriered(new));
                            } else {
                                slot.store_pub_unbarriered(new);
                            }
                        }
                    }
                });
                scope.spawn(move || {
                    WITHOUT_AVX.set(without_avx);
                    for _ in 0..rounds {
                        tag_of(slot.get_relaxed());
                        tag_of(slot.get());
                    }
                });
            }
        });
        assert!(matches!(tag_of(slot.get_relaxed()), 2 | 3));
    }

    #[test]
    #[expect(unsafe_code)]
    fn every_stored_value_is_returned_once() {
        let slot = SharedValue::new(value(0));
        let rounds: u32 = if cfg!(miri) { 30 } else { 10_000 };
        let returned: Vec<[u32; 4]> = thread::scope(|scope| {
            let workers: Vec<_> = (1..=3_u8)
                .map(|worker| {
                    let slot = &slot;
                    scope.spawn(move || {
                        let mut seen = [0; 4];
                        for _ in 0..rounds {
                            // SAFETY: stack test slot holding immediate values.
                            seen[usize::from(tag_of(unsafe {
                                slot.swap_unbarriered(value(worker))
                            }))] += 1;
                        }
                        seen
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect()
        });
        let mut seen = [0; 4];
        for worker in returned {
            for (total, count) in seen.iter_mut().zip(worker) {
                *total += count;
            }
        }
        seen[usize::from(tag_of(slot.get()))] += 1;
        assert_eq!(seen, [1, rounds, rounds, rounds]);
    }

    #[test]
    fn relaxed_store_pub_cas_and_u128_helpers() {
        for without_avx in [false, true] {
            WITHOUT_AVX.set(without_avx);
            check_relaxed_store_pub_cas_and_u128_helpers();
        }
        WITHOUT_AVX.set(false);
    }

    #[expect(unsafe_code)]
    fn check_relaxed_store_pub_cas_and_u128_helpers() {
        #[repr(C, align(16))]
        struct Aligned128(u128);

        let slot = SharedValue::new(value(1));
        assert_eq!(tag_of(slot.get_relaxed()), 1);

        // SAFETY: stack test slot holding immediate values.
        unsafe { slot.store_pub_unbarriered(value(2)) };
        assert_eq!(tag_of(slot.get_relaxed()), 2);

        // SAFETY: stack test slot holding immediate values.
        let err = unsafe { slot.compare_exchange_unbarriered(value(1), value(3)) }.unwrap_err();
        assert_eq!(tag_of(err), 2);
        // SAFETY: stack test slot holding immediate values.
        let ok = unsafe { slot.compare_exchange_unbarriered(value(2), value(3)) }.unwrap();
        assert_eq!(tag_of(ok), 2);
        assert_eq!(tag_of(slot.get()), 3);

        let mut cell = Aligned128(0);
        let expected = 0x1234_5678_9abc_def0_0011_2233_4455_6677_u128;
        // SAFETY: `cell.0` is 16-byte aligned, writable, and bit 63 of the low word is clear.
        unsafe {
            atomic_store_u128_pub(&raw mut cell.0, expected);
            assert_eq!(atomic_load_u128_relaxed(&raw const cell.0), expected);
        }
    }
}
