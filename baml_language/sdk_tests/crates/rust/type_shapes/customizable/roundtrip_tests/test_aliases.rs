use baml_sdk::aliases::round_trip_string_list_sync;

#[test]
fn test_aliases_round_trip_string_list() {
    assert_eq!(
        round_trip_string_list_sync(vec!["a".to_string(), "b".to_string()]).unwrap(),
        vec!["a".to_string(), "b".to_string()]
    );
}

#[test]
fn test_aliases_round_trip_rec_list() {
}

#[test]
fn test_aliases_round_trip_alias_container() {
}
