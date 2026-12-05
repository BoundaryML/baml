use std::sync::atomic::AtomicU32;

use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, SharedValue, ThinAccess, ThinPtr, TypeObject,
    WritableLayout, align_up_16,
};

/// A `map<K, V>`: a table in insertion order.
///
/// The records are in an entries object. Past 8 entries an index object says
/// which record a hash is in; up to 8 are searched by comparing every hash.
#[repr(C, align(16))]
pub struct MapObject {
    pub(crate) header: ObjectHeader,
    pub key_ty: Option<ThinPtr<TypeObject>>,
    pub value_ty: Option<ThinPtr<TypeObject>>,
    /// How many keys the map has.
    pub len: u32,
    /// How many records are used, deleted ones included.
    pub used: u32,
    pub entries: Option<ThinPtr<MapEntriesObject>>,
    /// `None` while the entries are few enough to search without one.
    pub index: Option<ThinPtr<MapIndexObject>>,
    /// The slot count of the index, less one.
    pub mask: u32,
    /// How many times the set of keys has changed.
    pub epoch: AtomicU32,
}
const _: () = assert!(::core::mem::size_of::<MapObject>() == 64);

impl MapObject {
    pub const fn new(
        key_ty: Option<ThinPtr<TypeObject>>,
        value_ty: Option<ThinPtr<TypeObject>>,
        entries: Option<ThinPtr<MapEntriesObject>>,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Map),
            key_ty,
            value_ty,
            len: 0,
            used: 0,
            entries,
            index: None,
            mask: 0,
            epoch: AtomicU32::new(0),
        }
    }
}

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
const _: () = assert!(::core::mem::offset_of!(MapEntriesObject, capacity) == 8);
const _: () = assert!(tail_offset_of!(MapEntriesObject, records) == 16);

impl MapEntriesObject {
    pub const RECORDS_OFFSET: usize = tail_offset_of!(Self, records);

    /// Total 16-byte-aligned allocation size for `cap` records plus `cap` trailing `u32` hashes.
    #[inline]
    pub const fn alloc_size(cap: usize) -> usize {
        align_up_16(
            Self::RECORDS_OFFSET
                + cap * ::core::mem::size_of::<MapRecord>()
                + cap * ::core::mem::size_of::<u32>(),
        )
    }

    /// Returns a mutable pointer to record `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`MapEntriesObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn records_ptr(ptr: *mut Self) -> *mut MapRecord {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).records).cast::<MapRecord>() }
    }

    /// Returns a mutable pointer to record `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`MapEntriesObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn records_ptr_raw(ptr: *mut u8) -> *mut MapRecord {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::RECORDS_OFFSET).cast::<MapRecord>() }
    }

    /// Returns a mutable pointer to the `[u32; capacity]` hash array immediately
    /// following the `capacity` [`MapRecord`]s.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`MapEntriesObject`] whose
    /// `capacity` field is initialized.
    #[inline]
    #[expect(
        unsafe_code,
        clippy::cast_possible_truncation,
        reason = "a word is 64 bits on every target this crate is built for"
    )]
    pub const unsafe fn hashes_ptr(ptr: *mut Self) -> *mut u32 {
        // SAFETY: caller's contract; `capacity` records sit at `RECORDS_OFFSET`.
        unsafe {
            let cap = (*ptr).capacity as usize;
            Self::records_ptr(ptr).add(cap).cast::<u32>()
        }
    }

    /// Returns a mutable pointer to the `[u32; cap]` hash array from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid [`MapEntriesObject`] with capacity `cap`.
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn hashes_ptr_raw(ptr: *mut u8, cap: usize) -> *mut u32 {
        // SAFETY: caller's contract.
        unsafe { Self::records_ptr_raw(ptr).add(cap).cast::<u32>() }
    }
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
const _: () = assert!(::core::mem::offset_of!(MapIndexObject, slot_count) == 8);
const _: () = assert!(tail_offset_of!(MapIndexObject, slots) == 16);

impl MapIndexObject {
    pub const SLOTS_OFFSET: usize = tail_offset_of!(Self, slots);

    /// Total 16-byte-aligned allocation size for `slot_count` `u64` slots.
    #[inline]
    pub const fn alloc_size(slot_count: usize) -> usize {
        align_up_16(Self::SLOTS_OFFSET + slot_count * ::core::mem::size_of::<u64>())
    }

    /// Returns a mutable pointer to slot `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`MapIndexObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn slots_ptr(ptr: *mut Self) -> *mut u64 {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).slots).cast::<u64>() }
    }

    /// Returns a mutable pointer to slot `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`MapIndexObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn slots_ptr_raw(ptr: *mut u8) -> *mut u64 {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::SLOTS_OFFSET).cast::<u64>() }
    }
}

// SAFETY: the tail is the slots.
#[expect(unsafe_code)]
unsafe impl ObjectTail for MapIndexObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.slot_count
    }
}
