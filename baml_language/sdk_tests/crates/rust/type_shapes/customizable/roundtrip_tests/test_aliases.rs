//! Roundtrip coverage for `baml_sdk::aliases` — type aliases (incl. recursive).

use baml_sdk::ListRef;
use baml_sdk::aliases::{
    AliasContainer, RecList, round_trip_alias_container, round_trip_rec_list,
    round_trip_string_list,
};

#[tokio::test]
async fn test_aliases_round_trip_string_list() {
    let list = ListRef::<String>::new(["a", "b"]).unwrap();
    let got = round_trip_string_list(&list).await.unwrap();
    assert_eq!(got, list);
    assert_eq!(got.slice(0, 2).unwrap(), vec!["a", "b"]);
}

#[tokio::test]
async fn test_aliases_round_trip_rec_list() {
    // RecList = int | RecList[]: the alias names its union's enum,
    // `IntOrRecListList`, which breaks the cycle.
    assert_eq!(
        round_trip_rec_list(RecList::Int(1)).await.unwrap(),
        RecList::Int(1)
    );
    let inner = ListRef::<RecList>::new([RecList::Int(2), RecList::Int(3)]).unwrap();
    let outer = ListRef::<RecList>::new([RecList::Int(1), RecList::RecListList(inner)]).unwrap();
    let r = RecList::RecListList(outer);
    assert_eq!(round_trip_rec_list(r.clone()).await.unwrap(), r);
}

#[tokio::test]
async fn test_aliases_round_trip_alias_container() {
    let inner = ListRef::<RecList>::new([RecList::Int(2)]).unwrap();
    let outer = ListRef::<RecList>::new([RecList::Int(1), RecList::RecListList(inner)]).unwrap();
    let c = AliasContainer::new(
        ListRef::<String>::new(["x"]).unwrap(),
        RecList::RecListList(outer),
    )
    .unwrap();
    assert_eq!(round_trip_alias_container(&c).await.unwrap(), c);
}
