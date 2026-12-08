//! A function whose return type is a projection through a pinned bound
//! (`pinned_projection.take_source<T extends Source<Item = string>>(source:
//! T) -> T.Item`). The symbol pool reads `T.Item` as `string`, so the SDK
//! generates the function (it used to skip it as unknown) and it must work
//! through the bridge.

use baml_sdk::pinned_projection::{TextSource, take_source, take_source_sync};

// SDK_PARITY_LINT(skip): calls a function only Rust, Go and Python check by host call
#[test]
fn test_pinned_projection_take_source_round_trips() {
    let got = take_source_sync(TextSource::new("ok".to_string())).unwrap();
    assert_eq!(got, "ok");
}

// SDK_PARITY_LINT(skip): calls a function only Rust, Go and Python check by host call
#[tokio::test]
async fn test_pinned_projection_take_source_async_round_trips() {
    let got = take_source(TextSource::new("async".to_string()))
        .await
        .unwrap();
    assert_eq!(got, "async");
}
