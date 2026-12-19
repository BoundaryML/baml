use std::{
    mem::ManuallyDrop,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicUsize, Ordering},
    },
};

use btel_settings::layout::Padded;

#[cfg(any(test, feature = "stats"))]
use crate::arena::Counters;
use crate::{Builder, arena::Meter, graph::Graph, shape::Shape};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_values: Option<usize>,
    pub max_objects: Option<usize>,
    pub max_depth: Option<usize>,
    pub max_leaf_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_values: None,
            max_objects: None,
            max_depth: None,
            max_leaf_bytes: btel_settings::snapshot::MAX_LEAF_BYTES,
        }
    }
}
impl Limits {
    pub(crate) fn holds_leaf(&self, bytes: usize) -> bool {
        bytes <= self.max_leaf_bytes
    }
}
#[derive(Clone, Copy, Debug)]
pub struct PoolConfig {
    pub initial_values: usize,
    pub initial_objects: usize,
    pub initial_entries: usize,
    pub initial_bytes: usize,
    pub retention_budget_bytes: usize,
    pub max_retained_allocation_bytes: usize,
}
impl Default for PoolConfig {
    fn default() -> Self {
        use btel_settings::snapshot as settings;
        Self {
            initial_values: settings::INITIAL_VALUES,
            initial_objects: settings::INITIAL_OBJECTS,
            initial_entries: settings::INITIAL_ENTRIES,
            initial_bytes: settings::INITIAL_BYTES,
            retention_budget_bytes: settings::RETENTION_BUDGET_BYTES,
            max_retained_allocation_bytes: settings::MAX_RETAINED_ALLOCATION_BYTES,
        }
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct PoolStats {
    pub allocated: usize,
    pub in_use: usize,
    pub allocation_misses: usize,
    pub idle_bytes: usize,
    pub held_bytes: usize,
    pub budget_bytes: usize,
    #[cfg(any(test, feature = "stats"))]
    pub peak_held_bytes: usize,
    #[cfg(any(test, feature = "stats"))]
    pub overage_acquisitions: usize,
    #[cfg(any(test, feature = "stats"))]
    pub allocated_bytes: usize,
    #[cfg(any(test, feature = "stats"))]
    pub peak_accounted_bytes: usize,
    #[cfg(any(test, feature = "stats"))]
    pub growths: usize,
}

struct Idle {
    storage: Box<Storage>,
    bytes: usize,
}
struct State {
    free: Vec<Idle>,
    allocated: usize,
    in_use: usize,
    misses: usize,
    idle_bytes: usize,
}
pub(crate) struct Pool {
    state: Mutex<State>,
    budget: usize,
    held: Padded<AtomicUsize>,
    #[cfg(any(test, feature = "stats"))]
    peak_held: AtomicUsize,
    #[cfg(any(test, feature = "stats"))]
    overage_acquisitions: AtomicUsize,
    limits: Limits,
    config: PoolConfig,
    #[cfg(any(test, feature = "stats"))]
    counters: Arc<Counters>,
}
#[derive(Clone)]
pub struct SnapshotPool(Arc<Pool>);

pub(crate) struct Storage {
    home: Weak<Pool>,
    charged: AtomicUsize,
    pub(crate) limits: Limits,
    pub(crate) meter: Meter,
    pub(crate) graph: Graph,
    pub(crate) shape: Shape,
}
impl Storage {
    pub(crate) fn capacity_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            .saturating_add(self.graph.capacity_bytes())
            .saturating_add(self.shape.capacity_bytes())
    }
    pub(crate) fn recharge(&self) {
        let now = self.capacity_bytes();
        let before = self.charged.swap(now, Ordering::Relaxed);
        if let Some(pool) = self.home.upgrade() {
            if now >= before {
                let added = now - before;
                #[cfg_attr(not(any(test, feature = "stats")), expect(unused_variables))]
                let held = pool.held.0.fetch_add(added, Ordering::Relaxed);
                #[cfg(any(test, feature = "stats"))]
                pool.peak_held.fetch_max(held + added, Ordering::Relaxed);
            } else {
                pool.held.0.fetch_sub(before - now, Ordering::Relaxed);
            }
        }
    }
    pub(crate) fn uncharge(&self) {
        if let Some(pool) = self.home.upgrade() {
            self.uncharge_from(&pool);
        }
    }
    fn uncharge_from(&self, pool: &Pool) {
        let charged = self.charged.swap(0, Ordering::Relaxed);
        if charged != 0 {
            pool.held.0.fetch_sub(charged, Ordering::Relaxed);
        }
    }
}

pub(crate) struct Lease(ManuallyDrop<Box<Storage>>);
impl std::ops::Deref for Lease {
    type Target = Storage;
    fn deref(&self) -> &Storage {
        &self.0
    }
}
impl std::ops::DerefMut for Lease {
    fn deref_mut(&mut self) -> &mut Storage {
        &mut self.0
    }
}
impl Drop for Lease {
    #[expect(unsafe_code, reason = "the one move out of a `ManuallyDrop` field")]
    fn drop(&mut self) {
        recycle(unsafe { ManuallyDrop::take(&mut self.0) });
    }
}

impl SnapshotPool {
    pub fn new(budget_bytes: usize, limits: Limits) -> Self {
        Self::with_config(budget_bytes, limits, PoolConfig::default())
    }
    pub fn unbounded(limits: Limits) -> Self {
        Self::new(usize::MAX, limits)
    }
    pub fn with_config(budget_bytes: usize, limits: Limits, config: PoolConfig) -> Self {
        assert!(budget_bytes > 0);
        assert!(
            [limits.max_values, limits.max_objects]
                .into_iter()
                .flatten()
                .chain([limits.max_leaf_bytes])
                .all(|n| n < u32::MAX as usize)
        );
        Self(Arc::new(Pool {
            state: Mutex::new(State {
                free: Vec::new(),
                allocated: 0,
                in_use: 0,
                misses: 0,
                idle_bytes: 0,
            }),
            budget: budget_bytes,
            held: Padded(AtomicUsize::new(0)),
            #[cfg(any(test, feature = "stats"))]
            peak_held: AtomicUsize::new(0),
            #[cfg(any(test, feature = "stats"))]
            overage_acquisitions: AtomicUsize::new(0),
            limits,
            config,
            #[cfg(any(test, feature = "stats"))]
            counters: Arc::default(),
        }))
    }
    pub fn try_acquire(&self) -> Option<Builder> {
        let pool = &self.0;
        if pool.held.0.load(Ordering::Relaxed) >= pool.budget {
            return None;
        }
        let state = pool
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Some(self.take(state))
    }
    pub fn acquire_beyond_budget(&self) -> Builder {
        #[cfg(any(test, feature = "stats"))]
        self.0.overage_acquisitions.fetch_add(1, Ordering::Relaxed);
        let state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.take(state)
    }
    pub fn overage_bytes(&self) -> usize {
        self.0
            .held
            .0
            .load(Ordering::Relaxed)
            .saturating_sub(self.0.budget)
    }
    fn take(&self, mut state: std::sync::MutexGuard<'_, State>) -> Builder {
        let pool = &self.0;
        let storage = if let Some(idle) = state.free.pop() {
            state.idle_bytes -= idle.bytes;
            idle.storage
        } else {
            state.allocated += 1;
            state.misses += 1;
            #[cfg(any(test, feature = "stats"))]
            pool.counters.add(std::mem::size_of::<Storage>());
            Box::new(Storage {
                home: Arc::downgrade(pool),
                charged: AtomicUsize::new(0),
                limits: pool.limits,
                meter: Meter {
                    #[cfg(any(test, feature = "stats"))]
                    counters: Arc::clone(&pool.counters),
                },
                graph: Graph::default(),
                shape: Shape::default(),
            })
        };
        state.in_use += 1;
        drop(state);
        let mut lease = Lease(ManuallyDrop::new(storage));
        let Storage { graph, meter, .. } = &mut *lease;
        graph.values.reserve(pool.config.initial_values, meter);
        graph.objects.reserve(pool.config.initial_objects, meter);
        graph.entries.reserve(pool.config.initial_entries, meter);
        graph.bytes.reserve(pool.config.initial_bytes, meter);
        lease.recharge();
        Builder::new(lease)
    }
    pub fn stats(&self) -> PoolStats {
        let s = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        PoolStats {
            allocated: s.allocated,
            in_use: s.in_use,
            allocation_misses: s.misses,
            idle_bytes: s.idle_bytes,
            held_bytes: self.0.held.0.load(Ordering::Relaxed),
            budget_bytes: self.0.budget,
            #[cfg(any(test, feature = "stats"))]
            peak_held_bytes: self.0.peak_held.load(Ordering::Relaxed),
            #[cfg(any(test, feature = "stats"))]
            overage_acquisitions: self.0.overage_acquisitions.load(Ordering::Relaxed),
            #[cfg(any(test, feature = "stats"))]
            allocated_bytes: self.0.counters.bytes.load(Ordering::Relaxed),
            #[cfg(any(test, feature = "stats"))]
            peak_accounted_bytes: self.0.counters.peak.load(Ordering::Relaxed),
            #[cfg(any(test, feature = "stats"))]
            growths: self.0.counters.growths.load(Ordering::Relaxed),
        }
    }
}

fn recycle(mut storage: Box<Storage>) {
    storage.graph.clear();
    storage.shape.clear();
    let bytes = storage.capacity_bytes();
    if let Some(pool) = storage.home.upgrade() {
        let mut state = pool
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.in_use -= 1;
        storage.uncharge_from(&pool);
        if bytes <= pool.config.max_retained_allocation_bytes
            && bytes
                <= pool
                    .config
                    .retention_budget_bytes
                    .saturating_sub(state.idle_bytes)
        {
            state.idle_bytes += bytes;
            state.free.push(Idle { storage, bytes });
            return;
        }
        state.allocated -= 1;
    }
    #[cfg(any(test, feature = "stats"))]
    storage.meter.counters.remove(bytes);
}
