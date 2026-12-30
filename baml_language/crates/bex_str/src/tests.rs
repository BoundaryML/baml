use std::sync::{Arc, atomic::Ordering};

use super::bex_str::BexStr;

#[test]
fn size_assertion() {
    assert_eq!(std::mem::size_of::<BexStr>(), 56);
}

#[test]
fn retained_heap_counts_shared_backing_in_full() {
    assert_eq!(BexStr::from("inline").retained_heap_bytes(), Some(0));
    let flat = BexStr::from("x".repeat(100_000));
    let bytes = flat.retained_heap_bytes().unwrap();
    assert!(bytes > flat.byte_len());
    assert_eq!(flat.clone().retained_heap_bytes(), Some(bytes));
}

#[test]
fn inline_boundary() {
    for (len, inline) in [(54, true), (55, false)] {
        let text = "a".repeat(len);
        for s in [BexStr::from(text.as_str()), BexStr::from(text.clone())] {
            assert_eq!(matches!(s, BexStr::Inline { .. }), inline, "{len} bytes");
            assert_eq!(s.as_str(), text);
            assert_eq!(s.byte_len(), len);
        }
    }
}

#[test]
fn clone_semantics() {
    // Flat clone shares Arc
    let s = BexStr::from("a".repeat(100));
    let (BexStr::Flat(a), BexStr::Flat(b)) = (&s, &s.clone()) else {
        panic!("expected flat strings")
    };
    assert!(Arc::ptr_eq(a, b));
}

#[test]
fn empty_string() {
    for e in [BexStr::empty(), BexStr::from("")] {
        assert!(matches!(e, BexStr::Inline { byte_len: 0, .. }));
        assert_eq!(e.byte_len(), 0);
        assert_eq!(e.as_str(), "");
    }
}

#[test]
fn content_hash_is_cached_and_reused_by_clones() {
    let text = "a string longer than the inline capacity, with some unicode: λ🦀";
    let flat = BexStr::from(text);
    let clone = flat.clone();
    let expected = xxhash_rust::xxh3::xxh3_128(text.as_bytes());
    assert_eq!(flat.content_hash(), expected);
    let BexStr::Flat(shared) = &clone else {
        panic!("expected a flat string")
    };
    assert_eq!(
        shared.hash[1].load(Ordering::Acquire),
        (expected >> 64) as u64
    );
    assert_eq!(clone.content_hash(), expected);
    for s in ["", "short", "🦀"] {
        assert_eq!(
            BexStr::from(s).content_hash(),
            xxhash_rust::xxh3::xxh3_128(s.as_bytes())
        );
    }
}

#[test]
fn content_hash_can_be_published_concurrently() {
    let text = "ab".repeat(512);
    let flat = BexStr::from(text.as_str());
    let expected = xxhash_rust::xxh3::xxh3_128(text.as_bytes());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..100 {
                    assert_eq!(flat.content_hash(), expected);
                }
            });
        }
    });
}
