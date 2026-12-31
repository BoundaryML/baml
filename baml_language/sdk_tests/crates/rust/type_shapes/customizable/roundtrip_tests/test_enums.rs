//! Roundtrip coverage for `baml_sdk::enums` — enums + EnumVariant-as-type.

use baml_sdk::enums::{
    Enums, Sentiment, pick_positive, pick_sentiment, round_trip_enums, round_trip_sentiment,
    round_trip_sentiment_positive,
};

#[tokio::test]
async fn test_enums_pick_sentiment() {
    assert_eq!(pick_sentiment(true).await.unwrap(), Sentiment::Positive);
    assert_eq!(pick_sentiment(false).await.unwrap(), Sentiment::Negative);
}

#[tokio::test]
async fn test_enums_pick_positive() {
    assert_eq!(pick_positive().await.unwrap(), Sentiment::Positive);
}

#[tokio::test]
async fn test_enums_round_trip_sentiment() {
    assert_eq!(
        round_trip_sentiment(Sentiment::Negative).await.unwrap(),
        Sentiment::Negative
    );
}

#[tokio::test]
async fn test_enums_round_trip_sentiment_positive() {
    // EnumVariant-as-type: the variant tag is dropped during TIR→codegen,
    // so the Rust type is just `Sentiment`.
    assert_eq!(
        round_trip_sentiment_positive(Sentiment::Positive)
            .await
            .unwrap(),
        Sentiment::Positive
    );
}

#[tokio::test]
async fn test_enums_round_trip_enums() {
    let e = Enums {
        bare_enum: Sentiment::Positive,
        variant_as_type: Sentiment::Positive,
    };
    assert_eq!(round_trip_enums(e.clone()).await.unwrap(), e);
}
