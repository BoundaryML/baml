use std::{
    any::Any,
    collections::HashMap,
    num::NonZeroU64,
    sync::{Arc, Mutex, PoisonError, Weak},
};

use once_cell::sync::Lazy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostValueKind {
    Callable,
    Opaque,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HostKey(NonZeroU64);

impl HostKey {
    pub const fn new(key: u64) -> Option<Self> {
        match NonZeroU64::new(key) {
            Some(key) => Some(Self(key)),
            None => None,
        }
    }

    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl std::fmt::Display for HostKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

pub type HostReleaseFn = extern "C" fn(host_value_key: u64, count: u64);

#[derive(Debug)]
pub struct HostValueArc {
    pub key: HostKey,
    pub kind: HostValueKind,
    annotation: Option<HostAnnotation>,
    held: std::sync::atomic::AtomicU64,
}

#[derive(Clone)]
struct HostAnnotation(Arc<dyn Any + Send + Sync>);
impl std::fmt::Debug for HostAnnotation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostAnnotation(..)")
    }
}
impl PartialEq for HostValueArc {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.kind == other.kind
    }
}
impl Eq for HostValueArc {}

static PENDING_ANNOTATIONS: Lazy<Mutex<HashMap<HostKey, HostAnnotation>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

static HOST_REFERENCES: Lazy<Mutex<HashMap<HostKey, Weak<HostValueArc>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

impl HostValueArc {
    pub fn register_annotation(key: HostKey, annotation: Arc<dyn Any + Send + Sync>) {
        let replaced = PENDING_ANNOTATIONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, HostAnnotation(annotation));
        drop(replaced);
    }

    pub fn discard_annotation(key: HostKey) {
        let removed = PENDING_ANNOTATIONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key);
        drop(removed);
    }

    pub fn annotation<T: Any>(&self) -> Option<&T> {
        self.annotation.as_ref()?.0.downcast_ref()
    }

    pub fn new(key: HostKey, kind: HostValueKind) -> Arc<Self> {
        Arc::new(Self {
            key,
            kind,
            annotation: None,
            held: std::sync::atomic::AtomicU64::new(1),
        })
    }

    pub fn try_intern(key: HostKey, kind: HostValueKind) -> Result<Arc<Self>, Arc<Self>> {
        let mut map = HOST_REFERENCES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
            return if existing.kind == kind {
                existing
                    .held
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                Ok(existing)
            } else {
                Err(existing)
            };
        }
        let annotation = PENDING_ANNOTATIONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key);
        let arc = Arc::new(Self {
            key,
            kind,
            annotation,
            held: std::sync::atomic::AtomicU64::new(1),
        });
        map.insert(key, Arc::downgrade(&arc));
        Ok(arc)
    }
}

impl Drop for HostValueArc {
    fn drop(&mut self) {
        {
            let mut map = HOST_REFERENCES
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if map.get(&self.key).is_some_and(|w| w.strong_count() == 0) {
                map.remove(&self.key);
            }
        }
        host_release_dispatch::fire(self.key, *self.held.get_mut());
    }
}

pub mod host_release_dispatch {
    #[cfg(test)]
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
    use std::sync::{Mutex, PoisonError};

    use once_cell::sync::{Lazy, OnceCell};

    use super::{HostKey, HostReleaseFn};

    static INSTALLED: OnceCell<HostReleaseFn> = OnceCell::new();

    #[cfg(test)]
    static TEST_DEFER: AtomicBool = AtomicBool::new(false);

    static PENDING_RELEASES: Lazy<Mutex<Vec<(HostKey, u64)>>> =
        Lazy::new(|| Mutex::new(Vec::new()));

    #[cfg(test)]
    static TEST_OVERRIDE: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

    pub fn install(release: HostReleaseFn) -> Result<(), AlreadyInstalled> {
        INSTALLED.set(release).map_err(|_| AlreadyInstalled)
    }

    pub fn fire(key: HostKey, count: u64) {
        if count == 0 {
            return;
        }
        #[cfg(test)]
        {
            let p = TEST_OVERRIDE.load(Ordering::Acquire);
            if !p.is_null() && !TEST_DEFER.load(Ordering::Acquire) {
                #[expect(
                    unsafe_code,
                    reason = "test-only AtomicPtr → fn-pointer transmute for the release-dispatch override"
                )]
                let f: HostReleaseFn = unsafe { std::mem::transmute(p) };
                f(key.get(), count);
                return;
            }
        }
        PENDING_RELEASES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((key, count));
    }

    pub fn drain() {
        let pending: Vec<(HostKey, u64)> = {
            let mut queue = PENDING_RELEASES
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *queue)
        };
        if pending.is_empty() {
            return;
        }
        let mut to_release: Vec<(HostKey, u64)> = Vec::with_capacity(pending.len());
        for (key, count) in pending {
            match to_release.iter_mut().find(|(seen, _)| *seen == key) {
                Some((_, total)) => *total += count,
                None => to_release.push((key, count)),
            }
        }

        #[cfg(test)]
        {
            let p = TEST_OVERRIDE.load(Ordering::Acquire);
            if !p.is_null() {
                #[expect(
                    unsafe_code,
                    reason = "test-only AtomicPtr → fn-pointer transmute for the release-dispatch override"
                )]
                let f: HostReleaseFn = unsafe { std::mem::transmute(p) };
                for (key, count) in to_release {
                    f(key.get(), count);
                }
                return;
            }
        }
        if let Some(f) = INSTALLED.get() {
            for (key, count) in to_release {
                f(key.get(), count);
            }
        }
    }

    #[derive(Debug)]
    pub struct AlreadyInstalled;

    #[cfg(test)]
    pub fn install_for_test(release: HostReleaseFn) {
        TEST_OVERRIDE.store(release as *mut (), Ordering::Release);
    }

    #[cfg(test)]
    pub fn clear_test_override() {
        TEST_OVERRIDE.store(std::ptr::null_mut(), Ordering::Release);
        TEST_DEFER.store(false, Ordering::Release);
    }

    #[cfg(test)]
    pub fn set_test_defer(defer: bool) {
        TEST_DEFER.store(defer, Ordering::Release);
    }

    #[cfg(test)]
    pub fn clear_pending_for_test() {
        PENDING_RELEASES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard};

    use super::*;

    static FIRED: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    extern "C" fn record_release(key: u64, count: u64) {
        FIRED.lock().unwrap().push((key, count));
    }

    fn key(key: u64) -> HostKey {
        HostKey::new(key).expect("test keys are nonzero")
    }

    fn intern(key: u64, kind: HostValueKind) -> Arc<HostValueArc> {
        HostValueArc::try_intern(self::key(key), kind).unwrap_or_else(|existing| existing)
    }

    fn lock_and_reset() -> MutexGuard<'static, ()> {
        let guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        FIRED.lock().unwrap().clear();
        host_release_dispatch::clear_test_override();
        host_release_dispatch::clear_pending_for_test();
        host_release_dispatch::install_for_test(record_release);
        guard
    }

    #[test]
    fn zero_is_not_a_host_key() {
        assert!(HostKey::new(0).is_none());
        assert_eq!(key(7).get(), 7);
        assert_eq!(key(7).to_string(), "7");
    }

    #[test]
    fn drop_fires_release_once_at_last_clone() {
        let _guard = lock_and_reset();
        let arc1 = HostValueArc::new(key(42), HostValueKind::Callable);
        let arc2 = arc1.clone();
        drop(arc1);
        assert!(
            FIRED.lock().unwrap().is_empty(),
            "clone alive => no release"
        );
        drop(arc2);
        assert_eq!(FIRED.lock().unwrap().as_slice(), &[(42, 1)]);
    }

    #[test]
    fn no_release_when_not_installed() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        host_release_dispatch::clear_test_override();
        let _ = HostValueArc::new(key(7), HostValueKind::Callable);
    }

    #[test]
    fn intern_same_key_shares_one_arc_and_releases_once() {
        let _guard = lock_and_reset();
        let arc1 = intern(100, HostValueKind::Callable);
        let arc2 = intern(100, HostValueKind::Callable);
        assert!(
            Arc::ptr_eq(&arc1, &arc2),
            "interning K twice must yield the same Arc identity"
        );

        drop(arc1);
        assert!(
            FIRED.lock().unwrap().is_empty(),
            "a live clone remains => release must not fire yet"
        );

        drop(arc2);
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(100, 2)],
            "the last drop gives back both crossings' references at once"
        );
        assert!(
            !HOST_REFERENCES.lock().unwrap().contains_key(&key(100)),
            "index entry must be removed once the last Arc drops"
        );
    }

    #[test]
    fn intern_after_release_creates_fresh_identity() {
        let _guard = lock_and_reset();
        let arc1 = intern(101, HostValueKind::Callable);
        drop(arc1);
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(101, 1)],
            "release fires when the only Arc drops"
        );

        let arc2 = intern(101, HostValueKind::Callable);
        drop(arc2);
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(101, 1), (101, 1)],
            "the fresh identity gives back its own reference on drop"
        );
    }

    #[test]
    fn round_trip_decode_keeps_one_identity_until_true_last_drop() {
        let _guard = lock_and_reset();

        let arc1 = intern(102, HostValueKind::Callable);
        let transient = Arc::clone(&arc1);

        let arc2 = intern(102, HostValueKind::Callable);
        assert!(
            Arc::ptr_eq(&arc1, &arc2),
            "re-decode of a live key must reuse the same Arc"
        );

        drop(transient);
        assert!(
            FIRED.lock().unwrap().is_empty(),
            "dropping a transient clone must not fire release while live"
        );

        drop(arc1);
        assert!(
            FIRED.lock().unwrap().is_empty(),
            "arc2 still alive => no release"
        );

        drop(arc2);
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(102, 2)],
            "the last drop gives back both decodes' references"
        );
    }

    #[test]
    fn drop_enqueues_and_only_drain_fires() {
        let _guard = lock_and_reset();
        host_release_dispatch::set_test_defer(true);

        let arc = intern(200, HostValueKind::Callable);
        drop(arc);
        assert!(
            FIRED.lock().unwrap().is_empty(),
            "last-Arc drop must enqueue, not fire inline"
        );

        host_release_dispatch::drain();
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(200, 1)],
            "drain fires the queued release exactly once"
        );

        host_release_dispatch::drain();
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(200, 1)],
            "an empty queue must not re-fire"
        );
    }

    #[test]
    fn a_re_passed_key_gives_back_each_identitys_references() {
        let _guard = lock_and_reset();
        host_release_dispatch::set_test_defer(true);

        let arc1 = intern(201, HostValueKind::Callable);
        drop(arc1);
        let arc2 = intern(201, HostValueKind::Callable);
        host_release_dispatch::drain();
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(201, 1)],
            "the dropped identity's reference is given back; the live one keeps its own"
        );

        drop(arc2);
        host_release_dispatch::drain();
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(201, 1), (201, 1)],
            "the second identity gives back its own reference"
        );
    }

    #[test]
    fn declaration_transfers_to_interned_identity_and_rollback_releases_it() {
        let _guard = lock_and_reset();
        let marker = Arc::new(String::from("declaration"));
        HostValueArc::register_annotation(key(203), marker.clone());
        assert_eq!(Arc::strong_count(&marker), 2);
        let value = intern(203, HostValueKind::Callable);
        assert_eq!(value.annotation::<String>().unwrap(), "declaration");
        let alias = intern(203, HostValueKind::Callable);
        assert!(Arc::ptr_eq(&value, &alias));
        HostValueArc::discard_annotation(key(203));
        drop(value);
        assert_eq!(Arc::strong_count(&marker), 2);
        drop(alias);
        assert_eq!(Arc::strong_count(&marker), 1);
        HostValueArc::register_annotation(key(204), marker.clone());
        HostValueArc::discard_annotation(key(204));
        assert_eq!(Arc::strong_count(&marker), 1);
        assert!(
            intern(204, HostValueKind::Callable)
                .annotation::<String>()
                .is_none()
        );
    }

    #[test]
    fn drain_sums_repeated_releases_of_one_key() {
        let _guard = lock_and_reset();
        host_release_dispatch::set_test_defer(true);

        let arc1 = intern(202, HostValueKind::Callable);
        drop(arc1);
        let arc2 = intern(202, HostValueKind::Callable);
        drop(arc2);
        assert!(
            FIRED.lock().unwrap().is_empty(),
            "deferred dispatch only enqueues at drop"
        );

        host_release_dispatch::drain();
        assert_eq!(FIRED.lock().unwrap().as_slice(), &[(202, 2)]);
    }

    #[test]
    fn giving_back_no_references_tells_the_host_nothing() {
        let _guard = lock_and_reset();
        host_release_dispatch::fire(key(206), 0);
        host_release_dispatch::drain();
        assert!(FIRED.lock().unwrap().is_empty());
    }

    #[test]
    fn opaque_kind_release_fires_on_last_drop() {
        let _guard = lock_and_reset();
        let arc = HostValueArc::new(key(200), HostValueKind::Opaque);
        drop(arc);
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(200, 1)],
            "Opaque-kind release must fire just like Callable"
        );
    }

    #[test]
    fn a_live_key_under_another_kind_is_refused_not_aliased() {
        let _guard = lock_and_reset();
        let callable = intern(205, HostValueKind::Callable);
        let refused = HostValueArc::try_intern(key(205), HostValueKind::Opaque)
            .expect_err("a live key keeps its kind");
        assert!(
            Arc::ptr_eq(&callable, &refused),
            "the refusal names the live identity"
        );
        assert_eq!(refused.kind, HostValueKind::Callable);
        drop(refused);
        drop(callable);
        assert_eq!(
            FIRED.lock().unwrap().as_slice(),
            &[(205, 1)],
            "the refusal took in nothing, so only the live crossing is given back"
        );
        let opaque = intern(205, HostValueKind::Opaque);
        assert_eq!(opaque.kind, HostValueKind::Opaque);
    }
}
