use std::{
    collections::HashMap,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use bex_project::HostKey;

pub struct HostValueRegistry<T> {
    next_key: AtomicU64,
    table: Mutex<HashMap<HostKey, Entry<T>>>,
}

struct Entry<T> {
    value: Option<T>,
    count: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Released<T> {
    Held,
    Last(Option<T>),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeadHostKey(pub HostKey);

impl std::fmt::Display for DeadHostKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "host value {} is no longer registered", self.0)
    }
}

impl std::error::Error for DeadHostKey {}

impl<T> Default for HostValueRegistry<T> {
    fn default() -> Self {
        Self {
            next_key: AtomicU64::new(1),
            table: Mutex::new(HashMap::new()),
        }
    }
}

impl<T> HostValueRegistry<T> {
    fn fresh_key(&self) -> HostKey {
        loop {
            if let Some(key) = HostKey::new(self.next_key.fetch_add(1, Ordering::Relaxed)) {
                return key;
            }
        }
    }

    fn table(&self) -> MutexGuard<'_, HashMap<HostKey, Entry<T>>> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn mint_key(&self) -> HostKey {
        let key = self.fresh_key();
        self.table().insert(
            key,
            Entry {
                value: None,
                count: 1,
            },
        );
        key
    }

    pub fn insert(&self, value: T) -> HostKey {
        let key = self.fresh_key();
        self.table().insert(
            key,
            Entry {
                value: Some(value),
                count: 1,
            },
        );
        key
    }

    pub fn send_again(&self, key: HostKey) -> Result<(), DeadHostKey> {
        match self.table().get_mut(&key) {
            Some(entry) => {
                entry.count += 1;
                Ok(())
            }
            None => Err(DeadHostKey(key)),
        }
    }

    pub fn release(&self, key: HostKey, count: u64) -> Released<T> {
        let mut table = self.table();
        let Some(entry) = table.get_mut(&key) else {
            return Released::Unknown;
        };
        entry.count = entry.count.saturating_sub(count);
        if entry.count > 0 {
            return Released::Held;
        }
        let entry = table
            .remove(&key)
            .unwrap_or_else(|| unreachable!("the entry was just read under this lock"));
        Released::Last(entry.value)
    }

    pub fn with<R>(&self, key: HostKey, read: impl FnOnce(&T) -> R) -> Option<R> {
        self.table().get(&key)?.value.as_ref().map(read)
    }

    pub fn contains(&self, key: HostKey) -> bool {
        self.table().contains_key(&key)
    }

    pub fn len(&self) -> usize {
        self.table().len()
    }

    pub fn is_empty(&self) -> bool {
        self.table().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, sync::Arc, thread};

    use super::*;

    #[test]
    fn stored_and_language_owned_values_share_one_key_sequence() {
        let registry = Arc::new(HostValueRegistry::default());
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let registry = Arc::clone(&registry);
                thread::spawn(move || (registry.insert("callable"), registry.mint_key()))
            })
            .collect();
        let keys: HashSet<_> = threads
            .into_iter()
            .flat_map(|thread| {
                let (stored, opaque) = thread.join().unwrap();
                assert_eq!(registry.with(stored, |value| *value), Some("callable"));
                assert!(registry.contains(opaque));
                assert_eq!(registry.with(opaque, |value| *value), None);
                [stored, opaque]
            })
            .collect();
        assert_eq!(keys.len(), 16);
    }

    #[test]
    fn a_key_lives_until_every_reference_is_given_back() {
        let registry = HostValueRegistry::default();
        let key = registry.insert("value");
        registry.send_again(key).unwrap();
        registry.send_again(key).unwrap();
        assert_eq!(registry.release(key, 2), Released::Held);
        assert!(registry.contains(key));
        assert_eq!(registry.release(key, 1), Released::Last(Some("value")));
        assert!(!registry.contains(key));
        assert_eq!(registry.release(key, 1), Released::Unknown);
        assert_eq!(registry.send_again(key), Err(DeadHostKey(key)));
    }

    #[test]
    fn sending_again_is_atomic_with_release() {
        let registry = Arc::new(HostValueRegistry::default());
        for _ in 0..200 {
            let key = registry.insert(());
            let sender = {
                let registry = Arc::clone(&registry);
                thread::spawn(move || registry.send_again(key))
            };
            let released = registry.release(key, 1);
            match (sender.join().unwrap(), released) {
                (Ok(()), Released::Held) => {
                    assert_eq!(registry.release(key, 1), Released::Last(Some(())));
                }
                (Ok(()), Released::Last(_)) => unreachable!("a taken reference keeps the key"),
                (Err(_), Released::Last(_)) => {}
                (_, released) => panic!("unexpected interleaving: {released:?}"),
            }
        }
    }
}
