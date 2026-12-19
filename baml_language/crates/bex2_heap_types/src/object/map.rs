use std::{
    iter::FusedIterator,
    ptr,
    sync::atomic::{AtomicU32, AtomicU64, Ordering, fence},
};

use crate::{
    ObjectHeader, ObjectHeaderFlags, ObjectLayout, ObjectTail, SharedValue, ThinAccess, ThinPtr,
    TypeObject, Value, WritableLayout, atomic_load_u128_relaxed,
};

pub type MapSnapshotEntry = (Value, Value, u32);

#[repr(C, align(16))]
pub struct MapObject {
    pub(crate) header: ObjectHeader,
    pub key_ty: ThinPtr<TypeObject>,
    pub value_ty: ThinPtr<TypeObject>,
    pub len: u32,
    pub used: u32,
    pub entries: ThinPtr<MapEntriesObject>,
    pub index: Option<ThinPtr<MapIndexObject>>,
    pub mask: u32,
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

    #[expect(unsafe_code)]
    pub unsafe fn try_snapshot(map: *const Self, out: &mut Vec<MapSnapshotEntry>) -> bool {
        let (header, epoch) = unsafe { (&(*map).header, &(*map).epoch) };
        let before = epoch.load(Ordering::Acquire);
        if header
            .flags
            .load(Ordering::Acquire)
            .contains(ObjectHeaderFlags::LOCKED)
        {
            return false;
        }
        unsafe { Self::copy_entries(map, out) };
        fence(Ordering::SeqCst);
        !header
            .flags
            .load(Ordering::Acquire)
            .contains(ObjectHeaderFlags::LOCKED)
            && epoch.load(Ordering::Relaxed) == before
    }

    #[expect(unsafe_code)]
    pub unsafe fn copy_entries(map: *const Self, out: &mut Vec<MapSnapshotEntry>) {
        out.clear();
        unsafe {
            out.reserve(
                (&*(&raw const (*map).len).cast::<AtomicU32>()).load(Ordering::Relaxed) as usize,
            );
            out.extend(Self::entries(map));
        }
    }

    #[expect(unsafe_code)]
    pub unsafe fn entries(map: *const Self) -> MapEntries {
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
        let entries =
            ptr::slice_from_raw_parts(ptr::with_exposed_provenance::<MapRecord>(address), 0)
                as *const MapEntriesObject;
        unsafe {
            let capacity =
                (&*(&raw const (*entries).capacity).cast::<AtomicU64>()).load(Ordering::Relaxed);
            #[expect(clippy::cast_possible_truncation, reason = "the records are in memory")]
            let capacity = capacity as usize;
            let records = (&raw const (*entries).records).cast::<MapRecord>();
            MapEntries {
                records,
                hashes: records.add(capacity).cast(),
                left: capacity.min(used as usize),
            }
        }
    }
}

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

#[expect(unsafe_code)]
unsafe impl WritableLayout for MapObject {}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct MapEntriesObject {
    pub(crate) header: ObjectHeader,
    pub capacity: u64,
    pub records: [MapRecord],
}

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
    pub slot_count: u64,
    pub slots: [u64],
}

#[expect(unsafe_code)]
unsafe impl ObjectTail for MapIndexObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.slot_count
    }
}
