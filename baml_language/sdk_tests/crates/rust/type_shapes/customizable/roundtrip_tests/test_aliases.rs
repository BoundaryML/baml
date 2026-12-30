//! Roundtrip coverage for `baml_sdk::aliases` — type aliases (incl. recursive).

use baml_sdk::aliases::{
    AliasContainer, RecList, round_trip_alias_container, round_trip_rec_list,
    round_trip_string_list,
};

#[tokio::test]
async fn test_aliases_round_trip_string_list() {
    assert_eq!(
        round_trip_string_list(vec!["a".to_string(), "b".to_string()])
            .await
            .unwrap(),
        vec!["a".to_string(), "b".to_string()]
    );
}

#[tokio::test]
async fn test_aliases_round_trip_rec_list() {
    // RecList = int | RecList[]: the alias names its union's enum,
    // `IntOrRecListList`, which breaks the cycle.
    assert_eq!(
        round_trip_rec_list(RecList::Int(1)).await.unwrap(),
        RecList::Int(1)
    );
    let r = RecList::RecListList(vec![
        RecList::Int(1),
        RecList::RecListList(vec![RecList::Int(2), RecList::Int(3)]),
    ]);
    assert_eq!(round_trip_rec_list(r.clone()).await.unwrap(), r);
}

#[tokio::test]
async fn test_aliases_round_trip_alias_container() {
    let c = AliasContainer {
        list_field: vec!["x".to_string()],
        rec_field: RecList::RecListList(vec![
            RecList::Int(1),
            RecList::RecListList(vec![RecList::Int(2)]),
        ]),
    };
    assert_eq!(round_trip_alias_container(c.clone()).await.unwrap(), c);
}
