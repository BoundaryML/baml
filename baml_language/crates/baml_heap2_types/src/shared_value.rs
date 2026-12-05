use std::{
    cell::UnsafeCell,
    ptr::{self, NonNull},
};

use crate::Value;

/// Provides synchronized access on a [`Value`].
/// Must never be accessed while aliasing with an unsynchronized `Value`
///
/// A slot is laid out as a `Value` is. What differs is how it is read and
/// written: [`get`](Self::get) and [`swap`](Self::swap) are whole for every
/// worker at once, and the unsynchronized ones are for a slot that only one
/// worker can reach.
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
unsafe impl Sync for SharedValue {}

/// How the two words of a slot are kept whole while several workers read and
/// write it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlotSync {
    /// The sixteen bytes are read and written as one atomic unit.
    Atomic128,
    /// The [`BUSY`](crate::ValueHeaderFlags::BUSY) flag of the header is a
    /// lock on the two words: whoever reads or writes the header holds the
    /// flag while it touches the payload, readers included.
    BusyBit,
}

/// What this target uses. Compiled code that shares a slot with
/// [`SharedValue`] has to use the same: a worker that reads the sixteen bytes
/// as one unit does not look at the busy flag.
pub const SLOT_SYNC: SlotSync = slot::SYNC;

impl SharedValue {
    pub const fn new(value: Value) -> Self {
        Self(UnsafeCell::new(value))
    }

    /// The value, with no synchronization: nothing else has the slot.
    pub const fn get_mut(&mut self) -> &mut Value {
        self.0.get_mut()
    }

    pub const fn into_inner(self) -> Value {
        self.0.into_inner()
    }

    /// A value that nothing else can reach, as a slot.
    #[expect(unsafe_code)]
    pub const fn from_mut(value: &mut Value) -> &mut Self {
        // SAFETY: a slot is a transparent wrapper of a value, and the value
        // is borrowed for as long as the slot is.
        unsafe { &mut *ptr::from_mut(value).cast::<Self>() }
    }

    /// Values that nothing else can reach, as slots.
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

    /// Where the value is, to read or write with no synchronization.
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

    /// Tear-free, relaxed 128-bit load of this slot (LSE2 `ldp` / AVX `vmovdqa` fast path).
    #[expect(unsafe_code)]
    pub fn get_relaxed(&self) -> Value {
        // SAFETY: as in `get`.
        unsafe { Value::from_words(slot::load_relaxed(self.0.get().cast())) }
    }

    #[expect(unsafe_code)]
    pub fn swap(&self, value: Value) -> Value {
        let new = value.to_words();
        debug_assert!(
            new[0] & Value::BUSY_WORD == 0,
            "a value outside a slot never has the busy flag"
        );
        // SAFETY: as in `get`.
        unsafe { Value::from_words(slot::swap(self.0.get().cast(), new)) }
    }

    /// Tear-free, publication-safe 128-bit store (guarantees prior object-init stores are visible).
    #[expect(unsafe_code)]
    pub fn store_pub(&self, value: Value) {
        let new = value.to_words();
        debug_assert!(
            new[0] & Value::BUSY_WORD == 0,
            "a value outside a slot never has the busy flag"
        );
        // SAFETY: as in `get`.
        unsafe { slot::store_pub(self.0.get().cast(), new) }
    }

    /// Atomically compares this slot against `expected`, replacing it with `new` if equal.
    #[expect(unsafe_code)]
    pub fn compare_exchange(&self, expected: Value, new: Value) -> Result<Value, Value> {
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

/// Tear-free, relaxed 128-bit load of a [`Value`] from a 16-byte-aligned slot.
///
/// # Safety
///
/// `slot` must be non-null, 16-byte aligned, and valid for reads (and writable
/// on targets without LSE2 / AVX single-copy 128-bit atomic loads).
#[inline]
#[expect(unsafe_code)]
pub unsafe fn atomic_load_value_relaxed(slot: *const Value) -> Value {
    debug_assert!(!slot.is_null(), "atomic_load_value_relaxed: null pointer");
    debug_assert_eq!(
        (slot as usize) % 16,
        0,
        "atomic_load_value_relaxed: pointer {slot:p} is not 16-byte aligned"
    );
    // SAFETY: caller's contract.
    unsafe { Value::from_words(slot::load_relaxed(slot.cast())) }
}

/// Tear-free, publication-safe 128-bit store of a [`Value`] to a 16-byte-aligned slot.
///
/// # Safety
///
/// `slot` must be non-null, 16-byte aligned, and valid for writes.
#[inline]
#[expect(unsafe_code)]
pub unsafe fn atomic_store_value_pub(slot: *mut Value, val: Value) {
    debug_assert!(!slot.is_null(), "atomic_store_value_pub: null pointer");
    debug_assert_eq!(
        (slot as usize) % 16,
        0,
        "atomic_store_value_pub: pointer {slot:p} is not 16-byte aligned"
    );
    let new = val.to_words();
    debug_assert!(
        new[0] & Value::BUSY_WORD == 0,
        "a value outside a slot never has the busy flag"
    );
    // SAFETY: caller's contract.
    unsafe { slot::store_pub(slot.cast(), new) }
}

/// Atomically compares the 16-byte [`Value`] at `slot` with `expected`, replacing it
/// with `new` if equal.
///
/// # Safety
///
/// `slot` must be non-null, 16-byte aligned, and valid for reads and writes.
#[inline]
#[expect(unsafe_code)]
pub unsafe fn atomic_cas_value(
    slot: *mut Value,
    expected: Value,
    new: Value,
) -> Result<Value, Value> {
    debug_assert!(!slot.is_null(), "atomic_cas_value: null pointer");
    debug_assert_eq!(
        (slot as usize) % 16,
        0,
        "atomic_cas_value: pointer {slot:p} is not 16-byte aligned"
    );
    let exp = expected.to_words();
    let next = new.to_words();
    debug_assert!(
        next[0] & Value::BUSY_WORD == 0,
        "a value outside a slot never has the busy flag"
    );
    // SAFETY: caller's contract.
    match unsafe { slot::cas(slot.cast(), exp, next) } {
        Ok(old) => Ok(unsafe { Value::from_words(old) }),
        Err(cur) => Err(unsafe { Value::from_words(cur) }),
    }
}

/// Tear-free, relaxed 128-bit load from a 16-byte-aligned `u128`.
///
/// # Safety
///
/// `ptr` must be non-null, 16-byte aligned, and valid for reads (and writable on
/// targets without LSE2 / AVX).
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
/// `ptr` must be non-null, 16-byte aligned, and valid for writes.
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
            unsafe {
                asm!(
                    "2:",
                    "ldxp xzr, {tmp}, [{slot}]",
                    "stlxp {tmp:w}, {lo}, {hi}, [{slot}]",
                    "cbnz {tmp:w}, 2b",
                    slot = in(reg) slot,
                    lo = in(reg) new[0],
                    hi = in(reg) new[1],
                    tmp = out(reg) _,
                    options(nostack, preserves_flags),
                );
            }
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
        // SAFETY: caller's contract; exclusive pair loop with conditional select.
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

/// The sixteen bytes as one unit, with `lock cmpxchg16b`. Only where the
/// instruction is known when this is compiled: it is not part of the first
/// x86-64 processors, so most targets leave it out unless told otherwise.
#[cfg(all(not(miri), target_arch = "x86_64", target_feature = "cmpxchg16b"))]
#[expect(unsafe_code)]
mod slot {
    use std::{arch::x86_64::cmpxchg16b, mem, sync::atomic::Ordering};

    use super::SlotSync;

    pub(super) const SYNC: SlotSync = SlotSync::Atomic128;

    /// # Safety
    ///
    /// `slot` is two initialized words, aligned to sixteen bytes, that
    /// nothing reads or writes but as one atomic unit.
    pub(super) unsafe fn load(slot: *mut [u64; 2]) -> [u64; 2] {
        // The instruction always says what the slot held. Where that is the
        // zero it is compared with, it stores the same zero back.
        // SAFETY: the caller's contract, and the instruction is enabled for
        // the whole crate.
        let held = unsafe { cmpxchg16b(slot.cast(), 0, 0, Ordering::SeqCst, Ordering::SeqCst) };
        // SAFETY: sixteen initialized bytes either way.
        unsafe { mem::transmute::<u128, [u64; 2]>(held) }
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn load_relaxed(slot: *const [u64; 2]) -> [u64; 2] {
        #[cfg(target_feature = "avx")]
        {
            let (lo, hi): (u64, u64);
            // SAFETY: with AVX, 16-byte-aligned `vmovdqa` is single-copy atomic.
            unsafe {
                std::arch::asm!(
                    "vmovdqa {tmp}, xmmword ptr [{slot}]",
                    "vmovq {lo}, {tmp}",
                    "vpextrq {hi}, {tmp}, 1",
                    slot = in(reg) slot,
                    tmp = out(xmm_reg) _,
                    lo = out(reg) lo,
                    hi = out(reg) hi,
                    options(nostack, preserves_flags),
                );
            }
            [lo, hi]
        }

        #[cfg(not(target_feature = "avx"))]
        {
            // SAFETY: caller's contract.
            unsafe { load(slot.cast_mut()) }
        }
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn swap(slot: *mut [u64; 2], new: [u64; 2]) -> [u64; 2] {
        // SAFETY: sixteen initialized bytes either way.
        let new = unsafe { mem::transmute::<[u64; 2], u128>(new) };
        let mut expected = 0;
        loop {
            // SAFETY: as in `load`.
            let held = unsafe {
                cmpxchg16b(
                    slot.cast(),
                    expected,
                    new,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
            };
            if held == expected {
                // SAFETY: sixteen initialized bytes either way.
                return unsafe { mem::transmute::<u128, [u64; 2]>(held) };
            }
            expected = held;
        }
    }

    /// # Safety
    ///
    /// As for [`load`].
    pub(super) unsafe fn store_pub(slot: *mut [u64; 2], new: [u64; 2]) {
        #[cfg(target_feature = "avx")]
        {
            // SAFETY: x86-TSO orders Store-Store; 16-byte-aligned `vmovdqa` is single-copy atomic.
            unsafe {
                std::arch::asm!(
                    "vmovq {lo_xmm}, {lo}",
                    "vmovq {hi_xmm}, {hi}",
                    "vpunpcklqdq {lo_xmm}, {lo_xmm}, {hi_xmm}",
                    "vmovdqa xmmword ptr [{slot}], {lo_xmm}",
                    slot = in(reg) slot,
                    lo = in(reg) new[0],
                    hi = in(reg) new[1],
                    lo_xmm = out(xmm_reg) _,
                    hi_xmm = out(xmm_reg) _,
                    options(nostack, preserves_flags),
                );
            }
        }

        #[cfg(not(target_feature = "avx"))]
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
        // SAFETY: sixteen initialized bytes either way.
        let exp_u128 = unsafe { mem::transmute::<[u64; 2], u128>(expected) };
        // SAFETY: sixteen initialized bytes either way.
        let new_u128 = unsafe { mem::transmute::<[u64; 2], u128>(new) };
        // SAFETY: caller's contract.
        let held = unsafe {
            cmpxchg16b(
                slot.cast(),
                exp_u128,
                new_u128,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
        };
        // SAFETY: sixteen initialized bytes either way.
        let observed = unsafe { mem::transmute::<u128, [u64; 2]>(held) };
        if held == exp_u128 {
            Ok(observed)
        } else {
            Err(observed)
        }
    }
}

/// The busy flag: for a target with no 128-bit atomic instruction, and for
/// Miri, which does not run assembly.
#[cfg(any(
    miri,
    not(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", target_feature = "cmpxchg16b")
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
        // The release: the header as it was.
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
        let cur_payload = payload.load(Ordering::SeqCst);
        let observed = [held, cur_payload];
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

    /// Takes the busy flag, and returns the header the slot held.
    fn lock(header: &AtomicU64) -> u64 {
        loop {
            // The `or` returns the old word and sets the flag in one step, so
            // exactly one worker sees the flag clear.
            let old = header.fetch_or(Value::BUSY_WORD, Ordering::SeqCst);
            if old & Value::BUSY_WORD == 0 {
                return old;
            }
            hint::spin_loop();
        }
    }
}

// Rust tests: the interleavings of two workers on one slot cannot be chosen
// from BAML.
#[cfg(test)]
mod tests {
    use std::thread;

    use super::{
        SharedValue, atomic_cas_value, atomic_load_u128_relaxed, atomic_load_value_relaxed,
        atomic_store_u128_pub, atomic_store_value_pub,
    };
    use crate::Value;

    /// A value whose payload says which header it was stored with, so that a
    /// header read with another value's payload is told apart.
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
    fn swap_returns_what_was_held() {
        let slot = SharedValue::new(value(2));
        assert_eq!(tag_of(slot.get()), 2);
        assert_eq!(tag_of(slot.swap(value(3))), 2);
        assert_eq!(tag_of(slot.get()), 3);
        assert_eq!(tag_of(slot.swap(value(2))), 3);
    }

    #[test]
    #[expect(unsafe_code)]
    fn relaxed_pub_and_cas_helpers_work() {
        let slot = SharedValue::new(Value::NULL);
        assert_eq!(slot.get_relaxed(), Value::NULL);
        slot.store_pub(Value::int(42));
        assert_eq!(slot.get_relaxed(), Value::int(42));
        assert_eq!(
            slot.compare_exchange(Value::int(99), Value::int(100)),
            Err(Value::int(42))
        );
        assert_eq!(
            slot.compare_exchange(Value::int(42), Value::int(100)),
            Ok(Value::int(42))
        );
        assert_eq!(slot.get(), Value::int(100));

        let mut raw_slot = Value::NULL;
        let ptr = &raw mut raw_slot;
        // SAFETY: `ptr` points to a 16-byte-aligned local `Value`.
        unsafe {
            atomic_store_value_pub(ptr, Value::int(-7));
            assert_eq!(atomic_load_value_relaxed(ptr), Value::int(-7));
            assert_eq!(
                atomic_cas_value(ptr, Value::int(0), Value::int(1)),
                Err(Value::int(-7))
            );
            assert_eq!(
                atomic_cas_value(ptr, Value::int(-7), Value::int(1)),
                Ok(Value::int(-7))
            );
            assert_eq!(atomic_load_value_relaxed(ptr), Value::int(1));
        }

        let mut raw_pair: u128 = 0;
        let pair_ptr = &raw mut raw_pair;
        let expected = 0x2A_u128 | (0x1234_5678_9ABC_DEF0_u128 << 64);
        // SAFETY: `pair_ptr` points to a 16-byte-aligned local `u128`.
        unsafe {
            atomic_store_u128_pub(pair_ptr, expected);
            assert_eq!(atomic_load_u128_relaxed(pair_ptr), expected);
        }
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
        assert_eq!(tag_of(slots[1].swap(value(3))), 2);
        let read = unsafe { SharedValue::as_unsynchronized_slice(slots) };
        assert_eq!([tag_of(read[0]), tag_of(read[1])], [1, 3]);
        *SharedValue::from_mut(&mut values[0]).get_mut() = value(2);
        assert_eq!(values.map(tag_of), [2, 3]);
    }

    #[test]
    fn no_worker_sees_a_torn_value() {
        let slot = SharedValue::new(value(1));
        let rounds = if cfg!(miri) { 40 } else { 20_000 };
        thread::scope(|scope| {
            for writer in [2, 3] {
                let slot = &slot;
                scope.spawn(move || {
                    for _ in 0..rounds {
                        tag_of(slot.swap(value(writer)));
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

    #[test]
    fn every_stored_value_is_returned_once() {
        // Each worker swaps its own values in; what the swaps return, with
        // what is left in the slot, is exactly what was stored.
        let slot = SharedValue::new(value(0));
        let rounds: u32 = if cfg!(miri) { 30 } else { 10_000 };
        let returned: Vec<[u32; 4]> = thread::scope(|scope| {
            let workers: Vec<_> = (1..=3_u8)
                .map(|worker| {
                    let slot = &slot;
                    scope.spawn(move || {
                        let mut seen = [0; 4];
                        for _ in 0..rounds {
                            seen[usize::from(tag_of(slot.swap(value(worker))))] += 1;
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
}
