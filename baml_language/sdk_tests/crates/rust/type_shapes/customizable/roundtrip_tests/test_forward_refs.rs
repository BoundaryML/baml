//! Roundtrip coverage for `baml_sdk::forward_refs` — forward references.
//!
//! `round_trip_node` is intentionally NOT exercised: `class Node { next Node }`
//! has a *required* (non-optional) self-reference, so no finite value can be
//! constructed from the host side. It still emits and type-checks; the
//! import below proves the symbol exists.

use baml_sdk::forward_refs::round_trip_node_sync as _; // uninhabitable (required self-ref); import-only
use baml_sdk::forward_refs::{
    Other, RecList, RecListWithOther, round_trip_other_sync, round_trip_rec_list_sync,
    round_trip_rec_list_with_other_sync,
};

#[test]
fn test_forward_refs_round_trip_other() {
    let o = Other { v: 7 };
    assert_eq!(round_trip_other_sync(o.clone()).unwrap(), o);
}

#[test]
fn test_forward_refs_round_trip_rec_list() {
    // `RecList = int | RecList[]`: the alias names its union's enum.
    let r = RecList::RecListList(vec![
        RecList::Int(1),
        RecList::RecListList(vec![RecList::Int(2), RecList::Int(3)]),
    ]);
    assert_eq!(round_trip_rec_list_sync(r.clone()).unwrap(), r);
}

#[test]
fn test_forward_refs_round_trip_rec_list_with_other() {
    // RecListWithOther = int | Other | RecListWithOther[]
    assert_eq!(
        round_trip_rec_list_with_other_sync(RecListWithOther::Int(1)).unwrap(),
        RecListWithOther::Int(1)
    );
    let r = RecListWithOther::RecListWithOtherList(vec![
        RecListWithOther::Int(1),
        RecListWithOther::Other(Other { v: 2 }),
        RecListWithOther::RecListWithOtherList(vec![RecListWithOther::Int(3)]),
    ]);
    assert_eq!(round_trip_rec_list_with_other_sync(r.clone()).unwrap(), r);
}

#[test]
fn test_forward_refs_round_trip_g_node_int() {
    // DIVERGENCE(rust): `GNode<T> { children: GNode<T>[] }` uses its type
    // parameter ONLY inside its recursive self-reference, which Rust rejects
    // outright ("type parameter `T` is only used recursively" — the param's
    // variance is undeterminable, and the only escape is a `PhantomData`
    // field leaking into the public struct literal). Codegen skips the class
    // (fail closed) and `round_trip_g_node_int` with it, so this round trip
    // is permanently inexpressible from Rust. Python's body:
    //
    //     g = GNode[int](children=[GNode[int](children=[])])
    //     assert round_trip_g_node_int(g) == g
}
