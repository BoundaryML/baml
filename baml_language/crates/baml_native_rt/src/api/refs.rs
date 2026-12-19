use std::{fmt, iter::FusedIterator, marker::PhantomData, ops::Deref};

use bex2_heap_types::{MapEntries, SharedValue};

use super::{
    Any, Array, BamlBytes, BamlStr, BamlType, Bytes, Cast, Class, Decode, Map, Names, Reading, Str,
};
use crate::{
    __glue::{self, RawVal},
    ffi,
};

pub struct Ref<'a, T> {
    pub(super) raw: RawVal,
    _scope: PhantomData<&'a *const ()>,
    _type: Names<T>,
}

impl<T> Clone for Ref<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Ref<'_, T> {}

impl<T> fmt::Debug for Ref<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ref<{}>", std::any::type_name::<T>())
    }
}

impl<'a, T> Ref<'a, T> {
    pub(super) const unsafe fn new(raw: RawVal) -> Self {
        Self {
            raw,
            _scope: PhantomData,
            _type: PhantomData,
        }
    }

    pub const fn into_any(self) -> Ref<'a, Any> {
        unsafe { Ref::new(self.raw) }
    }
}

unsafe impl<'a, T> Decode<Reading<'a>> for Ref<'a, T> {
    unsafe fn decode(_cx: Reading<'a>, raw: RawVal) -> Self {
        unsafe { Self::new(raw) }
    }
}

impl<'a, T: Class> Deref for Ref<'a, T> {
    type Target = T::Fields<'a>;

    fn deref(&self) -> &Self::Target {
        unsafe { &*std::ptr::from_ref(self).cast() }
    }
}

impl<'a, T: Class> Ref<'a, T> {
    #[doc(hidden)]
    pub unsafe fn field<F: BamlType>(self, index: usize) -> F::Ref<'a> {
        unsafe {
            F::Ref::decode(
                Reading(PhantomData),
                __glue::instance_get_field(self.raw, index),
            )
        }
    }
}

impl<'a> Ref<'a, Str> {
    pub fn as_str(self) -> &'a str {
        unsafe { __glue::borrow_str(self.raw) }
    }

    pub fn keep(self) -> BamlStr {
        unsafe { __glue::snapshot_str_lease(self.raw) }
    }
}

impl Deref for Ref<'_, Str> {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for Ref<'_, Str> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl PartialEq for Ref<'_, Str> {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Ref<'_, Str> {}

impl PartialEq<str> for Ref<'_, Str> {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Ref<'_, Str> {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<BamlStr> for Ref<'_, Str> {
    fn eq(&self, other: &BamlStr) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Ref<'_, Bytes> {
    pub fn keep(self) -> BamlBytes {
        unsafe { __glue::borrow_bytes(self.raw) }
    }
}

impl<'a, T: BamlType> Ref<'a, Array<T>> {
    pub fn len(self) -> usize {
        unsafe { __glue::array_len(self.raw) }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn get(self, index: usize) -> Option<T::Ref<'a>> {
        unsafe {
            let item = __glue::array_get(self.raw, index)?;
            Some(T::Ref::decode(Reading(PhantomData), item))
        }
    }

    pub fn iter(self) -> Iter<'a, T> {
        let (items, len) = unsafe { __glue::array_items(self.raw) };
        Iter {
            next: items,
            left: len,
            _type: PhantomData,
        }
    }

    #[allow(
        clippy::should_implement_trait,
        reason = "`ToOwned` would return another `Ref`"
    )]
    pub fn to_owned(&self) -> Vec<T::Ref<'a>> {
        self.iter().collect()
    }
}

impl<'a, T: BamlType> IntoIterator for Ref<'a, Array<T>> {
    type Item = T::Ref<'a>;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Iter<'a, T> {
        self.iter()
    }
}

pub struct Iter<'a, T> {
    next: *const SharedValue,
    left: usize,
    _type: PhantomData<Ref<'a, Array<T>>>,
}

impl<'a, T: BamlType> Iterator for Iter<'a, T> {
    type Item = T::Ref<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        unsafe {
            let item = (*self.next).get_relaxed();
            self.next = self.next.add(1);
            Some(T::Ref::decode(Reading(PhantomData), item))
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl<T: BamlType> ExactSizeIterator for Iter<'_, T> {}
impl<T: BamlType> FusedIterator for Iter<'_, T> {}

impl<'a, K: BamlType, V: BamlType> Ref<'a, Map<K, V>> {
    pub fn len(self) -> usize {
        unsafe { __glue::map_len(self.raw) }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn iter(self) -> MapIter<'a, K, V> {
        MapIter {
            entries: unsafe { __glue::map_entries(self.raw) },
            _type: PhantomData,
        }
    }

    #[allow(
        clippy::should_implement_trait,
        reason = "`ToOwned` would return another `Ref`"
    )]
    pub fn to_owned(&self) -> Vec<(K::Ref<'a>, V::Ref<'a>)> {
        let mut entries = Vec::with_capacity(self.len());
        entries.extend(self.iter());
        entries
    }
}

impl<'a, V: BamlType> Ref<'a, Map<Str, V>> {
    pub fn get(self, key: &str) -> Option<V::Ref<'a>> {
        unsafe {
            let value = map_get(self.raw, key)?;
            Some(V::Ref::decode(Reading(PhantomData), value))
        }
    }
}

pub(super) unsafe fn map_get(map: RawVal, key: &str) -> Option<RawVal> {
    let mut value = RawVal::NULL;
    let found = unsafe {
        ffi::baml_native_rt_map_get_str(&raw const map, key.as_ptr(), key.len(), &raw mut value)
    };
    (found != 0).then_some(value)
}

impl<'a, K: BamlType, V: BamlType> IntoIterator for Ref<'a, Map<K, V>> {
    type Item = (K::Ref<'a>, V::Ref<'a>);
    type IntoIter = MapIter<'a, K, V>;

    fn into_iter(self) -> MapIter<'a, K, V> {
        self.iter()
    }
}

pub struct MapIter<'a, K, V> {
    entries: MapEntries,
    _type: PhantomData<Ref<'a, Map<K, V>>>,
}

impl<'a, K: BamlType, V: BamlType> Iterator for MapIter<'a, K, V> {
    type Item = (K::Ref<'a>, V::Ref<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let (key, value, _hash) = self.entries.next()?;
        let cx = Reading(PhantomData);
        Some(unsafe { (K::Ref::decode(cx, key), V::Ref::decode(cx, value)) })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.entries.size_hint()
    }
}

impl<K: BamlType, V: BamlType> FusedIterator for MapIter<'_, K, V> {}

impl<'a> Ref<'a, Any> {
    pub fn cast<T: Cast>(self) -> Option<T::Ref<'a>> {
        unsafe { T::matches(self.raw).then(|| T::Ref::decode(Reading(PhantomData), self.raw)) }
    }

    pub fn is_null(self) -> bool {
        self.raw.is_null()
    }
}
