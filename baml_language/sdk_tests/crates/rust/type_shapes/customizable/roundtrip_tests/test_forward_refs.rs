use baml_sdk::forward_refs::round_trip_node_sync as _;
use baml_sdk::forward_refs::{Other, round_trip_other_sync};

#[test]
fn test_forward_refs_round_trip_other() {
    let o = Other { v: 7 };
    assert_eq!(round_trip_other_sync(o.clone()).unwrap(), o);
}

#[test]
fn test_forward_refs_round_trip_rec_list() {
}

#[test]
fn test_forward_refs_round_trip_rec_list_with_other() {
}

#[test]
fn test_forward_refs_round_trip_g_node_int() {
}
