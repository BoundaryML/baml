use ::bex_vm_types::{PermitProof, RootHaver, RootVisitor};
use ::core::{
    cell::UnsafeCell,
    marker::PhantomData,
    ops::{Deref, DerefMut},
};
use ::std::sync::{
    Arc, Weak,
    atomic::{AtomicIsize, Ordering},
};

const MAX_PERMITS: u32 = {
    #[cfg(target_pointer_width = "64")]
    {
        u32::MAX
    }
    #[cfg(any(target_pointer_width = "16", target_pointer_width = "32"))]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "This is only on a 32-bit or less target"
    )]
    {
        tokio::sync::Semaphore::MAX_PERMITS as u32
    }
};

const DEAD_HOLDER_SLACK: usize = 64;

pub trait HeapPermit<T: RootHaver> {
    fn holder(&self) -> &T;
    fn holder_mut(&mut self) -> &mut T;
    fn proof(&self) -> PermitProof<'_>;
}

pub struct ActiveHeapPermit<T: RootHaver> {
    state: InactiveHeapPermit<T>,
    _permit: tokio::sync::OwnedSemaphorePermit,
    _marker: PhantomData<T>,
}
impl<T: RootHaver> ActiveHeapPermit<T> {
    #[inline]
    pub fn release(self) -> InactiveHeapPermit<T> {
        self.state
    }
    #[inline]
    pub async fn renew(self) -> Self {
        self.release().acquire().await
    }
}
impl<T: RootHaver> HeapPermit<T> for ActiveHeapPermit<T> {
    fn holder(&self) -> &T {
        unsafe { self.state.holder() }
    }
    fn holder_mut(&mut self) -> &mut T {
        unsafe { self.state.holder_mut() }
    }
    fn proof(&self) -> PermitProof<'_> {
        #[allow(
            unsafe_code,
            reason = "this is the canonical safe constructor of PermitProof"
        )]
        unsafe {
            PermitProof::new()
        }
    }
}

impl<T: RootHaver> Deref for ActiveHeapPermit<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.holder()
    }
}

impl<T: RootHaver> DerefMut for ActiveHeapPermit<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.holder_mut()
    }
}

pub struct InactiveHeapPermit<T: RootHaver> {
    active: Arc<tokio::sync::Semaphore>,
    holder: Arc<PermitCell<T>>,
    dead_holders: Arc<AtomicIsize>,
}
impl<T: RootHaver> Drop for InactiveHeapPermit<T> {
    fn drop(&mut self) {
        self.dead_holders.fetch_add(1, Ordering::Relaxed);
    }
}
impl<T: RootHaver> InactiveHeapPermit<T> {
    pub async fn acquire(self) -> ActiveHeapPermit<T> {
        let permit = Arc::clone(&self.active)
            .acquire_owned()
            .await
            .unwrap_or_else(|_| unreachable!("Semaphore should never be closed"));
        ActiveHeapPermit {
            state: self,
            _permit: permit,
            _marker: PhantomData,
        }
    }
    pub fn try_acquire(self) -> Result<ActiveHeapPermit<T>, Self> {
        match Arc::clone(&self.active).try_acquire_owned() {
            Ok(permit) => Ok(ActiveHeapPermit {
                state: self,
                _permit: permit,
                _marker: PhantomData,
            }),
            Err(tokio::sync::TryAcquireError::NoPermits) => Err(self),
            Err(tokio::sync::TryAcquireError::Closed) => {
                unreachable!("Semaphore should never be closed")
            }
        }
    }
    pub unsafe fn holder(&self) -> &T {
        let ptr = self.holder.get();
        unsafe { &*ptr }
    }

    pub unsafe fn holder_mut(&mut self) -> &mut T {
        let ptr = self.holder.get();
        unsafe { &mut *ptr }
    }
}

pub struct HeapPermitManager {
    active: Arc<tokio::sync::Semaphore>,
    holders: tokio::sync::Mutex<Vec<Weak<PermitCell<dyn RootHaver>>>>,
    dead_holders: Arc<AtomicIsize>,
    #[cfg(test)]
    scanned: std::sync::atomic::AtomicUsize,
}

impl HeapPermitManager {
    #[expect(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            active: Arc::new(tokio::sync::Semaphore::const_new(MAX_PERMITS as usize)),
            holders: tokio::sync::Mutex::new(Vec::new()),
            dead_holders: Arc::new(AtomicIsize::new(0)),
            #[cfg(test)]
            scanned: std::sync::atomic::AtomicUsize::new(0),
        }
    }
    pub async fn new_permit<T: RootHaver + 'static>(&self, with_roots: T) -> InactiveHeapPermit<T> {
        let mut guard = self.holders.lock().await;
        let permit = self.register(&mut guard, with_roots);
        drop(guard);
        permit
    }
    pub fn try_new_permit<T: RootHaver + 'static>(
        &self,
        with_roots: T,
    ) -> Result<InactiveHeapPermit<T>, T> {
        let Ok(mut guard) = self.holders.try_lock() else {
            return Err(with_roots);
        };
        let permit = self.register(&mut guard, with_roots);
        drop(guard);
        Ok(permit)
    }
    fn register<T: RootHaver + 'static>(
        &self,
        holders: &mut Vec<Weak<PermitCell<dyn RootHaver>>>,
        with_roots: T,
    ) -> InactiveHeapPermit<T> {
        let dead = self.dead_holders(holders);
        if dead > holders.len() - dead + DEAD_HOLDER_SLACK {
            self.prune(holders);
        }
        debug_assert!(holders.len() < MAX_PERMITS as usize);
        let holder = Arc::new(PermitCell::new(with_roots));
        holders.push(Arc::downgrade(&holder) as Weak<PermitCell<dyn RootHaver>>);
        InactiveHeapPermit {
            active: self.active.clone(),
            holder,
            dead_holders: Arc::clone(&self.dead_holders),
        }
    }
    fn dead_holders(&self, holders: &[Weak<PermitCell<dyn RootHaver>>]) -> usize {
        usize::try_from(self.dead_holders.load(Ordering::Relaxed))
            .unwrap_or(0)
            .min(holders.len())
    }
    fn prune(&self, holders: &mut Vec<Weak<PermitCell<dyn RootHaver>>>) {
        #[cfg(test)]
        self.scanned
            .fetch_add(holders.len(), std::sync::atomic::Ordering::Relaxed);
        let before = holders.len();
        holders.retain(|holder| holder.strong_count() > 0);
        let removed = isize::try_from(before - holders.len()).unwrap_or(isize::MAX);
        self.dead_holders.fetch_sub(removed, Ordering::Relaxed);
        if holders.capacity() > 4 * (holders.len() + DEAD_HOLDER_SLACK) {
            holders.shrink_to(2 * (holders.len() + DEAD_HOLDER_SLACK));
        }
    }
    pub async fn request_park(&self) -> HeapGuard<'_> {
        let permits = self
            .active
            .acquire_many(MAX_PERMITS)
            .await
            .unwrap_or_else(|_| unreachable!("We do not close the semaphore"));
        let mut guard = self.holders.lock().await;
        self.prune(&mut guard);
        HeapGuard {
            guard,
            _permits: permits,
        }
    }
}

pub struct HeapGuard<'a> {
    guard: ::tokio::sync::MutexGuard<'a, Vec<Weak<PermitCell<dyn RootHaver>>>>,
    _permits: ::tokio::sync::SemaphorePermit<'a>,
}
impl RootHaver for HeapGuard<'_> {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        for permit_holder in self.guard.iter() {
            if let Some(permit_holder) = permit_holder.upgrade() {
                let ptr = permit_holder.get();
                let root_haver = unsafe { &mut *ptr };
                root_haver.visit_roots(visitor);
            }
        }
    }

    fn relocated(&mut self) {
        for permit_holder in self.guard.iter() {
            if let Some(permit_holder) = permit_holder.upgrade() {
                let ptr = permit_holder.get();
                let root_haver = unsafe { &mut *ptr };
                root_haver.relocated();
            }
        }
    }
}
impl HeapGuard<'_> {
    pub fn for_each_holder(&mut self, mut f: impl FnMut(&mut dyn RootHaver)) {
        for permit_holder in self.guard.iter() {
            if let Some(permit_holder) = permit_holder.upgrade() {
                let ptr = permit_holder.get();
                f(unsafe { &mut *ptr });
            }
        }
    }

    pub fn num_permits(&self) -> usize {
        self.guard.len()
    }
}

#[repr(transparent)]
struct PermitCell<T: ?Sized + RootHaver>(UnsafeCell<T>);

impl<T: RootHaver> PermitCell<T> {
    fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }
}

impl<T: ?Sized + RootHaver> PermitCell<T> {
    fn get(&self) -> *mut T {
        self.0.get()
    }
}

unsafe impl<T: ?Sized + RootHaver> Send for PermitCell<T> {}
unsafe impl<T: ?Sized + RootHaver> Sync for PermitCell<T> {}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    struct Probe(usize);
    impl RootHaver for Probe {
        fn visit_roots(&mut self, _: &mut dyn RootVisitor) {}
        fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
            Some(self)
        }
    }

    fn register(manager: &HeapPermitManager, id: usize) -> InactiveHeapPermit<Probe> {
        manager
            .try_new_permit(Probe(id))
            .unwrap_or_else(|_| panic!("the registry is uncontended in these tests"))
    }

    fn entries(manager: &HeapPermitManager) -> usize {
        manager.holders.try_lock().expect("uncontended").len()
    }

    fn scanned(manager: &HeapPermitManager) -> usize {
        manager.scanned.load(Ordering::Relaxed)
    }

    fn dead_entries(manager: &HeapPermitManager) -> usize {
        let holders = manager.holders.try_lock().expect("uncontended");
        holders.iter().filter(|h| h.strong_count() == 0).count()
    }

    #[test]
    fn finished_holders_do_not_pile_up_between_collections() {
        let manager = HeapPermitManager::new();
        for id in 0..100_000 {
            drop(register(&manager, id));
            assert!(entries(&manager) <= DEAD_HOLDER_SLACK + 2, "{id}");
        }
    }

    #[tokio::test]
    async fn live_holders_survive_every_prune_and_are_walked_by_the_collector() {
        let manager = HeapPermitManager::new();
        let mut live = Vec::new();
        for id in 0..10_000 {
            let permit = register(&manager, id);
            if id % 7 == 0 {
                live.push(permit);
            }
        }
        assert!(scanned(&manager) > 0, "registrations pruned");
        let expected: Vec<usize> = (0..10_000).step_by(7).collect();
        let mut guard = manager.request_park().await;
        let mut seen = Vec::new();
        guard.for_each_holder(|holder| {
            let probe = holder
                .as_any_mut()
                .and_then(|any| any.downcast_mut::<Probe>())
                .expect("every holder is a probe");
            seen.push(probe.0);
        });
        assert_eq!(
            seen, expected,
            "each live holder, once, in registration order"
        );
        assert_eq!(
            guard.num_permits(),
            expected.len(),
            "the collector pruned the rest"
        );
        drop(guard);
        drop(live);
    }

    #[test]
    fn a_burst_then_a_quiet_period_does_not_keep_the_burst_alive() {
        let manager = HeapPermitManager::new();
        let burst: Vec<_> = (0..1_000_000).map(|id| register(&manager, id)).collect();
        assert_eq!(entries(&manager), 1_000_000);
        drop(burst);
        let quiet: Vec<_> = (0..10).map(|id| register(&manager, id)).collect();
        let capacity = manager.holders.try_lock().expect("uncontended").capacity();
        assert!(
            capacity <= 4 * (10 + DEAD_HOLDER_SLACK),
            "the burst's capacity is released ({capacity})"
        );
        for id in 0..1_000_000 {
            drop(register(&manager, id));
            assert!(dead_entries(&manager) <= 10 + DEAD_HOLDER_SLACK + 1, "{id}");
        }
        drop(quiet);
    }

    #[test]
    fn many_live_holders_and_a_churn_of_short_ones_stay_cheap() {
        let manager = HeapPermitManager::new();
        let live: Vec<_> = (0..10_000).map(|id| register(&manager, id)).collect();
        let before = scanned(&manager);
        let spawns = 200_000;
        for id in 0..spawns {
            drop(register(&manager, id));
        }
        let visited = scanned(&manager) - before;
        assert!(
            visited < 3 * spawns,
            "{visited} entries visited for {spawns} registrations"
        );
        assert!(dead_entries(&manager) <= live.len() + DEAD_HOLDER_SLACK + 1);
        drop(live);
    }

    #[test]
    fn the_drop_count_tracks_what_prunes_remove() {
        let manager = HeapPermitManager::new();
        let kept = register(&manager, 0);
        for id in 1..=100 {
            drop(register(&manager, id));
        }
        let dead = manager.dead_holders.load(Ordering::Relaxed);
        assert_eq!(usize::try_from(dead).unwrap(), dead_entries(&manager));
        drop(kept);
    }
}
