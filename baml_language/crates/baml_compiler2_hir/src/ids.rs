//! Position-independent item identifiers.

use std::hash::{DefaultHasher, Hash, Hasher};

/// An item's identity within its file and kind: the upper 16 bits are a hash
/// of its name, the lower 16 tell apart items whose hashes collide. The hash
/// is what makes it independent of the item's position.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalItemId(u32);

impl std::fmt::Debug for LocalItemId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LocalItemId({:#010x})", self.0)
    }
}

impl LocalItemId {
    /// `key` is the item's name, or for an `implements` block, which has none,
    /// the heads of its interface and for-target.
    pub fn new(key: impl Hash, collision: u16) -> Self {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        #[expect(clippy::cast_possible_truncation)]
        let hash = hasher.finish() as u16;
        Self((u32::from(hash) << 16) | u32::from(collision))
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}
