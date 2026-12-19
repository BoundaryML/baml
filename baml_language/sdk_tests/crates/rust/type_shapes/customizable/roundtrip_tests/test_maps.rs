use baml_sdk::baml_bridge::Map;
use baml_sdk::maps::{
    Resume, Sentiment, round_trip_list_valued_map_sync, round_trip_resume_sync,
    round_trip_sentiment_sync, round_trip_simple_map_sync,
};

#[test]
fn test_maps_round_trip_simple_map() {
    let m = Map::from([("a".to_string(), 1), ("b".to_string(), 2)]);
    assert_eq!(round_trip_simple_map_sync(m.clone()).unwrap(), m);
}

#[test]
fn test_maps_round_trip_list_valued_map() {
    let m = Map::from([("k".to_string(), vec![1, 2])]);
    assert_eq!(round_trip_list_valued_map_sync(m.clone()).unwrap(), m);
}

#[test]
fn test_maps_round_trip_sentiment() {
    assert_eq!(
        round_trip_sentiment_sync(Sentiment::Positive).unwrap(),
        Sentiment::Positive
    );
}

#[test]
fn test_maps_round_trip_resume() {
    let r = Resume {
        name: "n".to_string(),
    };
    assert_eq!(round_trip_resume_sync(r.clone()).unwrap(), r);
}
