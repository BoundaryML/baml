//! Roundtrip coverage for `baml_sdk::class_refs` — class composition.

use std::sync::Arc;

use baml_sdk::class_refs::{Inner, Outer, make_outer, round_trip_inner, round_trip_outer};

#[tokio::test]
async fn test_class_refs_make_outer() {
    let o = make_outer(5).await.unwrap();
    assert_eq!(o.inner().unwrap().value().unwrap(), 5);
}

#[tokio::test]
async fn test_class_refs_round_trip_inner() {
    let i = Inner::new(3).unwrap();
    assert_eq!(round_trip_inner(i.clone()).await.unwrap(), i);
}

#[tokio::test]
async fn test_class_refs_round_trip_outer() {
    let i = Inner::new(9).unwrap();
    let o = Outer::new(&i).unwrap();
    assert_eq!(round_trip_outer(o.clone()).await.unwrap(), o);
}

// SDK_PARITY_LINT(skip): Rust class parameters take `impl Borrow<Class>`, so callers pass a value or a reference
#[tokio::test]
async fn test_class_refs_round_trip_by_value_or_reference_rust_only() {
    let i = Inner::new(3).unwrap();
    // By reference: `i` stays with the caller, so repeat calls need no clone.
    assert_eq!(round_trip_inner(&i).await.unwrap(), i);
    assert_eq!(round_trip_inner(&i).await.unwrap(), i);
    // By value, as before.
    assert_eq!(round_trip_inner(i.clone()).await.unwrap(), i);
    // Any other `Borrow<Inner>`, such as a shared `Arc`.
    assert_eq!(round_trip_inner(Arc::new(i.clone())).await.unwrap(), i);

    let o = Outer::new(&i).unwrap();
    assert_eq!(round_trip_outer(&o).await.unwrap(), o);
    assert_eq!(round_trip_outer(o.clone()).await.unwrap(), o);
}

// SDK_PARITY_LINT(skip): Rust class parameters take `impl Borrow<Class>`, so callers pass a value or a reference
#[tokio::test(flavor = "multi_thread")]
async fn test_class_refs_round_trip_async_by_value_or_reference_rust_only() {
    let i = Inner::new(4).unwrap();
    // A borrowed argument lives as long as the future that is awaited here.
    assert_eq!(round_trip_inner(&i).await.unwrap(), i);
    assert_eq!(round_trip_inner(&i).await.unwrap(), i);
    assert_eq!(round_trip_inner(i.clone()).await.unwrap(), i);
    // An owned argument (a value or an `Arc`) keeps the future `'static`,
    // so it can be spawned.
    let spawned = tokio::spawn(round_trip_inner(Arc::new(i.clone())))
        .await
        .unwrap();
    assert_eq!(spawned.unwrap(), i);

    let o = Outer::new(&i).unwrap();
    assert_eq!(round_trip_outer(&o).await.unwrap(), o);
    assert_eq!(round_trip_outer(o.clone()).await.unwrap(), o);
}
