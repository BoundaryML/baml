//! Roundtrip coverage for `baml_sdk::literals` — literal Ty variants.
//!
//! Float literals are intentionally absent (Python `Literal` rejects
//! floats). The negative-literal-as-field case is still parser-blocked, but
//! the function-return form `return_literal_neg_one() -> -1` emits and is
//! exercised here.

// PROVISIONAL: literal types have no Rust SDK design yet. This port assumes
// they surface as their base primitive types (i64 / String / bool) in
// generated signatures and struct fields.
use baml_sdk::literals::{Flag, round_trip_flag};
use baml_sdk::literals::{
    Literals, return_literal_draft, return_literal_escaped, return_literal_false,
    return_literal_neg_one, return_literal_true, return_literal42, round_trip_literal_draft,
    round_trip_literal_escaped, round_trip_literal_false, round_trip_literal_true,
    round_trip_literal42, round_trip_literals,
};

#[tokio::test]
async fn test_literals_return_literals() {
    assert_eq!(return_literal42().await.unwrap(), 42);
    assert_eq!(return_literal_neg_one().await.unwrap(), -1);
    assert_eq!(return_literal_draft().await.unwrap(), "draft");
    assert_eq!(return_literal_escaped().await.unwrap(), "has \"quotes\"");
    assert!(return_literal_true().await.unwrap());
    assert!(!return_literal_false().await.unwrap());
}

#[tokio::test]
async fn test_literals_round_trip_literal42() {
    assert_eq!(round_trip_literal42(42).await.unwrap(), 42);
}

#[tokio::test]
async fn test_literals_round_trip_literal_draft() {
    assert_eq!(
        round_trip_literal_draft("draft".to_string()).await.unwrap(),
        "draft"
    );
}

#[tokio::test]
async fn test_literals_round_trip_literal_escaped() {
    assert_eq!(
        round_trip_literal_escaped("has \"quotes\"".to_string())
            .await
            .unwrap(),
        "has \"quotes\""
    );
}

#[tokio::test]
async fn test_literals_round_trip_literal_true() {
    assert!(round_trip_literal_true(true).await.unwrap());
}

#[tokio::test]
async fn test_literals_round_trip_literal_false() {
    assert!(!round_trip_literal_false(false).await.unwrap());
}

#[tokio::test]
async fn test_literals_round_trip_literals() {
    let lit = Literals {
        literal_42: 42,
        literal_draft: "draft".to_string(),
        literal_escaped: "has \"quotes\"".to_string(),
        literal_true: true,
        literal_false: false,
    };
    assert_eq!(round_trip_literals(lit.clone()).await.unwrap(), lit);
}

#[tokio::test]
async fn test_literals_round_trip_flag_mixed_literal_union() {
    // `type Flag = "active" | 1 | true`: a union of literals of three kinds,
    // each member a unit variant named by its value.
    for value in [Flag::Active, Flag::Int1, Flag::True] {
        assert_eq!(round_trip_flag(value.clone()).await.unwrap(), value);
    }
}
