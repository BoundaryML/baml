use std::{
    cell::UnsafeCell,
    collections::{
        HashMap,
        hash_map::{DefaultHasher, RandomState},
    },
    hash::{BuildHasher, BuildHasherDefault, Hasher},
    sync::LazyLock,
};

use indexmap::IndexMap;
use rustc_hash::FxBuildHasher;
use smallvec::SmallVec;

use crate::{AllocDebt, Value, lazy_biased_mutex::LazyBiasedMutex};

#[cfg(debug_assertions)]
mod lock_stats {
    use std::sync::{
        Once,
        atomic::{AtomicU64, Ordering::Relaxed},
    };
    static LOCKS: AtomicU64 = AtomicU64::new(0);
    static LOCAL: AtomicU64 = AtomicU64::new(0);
    static INIT: Once = Once::new();
    pub(super) fn count(local: bool) {
        INIT.call_once(|| {
            #[cfg(not(target_family = "wasm"))]
            if std::env::var("BAML_LOCK_STATS").as_deref() == Ok("1") {
                unsafe extern "C" {
                    fn atexit(callback: extern "C" fn()) -> std::ffi::c_int;
                }
                #[allow(clippy::print_stderr, reason = "opt-in process-exit lock statistics")]
                extern "C" fn report() {
                    eprintln!(
                        "locks={} lock_free={}",
                        LOCKS.load(Relaxed),
                        LOCAL.load(Relaxed)
                    );
                }
                unsafe {
                    atexit(report);
                }
            }
        });
        (if local { &LOCAL } else { &LOCKS }).fetch_add(1, Relaxed);
    }
}

#[derive(Debug)]
pub struct LockedContainer<T> {
    mutex: LazyBiasedMutex,
    data: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for LockedContainer<T> {}

impl<T> LockedContainer<T> {
    pub fn new(data: T) -> Self {
        Self {
            mutex: LazyBiasedMutex::new(),
            data: UnsafeCell::new(data),
        }
    }

    pub fn lock(&self) -> LockedReadGuard<'_, T> {
        #[cfg(debug_assertions)]
        lock_stats::count(false);
        let access = self.mutex.enter();
        let data = unsafe { &*self.data.get() };
        LockedReadGuard {
            data,
            _access: Some(access),
        }
    }

    pub fn lock_mut<'a>(&'a self, debt: &'a AllocDebt) -> LockedWriteGuard<'a, T>
    where
        T: Footprint,
    {
        #[cfg(debug_assertions)]
        lock_stats::count(false);
        let access = self.mutex.enter();
        let data = unsafe { &mut *self.data.get() };
        LockedWriteGuard {
            before: data.footprint(),
            data,
            _access: Some(access),
            debt,
        }
    }

    pub unsafe fn lock_thread_local(&self) -> LockedReadGuard<'_, T> {
        #[cfg(debug_assertions)]
        lock_stats::count(true);
        let access = self.assert_thread_local();
        let data = unsafe { &*self.data.get() };
        LockedReadGuard {
            data,
            _access: access,
        }
    }

    pub unsafe fn lock_mut_thread_local<'a>(
        &'a self,
        debt: &'a AllocDebt,
    ) -> LockedWriteGuard<'a, T>
    where
        T: Footprint,
    {
        #[cfg(debug_assertions)]
        lock_stats::count(true);
        let access = self.assert_thread_local();
        let data = unsafe { &mut *self.data.get() };
        LockedWriteGuard {
            before: data.footprint(),
            data,
            _access: access,
            debt,
        }
    }

    fn assert_thread_local(&self) -> Option<crate::lazy_biased_mutex::AccessGuard<'_>> {
        cfg!(debug_assertions).then(|| {
            self.mutex.try_enter().unwrap_or_else(|| {
                panic!("a container accessed as thread-local is locked by another holder")
            })
        })
    }

    #[allow(clippy::missing_safety_doc)]
    pub unsafe fn data_unchecked(&self) -> &T {
        unsafe { &*self.data.get() }
    }

    #[allow(clippy::missing_safety_doc, clippy::mut_from_ref)]
    pub unsafe fn data_unchecked_mut(&self) -> &mut T {
        unsafe { &mut *self.data.get() }
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.data.get_mut()
    }
}

impl<T> From<T> for LockedContainer<T> {
    fn from(data: T) -> Self {
        Self::new(data)
    }
}

pub trait Footprint {
    fn footprint(&self) -> usize;
}

impl<T> Footprint for Vec<T> {
    fn footprint(&self) -> usize {
        self.capacity().saturating_mul(size_of::<T>())
    }
}

impl Footprint for Box<MapData> {
    fn footprint(&self) -> usize {
        size_of::<MapData>().saturating_add(self.backing_bytes())
    }
}

impl<T: Clone> Clone for LockedContainer<T> {
    fn clone(&self) -> Self {
        let guard = self.lock();
        Self::new(guard.clone())
    }
}

impl<T> LockedContainer<Vec<T>> {
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }
}

impl<T: Copy> LockedContainer<Vec<T>> {
    pub fn get(&self, idx: usize) -> Option<T> {
        self.lock().get(idx).copied()
    }
}

impl<T: Clone> LockedContainer<Vec<T>> {
    pub fn to_vec(&self) -> Vec<T> {
        self.lock().clone()
    }
}

pub struct LockedReadGuard<'a, T> {
    data: &'a T,
    _access: Option<crate::lazy_biased_mutex::AccessGuard<'a>>,
}

impl<T> std::ops::Deref for LockedReadGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.data
    }
}

pub struct LockedWriteGuard<'a, T: Footprint> {
    data: &'a mut T,
    _access: Option<crate::lazy_biased_mutex::AccessGuard<'a>>,
    debt: &'a AllocDebt,
    before: usize,
}

impl<T: Footprint> Drop for LockedWriteGuard<'_, T> {
    fn drop(&mut self) {
        let after = self.data.footprint();
        let before = self.before;
        let delta = if after >= before {
            isize::try_from(after - before).unwrap_or(isize::MAX)
        } else {
            isize::try_from(before - after).map_or(isize::MIN, |shrink| -shrink)
        };
        self.debt.add(delta);
    }
}

impl<T: Footprint> std::ops::Deref for LockedWriteGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.data
    }
}

impl<T: Footprint> std::ops::DerefMut for LockedWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.data
    }
}

#[derive(Clone, Debug)]
pub struct Array {
    pub element_ty: Box<crate::RealizedTy>,
    pub data: ArrayContainer,
}

impl Array {
    pub fn new(element_ty: crate::RealizedTy, data: Vec<Value>) -> Self {
        Self {
            element_ty: Box::new(element_ty),
            data: ArrayContainer::new(data),
        }
    }

    pub fn lock(&self) -> ArrayReadGuard<'_> {
        self.data.lock()
    }

    pub fn lock_mut<'a>(&'a self, debt: &'a AllocDebt) -> ArrayWriteGuard<'a> {
        self.data.lock_mut(debt)
    }

    pub unsafe fn lock_thread_local(&self) -> ArrayReadGuard<'_> {
        unsafe { self.data.lock_thread_local() }
    }

    pub unsafe fn lock_mut_thread_local<'a>(&'a self, debt: &'a AllocDebt) -> ArrayWriteGuard<'a> {
        unsafe { self.data.lock_mut_thread_local(debt) }
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn get(&self, idx: usize) -> Option<Value> {
        self.data.get(idx)
    }

    pub fn to_vec(&self) -> Vec<Value> {
        self.data.to_vec()
    }

    pub unsafe fn data_unchecked(&self) -> &Vec<Value> {
        unsafe { self.data.data_unchecked() }
    }

    #[expect(clippy::mut_from_ref)]
    pub unsafe fn data_unchecked_mut(&self) -> &mut Vec<Value> {
        unsafe { self.data.data_unchecked_mut() }
    }
}

#[derive(Clone, Debug)]
pub struct Tuple {
    pub element_tys: Box<[crate::RealizedTy]>,
    slots: Box<[Value]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TupleShapeMismatch {
    pub types: usize,
    pub values: usize,
}

impl std::fmt::Display for TupleShapeMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "tuple of {} slot types given {} elements",
            self.types, self.values
        )
    }
}

impl std::error::Error for TupleShapeMismatch {}

impl Tuple {
    pub fn new(
        element_tys: impl Into<Box<[crate::RealizedTy]>>,
        data: impl IntoIterator<Item = Value>,
    ) -> Result<Self, TupleShapeMismatch> {
        let element_tys = element_tys.into();
        let slots: Box<[Value]> = data.into_iter().collect();
        if element_tys.len() != slots.len() {
            return Err(TupleShapeMismatch {
                types: element_tys.len(),
                values: slots.len(),
            });
        }
        Ok(Self { element_tys, slots })
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    #[inline]
    pub fn try_load_slot(&self, idx: usize) -> Option<Value> {
        self.slots.get(idx).copied()
    }

    #[inline]
    pub fn load_slot(&self, idx: usize) -> Value {
        self.slots[idx]
    }

    pub fn values_mut(&mut self) -> &mut [Value] {
        &mut self.slots
    }

    pub fn slot_values(&self) -> impl ExactSizeIterator<Item = Value> + '_ {
        self.slots.iter().copied()
    }
}

pub type ArrayContainer = LockedContainer<Vec<Value>>;
pub type ArrayReadGuard<'a> = LockedReadGuard<'a, Vec<Value>>;
pub type ArrayWriteGuard<'a> = LockedWriteGuard<'a, Vec<Value>>;

pub type Uint8ArrayContainer = LockedContainer<Vec<u8>>;
pub type Uint8ArrayReadGuard<'a> = LockedReadGuard<'a, Vec<u8>>;
pub type Uint8ArrayWriteGuard<'a> = LockedWriteGuard<'a, Vec<u8>>;

#[derive(Clone, Debug)]
pub struct Map {
    pub key_ty: Box<crate::RealizedTy>,
    pub value_ty: Box<crate::RealizedTy>,
    pub data: MapContainer,
}
pub type MapContainer = LockedContainer<Box<MapData>>;
pub type MapReadGuard<'a> = LockedReadGuard<'a, Box<MapData>>;
pub type MapWriteGuard<'a> = LockedWriteGuard<'a, Box<MapData>>;

pub type EntryId = u64;

static MAP_KEY_STATE: LazyLock<RandomState> = LazyLock::new(RandomState::new);

pub fn map_key_hasher() -> DefaultHasher {
    MAP_KEY_STATE.build_hasher()
}

pub fn map_string_hash(key: &str) -> u64 {
    framed_hash(5, key.as_bytes())
}

pub fn map_int_hash(key: i64) -> u64 {
    framed_hash(1, &key.to_le_bytes())
}

fn framed_hash(tag: u8, bytes: &[u8]) -> u64 {
    const HEADER: usize = 1 + size_of::<u64>();
    const INLINE: usize = 128;
    let len = (bytes.len() as u64).to_le_bytes();
    let mut hasher = map_key_hasher();
    if HEADER + bytes.len() <= INLINE {
        let mut stream = [0_u8; INLINE];
        stream[0] = tag;
        stream[1..HEADER].copy_from_slice(&len);
        stream[HEADER..HEADER + bytes.len()].copy_from_slice(bytes);
        hasher.write(&stream[..HEADER + bytes.len()]);
    } else {
        hasher.write(&[tag]);
        hasher.write(&len);
        hasher.write(bytes);
    }
    hasher.finish()
}

#[derive(Default)]
struct KeyHashHasher(u64);

impl Hasher for KeyHashHasher {
    fn write(&mut self, _bytes: &[u8]) {
        unreachable!("bucket-table keys are u64 hashes")
    }

    fn write_u64(&mut self, hash: u64) {
        self.0 = hash;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MapEntry {
    pub key: Value,
    pub value: Value,
    pub hash: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapEpochChanged;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapKeyUndecided;

type MapBucket = SmallVec<[EntryId; 2]>;

fn spilled_capacity(bucket: &MapBucket) -> usize {
    if bucket.spilled() {
        bucket.capacity()
    } else {
        0
    }
}

#[derive(Debug, Default)]
pub struct MapData {
    entries: IndexMap<EntryId, MapEntry, FxBuildHasher>,
    buckets: HashMap<u64, MapBucket, BuildHasherDefault<KeyHashHasher>>,
    spilled_capacity: usize,
    next_id: EntryId,
    epoch: u64,
}

impl Clone for MapData {
    fn clone(&self) -> Self {
        let buckets = self.buckets.clone();
        let spilled_capacity = buckets.values().map(spilled_capacity).sum();
        Self {
            entries: self.entries.clone(),
            buckets,
            spilled_capacity,
            next_id: self.next_id,
            epoch: self.epoch,
        }
    }
}

impl MapData {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_hashed_entries(entries: impl IntoIterator<Item = (u64, Value, Value)>) -> Self {
        let mut data = Self::new();
        for (hash, key, value) in entries {
            data.insert_hashed(hash, key, value);
        }
        data
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    fn backing_bytes(&self) -> usize {
        let entry = size_of::<EntryId>() + size_of::<MapEntry>() + 2 * size_of::<usize>();
        let bucket_slot = size_of::<u64>() + size_of::<MapBucket>() + 1;
        self.entries
            .capacity()
            .saturating_mul(entry)
            .saturating_add(self.buckets.capacity().saturating_mul(bucket_slot))
            .saturating_add(self.spilled_capacity.saturating_mul(size_of::<EntryId>()))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.advance_epoch();
            self.entries.clear();
            self.buckets.clear();
            self.spilled_capacity = 0;
        }
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Value, &Value)> {
        self.entries
            .values()
            .map(|entry| (&entry.key, &entry.value))
    }

    pub fn entries(&self) -> impl ExactSizeIterator<Item = (&EntryId, &MapEntry)> {
        self.entries.iter()
    }

    pub fn entry_at(&self, index: usize) -> Option<&MapEntry> {
        self.entries.get_index(index).map(|(_, entry)| entry)
    }

    pub fn keys(&self) -> impl ExactSizeIterator<Item = &Value> {
        self.entries.values().map(|entry| &entry.key)
    }

    pub fn values(&self) -> impl ExactSizeIterator<Item = &Value> {
        self.entries.values().map(|entry| &entry.value)
    }

    pub fn trace_values_mut(&mut self) -> impl Iterator<Item = &mut Value> {
        self.entries
            .values_mut()
            .flat_map(|entry| [&mut entry.key, &mut entry.value])
    }

    pub fn snapshot_bucket(&self, hash: u64) -> (u64, Vec<(EntryId, MapEntry)>) {
        (
            self.epoch,
            self.buckets
                .get(&hash)
                .into_iter()
                .flatten()
                .map(|id| (*id, self.entries[id]))
                .collect(),
        )
    }

    pub fn find_hashed(
        &self,
        hash: u64,
        mut matches: impl FnMut(&Value) -> Option<bool>,
    ) -> Result<Option<EntryId>, MapKeyUndecided> {
        let Some(bucket) = self.buckets.get(&hash) else {
            return Ok(None);
        };
        for id in bucket {
            match matches(&self.entries[id].key) {
                Some(true) => return Ok(Some(*id)),
                Some(false) => {}
                None => return Err(MapKeyUndecided),
            }
        }
        Ok(None)
    }

    pub fn get_hashed(&self, hash: u64, mut matches: impl FnMut(&Value) -> bool) -> Option<Value> {
        self.buckets
            .get(&hash)?
            .iter()
            .map(|id| &self.entries[id])
            .find(|entry| matches(&entry.key))
            .map(|entry| entry.value)
    }

    fn advance_epoch(&mut self) {
        self.epoch = self.epoch.checked_add(1).expect("map epoch exhausted");
    }

    pub fn insert_hashed(&mut self, hash: u64, key: Value, value: Value) -> EntryId {
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("map entry IDs exhausted");
        self.advance_epoch();
        self.entries.insert(id, MapEntry { key, value, hash });
        let bucket = self.buckets.entry(hash).or_default();
        let before = spilled_capacity(bucket);
        bucket.push(id);
        self.spilled_capacity = self.spilled_capacity - before + spilled_capacity(bucket);
        id
    }

    pub fn get_if_epoch(
        &self,
        epoch: u64,
        id: Option<EntryId>,
    ) -> Result<Option<Value>, MapEpochChanged> {
        if epoch != self.epoch {
            return Err(MapEpochChanged);
        }
        Ok(id.map(|id| self.entries[&id].value))
    }

    pub fn set_if_epoch(
        &mut self,
        epoch: u64,
        id: Option<EntryId>,
        hash: u64,
        key: Value,
        value: Value,
    ) -> Result<Option<Value>, MapEpochChanged> {
        if epoch != self.epoch {
            return Err(MapEpochChanged);
        }
        if let Some(id) = id {
            Ok(Some(std::mem::replace(&mut self.entries[&id].value, value)))
        } else {
            self.insert_hashed(hash, key, value);
            Ok(None)
        }
    }

    pub fn remove_if_epoch(
        &mut self,
        epoch: u64,
        id: Option<EntryId>,
    ) -> Result<Option<Value>, MapEpochChanged> {
        if epoch != self.epoch {
            return Err(MapEpochChanged);
        }
        let Some(id) = id else {
            return Ok(None);
        };
        self.advance_epoch();
        let entry = self.entries.shift_remove(&id).expect("validated map entry");
        let bucket = self.buckets.get_mut(&entry.hash).expect("map bucket");
        bucket.retain(|candidate| *candidate != id);
        if bucket.is_empty() {
            self.spilled_capacity -= spilled_capacity(bucket);
            self.buckets.remove(&entry.hash);
        }
        Ok(Some(entry.value))
    }
}

impl Map {
    pub fn new(key_ty: crate::RealizedTy, value_ty: crate::RealizedTy, data: MapData) -> Self {
        Self {
            key_ty: Box::new(key_ty),
            value_ty: Box::new(value_ty),
            data: MapContainer::new(Box::new(data)),
        }
    }

    pub fn lock(&self) -> MapReadGuard<'_> {
        self.data.lock()
    }

    pub fn lock_mut<'a>(&'a self, debt: &'a AllocDebt) -> MapWriteGuard<'a> {
        self.data.lock_mut(debt)
    }

    pub unsafe fn lock_thread_local(&self) -> MapReadGuard<'_> {
        unsafe { self.data.lock_thread_local() }
    }

    pub unsafe fn lock_mut_thread_local<'a>(&'a self, debt: &'a AllocDebt) -> MapWriteGuard<'a> {
        unsafe { self.data.lock_mut_thread_local(debt) }
    }

    pub unsafe fn data_unchecked(&self) -> &MapData {
        unsafe { self.data.data_unchecked() }
    }

    #[expect(clippy::mut_from_ref)]
    pub unsafe fn data_unchecked_mut(&self) -> &mut MapData {
        unsafe { self.data.data_unchecked_mut() }
    }

    pub fn len(&self) -> usize {
        self.data.lock().data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.lock().data.is_empty()
    }

    pub fn snapshot_bucket(&self, hash: u64) -> (u64, Vec<(EntryId, MapEntry)>) {
        self.lock().snapshot_bucket(hash)
    }

    pub fn snapshot_entries(&self) -> Vec<(Value, Value)> {
        self.lock()
            .iter()
            .map(|(key, value)| (*key, *value))
            .collect()
    }
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    #[test]
    fn write_guards_charge_the_change_in_footprint() {
        let debt = AllocDebt::new();
        let array: ArrayContainer = LockedContainer::new(vec![Value::int(1); 4]);

        array.lock_mut(&debt)[..].fill(Value::int(0));
        assert_eq!(debt.balance(), 0, "an in-place write costs nothing");

        {
            let mut guard = array.lock_mut(&debt);
            guard.extend((0..100).map(Value::int));
        }
        let grown = debt.balance();
        assert!(
            grown >= 96 * size_of::<Value>().cast_signed(),
            "{grown} bytes charged for growing from 4 to at least 104 elements"
        );

        array.lock_mut(&debt).clear();
        assert_eq!(debt.balance(), grown, "clearing keeps the capacity");

        *array.lock_mut(&debt) = Vec::new();
        assert_eq!(
            debt.balance(),
            -(4 * size_of::<Value>().cast_signed()),
            "replacing the store credits its whole capacity"
        );
    }

    #[test]
    fn thread_local_guards_skip_the_lock_and_still_charge() {
        let debt = AllocDebt::new();
        let array: ArrayContainer = LockedContainer::new(vec![Value::int(1)]);
        unsafe { array.lock_mut_thread_local(&debt) }.extend((0..100).map(Value::int));
        assert!(
            debt.balance() > 0,
            "growth through a thread-local guard is charged"
        );
        assert_eq!(unsafe { array.lock_thread_local() }.len(), 101);

        if cfg!(debug_assertions) {
            let held = array.lock();
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = unsafe { array.lock_thread_local() }.len();
            }));
            drop(held);
            assert!(
                caught.is_err(),
                "a held lock must fail a thread-local access"
            );
        }
    }
}

#[cfg(test)]
mod map_tests {
    use super::*;

    #[test]
    fn collisions_updates_and_reinsertion_preserve_order() {
        let mut map = MapData::new();
        let first = map.insert_hashed(7, Value::int(1), Value::int(10));
        let second = map.insert_hashed(7, Value::int(2), Value::int(20));
        let (epoch, candidates) = map.snapshot_bucket(7);
        assert_eq!(candidates.len(), 2);
        assert_eq!(
            map.set_if_epoch(epoch, Some(first), 7, Value::int(99), Value::int(11)),
            Ok(Some(Value::int(10)))
        );
        assert_eq!(
            map.keys().copied().collect::<Vec<_>>(),
            vec![Value::int(1), Value::int(2)]
        );
        assert_eq!(
            map.remove_if_epoch(map.epoch(), Some(first)),
            Ok(Some(Value::int(11)))
        );
        let third = map.insert_hashed(7, Value::int(1), Value::int(12));
        assert!(third > second);
        assert_eq!(
            map.keys().copied().collect::<Vec<_>>(),
            vec![Value::int(2), Value::int(1)]
        );
        assert_eq!(
            map.snapshot_bucket(7)
                .1
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            vec![second, third]
        );
    }

    #[test]
    fn membership_changes_invalidate_searches_but_value_updates_do_not() {
        let mut map = MapData::new();
        let (epoch, _) = map.snapshot_bucket(0);
        let id = map.insert_hashed(0, Value::TRUE, Value::FALSE);
        assert_eq!(map.get_if_epoch(epoch, None), Err(MapEpochChanged));
        assert_eq!(
            map.set_if_epoch(epoch, None, 0, Value::NULL, Value::NULL),
            Err(MapEpochChanged)
        );
        assert_eq!(map.remove_if_epoch(epoch, Some(id)), Err(MapEpochChanged));
        assert_eq!(map.len(), 1);
        let epoch = map.epoch();
        map.set_if_epoch(epoch, Some(id), 0, Value::TRUE, Value::NULL)
            .unwrap();
        assert_eq!(map.get_if_epoch(epoch, Some(id)), Ok(Some(Value::NULL)));
    }

    #[test]
    fn spilled_buckets_are_charged_until_they_are_dropped() {
        let mut map = MapData::new();
        let ids: Vec<_> = (0..3)
            .map(|i| map.insert_hashed(7, Value::int(i), Value::NULL))
            .collect();
        let spilled = map.backing_bytes();
        assert!(map.spilled_capacity >= 3, "three colliding ids spill");
        for id in &ids[..2] {
            map.remove_if_epoch(map.epoch(), Some(*id)).unwrap();
        }
        assert_eq!(
            map.backing_bytes(),
            spilled,
            "removal keeps the bucket's allocation"
        );
        map.remove_if_epoch(map.epoch(), Some(ids[2])).unwrap();
        assert_eq!(map.spilled_capacity, 0, "the empty bucket is dropped");
        assert!(map.backing_bytes() < spilled);
    }

    #[test]
    fn a_clone_charges_the_spilled_room_it_holds() {
        let mut map = MapData::new();
        let ids: Vec<_> = (0..3)
            .map(|i| map.insert_hashed(7, Value::int(i), Value::NULL))
            .collect();
        for id in &ids[..2] {
            map.remove_if_epoch(map.epoch(), Some(*id)).unwrap();
        }
        assert!(map.spilled_capacity > 0, "removal keeps the allocation");

        let mut clone = map.clone();
        assert_eq!(clone.spilled_capacity, 0, "one id clones back inline");
        clone.remove_if_epoch(clone.epoch(), Some(ids[2])).unwrap();
        assert_eq!(
            clone.spilled_capacity, 0,
            "an emptied clone charges no spilled room"
        );

        let mut spilled = MapData::new();
        for i in 0..5 {
            spilled.insert_hashed(7, Value::int(i), Value::NULL);
        }
        let clone = spilled.clone();
        assert_eq!(
            clone.spilled_capacity,
            clone.buckets.values().map(spilled_capacity).sum::<usize>(),
            "a spilled bucket's clone is charged for its own allocation"
        );
    }

    #[test]
    fn forwarding_visits_keys_and_values_without_changing_hashes() {
        let mut map = MapData::from_hashed_entries([(123, Value::int(1), Value::int(2))]);
        for value in map.trace_values_mut() {
            *value = Value::int(value.as_int().unwrap() + 10);
        }
        let (_, entries) = map.snapshot_bucket(123);
        assert_eq!(entries[0].1.key, Value::int(11));
        assert_eq!(entries[0].1.value, Value::int(12));
        assert_eq!(entries[0].1.hash, 123);
    }
}
