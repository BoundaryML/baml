//! Roundtrip coverage for `baml_sdk::lists` — list Ty variants.

use baml_sdk::ListRef;
use baml_sdk::lists::{
    IntOrString, ListContainer, round_trip_ints, round_trip_list_container,
    round_trip_optional_strings, round_trip_union_list,
};

#[tokio::test]
async fn test_lists_round_trip_ints() {
    let xs = ListRef::<i64>::new([1, 2, 3]).unwrap();
    let got = round_trip_ints(&xs).await.unwrap();
    assert_eq!(got, xs);
    assert_eq!(got.slice(0, 3).unwrap(), vec![1, 2, 3]);
}

#[tokio::test]
async fn test_lists_round_trip_empty_list() {
    // Regression pinned from the python encoder: an empty list used to
    // encode as an unset `list_value` oneof, which the engine read as null
    // and returned as `None`. An empty list must stay distinct from null on
    // the wire.
    let xs = ListRef::<i64>::empty().unwrap();
    let got = round_trip_ints(&xs).await.unwrap();
    assert_eq!(got, xs);
    assert_eq!(got.len().unwrap(), 0);
}

#[tokio::test]
async fn test_lists_round_trip_optional_strings() {
    let xs = ListRef::<Option<String>>::new([Some("a"), None, Some("b")]).unwrap();
    let got = round_trip_optional_strings(&xs).await.unwrap();
    assert_eq!(got, xs);
    assert_eq!(
        got.slice(0, 3).unwrap(),
        vec![Some("a".to_string()), None, Some("b".to_string())]
    );
}

#[tokio::test]
async fn test_lists_round_trip_union_list() {
    let items = vec![
        IntOrString::Int(1),
        IntOrString::String("two".to_string()),
        IntOrString::Int(3),
    ];
    let xs = ListRef::<IntOrString>::new(items.clone()).unwrap();
    let got = round_trip_union_list(&xs).await.unwrap();
    assert_eq!(got, xs);
    assert_eq!(got.slice(0, 3).unwrap(), items);
}

#[tokio::test]
async fn test_lists_round_trip_list_container() {
    let c = ListContainer::new(
        ListRef::<i64>::new([1, 2]).unwrap(),
        ListRef::<Option<String>>::new([None, Some("z")]).unwrap(),
        ListRef::<IntOrString>::new([IntOrString::Int(1), IntOrString::String("x".to_string())])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(round_trip_list_container(c.clone()).await.unwrap(), c);
}
