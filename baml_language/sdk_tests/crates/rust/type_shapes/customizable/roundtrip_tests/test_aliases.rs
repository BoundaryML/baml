//! Roundtrip coverage for `baml_sdk::aliases` — type aliases (incl. recursive).

use baml_sdk::aliases::{
    AliasContainer, RecList, round_trip_alias_container_sync, round_trip_rec_list_sync,
    round_trip_string_list_sync,
};

#[test]
fn test_aliases_round_trip_string_list() {
    assert_eq!(
        round_trip_string_list_sync(vec!["a".to_string(), "b".to_string()]).unwrap(),
        vec!["a".to_string(), "b".to_string()]
    );
}

#[test]
fn test_aliases_round_trip_rec_list() {
    // RecList = int | RecList[]: the alias names its union's enum,
    // `IntOrRecListList`, which breaks the cycle.
    assert_eq!(
        round_trip_rec_list_sync(RecList::Int(1)).unwrap(),
        RecList::Int(1)
    );
    let r = RecList::RecListList(vec![
        RecList::Int(1),
        RecList::RecListList(vec![RecList::Int(2), RecList::Int(3)]),
    ]);
    assert_eq!(round_trip_rec_list_sync(r.clone()).unwrap(), r);
}

#[test]
fn test_aliases_round_trip_alias_container() {
    let c = AliasContainer {
        list_field: vec!["x".to_string()],
        rec_field: RecList::RecListList(vec![
            RecList::Int(1),
            RecList::RecListList(vec![RecList::Int(2)]),
        ]),
    };
    assert_eq!(round_trip_alias_container_sync(c.clone()).unwrap(), c);
}
