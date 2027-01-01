//! Roundtrip coverage for `baml_sdk::unions` — union normalization variants.

// One generated enum per distinct union (its flat members, whatever order
// and aliases it is written with), named by its members' components in
// alphabetical order joined with `Or` (`IntOrString`, `StringOrT`), with a
// `null` member surfacing as `Option<..>` around the enum. Python passes and
// compares bare arm values; Rust wraps both sides in the enum.
use baml_sdk::ListRef;
use baml_sdk::go_codegen::union_edges::{
    FalseOrTrue, Int42OrIntNeg1, IntListOrOptionalIntList, round_trip_bool_literals,
    round_trip_int_literals, round_trip_overlapping_lists,
};
use baml_sdk::unions::{
    IntListOrStringList, IntOrString, StringOrT, T, UnionContainer, round_trip_dedup,
    round_trip_null_to_end, round_trip_optional_plus_null, round_trip_singleton_unwrap,
    round_trip_str_or_int_list, round_trip_t, round_trip_union_container,
};

#[tokio::test]
async fn test_unions_round_trip_null_to_end() {
    assert_eq!(
        round_trip_null_to_end(Some(IntOrString::Int(1)))
            .await
            .unwrap(),
        Some(IntOrString::Int(1))
    );
    assert_eq!(
        round_trip_null_to_end(Some(IntOrString::String("s".to_string())))
            .await
            .unwrap(),
        Some(IntOrString::String("s".to_string()))
    );
    assert_eq!(round_trip_null_to_end(None).await.unwrap(), None);
}

#[tokio::test]
async fn test_unions_round_trip_dedup() {
    assert_eq!(
        round_trip_dedup(IntOrString::Int(2)).await.unwrap(),
        IntOrString::Int(2)
    );
    assert_eq!(
        round_trip_dedup(IntOrString::String("x".to_string()))
            .await
            .unwrap(),
        IntOrString::String("x".to_string())
    );
}

#[tokio::test]
async fn test_unions_round_trip_singleton_unwrap() {
    // `int | int` collapses to plain `int`.
    assert_eq!(round_trip_singleton_unwrap(7).await.unwrap(), 7);
}

#[tokio::test]
async fn test_unions_round_trip_optional_plus_null() {
    let t = T::new(1).unwrap();
    assert_eq!(
        round_trip_optional_plus_null(Some(StringOrT::T(t.clone())))
            .await
            .unwrap(),
        Some(StringOrT::T(t))
    );
    assert_eq!(
        round_trip_optional_plus_null(Some(StringOrT::String("s".to_string())))
            .await
            .unwrap(),
        Some(StringOrT::String("s".to_string()))
    );
    assert_eq!(round_trip_optional_plus_null(None).await.unwrap(), None);
}

#[tokio::test]
async fn test_unions_round_trip_str_or_int_list() {
    for value in [
        IntListOrStringList::StringList(ListRef::<String>::new(["hello"]).unwrap()),
        IntListOrStringList::IntList(ListRef::<i64>::new([1, 2]).unwrap()),
        IntListOrStringList::StringList(ListRef::<String>::empty().unwrap()),
        IntListOrStringList::IntList(ListRef::<i64>::empty().unwrap()),
    ] {
        assert_eq!(
            round_trip_str_or_int_list(value.clone()).await.unwrap(),
            value
        );
    }
}

#[tokio::test]
async fn test_unions_round_trip_t() {
    let t = T::new(4).unwrap();
    assert_eq!(round_trip_t(&t).await.unwrap(), t);
}

#[tokio::test]
async fn test_unions_round_trip_union_container() {
    let c = UnionContainer::new(
        None,
        IntOrString::String("d".to_string()),
        5,
        Some(StringOrT::T(T::new(2).unwrap())),
    )
    .unwrap();
    assert_eq!(round_trip_union_container(c.clone()).await.unwrap(), c);
}

// SDK_PARITY_LINT(skip): the go_codegen union edges are exercised by the Go and Rust SDKs
#[tokio::test]
async fn test_unions_round_trip_int_literals() {
    // `-1 | 42` and `42 | -1` are one enum; a literal member is its value.
    for value in [Int42OrIntNeg1::IntNeg1, Int42OrIntNeg1::Int42] {
        assert_eq!(round_trip_int_literals(value.clone()).await.unwrap(), value);
    }
}

// SDK_PARITY_LINT(skip): the go_codegen union edges are exercised by the Go and Rust SDKs
#[tokio::test]
async fn test_unions_round_trip_bool_literals() {
    for value in [FalseOrTrue::True, FalseOrTrue::False] {
        assert_eq!(
            round_trip_bool_literals(value.clone()).await.unwrap(),
            value
        );
    }
}

// SDK_PARITY_LINT(skip): the go_codegen union edges are exercised by the Go and Rust SDKs
#[tokio::test]
async fn test_unions_round_trip_overlapping_lists() {
    // `int[] | int?[]` and `int?[] | int[]`: one enum with both members.
    for value in [
        IntListOrOptionalIntList::IntList(ListRef::<i64>::new([1, 2]).unwrap()),
        IntListOrOptionalIntList::OptionalIntList(
            ListRef::<Option<i64>>::new([Some(1), None]).unwrap(),
        ),
    ] {
        assert_eq!(
            round_trip_overlapping_lists(value.clone()).await.unwrap(),
            value
        );
    }
}
