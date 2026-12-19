use std::{
    collections::{HashMap, HashSet, VecDeque, hash_map::Entry},
    hash::{BuildHasher, BuildHasherDefault},
    num::NonZeroU64,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU8, Ordering},
    },
};

use rustc_hash::FxHasher;
use tokio::sync::Notify;

use crate::{HeapPtr, RootVisitor};

type FxHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
type Keys = FxHashMap<HeapPtr, Monitor>;

const SHARDS: usize = 16;

const WAITING: u8 = 0;
const GRANTED: u8 = 1;
const CANCELLED: u8 = 2;

pub struct MonitorTable {
    shards: [Shard; SHARDS],
}

#[repr(align(128))]
struct Shard(Mutex<Keys>);

struct Monitor {
    owner: Option<NonZeroU64>,
    depth: u32,
    waiters: VecDeque<Arc<Waiter>>,
}

pub struct Waiter {
    task: NonZeroU64,
    state: AtomicU8,
    notify: Notify,
    keys: Mutex<Vec<HeapPtr>>,
}

impl std::fmt::Debug for MonitorTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MonitorTable").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Waiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waiter")
            .field("task", &self.task)
            .finish_non_exhaustive()
    }
}

impl Default for MonitorTable {
    fn default() -> Self {
        Self::new()
    }
}

impl MonitorTable {
    pub fn new() -> Self {
        Self {
            shards: std::array::from_fn(|_| Shard(Mutex::new(FxHashMap::default()))),
        }
    }

    fn one(&self, key: HeapPtr) -> OneShard<'_> {
        let index = shard_index(key);
        OneShard {
            index,
            keys: lock(&self.shards[index].0),
        }
    }

    fn all(&self) -> AllShards<'_> {
        AllShards(self.shards.iter().map(|shard| lock(&shard.0)).collect())
    }

    pub fn enter(&self, key: HeapPtr, task: NonZeroU64) -> Option<Arc<Waiter>> {
        let mut shard = self.one(key);
        let waiter = match shard.keys.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(Monitor::held(task));
                return None;
            }
            Entry::Occupied(mut slot) => {
                let monitor = slot.get_mut();
                if monitor.owner == Some(task) {
                    monitor.depth += 1;
                    return None;
                }
                let waiter = Waiter::new(task, vec![key]);
                monitor.waiters.push_back(Arc::clone(&waiter));
                if monitor.owner.is_some() {
                    return Some(waiter);
                }
                waiter
            }
        };
        if !promote(&mut shard, key) {
            drop(shard);
            promote(&mut self.all(), key);
        }
        waiter.pending()
    }

    pub fn enter_all(&self, keys: &[HeapPtr], task: NonZeroU64) -> Option<Arc<Waiter>> {
        let mut all = self.all();
        let mut needed = Vec::new();
        for &key in keys {
            match all.keys(key).get_mut(&key) {
                Some(monitor) if monitor.owner == Some(task) => monitor.depth += 1,
                _ => needed.push(key),
            }
        }
        if needed.iter().all(|key| !all.keys(*key).contains_key(key)) {
            for &key in &needed {
                all.keys(key).insert(key, Monitor::held(task));
            }
            return None;
        }
        let waiter = Waiter::new(task, needed.clone());
        for &key in &needed {
            all.keys(key)
                .entry(key)
                .or_insert_with(Monitor::free)
                .waiters
                .push_back(Arc::clone(&waiter));
        }
        for &key in &needed {
            promote(&mut all, key);
        }
        waiter.pending()
    }

    pub fn exit(&self, key: HeapPtr, task: NonZeroU64) {
        let mut shard = self.one(key);
        if release(&mut shard.keys, key, task) && !promote(&mut shard, key) {
            drop(shard);
            promote(&mut self.all(), key);
        }
    }

    pub fn exit_all(&self, keys: &[HeapPtr], task: NonZeroU64) {
        let mut all = self.all();
        let freed: Vec<_> = keys
            .iter()
            .copied()
            .filter(|&key| release(all.keys(key), key, task))
            .collect();
        for key in freed {
            promote(&mut all, key);
        }
    }

    pub fn release_all(&self, task: NonZeroU64) {
        let mut all = self.all();
        let mut freed = Vec::new();
        for shard in &mut all.0 {
            shard.retain(|&key, monitor| {
                withdraw(monitor, task);
                if monitor.owner == Some(task) {
                    monitor.owner = None;
                    monitor.depth = 0;
                    freed.push(key);
                }
                monitor.owner.is_some() || !monitor.waiters.is_empty()
            });
        }
        for key in freed {
            promote(&mut all, key);
        }
    }

    pub fn visit_keys(&self, visitor: &mut dyn RootVisitor) {
        let mut all = self.all();
        let mut seen = HashSet::new();
        for shard in &all.0 {
            for waiter in shard.values().flat_map(|monitor| &monitor.waiters) {
                if seen.insert(Arc::as_ptr(waiter)) {
                    for key in lock(&waiter.keys).iter_mut() {
                        let live = visitor.visit_weak(key);
                        debug_assert!(live, "a waited-for key outlived by its waiter");
                    }
                }
            }
        }
        let mut live = Vec::new();
        for shard in &mut all.0 {
            live.extend(shard.drain().filter_map(|(mut key, monitor)| {
                visitor.visit_weak(&mut key).then_some((key, monitor))
            }));
        }
        for (key, monitor) in live {
            let previous = all.keys(key).insert(key, monitor);
            debug_assert!(previous.is_none(), "two locks forwarded to one object");
        }
    }

    pub fn blocked_by(&self) -> Vec<(NonZeroU64, NonZeroU64)> {
        let mut pairs = Vec::new();
        for shard in &self.shards {
            for monitor in lock(&shard.0).values() {
                let Some(owner) = monitor.owner else {
                    continue;
                };
                for waiter in &monitor.waiters {
                    if waiter.state.load(Ordering::Acquire) == WAITING {
                        pairs.push((waiter.task, owner));
                    }
                }
            }
        }
        pairs.sort_unstable();
        pairs.dedup();
        pairs
    }
}

impl Monitor {
    fn held(task: NonZeroU64) -> Self {
        Self {
            owner: Some(task),
            depth: 1,
            waiters: VecDeque::new(),
        }
    }

    fn free() -> Self {
        Self {
            owner: None,
            depth: 0,
            waiters: VecDeque::new(),
        }
    }
}

trait Locked {
    fn get(&mut self, key: HeapPtr) -> Option<&mut Keys>;
}

struct OneShard<'a> {
    index: usize,
    keys: MutexGuard<'a, Keys>,
}

impl Locked for OneShard<'_> {
    fn get(&mut self, key: HeapPtr) -> Option<&mut Keys> {
        (shard_index(key) == self.index).then_some(&mut *self.keys)
    }
}

struct AllShards<'a>(Vec<MutexGuard<'a, Keys>>);

impl AllShards<'_> {
    fn keys(&mut self, key: HeapPtr) -> &mut Keys {
        &mut self.0[shard_index(key)]
    }
}

impl Locked for AllShards<'_> {
    fn get(&mut self, key: HeapPtr) -> Option<&mut Keys> {
        Some(self.keys(key))
    }
}

fn shard_index(key: HeapPtr) -> usize {
    let hash = BuildHasherDefault::<FxHasher>::default().hash_one(key);
    #[allow(clippy::cast_possible_truncation, reason = "reduced modulo SHARDS")]
    let index = (hash >> 32) as usize % SHARDS;
    index
}

fn release(keys: &mut Keys, key: HeapPtr, task: NonZeroU64) -> bool {
    let Some(monitor) = keys.get_mut(&key) else {
        return false;
    };
    if monitor.owner != Some(task) {
        withdraw(monitor, task);
        if monitor.owner.is_none() && monitor.waiters.is_empty() {
            keys.remove(&key);
        }
        return false;
    }
    monitor.depth -= 1;
    if monitor.depth > 0 {
        return false;
    }
    monitor.owner = None;
    true
}

fn withdraw(monitor: &mut Monitor, task: NonZeroU64) {
    monitor.waiters.retain(|waiter| {
        if waiter.task == task {
            waiter.cancel();
            false
        } else {
            true
        }
    });
}

fn promote(locked: &mut impl Locked, key: HeapPtr) -> bool {
    let mut next = 0;
    loop {
        let keys = locked.get(key).expect("the promoted key's shard is locked");
        let Some(monitor) = keys.get_mut(&key) else {
            return true;
        };
        if monitor.owner.is_some() {
            return true;
        }
        let Some(waiter) = monitor.waiters.get(next).map(Arc::clone) else {
            if monitor.waiters.is_empty() {
                keys.remove(&key);
            }
            return true;
        };
        if waiter.state.load(Ordering::Acquire) == CANCELLED {
            monitor.waiters.remove(next);
            continue;
        }
        let needs = lock(&waiter.keys);
        let mut takeable = true;
        for &need in needs.iter() {
            let Some(keys) = locked.get(need) else {
                return false;
            };
            takeable &= keys
                .get(&need)
                .is_some_and(|monitor| monitor.owner.is_none());
        }
        if !takeable {
            next += 1;
            continue;
        }
        let granted = waiter
            .state
            .compare_exchange(WAITING, GRANTED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        for &need in needs.iter() {
            let keys = locked.get(need).expect("checked above");
            let monitor = keys.get_mut(&need).expect("checked above");
            monitor
                .waiters
                .retain(|queued| !Arc::ptr_eq(queued, &waiter));
            if granted {
                monitor.owner = Some(waiter.task);
                monitor.depth = 1;
            }
        }
        if granted {
            waiter.notify.notify_one();
            return true;
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Waiter {
    fn new(task: NonZeroU64, keys: Vec<HeapPtr>) -> Arc<Self> {
        Arc::new(Self {
            task,
            state: AtomicU8::new(WAITING),
            notify: Notify::new(),
            keys: Mutex::new(keys),
        })
    }

    fn pending(self: Arc<Self>) -> Option<Arc<Self>> {
        (self.state.load(Ordering::Acquire) != GRANTED).then_some(self)
    }

    pub async fn granted(self: Arc<Self>) {
        struct Withdraw<'a>(&'a Waiter);
        impl Drop for Withdraw<'_> {
            fn drop(&mut self) {
                self.0.cancel();
            }
        }
        let withdraw = Withdraw(&self);
        while self.state.load(Ordering::Acquire) != GRANTED {
            self.notify.notified().await;
        }
        std::mem::forget(withdraw);
    }

    fn cancel(&self) {
        let _ =
            self.state
                .compare_exchange(WAITING, CANCELLED, Ordering::AcqRel, Ordering::Acquire);
    }
}

impl crate::BexRustData for Waiter {
    fn measure(&self, meter: &mut crate::Meter) {
        meter.bytes(size_of::<Self>());
    }
}
