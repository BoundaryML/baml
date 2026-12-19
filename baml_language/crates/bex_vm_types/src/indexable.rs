#![allow(unsafe_code)]

use std::{cell::UnsafeCell, marker::PhantomData, sync::Arc};

use borsh::{BorshDeserialize, BorshSerialize};

use crate::{Object, PermitProof, RootHaver, RootVisitor, Value};

#[derive(Copy, Clone, Debug, Default, BorshSerialize, BorshDeserialize)]
pub struct StackKind;

#[derive(Copy, Clone, Debug, Default, BorshSerialize, BorshDeserialize)]
pub struct GlobalKind;

#[derive(Copy, Clone, Debug, Default, BorshSerialize, BorshDeserialize)]
pub struct ObjectKind;

#[derive(Clone, Copy)]
pub struct Index<K>(pub(crate) usize, PhantomData<K>);

impl<K> Default for Index<K> {
    fn default() -> Self {
        Self(0, PhantomData)
    }
}

impl<K> BorshSerialize for Index<K> {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        BorshSerialize::serialize(&self.0, writer)
    }
}

impl<K> BorshDeserialize for Index<K> {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        usize::deserialize_reader(reader).map(|v| Self(v, PhantomData))
    }
}

impl<K> Index<K> {
    pub fn into_raw(self) -> usize {
        self.0
    }
}

impl<K> std::fmt::Debug for Index<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}({})",
            std::any::type_name::<K>().split("::").last().unwrap_or(""),
            self.0
        )
    }
}

impl<K> Index<K> {
    pub fn from_raw(raw: usize) -> Self {
        Self(raw, PhantomData)
    }

    pub fn raw(self) -> usize {
        self.0
    }

    fn usize_range<R>(range: R) -> (std::ops::Bound<usize>, std::ops::Bound<usize>)
    where
        R: std::ops::RangeBounds<Index<K>>,
    {
        use std::ops::Bound::{Excluded, Included, Unbounded};

        let start = match range.start_bound() {
            Unbounded => Unbounded,
            Included(idx) => Included(idx.0),
            Excluded(idx) => Excluded(idx.0),
        };

        let end = match range.end_bound() {
            Unbounded => Unbounded,
            Included(idx) => Included(idx.0),
            Excluded(idx) => Excluded(idx.0),
        };

        (start, end)
    }
}

impl<K> std::ops::Add<usize> for Index<K> {
    type Output = Self;
    fn add(self, rhs: usize) -> Self {
        Self(self.0 + rhs, PhantomData)
    }
}

impl<K> PartialEq for Index<K> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<K> PartialOrd for Index<K> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<K> Ord for Index<K> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.cmp(&other.0)
    }
}

impl<K> Eq for Index<K> {}

impl<K> std::hash::Hash for Index<K> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl<K> std::fmt::Display for Index<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

#[derive(Clone)]
#[repr(transparent)]
pub struct Pool<T, K>(pub Vec<T>, PhantomData<K>);

impl<T: BorshSerialize, K> BorshSerialize for Pool<T, K> {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        BorshSerialize::serialize(&self.0, writer)
    }
}

impl<T: BorshDeserialize, K> BorshDeserialize for Pool<T, K> {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        Vec::<T>::deserialize_reader(reader).map(|v| Self(v, PhantomData))
    }
}

impl<T, K> Default for Pool<T, K> {
    fn default() -> Self {
        Self(Vec::new(), PhantomData)
    }
}

impl<T, K> Pool<T, K> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_vec(vec: Vec<T>) -> Self {
        Self(vec, PhantomData)
    }
}

impl<T, K> std::fmt::Debug for Pool<T, K>
where
    T: std::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

impl<T, K> std::ops::Deref for Pool<T, K> {
    type Target = Vec<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T, K> std::ops::DerefMut for Pool<T, K> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T, K> std::ops::Index<Index<K>> for Pool<T, K> {
    type Output = T;

    fn index(&self, index: Index<K>) -> &Self::Output {
        &self.0[index.0]
    }
}

impl<T, K> std::ops::IndexMut<Index<K>> for Pool<T, K> {
    fn index_mut(&mut self, index: Index<K>) -> &mut Self::Output {
        &mut self.0[index.0]
    }
}

impl<T, K, R> std::ops::Index<R> for Pool<T, K>
where
    R: std::ops::RangeBounds<Index<K>>,
{
    type Output = [T];

    fn index(&self, range: R) -> &Self::Output {
        self.0.index(Index::usize_range(range))
    }
}

impl<T, K, R> std::ops::IndexMut<R> for Pool<T, K>
where
    R: std::ops::RangeBounds<Index<K>>,
{
    fn index_mut(&mut self, range: R) -> &mut Self::Output {
        self.0.index_mut(Index::usize_range(range))
    }
}

impl<T, K> std::iter::IntoIterator for Pool<T, K> {
    type Item = T;
    type IntoIter = <Vec<T> as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a, T, K> std::iter::IntoIterator for &'a Pool<T, K> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a, T, K> std::iter::IntoIterator for &'a mut Pool<T, K> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter_mut()
    }
}

pub type GlobalPool = Pool<Value, GlobalKind>;
pub type ObjectPool = Pool<Object, ObjectKind>;

pub struct SharedGlobals {
    inner: Arc<SharedGlobalsInner>,
}

struct SharedGlobalsInner {
    values: UnsafeCell<Box<[Value]>>,
}

unsafe impl Send for SharedGlobalsInner {}
unsafe impl Sync for SharedGlobalsInner {}

impl Clone for SharedGlobals {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl std::fmt::Debug for SharedGlobals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let slice = unsafe { &*self.inner.values.get() };
        f.debug_struct("SharedGlobals")
            .field("len", &slice.len())
            .finish_non_exhaustive()
    }
}

impl SharedGlobals {
    pub fn from_vec(values: Vec<Value>) -> Self {
        Self {
            inner: Arc::new(SharedGlobalsInner {
                values: UnsafeCell::new(values.into_boxed_slice()),
            }),
        }
    }

    pub fn get(&self, _proof: PermitProof<'_>, index: GlobalIndex) -> Value {
        #[allow(unsafe_code, reason = "UnsafeCell projection gated by `_proof`")]
        unsafe {
            (&*self.inner.values.get())[index.into_raw()]
        }
    }

    pub fn as_slice<'a>(&'a self, _proof: PermitProof<'a>) -> &'a [Value] {
        #[allow(unsafe_code, reason = "UnsafeCell projection gated by `_proof`")]
        unsafe {
            &*self.inner.values.get()
        }
    }
}

impl RootHaver for SharedGlobals {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self { inner } = self;
        let slice = unsafe { &mut *inner.values.get() };
        slice.visit_roots(visitor);
    }
}

#[derive(Clone, Debug)]
pub enum VmGlobals {
    Owned(GlobalPool),
    Shared(SharedGlobals),
}

impl VmGlobals {
    pub fn get(&self, proof: PermitProof<'_>, index: GlobalIndex) -> Value {
        match self {
            Self::Owned(pool) => pool[index],
            Self::Shared(globals) => globals.get(proof, index),
        }
    }

    pub fn set<E>(&mut self, index: GlobalIndex, value: Value, on_shared: E) -> Result<(), E> {
        match self {
            Self::Owned(pool) => {
                pool[index] = value;
                Ok(())
            }
            Self::Shared(_) => Err(on_shared),
        }
    }

    pub fn as_slice<'a>(&'a self, proof: PermitProof<'a>) -> &'a [Value] {
        match self {
            Self::Owned(pool) => &pool.0,
            Self::Shared(globals) => globals.as_slice(proof),
        }
    }
}

pub type StackIndex = Index<StackKind>;
pub type GlobalIndex = Index<GlobalKind>;

#[cfg(feature = "heap_debug")]
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ObjectIndex {
    raw: usize,
    epoch: u32,
}

#[cfg(feature = "heap_debug")]
impl BorshSerialize for ObjectIndex {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        BorshSerialize::serialize(&self.raw, writer)
    }
}

#[cfg(feature = "heap_debug")]
impl BorshDeserialize for ObjectIndex {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        usize::deserialize_reader(reader).map(|raw| Self { raw, epoch: 0 })
    }
}

#[cfg(feature = "heap_debug")]
impl ObjectIndex {
    pub fn from_raw(raw: usize) -> Self {
        Self { raw, epoch: 0 }
    }

    pub fn into_raw(self) -> usize {
        self.raw
    }

    pub fn raw(self) -> usize {
        self.raw
    }
}

#[cfg(feature = "heap_debug")]
impl std::fmt::Debug for ObjectIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ObjectIndex({}@{})", self.raw, self.epoch)
    }
}

#[cfg(feature = "heap_debug")]
impl std::fmt::Display for ObjectIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.raw, f)
    }
}

#[cfg(feature = "heap_debug")]
impl std::ops::Add<usize> for ObjectIndex {
    type Output = Self;
    fn add(self, rhs: usize) -> Self {
        Self {
            raw: self.raw + rhs,
            epoch: self.epoch,
        }
    }
}

#[cfg(feature = "heap_debug")]
impl<T> std::ops::Index<ObjectIndex> for Pool<T, ObjectKind> {
    type Output = T;

    fn index(&self, index: ObjectIndex) -> &Self::Output {
        &self.0[index.raw]
    }
}

#[cfg(feature = "heap_debug")]
impl<T> std::ops::IndexMut<ObjectIndex> for Pool<T, ObjectKind> {
    fn index_mut(&mut self, index: ObjectIndex) -> &mut Self::Output {
        &mut self.0[index.raw]
    }
}

#[cfg(not(feature = "heap_debug"))]
pub type ObjectIndex = Index<ObjectKind>;

#[cfg(not(feature = "heap_debug"))]
#[cfg(test)]
mod shared_globals_tests {
    use super::*;
    use crate::{HeapPtr, RootHaverExt};

    fn fake_ptr(addr: usize) -> HeapPtr {
        #[cfg(feature = "heap_debug")]
        unsafe {
            HeapPtr::from_ptr(addr as *mut crate::Object, 0)
        }
        #[cfg(not(feature = "heap_debug"))]
        unsafe {
            HeapPtr::from_ptr(addr as *mut crate::Object)
        }
    }

    #[test]
    fn collect_roots_returns_only_object_values() {
        let p1 = fake_ptr(0x1000);
        let p2 = fake_ptr(0x2000);
        let mut globals = SharedGlobals::from_vec(vec![
            Value::int(1),
            Value::object(p1),
            Value::int(99),
            Value::object(p2),
            Value::NULL,
        ]);

        let mut roots = Vec::new();
        globals.collect_roots(&mut roots);

        assert_eq!(roots.len(), 2);
        assert!(roots.contains(&p1));
        assert!(roots.contains(&p2));
    }

    #[test]
    fn forward_roots_rewrites_in_place_through_unsafecell() {
        let old1 = fake_ptr(0x1000);
        let new1 = fake_ptr(0x9000);
        let old2 = fake_ptr(0x2000);
        let new2 = fake_ptr(0xA000);
        let stable = fake_ptr(0x3000);

        let mut globals = SharedGlobals::from_vec(vec![
            Value::object(old1),
            Value::int(42),
            Value::object(old2),
            Value::object(stable),
        ]);

        let mut forwarding = std::collections::HashMap::new();
        forwarding.insert(old1, new1);
        forwarding.insert(old2, new2);
        globals.forward_roots(&mut crate::ForwardRoots::new(
            &forwarding,
            &crate::NothingCollected,
        ));

        #[allow(unsafe_code, reason = "test mock proof")]
        let proof = unsafe { PermitProof::new() };
        let slice = globals.as_slice(proof);
        assert_eq!(slice[0], Value::object(new1));
        assert_eq!(slice[1], Value::int(42));
        assert_eq!(slice[2], Value::object(new2));
        assert_eq!(slice[3], Value::object(stable));
    }

    #[test]
    fn clone_shares_underlying_storage_with_engine() {
        let old = fake_ptr(0x1000);
        let new = fake_ptr(0x9000);
        let original = SharedGlobals::from_vec(vec![Value::object(old)]);
        let mut held_by_holder = original.clone();

        let mut forwarding = std::collections::HashMap::new();
        forwarding.insert(old, new);
        held_by_holder.forward_roots(&mut crate::ForwardRoots::new(
            &forwarding,
            &crate::NothingCollected,
        ));

        #[allow(unsafe_code, reason = "test mock proof")]
        let proof = unsafe { PermitProof::new() };
        let v = original.get(proof, GlobalIndex::from_raw(0));
        assert_eq!(v, Value::object(new));
    }
}
