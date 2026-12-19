use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Debug, Default)]
pub struct OwnedState<T>(Mutex<T>);

impl<T> OwnedState<T> {
    pub fn new(state: T) -> Self {
        Self(Mutex::new(state))
    }

    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T: Clone> Clone for OwnedState<T> {
    fn clone(&self) -> Self {
        Self::new(self.lock().clone())
    }
}
