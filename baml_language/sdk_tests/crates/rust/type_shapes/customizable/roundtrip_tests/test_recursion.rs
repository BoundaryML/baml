//! Roundtrip coverage for `baml_sdk::recursion` — recursive classes / SCCs.
//!
//! All recursive child fields are optional, so finite values are built by
//! terminating recursion with `None`. Recursive fields are boxed at the
//! cycle site (`Option<Box<T>>`), so children are wrapped in
//! `Some(Box::new(…))`.

use baml_sdk::recursion::{
    A, B, IntBinaryTree, T1, T2, T3, T4, T5, T6, round_trip_a, round_trip_b,
    round_trip_int_binary_tree, round_trip_t1, round_trip_t2, round_trip_t3, round_trip_t4,
    round_trip_t5, round_trip_t6,
};

#[tokio::test]
async fn test_recursion_round_trip_int_binary_tree() {
    let left = IntBinaryTree::new(2, None, None).unwrap();
    let t = IntBinaryTree::new(1, Some(&left), None).unwrap();
    assert_eq!(round_trip_int_binary_tree(t.clone()).await.unwrap(), t);
}

/// A chain of `nodes` trees, each the left child of the one above.
fn left_chain(nodes: usize) -> IntBinaryTree {
    let leaf = IntBinaryTree::new(0, None, None).unwrap();
    (1..nodes).fold(leaf, |child, value| {
        IntBinaryTree::new(
            i64::try_from(value).expect("a small chain"),
            Some(&child),
            None,
        )
        .unwrap()
    })
}

#[tokio::test]
async fn test_recursion_int_binary_tree_deeper_than_the_wire_is_refused() {
    // Under Bridge3 Format v7, class instances cross as flat O(1) heap handles
    // rather than recursively serialized wire trees, so deep chains (including
    // chains well past the pre-Bridge3 256-level nesting cap) round-trip
    // cleanly without hitting `EncodeError::TooDeep`.
    for nodes in [127, 257] {
        let chain = left_chain(nodes);
        assert_eq!(
            round_trip_int_binary_tree(&chain).await.unwrap(),
            chain,
            "{nodes}-deep tree"
        );
    }
}

#[tokio::test]
async fn test_recursion_round_trip_mutual_recursion() {
    let b_leaf = B::new(None).unwrap();
    let a = A::new(Some(&b_leaf)).unwrap();
    let a_leaf = A::new(None).unwrap();
    let b = B::new(Some(&a_leaf)).unwrap();
    assert_eq!(round_trip_a(a.clone()).await.unwrap(), a);
    assert_eq!(round_trip_b(b.clone()).await.unwrap(), b);
}

#[tokio::test]
async fn test_recursion_round_trip_scc_t1_t2_t3() {
    let t2_leaf = T2::new(None, None).unwrap();
    let t1 = T1::new(Some(&t2_leaf), None).unwrap();
    let t3_leaf = T3::new(None, None).unwrap();
    let t2 = T2::new(None, Some(&t3_leaf)).unwrap();
    let t3 = T3::new(None, None).unwrap();
    assert_eq!(round_trip_t1(t1.clone()).await.unwrap(), t1);
    assert_eq!(round_trip_t2(t2.clone()).await.unwrap(), t2);
    assert_eq!(round_trip_t3(t3.clone()).await.unwrap(), t3);
}

#[tokio::test]
async fn test_recursion_round_trip_scc_t4_t5_t6() {
    let t5_leaf = T5::new(None, None).unwrap();
    let t4 = T4::new(Some(&t5_leaf), None).unwrap();
    let t6_leaf = T6::new(None, None).unwrap();
    let t5 = T5::new(None, Some(&t6_leaf)).unwrap();
    let t6 = T6::new(None, None).unwrap();
    assert_eq!(round_trip_t4(t4.clone()).await.unwrap(), t4);
    assert_eq!(round_trip_t5(t5.clone()).await.unwrap(), t5);
    assert_eq!(round_trip_t6(t6.clone()).await.unwrap(), t6);
}
