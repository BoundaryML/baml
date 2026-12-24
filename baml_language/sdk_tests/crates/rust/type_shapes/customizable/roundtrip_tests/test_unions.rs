//! Roundtrip coverage for `baml_sdk::unions` — union normalization variants.

// One generated enum per distinct union (its flat members, whatever order
// and aliases it is written with), named by its members' components in
// alphabetical order joined with `Or` (`IntOrString`, `StringOrT`), with a
// `null` member surfacing as `Option<..>` around the enum. Python passes and
// compares bare arm values; Rust wraps both sides in the enum.
use baml_sdk::go_codegen::union_edges::{
    FalseOrTrue, Int42OrIntNeg1, IntListOrOptionalIntList, round_trip_bool_literals_sync,
    round_trip_int_literals_sync, round_trip_overlapping_lists_sync,
};
use baml_sdk::unions::{
    IntListOrStringList, IntOrString, StringOrT, T, UnionContainer, round_trip_dedup_sync,
    round_trip_null_to_end_sync, round_trip_optional_plus_null_sync,
    round_trip_singleton_unwrap_sync, round_trip_str_or_int_list_sync, round_trip_t_sync,
    round_trip_union_container_sync,
};

#[test]
fn test_unions_round_trip_null_to_end() {
    assert_eq!(
        round_trip_null_to_end_sync(Some(IntOrString::Int(1))).unwrap(),
        Some(IntOrString::Int(1))
    );
    assert_eq!(
        round_trip_null_to_end_sync(Some(IntOrString::String("s".to_string()))).unwrap(),
        Some(IntOrString::String("s".to_string()))
    );
    assert_eq!(round_trip_null_to_end_sync(None).unwrap(), None);
}

#[test]
fn test_unions_round_trip_dedup() {
    assert_eq!(
        round_trip_dedup_sync(IntOrString::Int(2)).unwrap(),
        IntOrString::Int(2)
    );
    assert_eq!(
        round_trip_dedup_sync(IntOrString::String("x".to_string())).unwrap(),
        IntOrString::String("x".to_string())
    );
}

#[test]
fn test_unions_round_trip_singleton_unwrap() {
    // `int | int` collapses to plain `int`.
    assert_eq!(round_trip_singleton_unwrap_sync(7).unwrap(), 7);
}

#[test]
fn test_unions_round_trip_optional_plus_null() {
    assert_eq!(
        round_trip_optional_plus_null_sync(Some(StringOrT::T(T { v: 1 }))).unwrap(),
        Some(StringOrT::T(T { v: 1 }))
    );
    assert_eq!(
        round_trip_optional_plus_null_sync(Some(StringOrT::String("s".to_string()))).unwrap(),
        Some(StringOrT::String("s".to_string()))
    );
    assert_eq!(round_trip_optional_plus_null_sync(None).unwrap(), None);
}

#[test]
fn test_unions_round_trip_str_or_int_list() {
    for value in [
        IntListOrStringList::StringList(vec!["hello".to_string()]),
        IntListOrStringList::IntList(vec![1, 2]),
        IntListOrStringList::StringList(vec![]),
        IntListOrStringList::IntList(vec![]),
    ] {
        assert_eq!(
            round_trip_str_or_int_list_sync(value.clone()).unwrap(),
            value
        );
    }
}

#[test]
fn test_unions_round_trip_t() {
    assert_eq!(round_trip_t_sync(T { v: 4 }).unwrap(), T { v: 4 });
}

#[test]
fn test_unions_round_trip_union_container() {
    let c = UnionContainer {
        null_to_end: None,
        dedup: IntOrString::String("d".to_string()),
        singleton_unwrap: 5,
        optional_plus_null: Some(StringOrT::T(T { v: 2 })),
    };
    assert_eq!(round_trip_union_container_sync(c.clone()).unwrap(), c);
}

// SDK_PARITY_LINT(skip): the go_codegen union edges are exercised by the Go and Rust SDKs
#[test]
fn test_unions_round_trip_int_literals() {
    // `-1 | 42` and `42 | -1` are one enum; a literal member is its value.
    for value in [Int42OrIntNeg1::IntNeg1, Int42OrIntNeg1::Int42] {
        assert_eq!(round_trip_int_literals_sync(value.clone()).unwrap(), value);
    }
}

// SDK_PARITY_LINT(skip): the go_codegen union edges are exercised by the Go and Rust SDKs
#[test]
fn test_unions_round_trip_bool_literals() {
    for value in [FalseOrTrue::True, FalseOrTrue::False] {
        assert_eq!(round_trip_bool_literals_sync(value.clone()).unwrap(), value);
    }
}

// SDK_PARITY_LINT(skip): the go_codegen union edges are exercised by the Go and Rust SDKs
#[test]
fn test_unions_round_trip_overlapping_lists() {
    // `int[] | int?[]` and `int?[] | int[]`: one enum with both members.
    for value in [
        IntListOrOptionalIntList::IntList(vec![1, 2]),
        IntListOrOptionalIntList::OptionalIntList(vec![Some(1), None]),
    ] {
        assert_eq!(
            round_trip_overlapping_lists_sync(value.clone()).unwrap(),
            value
        );
    }
}
