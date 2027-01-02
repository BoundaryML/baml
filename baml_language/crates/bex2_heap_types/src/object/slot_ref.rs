use crate::{ObjectHeader, ObjectLayout, SharedValue, Value};

pub const SLOT_REF_CELL: u64 = 0;
pub const SLOT_REF_FIELD: u64 = 1;
pub const SLOT_REF_ARRAY_ELEM: u64 = 2;
pub const SLOT_REF_MAP_ENTRY: u64 = 3;
pub const SLOT_REF_MUTEX_SLOT: u64 = 4;

/// Minimal GC-traced indirect slot reference used selectively when MIR lowers
/// `MutSlotIndirect` (`lends mut`, `Mutex.with_lock`, view `mut` fields,
/// `|mut x.f|` captures, or reassigned `mut` parameters).
#[repr(C, align(16))]
pub struct SlotRefObject {
    pub(crate) header: ObjectHeader,
    pub kind: u64,
    pub base: SharedValue,
    pub index: u64,
    pub key: SharedValue,
}

const _: () = assert!(::core::mem::size_of::<SlotRefObject>() == 64);
const _: () = assert!(::core::mem::offset_of!(SlotRefObject, kind) == 8);
const _: () = assert!(::core::mem::offset_of!(SlotRefObject, base) == 16);
const _: () = assert!(::core::mem::offset_of!(SlotRefObject, index) == 32);
const _: () = assert!(::core::mem::offset_of!(SlotRefObject, key) == 48);
const _: () = assert!(!::core::mem::needs_drop::<SlotRefObject>());

impl SlotRefObject {
    pub const fn new(kind: u64, base: Value, index: u64, key: Value) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::SlotRef),
            kind,
            base: SharedValue::new(base),
            index,
            key: SharedValue::new(key),
        }
    }
}
