use std::{
    iter::FusedIterator,
    ptr,
    sync::atomic::{AtomicU32, AtomicU64, Ordering, fence},
};

use crate::{
    ObjectHeader, ObjectHeaderFlags, ObjectLayout, ObjectTail, SLOT_SYNC, SharedValue, SlotSync,
    ThinAccess, ThinPtr, TypeObject, Value, WritableLayout, atomic_load_u128_relaxed,
};

/// A live entry of a map: its key, its value and the hash of its key.
pub type MapSnapshotEntry = (Value, Value, u32);

/// A `map<K, V>`: a table in insertion order.
///
/// The records are in an entries object. Past 8 entries an index object says
/// which record a hash is in; up to 8 are searched by comparing every hash.
#[repr(C, align(16))]
pub struct MapObject {
    pub(crate) header: ObjectHeader,
    pub key_ty: ThinPtr<TypeObject>,
    pub value_ty: ThinPtr<TypeObject>,
    pub len: u32,
    /// How many records are used, deleted ones included.
    pub used: u32,
    pub entries: ThinPtr<MapEntriesObject>,
    pub index: Option<ThinPtr<MapIndexObject>>,
    /// How many times the set of keys has changed.
    pub epoch: AtomicU32,
}
const _: () = assert!(::core::mem::size_of::<MapObject>() == 64);
const _: () = assert!(::core::mem::offset_of!(MapObject, entries) == 32);
const _: () = assert!(::core::mem::offset_of!(MapObject, index) == 40);
const _: () = assert!(::core::mem::offset_of!(MapObject, epoch) == 48);

impl MapObject {
    pub const fn new(
        key_ty: ThinPtr<TypeObject>,
        value_ty: ThinPtr<TypeObject>,
        entries: ThinPtr<MapEntriesObject>,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Map),
            key_ty,
            value_ty,
            len: 0,
            used: 0,
            entries,
            index: None,
            epoch: AtomicU32::new(0),
        }
    }

    /// Runs `read`, which reads `map` in place, and gives what it gave if no
    /// writer changed the map meanwhile. If one did, gives `None`, and nothing
    /// `read` found is to be relied on.
    ///
    /// Takes no lock and never waits: the caller decides how to wait before it
    /// tries again, because only the caller knows if it may let the collector
    /// run.
    ///
    /// # Safety
    ///
    /// `map` must point to a live map, and the collector must not run during
    /// the call.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn try_read<R>(map: *const Self, read: impl FnOnce() -> R) -> Option<R> {
        // There is one thread, and it does not leave a write half done.
        if SLOT_SYNC == SlotSync::SingleThread {
            return Some(read());
        }
        // SAFETY: the caller's contract. Writers change both fields atomically.
        let (header, epoch) = unsafe { (&(*map).header, &(*map).epoch) };
        let is_locked = || {
            header
                .flags
                .load(Ordering::Acquire)
                .contains(ObjectHeaderFlags::LOCKED)
        };
        let before = epoch.load(Ordering::Acquire);
        if is_locked() {
            return None;
        }
        let out = read();
        // Pairs with the fence a writer issues after it takes the lock: if a
        // read above saw its change, the lock is visible below, or the unlock
        // is, and with it the new epoch.
        fence(Ordering::SeqCst);
        (!is_locked() && epoch.load(Ordering::Relaxed) == before).then_some(out)
    }

    /// Copies the live entries of `map` into `out` in insertion order, if no
    /// writer changes the map meanwhile. Returns `false` if one does, and then
    /// `out` holds nothing to rely on.
    ///
    /// # Safety
    ///
    /// As for [`try_read`](Self::try_read).
    #[expect(unsafe_code)]
    pub unsafe fn try_snapshot(map: *const Self, out: &mut Vec<MapSnapshotEntry>) -> bool {
        // SAFETY: the caller's contract.
        unsafe { Self::try_read(map, || Self::copy_entries(map, out)) }.is_some()
    }

    /// Replaces `out` with what [`entries`](Self::entries) gives.
    ///
    /// # Safety
    ///
    /// As for [`try_snapshot`](Self::try_snapshot).
    #[expect(unsafe_code)]
    pub unsafe fn copy_entries(map: *const Self, out: &mut Vec<MapSnapshotEntry>) {
        out.clear();
        // SAFETY: the caller's contract. Writers store `len` atomically.
        unsafe {
            out.reserve(
                (&*(&raw const (*map).len).cast::<AtomicU32>()).load(Ordering::Relaxed) as usize,
            );
            out.extend(Self::entries(map));
        }
    }

    /// The live entries of `map` in insertion order, read in place.
    ///
    /// Takes no lock, so it is safe while a writer is active, but it may then
    /// miss an entry, or give one that was just removed. Every key and value
    /// it gives is one the map had.
    ///
    /// # Safety
    ///
    /// `map` must point to a live map, and the collector must not run while
    /// the iterator is in use.
    #[expect(unsafe_code)]
    pub unsafe fn entries(map: *const Self) -> MapEntries {
        // SAFETY: the caller's contract. Writers store `entries` and `index`
        // together in one 16-byte store, and `used` atomically after it.
        let (backing, used) = unsafe {
            let backing = atomic_load_u128_relaxed((&raw const (*map).entries).cast());
            fence(Ordering::Acquire);
            (
                backing,
                (&*(&raw const (*map).used).cast::<AtomicU32>()).load(Ordering::Relaxed),
            )
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the pointer is in the low half"
        )]
        let address = backing as u64 as usize;
        // The tail length only matters for a reference, and none is made.
        let entries =
            ptr::slice_from_raw_parts(ptr::with_exposed_provenance::<MapRecord>(address), 0)
                as *const MapEntriesObject;
        // SAFETY: the map points to an entries object, which stays in memory
        // until the collector runs, even after the map stops using it. There
        // are `capacity` records and then as many hashes.
        unsafe {
            let capacity =
                (&*(&raw const (*entries).capacity).cast::<AtomicU64>()).load(Ordering::Relaxed);
            #[expect(clippy::cast_possible_truncation, reason = "the records are in memory")]
            let capacity = capacity as usize;
            let records = (&raw const (*entries).records).cast::<MapRecord>();
            MapEntries {
                records,
                hashes: records.add(capacity).cast(),
                // `used` may be of a larger table that was just replaced.
                left: capacity.min(used as usize),
            }
        }
    }
}

/// The iterator of [`MapObject::entries`].
///
/// It reads the table the map had at the start. A map that grows moves to a
/// new table, and the records of the old one stay as they were.
pub struct MapEntries {
    records: *const MapRecord,
    hashes: *const AtomicU32,
    left: usize,
}

impl Iterator for MapEntries {
    type Item = MapSnapshotEntry;

    #[inline]
    #[expect(unsafe_code)]
    fn next(&mut self) -> Option<MapSnapshotEntry> {
        while self.left > 0 {
            // SAFETY: `left` records and hashes were not read yet, and they
            // stay in place, as `MapObject::entries` requires. Writers store
            // all of them atomically.
            let (record, hash) = unsafe {
                let next = (&*self.records, &*self.hashes);
                self.records = self.records.add(1);
                self.hashes = self.hashes.add(1);
                next
            };
            self.left -= 1;
            let before = hash.load(Ordering::Acquire);
            if before == 0 {
                continue;
            }
            let entry = (record.key.get_relaxed(), record.value.get_relaxed(), before);
            // Removing a key clears its hash first, and a record is never used
            // again. So if the hash is still there, neither read above was of
            // the null that replaces a removed key or value.
            fence(Ordering::Acquire);
            if hash.load(Ordering::Relaxed) != 0 {
                return Some(entry);
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.left))
    }
}

impl FusedIterator for MapEntries {}

// SAFETY: nothing in this crate reads the counts, the entries or the index
// of a map to decide what memory to touch.
#[expect(unsafe_code)]
unsafe impl WritableLayout for MapObject {}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct MapEntriesObject {
    pub(crate) header: ObjectHeader,
    pub capacity: u64,
    /// Length is `capacity`, in insertion order.
    ///
    /// The hashes are not here: `capacity` `u32`s follow the records, so that
    /// a small map's probe compares all eight at once. The hash of a record
    /// says whether the record is in use: it is zero for one never used or
    /// deleted, and no key hashes to zero. A record cannot say so itself,
    /// because `null` is a key and a value.
    pub records: [MapRecord],
}

// SAFETY: there is a record for all of the capacity, used or not, and a hash
// for each record after them.
#[expect(unsafe_code)]
unsafe impl ObjectTail for MapEntriesObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.capacity
    }

    unsafe fn bytes_after_tail(prefix: &Self) -> u64 {
        prefix
            .capacity
            .checked_mul(::core::mem::size_of::<u32>() as u64)
            .unwrap_or_else(|| unreachable!("the hashes of an object are in memory"))
    }
}

/// The key is a whole [`Value`](crate::Value), so the collector scans entries with no map
/// in hand.
#[repr(C, align(16))]
pub struct MapRecord {
    pub key: SharedValue,
    pub value: SharedValue,
}
const _: () = assert!(::core::mem::size_of::<MapRecord>() == 32);

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct MapIndexObject {
    pub(crate) header: ObjectHeader,
    /// Twice the capacity of the entries.
    pub slot_count: u64,
    /// Length is `slot_count`. A slot is the hash of a record in the low half
    /// and the record's number plus one in the high half.
    pub slots: [u64],
}

// SAFETY: the tail is the slots.
#[expect(unsafe_code)]
unsafe impl ObjectTail for MapIndexObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.slot_count
    }
}
