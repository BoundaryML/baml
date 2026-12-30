use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// Maximum bytes stored inline without heap allocation.
/// 56 (target size) - 1 (discriminant) - 1 (byte_len) = 54.
const INLINE_CAPACITY: usize = 54;

/// Immutable string with O(1) clone. 56 bytes.
pub enum BexStr {
    /// Strings ≤54 bytes: zero heap allocation, clone = memcpy.
    Inline {
        byte_len: u8,
        data: [u8; INLINE_CAPACITY],
    },
    /// Heap-allocated, ref-counted, immutable. Clone = Arc bump.
    Flat(Arc<FlatStr>),
}

/// Heap-allocated immutable string data with cached hash.
pub struct FlatStr {
    /// Cached XXH3-128; the high word publishes the immutable low word.
    /// A zero high word is uncached (that rare digest is simply recomputed).
    pub(crate) hash: [AtomicU64; 2],
    /// UTF-8 byte data. Tight allocation (no excess capacity).
    data: Box<[u8]>,
}

/// Bytes of an `Arc<FlatStr>` allocation beyond the text itself: the two
/// reference counts and the header.
const FLAT_OVERHEAD: usize = 2 * std::mem::size_of::<usize>() + std::mem::size_of::<FlatStr>();

const _: () = assert!(
    std::mem::size_of::<BexStr>() == 56,
    "BexStr size changed — expected exactly 56 bytes"
);

// Send + Sync assertions
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<BexStr>();
};

impl BexStr {
    /// Empty string constant (Inline with byte_len = 0).
    pub fn empty() -> BexStr {
        BexStr::Inline {
            byte_len: 0,
            data: [0; INLINE_CAPACITY],
        }
    }

    /// Heap allocation bytes retained by this string, excluding `Self` and
    /// allocator metadata. Shared backing is charged in full.
    ///
    /// Returns `None` on arithmetic overflow.
    pub fn retained_heap_bytes(&self) -> Option<usize> {
        match self {
            Self::Inline { .. } => Some(0),
            Self::Flat(flat) => FLAT_OVERHEAD.checked_add(flat.data.len()),
        }
    }

    /// Length in bytes. O(1).
    pub fn byte_len(&self) -> usize {
        self.as_bytes().len()
    }

    pub fn as_bytes(&self) -> &[u8] {
        match self {
            BexStr::Inline { byte_len, data } => &data[..*byte_len as usize],
            BexStr::Flat(f) => &f.data,
        }
    }

    /// XXH3-128 (seed zero) of the UTF-8 bytes. A heap string caches the
    /// result, shared by its clones; an inline string computes it directly.
    pub fn content_hash(&self) -> u128 {
        match self {
            Self::Inline { .. } => xxhash_rust::xxh3::xxh3_128(self.as_bytes()),
            Self::Flat(flat) => cached_hash(&flat.hash, &flat.data),
        }
    }

    pub fn as_str(&self) -> &str {
        // SAFETY: BexStr is always constructed from valid UTF-8.
        #[allow(unsafe_code)]
        unsafe {
            std::str::from_utf8_unchecked(self.as_bytes())
        }
    }

    /// `s` stored inline, or `None` if it is too long.
    fn inline(s: &str) -> Option<BexStr> {
        let mut data = [0u8; INLINE_CAPACITY];
        data.get_mut(..s.len())?.copy_from_slice(s.as_bytes());
        Some(BexStr::Inline {
            byte_len: s.len() as u8,
            data,
        })
    }

    fn flat(data: Box<[u8]>) -> BexStr {
        BexStr::Flat(Arc::new(FlatStr {
            hash: [const { AtomicU64::new(0) }; 2],
            data,
        }))
    }
}

impl Clone for BexStr {
    fn clone(&self) -> Self {
        match self {
            BexStr::Inline { byte_len, data } => BexStr::Inline {
                byte_len: *byte_len,
                data: *data,
            },
            BexStr::Flat(f) => BexStr::Flat(f.clone()),
        }
    }
}

impl fmt::Debug for BexStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl From<String> for BexStr {
    fn from(s: String) -> Self {
        BexStr::inline(&s).unwrap_or_else(|| BexStr::flat(s.into_bytes().into_boxed_slice()))
    }
}

impl From<&str> for BexStr {
    fn from(s: &str) -> Self {
        BexStr::inline(s).unwrap_or_else(|| BexStr::flat(s.as_bytes().into()))
    }
}

// All writers compute the same digest of immutable bytes. Publishing the high
// word with Release makes the low word visible; racing writers only repeat
// identical stores. No torn *different* digest can be observed. Zero-high hashes
// are returned exactly but not cached, so no valid digest needs remapping.
fn cached_hash(cache: &[AtomicU64; 2], bytes: &[u8]) -> u128 {
    let high = cache[1].load(Ordering::Acquire);
    if high != 0 {
        return (u128::from(high) << 64) | u128::from(cache[0].load(Ordering::Relaxed));
    }
    let hash = xxhash_rust::xxh3::xxh3_128(bytes);
    cache[0].store(hash as u64, Ordering::Relaxed);
    cache[1].store((hash >> 64) as u64, Ordering::Release);
    hash
}
