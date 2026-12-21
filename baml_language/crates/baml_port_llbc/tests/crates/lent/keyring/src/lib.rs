//! Stands for a crate that stays in Rust whole and is not translated: its
//! `Key` is a handle wherever BAML has one, and says when it is dropped.

use std::sync::atomic::{AtomicU32, Ordering};

pub struct Key {
    id: u32,
    turns: AtomicU32,
}

impl Key {
    pub fn new(id: u32) -> Key {
        Key {
            id,
            turns: AtomicU32::new(0),
        }
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    /// How often it was turned, which a `&Key` changes.
    pub fn turns(&self) -> u32 {
        self.turns.load(Ordering::Relaxed)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        println!("drop key {} after {} turns", self.id, self.turns());
    }
}

/// No binding calls it: nothing crosses as a `&dyn Fn`.
pub fn turn(key: &Key, by: &dyn Fn(u32) -> u32) -> u32 {
    key.turns.fetch_add(1, Ordering::Relaxed);
    by(key.id)
}

pub fn recut(key: &mut Key, by: &dyn Fn(u32) -> u32) {
    key.id = by(key.id);
}

/// With a parameter, it is no handle: what holds one is.
pub struct Ring<T> {
    items: Vec<T>,
}

impl<T> Ring<T> {
    pub fn new(item: T) -> Ring<T> {
        Ring { items: vec![item] }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }
}
