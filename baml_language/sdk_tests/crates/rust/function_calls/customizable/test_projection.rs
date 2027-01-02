//! A projection the bound does not fix (`projection.take_any<T extends
//! Source>(source: T) -> T.Item`). The SDK has a trait per BAML interface
//! (`Source`, with `type Item`) and an `impl` per implementor, so each call's
//! result has the static type of its instance: `String` for `TextSource`,
//! `i64` for `CountSource`, `Vec<i64>` for `Wrap<i64>`.

use std::marker::PhantomData;

use baml_sdk::ListRef;
use baml_sdk::projection::{
    CountSource, Plain, Source, TextSource, Wrap, take_any, take_list, take_pair, take_pinned,
};

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[tokio::test]
async fn test_projection_take_any_text_source() {
    let got: String = take_any(TextSource::new("text").unwrap()).await.unwrap();
    assert_eq!(got, "text");
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[tokio::test]
async fn test_projection_take_any_count_source() {
    let got: i64 = take_any(CountSource::new(7).unwrap()).await.unwrap();
    assert_eq!(got, 7);
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[tokio::test]
async fn test_projection_take_any_async() {
    let got: i64 = take_any(CountSource::new(9).unwrap()).await.unwrap();
    assert_eq!(got, 9);
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[tokio::test]
async fn test_projection_take_pinned() {
    let got: String = take_pinned(TextSource::new("pinned").unwrap())
        .await
        .unwrap();
    assert_eq!(got, "pinned");
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[tokio::test]
async fn test_projection_generic_implementor() {
    let got: ListRef<i64> = take_any(Wrap::new(ListRef::new([1, 2, 3]).unwrap()).unwrap())
        .await
        .unwrap();
    assert_eq!(got.slice(0, 3).unwrap(), vec![1, 2, 3]);
    let got: ListRef<String> = take_any(Wrap::new(ListRef::new(["a"]).unwrap()).unwrap())
        .await
        .unwrap();
    assert_eq!(got.slice(0, 1).unwrap(), vec!["a".to_string()]);
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[tokio::test]
async fn test_projection_list() {
    let got: ListRef<String> = take_list(TextSource::new("x").unwrap()).await.unwrap();
    assert_eq!(
        got.slice(0, 2).unwrap(),
        vec!["x".to_string(), "x".to_string()]
    );
    let got: ListRef<i64> = take_list(CountSource::new(2).unwrap()).await.unwrap();
    assert_eq!(got.slice(0, 2).unwrap(), vec![2, 2]);
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[tokio::test]
async fn test_projection_parameter() {
    let got: ListRef<i64> = take_pair(CountSource::new(1).unwrap(), 5).await.unwrap();
    assert_eq!(got.slice(0, 2).unwrap(), vec![1, 5]);
    let got: ListRef<String> = take_pair(TextSource::new("a").unwrap(), "b".to_string())
        .await
        .unwrap();
    assert_eq!(
        got.slice(0, 2).unwrap(),
        vec!["a".to_string(), "b".to_string()]
    );
}

/// Whether `T` implements `Source`, read without requiring it (autoref:
/// the `&Probe` impl applies only when the bounded one does not).
struct Probe<T>(PhantomData<T>);
trait Implements {
    fn implements(&self) -> bool {
        true
    }
}
impl<T: Source> Implements for Probe<T> {}
trait DoesNotImplement {
    fn implements(&self) -> bool {
        false
    }
}
impl<T> DoesNotImplement for &Probe<T> {}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[test]
fn test_projection_broken_bound_refused() {
    // Rust refuses the call when it is compiled: `take_any_sync(Plain::new(..))`
    // does not type-check, because `Plain` has no `impl Source`. A test crate
    // cannot add one (the orphan rule), so the library's own refusal at
    // instantiation is out of a Rust host's reach.
    assert!(!(&Probe::<Plain>(PhantomData)).implements());
    #[allow(clippy::needless_borrow)]
    {
        assert!((&Probe::<TextSource>(PhantomData)).implements());
        assert!((&Probe::<Wrap<i64>>(PhantomData)).implements());
    }
    let _ = Plain::new("unused").unwrap();
}
