//! Instances the runtime keeps to itself (`baml.hash.DefaultHasher`) cross as
//! references: one passed back is the same instance, wherever a class can
//! sit. Its state shows which instance a call reached: one hasher fed "a" and
//! then "b" hashes as a fresh one fed "ab".

use std::sync::{Arc, Mutex};

use baml_sdk::baml::hash::DefaultHasher;
use baml_sdk::references::{
    DefaultHasherOrHasherMarker, HasherMarker, describe_hasher_or_marker, hash_after,
    hasher_or_marker, hasher_through_callback, hasher_twice, hasher_under, hold_hasher,
    make_hasher, maybe_hasher, same_hasher,
};

#[tokio::test]
async fn test_references_a_returned_instance_passed_back_is_the_same_instance() {
    let hasher = make_hasher().await.unwrap();
    hash_after(&hasher, "a".to_string()).await.unwrap();
    let fed_twice = hash_after(&hasher, "b".to_string()).await.unwrap();
    assert_eq!(
        fed_twice,
        hash_after(make_hasher().await.unwrap(), "ab".to_string())
            .await
            .unwrap()
    );
    // Negative control: a fresh hasher fed only "b" differs.
    assert_ne!(
        fed_twice,
        hash_after(make_hasher().await.unwrap(), "b".to_string())
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn test_references_one_engine_instance_is_one_reference() {
    let hasher = make_hasher().await.unwrap();
    assert_eq!(same_hasher(&hasher).await.unwrap(), hasher);
    assert_ne!(make_hasher().await.unwrap(), hasher);
}

#[tokio::test]
async fn test_references_containers_hold_the_instance() {
    let hasher = make_hasher().await.unwrap();
    assert!(maybe_hasher(true).await.unwrap().is_some());
    assert!(maybe_hasher(false).await.unwrap().is_none());
    let twice = hasher_twice(&hasher).await.unwrap();
    assert_eq!(
        twice.slice(0, 2).unwrap(),
        vec![hasher.clone(), hasher.clone()]
    );
    let under = hasher_under("key".to_string(), &hasher).await.unwrap();
    assert_eq!(under.len().unwrap(), 1);
    assert_eq!(under.get("key").unwrap(), Some(hasher));
}

#[tokio::test]
async fn test_references_a_field_holds_the_instance() {
    let hasher = make_hasher().await.unwrap();
    let holder = hold_hasher("label".to_string(), &hasher).await.unwrap();
    assert_eq!(holder.label().unwrap(), "label");
    assert_eq!(holder.hasher().unwrap(), hasher);
}

#[tokio::test]
async fn test_references_a_union_selects_the_instance_arm() {
    assert!(matches!(
        hasher_or_marker(true).await.unwrap(),
        DefaultHasherOrHasherMarker::DefaultHasher(_)
    ));
    let marker = HasherMarker::new("marker").unwrap();
    match hasher_or_marker(false).await.unwrap() {
        DefaultHasherOrHasherMarker::HasherMarker(m) => {
            assert_eq!(m.tag().unwrap(), "marker");
        }
        other => panic!("expected HasherMarker, got {other:?}"),
    }
    assert_eq!(
        describe_hasher_or_marker(DefaultHasherOrHasherMarker::DefaultHasher(
            make_hasher().await.unwrap()
        ))
        .await
        .unwrap(),
        "hasher"
    );
    assert_eq!(
        describe_hasher_or_marker(DefaultHasherOrHasherMarker::HasherMarker(marker))
            .await
            .unwrap(),
        "marker"
    );
}

#[tokio::test]
async fn test_references_a_callback_receives_and_returns_the_instance() {
    let hasher = make_hasher().await.unwrap();
    let received: Arc<Mutex<Vec<DefaultHasher>>> = Arc::default();
    let record = Arc::clone(&received);
    let callback = move |value: DefaultHasher| {
        record.lock().unwrap().push(value.clone());
        value
    };
    assert_eq!(
        hasher_through_callback(&hasher, callback).await.unwrap(),
        hasher
    );
    assert_eq!(*received.lock().unwrap(), vec![hasher]);
}
