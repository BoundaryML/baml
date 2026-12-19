use std::sync::Arc;

use baml_sdk::class_refs::{
    Inner, Outer, make_outer_sync, round_trip_inner, round_trip_inner_sync, round_trip_outer,
    round_trip_outer_sync,
};

#[test]
fn test_class_refs_make_outer() {
    let o = make_outer_sync(5).unwrap();
    assert_eq!(o.inner.value, 5);
}

#[test]
fn test_class_refs_round_trip_inner() {
    let i = Inner { value: 3 };
    assert_eq!(round_trip_inner_sync(i.clone()).unwrap(), i);
}

#[test]
fn test_class_refs_round_trip_outer() {
    let o = Outer {
        inner: Inner { value: 9 },
    };
    assert_eq!(round_trip_outer_sync(o.clone()).unwrap(), o);
}

#[test]
fn test_class_refs_round_trip_by_value_or_reference_rust_only() {
    let i = Inner { value: 3 };
    assert_eq!(round_trip_inner_sync(&i).unwrap(), i);
    assert_eq!(round_trip_inner_sync(&i).unwrap(), i);
    assert_eq!(round_trip_inner_sync(i.clone()).unwrap(), i);
    assert_eq!(round_trip_inner_sync(Arc::new(i.clone())).unwrap(), i);

    let o = Outer { inner: i };
    assert_eq!(round_trip_outer_sync(&o).unwrap(), o);
    assert_eq!(round_trip_outer_sync(o.clone()).unwrap(), o);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_class_refs_round_trip_async_by_value_or_reference_rust_only() {
    let i = Inner { value: 4 };
    assert_eq!(round_trip_inner(&i).await.unwrap(), i);
    assert_eq!(round_trip_inner(&i).await.unwrap(), i);
    assert_eq!(round_trip_inner(i.clone()).await.unwrap(), i);
    let spawned = tokio::spawn(round_trip_inner(Arc::new(i.clone())))
        .await
        .unwrap();
    assert_eq!(spawned.unwrap(), i);

    let o = Outer { inner: i };
    assert_eq!(round_trip_outer(&o).await.unwrap(), o);
    assert_eq!(round_trip_outer(o.clone()).await.unwrap(), o);
}
