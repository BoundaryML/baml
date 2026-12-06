use std::sync::atomic::AtomicU32;

use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, SharedValue, ThinAccess, ThinPtr, TypeObject,
    WritableLayout,
};

/// A `map<K, V>`: a table in insertion order.
///
/// The records are in an entries object. Past 8 entries an index object says
/// which record a hash is in; up to 8 are searched by comparing every hash.
#[repr(C, align(16))]
pub struct MapObject {
    pub(crate) header: ObjectHeader,
    pub key_ty: ThinPtr<TypeObject>,
    pub value_ty: ThinPtr<TypeObject>,
    /// How many keys the map has.
    pub len: u32,
    /// How many records are used, deleted ones included.
    pub used: u32,
    pub entries: ThinPtr<MapEntriesObject>,
    /// `None` while the entries are few enough to search without one.
    pub index: Option<ThinPtr<MapIndexObject>>,
    /// The slot count of the index, less one.
    pub mask: u32,
    /// How many times the set of keys has changed.
    pub epoch: AtomicU32,
}
const _: () = assert!(::core::mem::size_of::<MapObject>() == 64);
const _: () = assert!(::core::mem::offset_of!(MapObject, entries) == 32);
const _: () = assert!(::core::mem::offset_of!(MapObject, index) == 40);
const _: () = assert!(::core::mem::offset_of!(MapObject, epoch) == 52);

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
