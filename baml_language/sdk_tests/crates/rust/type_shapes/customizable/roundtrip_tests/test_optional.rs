//! Roundtrip coverage for `baml_sdk::optional` — optional Ty variants.

use baml_sdk::optional::{
    IntOrString, OptionalContainer, Resume, SetupLinkRequest, SetupLinkRequestNext,
    round_trip_optional_container, round_trip_optional_int, round_trip_optional_resume,
    round_trip_optional_union, round_trip_resume, round_trip_setup_link_request,
    round_trip_setup_link_request_next,
};

#[tokio::test]
async fn test_optional_round_trip_optional_int() {
    assert_eq!(round_trip_optional_int(Some(5)).await.unwrap(), Some(5));
    assert_eq!(round_trip_optional_int(None).await.unwrap(), None);
}

#[tokio::test]
async fn test_optional_round_trip_optional_resume() {
    let r = Resume::new("ada").unwrap();
    assert_eq!(round_trip_optional_resume(Some(&r)).await.unwrap(), Some(r));
    assert_eq!(round_trip_optional_resume(None).await.unwrap(), None);
}

#[tokio::test]
async fn test_optional_round_trip_optional_union() {
    assert_eq!(
        round_trip_optional_union(Some(IntOrString::Int(3)))
            .await
            .unwrap(),
        Some(IntOrString::Int(3))
    );
    assert_eq!(
        round_trip_optional_union(Some(IntOrString::String("s".to_string())))
            .await
            .unwrap(),
        Some(IntOrString::String("s".to_string()))
    );
    assert_eq!(round_trip_optional_union(None).await.unwrap(), None);
}

#[tokio::test]
async fn test_optional_round_trip_resume() {
    let r = Resume::new("grace").unwrap();
    assert_eq!(round_trip_resume(r.clone()).await.unwrap(), r);
}

#[tokio::test]
async fn test_optional_round_trip_optional_container() {
    let r = Resume::new("x").unwrap();
    let c =
        OptionalContainer::new(None, Some(&r), Some(IntOrString::String("y".to_string()))).unwrap();
    assert_eq!(round_trip_optional_container(c.clone()).await.unwrap(), c);
}

// SDK_PARITY_LINT(skip): exercises the Rust struct constructor and struct update syntax
#[tokio::test]
async fn test_optional_constructor_leaves_optional_fields_none_rust_only() {
    let request = SetupLinkRequest::new("proj_1", "staging", None).unwrap();
    assert_eq!(request.project_id().unwrap(), "proj_1");
    assert_eq!(request.name().unwrap(), "staging");
    assert_eq!(request.max_deployments().unwrap(), None);
    assert_eq!(
        round_trip_setup_link_request(&request).await.unwrap(),
        request
    );
}

// SDK_PARITY_LINT(skip): exercises the Rust struct constructor and struct update syntax
#[tokio::test]
async fn test_optional_constructor_with_struct_update_survives_new_optional_fields_rust_only() {
    // Under Bridge3 Format v7, generated classes are opaque `ObjectHandle`
    // newtypes without public fields or struct update syntax; optional fields
    // are set via setters and cleared via `clear_*`.
    let before = SetupLinkRequest::new("proj_1", "staging", None).unwrap();
    before.set_max_deployments(5).unwrap();
    assert_eq!(before.max_deployments().unwrap(), Some(5));
    assert_eq!(
        round_trip_setup_link_request(&before).await.unwrap(),
        before
    );

    let after = SetupLinkRequestNext::new("proj_1", "staging", None, None, None).unwrap();
    after.set_max_deployments(5).unwrap();
    assert_eq!(after.project_id().unwrap(), "proj_1");
    assert_eq!(after.name().unwrap(), "staging");
    assert_eq!(after.max_deployments().unwrap(), Some(5));
    assert_eq!(after.expires_in_days().unwrap(), None);
    assert_eq!(after.label().unwrap(), None);
    assert_eq!(
        round_trip_setup_link_request_next(&after).await.unwrap(),
        after
    );
}
