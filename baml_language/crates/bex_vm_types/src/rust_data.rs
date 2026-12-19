use std::{
    any::{Any, TypeId},
    fmt,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{AllocDebt, Meter};

pub trait BexRustData: Any + Send + Sync {
    fn measure(&self, meter: &mut Meter);

    fn type_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

impl dyn BexRustData {
    pub fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }

    pub fn payload_type_id(&self) -> TypeId {
        self.as_any().type_id()
    }

    pub fn is<T: BexRustData>(&self) -> bool {
        self.as_any().is::<T>()
    }

    pub fn downcast_ref<T: BexRustData>(&self) -> Option<&T> {
        self.as_any().downcast_ref::<T>()
    }
}

impl fmt::Debug for dyn BexRustData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<rust data: {}>", self.type_name())
    }
}

pub trait RustDataArc: Sized {
    fn downcast_payload<T: BexRustData>(self) -> Result<Arc<T>, Self>;

    fn payload_type_id(&self) -> TypeId;
}

impl RustDataArc for Arc<dyn BexRustData> {
    fn downcast_payload<T: BexRustData>(self) -> Result<Arc<T>, Self> {
        if !self.is::<T>() {
            return Err(self);
        }
        let any: Arc<dyn Any + Send + Sync> = self;
        any.downcast::<T>()
            .map_err(|_| unreachable!("the type was checked just above"))
    }

    fn payload_type_id(&self) -> TypeId {
        (**self).payload_type_id()
    }
}

pub use bex_resource_types::RetainedBytes;

pub trait RetainedFootprint {
    fn retained_bytes(&self) -> usize;
}

#[derive(Debug)]
pub struct MeteredMutex<T> {
    state: Mutex<T>,
    retained: RetainedBytes,
    charged: AtomicUsize,
}

impl<T: RetainedFootprint> MeteredMutex<T> {
    pub fn new(value: T) -> Self {
        let initial = value.retained_bytes();
        Self {
            state: Mutex::new(value),
            retained: RetainedBytes::new(initial),
            charged: AtomicUsize::new(initial),
        }
    }

    pub fn lock(&self, debt: &AllocDebt) -> MeteredGuard<'_, T> {
        let now = self.retained.get();
        let before = self.charged.swap(now, Ordering::Relaxed);
        debt.add(
            isize::try_from(now).unwrap_or(isize::MAX)
                - isize::try_from(before).unwrap_or(isize::MAX),
        );
        self.lock_uncharged()
    }

    pub fn lock_uncharged(&self) -> MeteredGuard<'_, T> {
        MeteredGuard {
            guard: self.state.lock().unwrap_or_else(PoisonError::into_inner),
            retained: &self.retained,
        }
    }

    pub fn retained_bytes(&self) -> usize {
        self.retained.get()
    }
}

pub struct MeteredGuard<'a, T: RetainedFootprint> {
    guard: MutexGuard<'a, T>,
    retained: &'a RetainedBytes,
}

impl<T: RetainedFootprint> std::ops::Deref for MeteredGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T: RetainedFootprint> std::ops::DerefMut for MeteredGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T: RetainedFootprint> Drop for MeteredGuard<'_, T> {
    fn drop(&mut self) {
        self.retained.set(self.guard.retained_bytes());
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestRustData(pub u64);

impl BexRustData for TestRustData {
    fn measure(&self, _: &mut Meter) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Payload {
        bytes: Vec<u8>,
    }

    impl BexRustData for Payload {
        fn measure(&self, meter: &mut Meter) {
            meter.bytes(self.bytes.capacity());
        }
    }

    #[test]
    fn type_ids_name_the_payload_not_the_arc() {
        let payload: Arc<dyn BexRustData> = Arc::new(Payload { bytes: vec![0; 10] });
        assert_eq!(payload.payload_type_id(), TypeId::of::<Payload>());
        assert_ne!(
            payload.payload_type_id(),
            TypeId::of::<Arc<dyn BexRustData>>()
        );
        assert!(payload.is::<Payload>());
        assert!(!payload.is::<TestRustData>());
        assert_eq!(payload.downcast_ref::<Payload>().unwrap().bytes.len(), 10);
        assert_eq!(
            format!("{payload:?}"),
            "<rust data: bex_vm_types::rust_data::tests::Payload>"
        );
    }

    #[test]
    fn downcasting_shares_the_allocation() {
        let payload: Arc<dyn BexRustData> = Arc::new(Payload { bytes: Vec::new() });
        let address = Arc::as_ptr(&payload).cast::<()>();
        let other = Arc::clone(&payload)
            .downcast_payload::<TestRustData>()
            .expect_err("wrong type comes back");
        assert_eq!(Arc::as_ptr(&other).cast::<()>(), address);
        let typed = other.downcast_payload::<Payload>().unwrap();
        assert_eq!(Arc::as_ptr(&typed).cast::<()>(), address);
        assert_eq!(Arc::strong_count(&typed), 2);
    }

    struct Buffer(Vec<u8>);

    impl RetainedFootprint for Buffer {
        fn retained_bytes(&self) -> usize {
            self.0.capacity()
        }
    }

    #[test]
    fn a_metered_mutex_charges_growth_one_lock_late() {
        let metered = MeteredMutex::new(Buffer(Vec::with_capacity(100)));
        let debt = AllocDebt::new();
        assert_eq!(
            metered.retained_bytes(),
            100,
            "the initial size is published"
        );

        metered.lock(&debt).0 = Vec::with_capacity(500);
        assert_eq!(metered.retained_bytes(), 500);
        assert_eq!(debt.balance(), 0, "not charged until the next lock");

        drop(metered.lock(&debt));
        assert_eq!(debt.balance(), 400);

        metered.lock_uncharged().0 = Vec::new();
        assert_eq!(metered.retained_bytes(), 0);
        assert_eq!(
            debt.balance(),
            400,
            "an unlock without an account charges nothing"
        );

        drop(metered.lock(&debt));
        assert_eq!(
            debt.balance(),
            -100,
            "the shrink is credited by the next charge"
        );
    }
}
