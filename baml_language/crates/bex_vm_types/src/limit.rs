use std::{
    collections::{BTreeMap, HashMap},
    hash::{Hash, Hasher},
    num::NonZeroUsize,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    task::Poll,
};

use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub struct LimitInner {
    capacity: NonZeroUsize,
    state: crate::MeteredMutex<LimitState>,
}

impl std::fmt::Debug for LimitInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LimitInner")
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}

struct LimitState {
    active: usize,
    queues: HashMap<LimitSet, BTreeMap<u64, Arc<Waiter>>>,
}

impl crate::RetainedFootprint for LimitState {
    fn retained_bytes(&self) -> usize {
        self.queued() * size_of::<(u64, Arc<Waiter>)>()
            + self.queues.len() * size_of::<(LimitSet, BTreeMap<u64, Arc<Waiter>>)>()
    }
}

impl LimitState {
    fn queued(&self) -> usize {
        self.queues.values().map(BTreeMap::len).sum()
    }

    fn enqueue(&mut self, waiter: &Arc<Waiter>) {
        self.queues
            .entry(waiter.limits.clone())
            .or_default()
            .insert(waiter.id, Arc::clone(waiter));
    }

    fn dequeue(&mut self, waiter: &Waiter) -> bool {
        let Some(queue) = self.queues.get_mut(&waiter.limits) else {
            return false;
        };
        let dequeued = queue.remove(&waiter.id).is_some();
        if queue.is_empty() {
            self.queues.remove(&waiter.limits);
        }
        dequeued
    }

    fn oldest_of(&self, limits: &LimitSet) -> Option<&Arc<Waiter>> {
        self.queues
            .get(limits)?
            .first_key_value()
            .map(|(_, waiter)| waiter)
    }
}

static NEXT_WAITER_ID: AtomicU64 = AtomicU64::new(0);

struct Waiter {
    id: u64,
    limits: LimitSet,
    grant: Mutex<Option<oneshot::Sender<Admission>>>,
}

enum TryAdmit {
    Admitted,
    Blocked,
    Gone,
}

#[derive(Clone, Debug, Default)]
pub struct LimitSet(Box<[Arc<LimitInner>]>);

impl PartialEq for LimitSet {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .zip(other.iter())
                .all(|(ours, theirs)| Arc::ptr_eq(ours, theirs))
    }
}

impl Eq for LimitSet {}

impl Hash for LimitSet {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for limit in self.iter() {
            address(limit).hash(state);
        }
    }
}

#[must_use = "dropping an admission releases its slots"]
pub struct Admission {
    limits: LimitSet,
}

pub struct AdmissionTicket {
    state: TicketState,
}

enum TicketState {
    Admitted(Admission),
    Parked(ParkedWaiter),
}

struct ParkedWaiter {
    waiter: Arc<Waiter>,
    granted: oneshot::Receiver<Admission>,
}

impl Drop for ParkedWaiter {
    fn drop(&mut self) {
        self.waiter.withdraw(&mut self.granted);
    }
}

fn address(limit: &Arc<LimitInner>) -> usize {
    Arc::as_ptr(limit).addr()
}

fn lock_all(limits: &[Arc<LimitInner>]) -> Vec<crate::MeteredGuard<'_, LimitState>> {
    debug_assert!(
        limits
            .windows(2)
            .all(|pair| address(&pair[0]) < address(&pair[1])),
        "a limit set is address-ordered"
    );
    limits.iter().map(|limit| limit.lock()).collect()
}

impl LimitInner {
    pub fn new(capacity: NonZeroUsize) -> Arc<Self> {
        Arc::new(Self {
            capacity,
            state: crate::MeteredMutex::new(LimitState {
                active: 0,
                queues: HashMap::new(),
            }),
        })
    }

    fn lock(&self) -> crate::MeteredGuard<'_, LimitState> {
        self.state.lock_uncharged()
    }

    pub fn capacity(&self) -> NonZeroUsize {
        self.capacity
    }

    pub fn active_count(&self) -> usize {
        self.lock().active
    }

    pub fn queued_count(&self) -> usize {
        self.lock().queued()
    }

    fn promote(&self) {
        let mut candidates: BTreeMap<u64, Arc<Waiter>> = {
            let state = self.lock();
            if state.active >= self.capacity.get() {
                return;
            }
            state
                .queues
                .values()
                .filter_map(BTreeMap::first_key_value)
                .map(|(&id, waiter)| (id, Arc::clone(waiter)))
                .collect()
        };
        while let Some((_, waiter)) = candidates.pop_first() {
            let outcome = waiter.try_admit();
            let state = self.lock();
            if state.active >= self.capacity.get() {
                return;
            }
            match outcome {
                TryAdmit::Blocked => {}
                TryAdmit::Admitted | TryAdmit::Gone => {
                    if let Some(next) = state.oldest_of(&waiter.limits) {
                        candidates.insert(next.id, Arc::clone(next));
                    }
                }
            }
        }
    }
}

impl LimitSet {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with(&self, limit: &Arc<LimitInner>) -> Self {
        if self.contains(limit) {
            return self.clone();
        }
        let mut limits = self.0.to_vec();
        let at = limits.partition_point(|present| address(present) < address(limit));
        limits.insert(at, Arc::clone(limit));
        Self(limits.into_boxed_slice())
    }

    pub fn contains(&self, limit: &Arc<LimitInner>) -> bool {
        self.0.iter().any(|present| Arc::ptr_eq(present, limit))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Arc<LimitInner>> {
        self.0.iter()
    }

    pub fn admit(&self) -> AdmissionTicket {
        let admitted = || AdmissionTicket {
            state: TicketState::Admitted(Admission {
                limits: self.clone(),
            }),
        };
        if self.is_empty() {
            return admitted();
        }
        let mut guards = lock_all(&self.0);
        let free: Vec<bool> = guards
            .iter()
            .zip(self.iter())
            .map(|(state, limit)| state.active < limit.capacity.get())
            .collect();
        if free.iter().all(|&free| free) && guards.iter().all(|state| state.queues.is_empty()) {
            for state in &mut guards {
                state.active += 1;
            }
            return admitted();
        }
        let (grant, granted) = oneshot::channel();
        let waiter = Arc::new(Waiter {
            id: NEXT_WAITER_ID.fetch_add(1, Ordering::Relaxed),
            limits: self.clone(),
            grant: Mutex::new(Some(grant)),
        });
        for state in &mut guards {
            state.enqueue(&waiter);
        }
        drop(guards);
        for (limit, free) in self.iter().zip(free) {
            if free {
                limit.promote();
            }
        }
        AdmissionTicket {
            state: TicketState::Parked(ParkedWaiter { waiter, granted }),
        }
    }
}

impl Waiter {
    fn try_admit(&self) -> TryAdmit {
        #[cfg(test)]
        tests::note_examined();
        let mut guards = lock_all(&self.limits.0);
        let mut grant = self
            .grant
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if grant.is_none() {
            return TryAdmit::Gone;
        }
        let free = guards
            .iter()
            .zip(self.limits.iter())
            .all(|(state, limit)| state.active < limit.capacity.get());
        if !free {
            return TryAdmit::Blocked;
        }
        for state in &mut guards {
            let dequeued = state.dequeue(self);
            debug_assert!(
                dequeued,
                "a queued waiter is queued in every limit of its set"
            );
            state.active += 1;
        }
        let sent = grant
            .take()
            .unwrap_or_else(|| unreachable!("checked under the same lock"))
            .send(Admission {
                limits: self.limits.clone(),
            });
        drop((grant, guards));
        match sent {
            Ok(()) => TryAdmit::Admitted,
            Err(_admission) => unreachable!(
                "a parked waiter withdraws, taking its grant, before its receiver goes"
            ),
        }
    }

    fn withdraw(&self, granted: &mut oneshot::Receiver<Admission>) {
        let queued = self
            .grant
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some();
        if queued {
            let mut guards = lock_all(&self.limits.0);
            let still_queued = self
                .grant
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .is_some();
            if still_queued {
                for state in &mut guards {
                    let dequeued = state.dequeue(self);
                    debug_assert!(
                        dequeued,
                        "a queued waiter is queued in every limit of its set"
                    );
                }
            }
        }
        if let Ok(admission) = granted.try_recv() {
            drop(admission);
        }
    }
}

impl AdmissionTicket {
    pub fn into_admitted(self) -> Result<Admission, Self> {
        match self.state {
            TicketState::Admitted(admission) => Ok(admission),
            TicketState::Parked(_) => Err(self),
        }
    }

    pub async fn acquire(self, cancelled_by: &[CancellationToken]) -> Option<Admission> {
        match self.state {
            TicketState::Admitted(admission) => Some(admission),
            TicketState::Parked(mut parked) => {
                let mut waits: Vec<_> = cancelled_by
                    .iter()
                    .map(|token| Box::pin(token.cancelled()))
                    .collect();
                let any_cancelled = std::future::poll_fn(|cx| {
                    if waits
                        .iter_mut()
                        .any(|wait| wait.as_mut().poll(cx).is_ready())
                    {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                });
                tokio::select! {
                    biased;
                    () = any_cancelled => None,
                    granted = &mut parked.granted => Some(granted.unwrap_or_else(|_| {
                        unreachable!("a queued waiter's grant is sent, never dropped")
                    })),
                }
            }
        }
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        for limit in self.limits.iter() {
            limit.lock().active -= 1;
        }
        for limit in self.limits.iter() {
            limit.promote();
        }
    }
}

pub struct PermitState {
    ticket: Mutex<Option<AdmissionTicket>>,
    admission: Mutex<Option<Admission>>,
}

impl PermitState {
    pub fn admit(limit: &Arc<LimitInner>) -> Self {
        match LimitSet::new().with(limit).admit().into_admitted() {
            Ok(admission) => Self {
                ticket: Mutex::new(None),
                admission: Mutex::new(Some(admission)),
            },
            Err(ticket) => Self {
                ticket: Mutex::new(Some(ticket)),
                admission: Mutex::new(None),
            },
        }
    }

    pub fn is_admitted(&self) -> bool {
        lock_poisoned(&self.admission).is_some()
    }

    pub async fn wait(self: Arc<Self>) {
        let ticket = lock_poisoned(&self.ticket).take();
        if let Some(ticket) = ticket
            && let Some(admission) = ticket.acquire(&[]).await
        {
            *lock_poisoned(&self.admission) = Some(admission);
        }
    }

    pub fn release(&self) {
        let ticket = lock_poisoned(&self.ticket).take();
        let admission = lock_poisoned(&self.admission).take();
        drop((ticket, admission));
    }
}

fn lock_poisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl crate::BexRustData for PermitState {
    fn measure(&self, meter: &mut crate::Meter) {
        meter.bytes(size_of::<Self>());
    }
}

impl crate::BexRustData for LimitInner {
    fn measure(&self, meter: &mut crate::Meter) {
        meter.bytes(self.state.retained_bytes());
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    use super::*;

    thread_local! {
        static EXAMINED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn note_examined() {
        EXAMINED.with(|examined| examined.set(examined.get() + 1));
    }

    fn examined() -> usize {
        EXAMINED.with(std::cell::Cell::get)
    }

    fn limit(capacity: usize) -> Arc<LimitInner> {
        LimitInner::new(NonZeroUsize::new(capacity).unwrap())
    }

    fn set(limits: &[&Arc<LimitInner>]) -> LimitSet {
        limits
            .iter()
            .fold(LimitSet::new(), |set, limit| set.with(limit))
    }

    fn poll_once<F: Future>(future: &mut std::pin::Pin<&mut F>) -> Poll<F::Output> {
        future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    }

    fn admitted(ticket: AdmissionTicket) -> Admission {
        let token = CancellationToken::new();
        let mut future = pin!(ticket.acquire(std::slice::from_ref(&token)));
        match poll_once(&mut future) {
            Poll::Ready(Some(admission)) => admission,
            Poll::Ready(None) => panic!("cancelled"),
            Poll::Pending => panic!("parked"),
        }
    }

    #[test]
    fn a_lone_limit_admits_to_capacity_then_parks_in_order() {
        let a = limit(2);
        let first = admitted(set(&[&a]).admit());
        let second = admitted(set(&[&a]).admit());
        let third = set(&[&a]).admit();
        let fourth = set(&[&a]).admit();
        assert_eq!((a.active_count(), a.queued_count()), (2, 2));

        let token = CancellationToken::new();
        let mut third = pin!(third.acquire(std::slice::from_ref(&token)));
        let mut fourth = pin!(fourth.acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut third).is_pending());
        assert!(poll_once(&mut fourth).is_pending());

        drop(first);
        let Poll::Ready(Some(third_admission)) = poll_once(&mut third) else {
            panic!("the freed slot goes to the oldest waiter")
        };
        assert!(poll_once(&mut fourth).is_pending(), "oldest first");
        assert_eq!((a.active_count(), a.queued_count()), (2, 1));

        drop(second);
        let Poll::Ready(Some(fourth_admission)) = poll_once(&mut fourth) else {
            panic!("the next freed slot goes to the next waiter")
        };
        assert_eq!((a.active_count(), a.queued_count()), (2, 0));
        drop((third_admission, fourth_admission));
        assert_eq!(a.active_count(), 0);
    }

    #[test]
    fn an_arrival_never_takes_a_slot_a_queued_waiter_can_take() {
        let a = limit(1);
        let hold = admitted(set(&[&a]).admit());
        let token = CancellationToken::new();
        let mut older = pin!(set(&[&a]).admit().acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut older).is_pending());

        std::mem::forget(hold);
        a.lock().active -= 1;

        let newer = set(&[&a]).admit();
        let Poll::Ready(Some(older_admission)) = poll_once(&mut older) else {
            panic!("the freed slot goes to the waiter queued for it, not the arrival")
        };
        let mut newer = pin!(newer.acquire(std::slice::from_ref(&token)));
        assert!(
            poll_once(&mut newer).is_pending(),
            "the arrival queues behind it"
        );
        assert_eq!((a.active_count(), a.queued_count()), (1, 1));

        drop(older_admission);
        let Poll::Ready(Some(newer_admission)) = poll_once(&mut newer) else {
            panic!("and is admitted next")
        };
        drop(newer_admission);
        assert_eq!((a.active_count(), a.queued_count()), (0, 0));
    }

    #[test]
    fn an_arrival_still_bypasses_a_waiter_blocked_on_another_limit() {
        let a = limit(1);
        let b = limit(1);
        let hold_b = admitted(set(&[&b]).admit());
        let token = CancellationToken::new();
        let mut both = pin!(set(&[&a, &b]).admit().acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut both).is_pending());

        let only_a = admitted(set(&[&a]).admit());
        assert_eq!((a.active_count(), a.queued_count()), (1, 1));

        drop(only_a);
        drop(hold_b);
        assert!(matches!(poll_once(&mut both), Poll::Ready(Some(_))));
    }

    #[test]
    fn several_limits_are_taken_together_or_not_at_all() {
        let a = limit(1);
        let b = limit(1);
        let hold_a = admitted(set(&[&a]).admit());

        let both = set(&[&a, &b]).admit();
        let token = CancellationToken::new();
        let mut both = pin!(both.acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut both).is_pending());
        assert_eq!((a.active_count(), a.queued_count()), (1, 1));
        assert_eq!((b.active_count(), b.queued_count()), (0, 1));
        let hold_b = admitted(set(&[&b]).admit());

        drop(hold_a);
        assert!(poll_once(&mut both).is_pending(), "B is still taken");
        assert_eq!(a.active_count(), 0, "A is not held while waiting for B");

        drop(hold_b);
        let Poll::Ready(Some(admission)) = poll_once(&mut both) else {
            panic!("admitted once both slots are free")
        };
        assert_eq!((a.active_count(), b.active_count()), (1, 1));
        assert_eq!((a.queued_count(), b.queued_count()), (0, 0));
        drop(admission);
        assert_eq!((a.active_count(), b.active_count()), (0, 0));
    }

    #[test]
    fn opposite_orders_cannot_deadlock() {
        let a = limit(1);
        let b = limit(1);
        let hold_a = admitted(set(&[&a]).admit());
        let hold_b = admitted(set(&[&b]).admit());

        let ab = set(&[&a, &b]);
        let ba = set(&[&b, &a]);
        assert!(
            ab.iter().zip(ba.iter()).all(|(x, y)| Arc::ptr_eq(x, y)),
            "one canonical order, whichever the user wrote"
        );
        let token = CancellationToken::new();
        let mut first = pin!(ab.admit().acquire(std::slice::from_ref(&token)));
        let mut second = pin!(ba.admit().acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut first).is_pending());
        assert!(poll_once(&mut second).is_pending());

        drop(hold_a);
        assert!(poll_once(&mut first).is_pending());
        assert!(poll_once(&mut second).is_pending());
        drop(hold_b);
        let Poll::Ready(Some(first_admission)) = poll_once(&mut first) else {
            panic!("the older waiter is admitted first")
        };
        assert!(poll_once(&mut second).is_pending());
        drop(first_admission);
        assert!(matches!(poll_once(&mut second), Poll::Ready(Some(_))));
    }

    #[test]
    fn the_same_limit_twice_is_one_slot() {
        let a = limit(1);
        let twice = set(&[&a, &a]);
        assert_eq!(twice.len(), 1);
        let admission = admitted(twice.admit());
        assert_eq!(a.active_count(), 1);
        drop(admission);
        assert_eq!(a.active_count(), 0);
    }

    #[test]
    fn a_cancelled_waiter_leaves_holding_nothing() {
        let a = limit(1);
        let hold = admitted(set(&[&a]).admit());
        let token = CancellationToken::new();
        let mut parked = pin!(set(&[&a]).admit().acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut parked).is_pending());
        assert_eq!(a.queued_count(), 1);

        token.cancel();
        assert!(matches!(poll_once(&mut parked), Poll::Ready(None)));
        assert_eq!((a.active_count(), a.queued_count()), (1, 0));
        drop(hold);
        assert_eq!(a.active_count(), 0, "nothing phantom was admitted");
    }

    #[test]
    fn a_grant_racing_a_cancellation_is_given_back() {
        let a = limit(1);
        let hold = admitted(set(&[&a]).admit());
        let token = CancellationToken::new();
        let mut parked = pin!(set(&[&a]).admit().acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut parked).is_pending());

        drop(hold);
        assert_eq!(a.active_count(), 1, "granted");
        token.cancel();
        assert!(matches!(poll_once(&mut parked), Poll::Ready(None)));
        assert_eq!(a.active_count(), 0, "the granted slot was released");
    }

    #[test]
    fn a_waiter_observes_every_token_that_cancels_it() {
        let a = limit(1);
        let hold = admitted(set(&[&a]).admit());
        let own = CancellationToken::new();
        let linked = CancellationToken::new();
        let cancelled_by = [own.clone(), linked.clone()];
        let mut parked = pin!(set(&[&a]).admit().acquire(&cancelled_by));
        assert!(poll_once(&mut parked).is_pending());

        linked.cancel();
        drop(hold);
        assert!(!own.is_cancelled());
        assert!(matches!(poll_once(&mut parked), Poll::Ready(None)));
        assert_eq!(
            (a.active_count(), a.queued_count()),
            (0, 0),
            "the grant was given back"
        );
    }

    #[test]
    fn overlapping_multi_limit_waiters_keep_their_own_wakeups() {
        let a = limit(1);
        let b = limit(1);
        let hold = admitted(set(&[&a, &b]).admit());
        let token = CancellationToken::new();
        let mut first = pin!(set(&[&a, &b]).admit().acquire(std::slice::from_ref(&token)));
        let mut second = pin!(set(&[&a, &b]).admit().acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut first).is_pending());
        assert!(poll_once(&mut second).is_pending());
        assert_eq!((a.queued_count(), b.queued_count()), (2, 2));

        drop(hold);
        let Poll::Ready(Some(first_admission)) = poll_once(&mut first) else {
            panic!("the older waiter is admitted")
        };
        assert!(poll_once(&mut second).is_pending());
        assert_eq!((a.queued_count(), b.queued_count()), (1, 1));

        drop(first_admission);
        assert!(
            matches!(poll_once(&mut second), Poll::Ready(Some(_))),
            "the second waiter's wakeup was not lost to the first's"
        );
        assert_eq!((a.queued_count(), b.queued_count()), (0, 0));
    }

    #[test]
    fn a_parked_ticket_dropped_unpolled_leaves_the_queue() {
        let a = limit(1);
        let hold = admitted(set(&[&a]).admit());
        let parked = set(&[&a]).admit();
        assert_eq!(a.queued_count(), 1);
        drop(parked);
        assert_eq!(a.queued_count(), 0);

        let parked = set(&[&a]).admit();
        drop(hold);
        assert_eq!(a.active_count(), 1, "granted to the parked launch");
        drop(parked);
        assert_eq!(a.active_count(), 0);
    }

    #[test]
    fn a_free_slot_goes_to_the_oldest_waiter_whatever_limits_it_needs() {
        let a = limit(1);
        let b = limit(1);
        let hold = admitted(set(&[&a]).admit());
        let token = CancellationToken::new();
        let mut first = pin!(set(&[&a]).admit().acquire(std::slice::from_ref(&token)));
        let mut second = pin!(set(&[&a, &b]).admit().acquire(std::slice::from_ref(&token)));
        let mut third = pin!(set(&[&a]).admit().acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut first).is_pending());
        assert!(poll_once(&mut second).is_pending());
        assert!(poll_once(&mut third).is_pending());

        drop(hold);
        let Poll::Ready(Some(first_admission)) = poll_once(&mut first) else {
            panic!("the oldest waiter is admitted")
        };
        drop(first_admission);
        let Poll::Ready(Some(second_admission)) = poll_once(&mut second) else {
            panic!("then the next oldest, though it needs another limit too")
        };
        assert!(poll_once(&mut third).is_pending());
        drop(second_admission);
        assert!(matches!(poll_once(&mut third), Poll::Ready(Some(_))));
    }

    #[test]
    fn a_blocked_limit_set_does_not_hold_back_a_younger_one() {
        let a = limit(1);
        let b = limit(1);
        let hold_a = admitted(set(&[&a]).admit());
        let hold_b = admitted(set(&[&b]).admit());
        let token = CancellationToken::new();
        let mut both = pin!(set(&[&a, &b]).admit().acquire(std::slice::from_ref(&token)));
        let mut only_a = pin!(set(&[&a]).admit().acquire(std::slice::from_ref(&token)));
        assert!(poll_once(&mut both).is_pending());
        assert!(poll_once(&mut only_a).is_pending());

        drop(hold_a);
        let Poll::Ready(Some(only_a_admission)) = poll_once(&mut only_a) else {
            panic!("A's slot goes to the younger waiter, since the older one still needs B")
        };
        assert!(poll_once(&mut both).is_pending());

        drop(hold_b);
        assert!(poll_once(&mut both).is_pending(), "A is taken now");
        drop(only_a_admission);
        assert!(matches!(poll_once(&mut both), Poll::Ready(Some(_))));
        assert_eq!((a.queued_count(), b.queued_count()), (0, 0));
    }

    #[test]
    fn admission_examines_only_the_oldest_launch_of_each_limit_set() {
        let n = 200;
        let roomy = limit(n);
        let one = limit(1);
        let hold = admitted(set(&[&one]).admit());
        let before = examined();
        let tickets: Vec<_> = (0..n).map(|_| set(&[&roomy, &one]).admit()).collect();
        drop(hold);
        for ticket in tickets {
            drop(admitted(ticket));
        }
        let examined = examined() - before;
        assert!(
            examined <= 3 * n,
            "admitting {n} launches examined {examined} waiters"
        );
        assert_eq!((roomy.active_count(), one.active_count()), (0, 0));
        assert_eq!((roomy.queued_count(), one.queued_count()), (0, 0));
    }

    #[test]
    fn no_limits_admit_at_once() {
        let admission = admitted(LimitSet::new().admit());
        drop(admission);
    }
}
