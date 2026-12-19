use std::{
    cell::UnsafeCell,
    ptr::{self, NonNull},
};

use crate::Value;

#[repr(transparent)]
pub struct SharedValue(UnsafeCell<Value>);
const _: () = assert!(::core::mem::size_of::<Value>() == ::core::mem::size_of::<SharedValue>());
const _: () = assert!(::core::mem::align_of::<Value>() == ::core::mem::align_of::<SharedValue>());

#[expect(unsafe_code)]
unsafe impl Send for SharedValue {}
#[expect(unsafe_code)]
unsafe impl Sync for SharedValue {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlotSync {
    Atomic128,
    BusyBit,
}

pub const SLOT_SYNC: SlotSync = slot::SYNC;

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
        unsafe { &mut *ptr::from_mut(value).cast::<Self>() }
    }

    #[expect(unsafe_code)]
    pub const fn from_mut_slice(values: &mut [Value]) -> &mut [Self] {
        unsafe { &mut *(ptr::from_mut(values) as *mut [Self]) }
    }

    #[expect(unsafe_code)]
    pub const unsafe fn from_ptr<'a>(value: NonNull<Value>) -> &'a Self {
        unsafe { value.cast::<Self>().as_ref() }
    }

    pub const fn as_ptr(&self) -> *mut Value {
        self.0.get()
    }

    #[expect(unsafe_code)]
    pub const unsafe fn get_unsynchronized(&self) -> Value {
        unsafe { self.0.get().read() }
    }

    #[expect(unsafe_code)]
    pub const unsafe fn swap_unsynchronized(&self, value: Value) -> Value {
        unsafe { self.0.get().replace(value) }
    }

    #[expect(unsafe_code)]
    pub const unsafe fn as_unsynchronized(&self) -> &Value {
        unsafe { &*self.0.get() }
    }

    #[expect(unsafe_code)]
    pub const unsafe fn as_unsynchronized_slice(slots: &[Self]) -> &[Value] {
        unsafe { &*(ptr::from_ref(slots) as *const [Value]) }
    }

    #[expect(unsafe_code)]
    pub fn get(&self) -> Value {
        unsafe { Value::from_words(slot::load(self.0.get().cast())) }
    }

    #[expect(unsafe_code)]
    pub fn get_relaxed(&self) -> Value {
        unsafe { Value::from_words(slot::load_relaxed(self.0.get().cast())) }
    }

    #[expect(unsafe_code)]
    pub unsafe fn swap_unbarriered(&self, value: Value) -> Value {
        let new = value.to_words();
        debug_assert!(
            new[0] & Value::BUSY_WORD == 0,
            "a value outside a slot never has the busy flag"
        );
        unsafe { Value::from_words(slot::swap(self.0.get().cast(), new)) }
    }

    #[expect(unsafe_code)]
    pub unsafe fn store_pub_unbarriered(&self, value: Value) {
        let new = value.to_words();
        debug_assert!(
            new[0] & Value::BUSY_WORD == 0,
            "a value outside a slot never has the busy flag"
        );
        unsafe { slot::store_pub(self.0.get().cast(), new) }
    }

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
        match unsafe { slot::cas(self.0.get().cast(), exp, next) } {
            Ok(old) => Ok(unsafe { Value::from_words(old) }),
            Err(cur) => Err(unsafe { Value::from_words(cur) }),
        }
    }
}

#[inline]
#[expect(unsafe_code)]
pub unsafe fn atomic_load_u128_relaxed(ptr: *const u128) -> u128 {
    debug_assert!(!ptr.is_null(), "atomic_load_u128_relaxed: null pointer");
    debug_assert_eq!(
        (ptr as usize) % 16,
        0,
        "atomic_load_u128_relaxed: pointer {ptr:p} is not 16-byte aligned"
    );
    let [lo, hi] = unsafe { slot::load_relaxed(ptr.cast()) };
    u128::from(lo) | (u128::from(hi) << 64)
}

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
        SLOT_SYNC == SlotSync::Atomic128 || words[0] & Value::BUSY_WORD == 0,
        "low word bit 63 is reserved on BusyBit targets"
    );
    unsafe { slot::store_pub(ptr.cast(), words) }
}

#[cfg(all(not(miri), target_arch = "aarch64"))]
#[expect(unsafe_code)]
mod slot {
    use std::arch::asm;

    use super::SlotSync;

    pub(super) const SYNC: SlotSync = SlotSync::Atomic128;

    pub(super) unsafe fn load(slot: *mut [u64; 2]) -> [u64; 2] {
        let (header, payload): (u64, u64);
        unsafe {
            asm!(
                "2:",
                "ldaxp {header}, {payload}, [{slot}]",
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

    pub(super) unsafe fn load_relaxed(slot: *const [u64; 2]) -> [u64; 2] {
        #[cfg(any(target_os = "macos", target_feature = "lse2"))]
        {
            let (header, payload): (u64, u64);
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
            unsafe { load(slot.cast_mut()) }
        }
    }

    pub(super) unsafe fn swap(slot: *mut [u64; 2], new: [u64; 2]) -> [u64; 2] {
        let (header, payload): (u64, u64);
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

    pub(super) unsafe fn store_pub(slot: *mut [u64; 2], new: [u64; 2]) {
        #[cfg(any(target_os = "macos", target_feature = "lse2"))]
        {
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
            let _ = unsafe { swap(slot, new) };
        }
    }

    pub(super) unsafe fn cas(
        slot: *mut [u64; 2],
        expected: [u64; 2],
        new: [u64; 2],
    ) -> Result<[u64; 2], [u64; 2]> {
        let (cur_lo, cur_hi): (u64, u64);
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

#[cfg(all(not(miri), target_arch = "x86_64"))]
#[expect(unsafe_code)]
mod slot {
    use std::arch::asm;

    use super::SlotSync;

    pub(super) const SYNC: SlotSync = SlotSync::Atomic128;

    #[inline]
    #[target_feature(enable = "cmpxchg16b")]
    unsafe fn cmpxchg16b_raw(slot: *mut [u64; 2], expected: [u64; 2], new: [u64; 2]) -> [u64; 2] {
        let cur_lo: u64;
        let cur_hi: u64;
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

    #[target_feature(enable = "cmpxchg16b")]
    pub(super) unsafe fn load(slot: *mut [u64; 2]) -> [u64; 2] {
        unsafe { cmpxchg16b_raw(slot, [0, 0], [0, 0]) }
    }

    #[target_feature(enable = "cmpxchg16b")]
    pub(super) unsafe fn load_relaxed(slot: *const [u64; 2]) -> [u64; 2] {
        #[cfg(target_feature = "avx")]
        {
            let (lo, hi): (u64, u64);
            unsafe {
                asm!(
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
            unsafe { load(slot.cast_mut()) }
        }
    }

    #[target_feature(enable = "cmpxchg16b")]
    pub(super) unsafe fn swap(slot: *mut [u64; 2], new: [u64; 2]) -> [u64; 2] {
        let mut expected = [0, 0];
        loop {
            let held = unsafe { cmpxchg16b_raw(slot, expected, new) };
            if held == expected {
                return held;
            }
            expected = held;
        }
    }

    #[target_feature(enable = "cmpxchg16b")]
    pub(super) unsafe fn store_pub(slot: *mut [u64; 2], new: [u64; 2]) {
        #[cfg(target_feature = "avx")]
        {
            unsafe {
                asm!(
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
            let _ = unsafe { swap(slot, new) };
        }
    }

    #[target_feature(enable = "cmpxchg16b")]
    pub(super) unsafe fn cas(
        slot: *mut [u64; 2],
        expected: [u64; 2],
        new: [u64; 2],
    ) -> Result<[u64; 2], [u64; 2]> {
        let observed = unsafe { cmpxchg16b_raw(slot, expected, new) };
        if observed == expected {
            Ok(observed)
        } else {
            Err(observed)
        }
    }
}

#[cfg(any(miri, not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
#[expect(unsafe_code)]
mod slot {
    use std::{
        hint,
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::SlotSync;
    use crate::Value;

    pub(super) const SYNC: SlotSync = SlotSync::BusyBit;

    pub(super) unsafe fn load(slot: *mut [u64; 2]) -> [u64; 2] {
        let (header, payload) = unsafe { words(slot) };
        let held = lock(header);
        let value = [held, payload.load(Ordering::SeqCst)];
        header.store(held, Ordering::SeqCst);
        value
    }

    pub(super) unsafe fn load_relaxed(slot: *const [u64; 2]) -> [u64; 2] {
        unsafe { load(slot.cast_mut()) }
    }

    pub(super) unsafe fn swap(slot: *mut [u64; 2], new: [u64; 2]) -> [u64; 2] {
        let (header, payload) = unsafe { words(slot) };
        let held = lock(header);
        let old = [held, payload.swap(new[1], Ordering::SeqCst)];
        header.store(new[0] & !Value::BUSY_WORD, Ordering::SeqCst);
        old
    }

    pub(super) unsafe fn store_pub(slot: *mut [u64; 2], new: [u64; 2]) {
        let _ = unsafe { swap(slot, new) };
    }

    pub(super) unsafe fn cas(
        slot: *mut [u64; 2],
        expected: [u64; 2],
        new: [u64; 2],
    ) -> Result<[u64; 2], [u64; 2]> {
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

    const unsafe fn words<'a>(slot: *mut [u64; 2]) -> (&'a AtomicU64, &'a AtomicU64) {
        let header = slot.cast::<u64>();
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
    use std::thread;

    use super::{
        SLOT_SYNC, SharedValue, SlotSync, atomic_load_u128_relaxed, atomic_store_u128_pub,
    };
    use crate::Value;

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
        assert_eq!(tag_of(unsafe { slot.swap_unbarriered(value(3)) }), 2);
        assert_eq!(tag_of(slot.get()), 3);
        assert_eq!(tag_of(unsafe { slot.swap_unbarriered(value(2)) }), 3);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_slot_that_one_worker_has_is_read_and_written_with_no_synchronization() {
        let slot = SharedValue::new(value(2));
        assert_eq!(tag_of(unsafe { slot.get_unsynchronized() }), 2);
        assert_eq!(tag_of(unsafe { slot.swap_unsynchronized(value(3)) }), 2);
        assert_eq!(tag_of(*unsafe { slot.as_unsynchronized() }), 3);
        assert_eq!(tag_of(slot.get()), 3);

        let mut values = [value(1), value(2)];
        let slots = SharedValue::from_mut_slice(&mut values);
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
    #[expect(unsafe_code)]
    fn relaxed_store_pub_cas_and_u128_helpers() {
        #[repr(C, align(16))]
        struct Aligned128(u128);

        let slot = SharedValue::new(value(1));
        assert_eq!(tag_of(slot.get_relaxed()), 1);

        unsafe { slot.store_pub_unbarriered(value(2)) };
        assert_eq!(tag_of(slot.get_relaxed()), 2);

        let err = unsafe { slot.compare_exchange_unbarriered(value(1), value(3)) }.unwrap_err();
        assert_eq!(tag_of(err), 2);
        let ok = unsafe { slot.compare_exchange_unbarriered(value(2), value(3)) }.unwrap();
        assert_eq!(tag_of(ok), 2);
        assert_eq!(tag_of(slot.get()), 3);

        let mut cell = Aligned128(0);
        let expected = 0x1234_5678_9abc_def0_0011_2233_4455_6677_u128;
        unsafe {
            atomic_store_u128_pub(&raw mut cell.0, expected);
            assert_eq!(atomic_load_u128_relaxed(&raw const cell.0), expected);
        }
    }
}
