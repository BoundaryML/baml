//! Roundtrip coverage for `baml_sdk::generics` — generic classes (over `<int>`).
//!
//! The generic *instance method* path (`WrapperMethods::get_value` /
//! `get_value_or_marker`) is covered separately in
//! `customizable/test_generic.rs`; here we cover the
//! concretely-instantiated generic class round trips.

// Generic classes emit as `BamlValue`-bounded structs with pub fields,
// instantiated with struct-path turbofish (`Wrapper::<i64> { .. }`), and
// recursive fields box (`next: Option<std::boxed::Box<GenericLinkedList<T>>>`).
// The generated `Box` (the fixture's `Box<T>` class) shadows the prelude's
// `std::boxed::Box`, so the recursion boxes below are spelled in full.
use baml_sdk::ListRef;
use baml_sdk::generics::{
    Box, DifferingInstantiation, GenericBinaryTree, GenericLinkedList, NestedGenerics, Wrapper,
    round_trip_box_int, round_trip_differing_instantiation, round_trip_generic_binary_tree_int,
    round_trip_generic_linked_list_int, round_trip_nested_generics, round_trip_wrapper_int,
};

#[tokio::test]
async fn test_generics_round_trip_wrapper_int() {
    let w = Wrapper::<i64>::new(5).unwrap();
    assert_eq!(round_trip_wrapper_int(w.clone()).await.unwrap(), w);
}

#[tokio::test]
async fn test_generics_round_trip_generic_linked_list_int() {
    let tail = GenericLinkedList::<i64>::new(2, None).unwrap();
    let ll = GenericLinkedList::<i64>::new(1, Some(&tail)).unwrap();
    assert_eq!(
        round_trip_generic_linked_list_int(ll.clone())
            .await
            .unwrap(),
        ll
    );
}

#[tokio::test]
async fn test_generics_round_trip_generic_binary_tree_int() {
    let t = GenericBinaryTree::<i64>::new(1, None, None).unwrap();
    assert_eq!(
        round_trip_generic_binary_tree_int(t.clone()).await.unwrap(),
        t
    );
}

#[tokio::test]
async fn test_generics_round_trip_box_int() {
    let w = Wrapper::<i64>::new(4).unwrap();
    let b = Box::<i64>::new(3, &w).unwrap();
    assert_eq!(round_trip_box_int(b.clone()).await.unwrap(), b);
}

#[tokio::test]
async fn test_generics_round_trip_nested_generics() {
    let ww = Wrapper::<Wrapper<i64>>::new(Wrapper::<i64>::new(1).unwrap()).unwrap();
    let wl = Wrapper::<ListRef<i64>>::new(ListRef::<i64>::new([1, 2]).unwrap()).unwrap();
    let wr =
        Wrapper::<GenericLinkedList<i64>>::new(GenericLinkedList::<i64>::new(9, None).unwrap())
            .unwrap();
    let n = NestedGenerics::new(&ww, &wl, &wr).unwrap();
    assert_eq!(round_trip_nested_generics(n.clone()).await.unwrap(), n);
}

#[tokio::test]
async fn test_generics_round_trip_differing_instantiation() {
    let list =
        GenericLinkedList::<Wrapper<i64>>::new(Wrapper::<i64>::new(1).unwrap(), None).unwrap();
    let d = DifferingInstantiation::new(&list).unwrap();
    assert_eq!(
        round_trip_differing_instantiation(d.clone()).await.unwrap(),
        d
    );
}
