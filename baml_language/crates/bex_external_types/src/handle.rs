use std::sync::Arc;

pub trait WeakHeapRef: Send + Sync {
    fn release_handle(&self, slab_key: usize);

    fn resolve_handle_ptr(&self, slab_key: usize) -> Option<bex_vm_types::HeapPtr>;
}

#[derive(Clone)]
pub struct Handle {
    pub(crate) inner: Arc<HandleInner>,
}

impl PartialEq for Handle {
    fn eq(&self, other: &Self) -> bool {
        self.slab_key() == other.slab_key() && self.same_heap_as(other)
    }
}

impl Eq for Handle {}

impl std::hash::Hash for Handle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.inner.slab_key.hash(state);
        self.inner
            .heap
            .as_ref()
            .map_or(std::ptr::null::<()>(), |heap| {
                Arc::as_ptr(heap).cast::<()>()
            })
            .hash(state);
    }
}

impl Ord for Handle {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let heap_of = |handle: &Self| {
            handle
                .inner
                .heap
                .as_ref()
                .map_or(std::ptr::null::<()>(), |heap| {
                    Arc::as_ptr(heap).cast::<()>()
                }) as usize
        };
        heap_of(self)
            .cmp(&heap_of(other))
            .then(self.slab_key().cmp(&other.slab_key()))
    }
}

impl PartialOrd for Handle {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

pub struct HandleInner {
    pub slab_key: usize,
    pub heap: Option<Arc<dyn WeakHeapRef>>,
}

impl Handle {
    pub fn new(slab_key: usize, heap: Arc<dyn WeakHeapRef>) -> Self {
        Self {
            inner: Arc::new(HandleInner {
                slab_key,
                heap: Some(heap),
            }),
        }
    }

    #[cfg(test)]
    pub fn new_detached(slab_key: usize) -> Self {
        Self {
            inner: Arc::new(HandleInner {
                slab_key,
                heap: None,
            }),
        }
    }

    #[must_use]
    pub fn from_inner(inner: Arc<HandleInner>) -> Self {
        Self { inner }
    }

    #[must_use]
    pub fn downgrade_inner(&self) -> std::sync::Weak<HandleInner> {
        Arc::downgrade(&self.inner)
    }

    pub fn slab_key(&self) -> usize {
        self.inner.slab_key
    }

    #[must_use]
    pub fn is_of_heap(&self, heap: &Arc<dyn WeakHeapRef>) -> bool {
        self.inner
            .heap
            .as_ref()
            .is_some_and(|own| Arc::ptr_eq(own, heap))
    }

    #[must_use]
    pub fn same_heap_as(&self, other: &Self) -> bool {
        match (&self.inner.heap, &other.inner.heap) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl Drop for HandleInner {
    fn drop(&mut self) {
        if let Some(ref heap) = self.heap {
            heap.release_handle(self.slab_key);
        }
    }
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handle")
            .field("slab_key", &self.inner.slab_key)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_handle_clone() {
        let handle1 = Handle::new_detached(42);
        let handle2 = handle1.clone();

        assert_eq!(handle1.slab_key(), 42);
        assert_eq!(handle2.slab_key(), 42);
    }

    #[test]
    fn test_handle_debug() {
        let handle = Handle::new_detached(42);
        let debug_str = format!("{:?}", handle);
        assert!(debug_str.contains("42"));
    }

    #[test]
    fn hash_agrees_with_eq() {
        use std::collections::HashMap;

        let handle = Handle::new_detached(42);
        let mut map = HashMap::new();
        map.insert(handle.clone(), "hit");

        assert_eq!(map.get(&handle.clone()), Some(&"hit"));
        assert_eq!(map.get(&Handle::new_detached(42)), Some(&"hit"));
        assert_eq!(map.get(&Handle::new_detached(7)), None);
    }
}
