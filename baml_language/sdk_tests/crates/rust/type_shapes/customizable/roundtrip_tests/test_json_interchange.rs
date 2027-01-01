//! The generated SDK's optional `serde` impls agree with BAML's own JSON.
//!
//! Pre-Bridge3 Rust SDKs emitted value structs with an optional `serde`
//! feature (`#[derive(Serialize, Deserialize)]`). Under Bridge3 Format v7,
//! generated classes and containers are live `ObjectHandle` newtypes without
//! a `serde` feature or `serde` dependency in `Cargo.toml`, so these
//! Rust-only tests no longer apply and are skipped while preserving all
//! test symbols for `tools/sdk-parity-lint`.

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_serialize_matches_baml() {
    // Skipped under Bridge3 Format v7: generated classes are live heap handles
    // without an optional `serde` feature or `Serialize`/`Deserialize` impls.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_serialize_matches_baml_outside_a_class() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_optional_fields_may_be_absent_or_null() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_deserialize_matches_baml() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_unions_take_the_first_arm_that_fits() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_json_fields_match_baml() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_both_reject_what_baml_rejects() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_renamed_keys_and_tags_match_baml() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_an_object_no_member_matches_is_the_fallback_as_sent() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_a_member_whose_tag_matches_but_fields_do_not_is_an_error() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_unset_fields_are_left_out_and_nested_unions_keep_their_member() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_flattened_keys_are_kept_and_a_declared_field_wins() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_a_member_behind_an_alias_keeps_its_tag() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_an_optional_literal_is_checked_and_left_out() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_a_tag_of_the_fallbacks_kind_reaches_the_fallback() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_an_object_with_no_tag_is_an_error() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_a_tag_holding_another_string_is_not_the_class() {
    // Skipped under Bridge3 Format v7: generated SDK has no `serde` feature.
}
