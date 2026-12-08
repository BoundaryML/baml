//! A projection the bound does not fix (`projection.take_any<T extends
//! Source>(source: T) -> T.Item`). The SDK has a trait per BAML interface
//! (`Source`, with `type Item`) and an `impl` per implementor, so each call's
//! result has the static type of its instance: `String` for `TextSource`,
//! `i64` for `CountSource`, `Vec<i64>` for `Wrap<i64>`.

use std::marker::PhantomData;

use baml_sdk::projection::{
    CountSource, Plain, Source, TextSource, Wrap, take_any, take_any_sync, take_list_sync,
    take_pair_sync, take_pinned_sync,
};

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[test]
fn test_projection_take_any_text_source() {
    let got: String = take_any_sync(TextSource::new("text".to_string())).unwrap();
    assert_eq!(got, "text");
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[test]
fn test_projection_take_any_count_source() {
    let got: i64 = take_any_sync(CountSource::new(7)).unwrap();
    assert_eq!(got, 7);
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[tokio::test]
async fn test_projection_take_any_async() {
    let got: i64 = take_any(CountSource::new(9)).await.unwrap();
    assert_eq!(got, 9);
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[test]
fn test_projection_take_pinned() {
    let got: String = take_pinned_sync(TextSource::new("pinned".to_string())).unwrap();
    assert_eq!(got, "pinned");
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
// WAITING(library) on the native back end: the library does not resolve
// `T.Item` for a generic implementor yet (its projection table leaves out
// implementations over their own type parameters), so the native SDK refuses
// `take_any::<Wrap<i64>>` at instantiation ("the library leaves a type in it
// erased") and this test fails there until the library commit lands. It
// passes on the VM back end.
#[test]
fn test_projection_generic_implementor() {
    let got: Vec<i64> = take_any_sync(Wrap::new(vec![1, 2, 3]))
        .expect("`Wrap<i64>.Item` is `Vec<i64>` (native: waits for the library commit)");
    assert_eq!(got, vec![1, 2, 3]);
    let got: Vec<String> = take_any_sync(Wrap::new(vec!["a".to_string()])).unwrap();
    assert_eq!(got, vec!["a".to_string()]);
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[test]
fn test_projection_list() {
    let got: Vec<String> = take_list_sync(TextSource::new("x".to_string())).unwrap();
    assert_eq!(got, vec!["x".to_string(), "x".to_string()]);
    let got: Vec<i64> = take_list_sync(CountSource::new(2)).unwrap();
    assert_eq!(got, vec![2, 2]);
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
#[test]
fn test_projection_parameter() {
    let got: Vec<i64> = take_pair_sync(CountSource::new(1), 5).unwrap();
    assert_eq!(got, vec![1, 5]);
    let got: Vec<String> =
        take_pair_sync(TextSource::new("a".to_string()), "b".to_string()).unwrap();
    assert_eq!(got, vec!["a".to_string(), "b".to_string()]);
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
    assert!((&Probe::<TextSource>(PhantomData)).implements());
    assert!((&Probe::<Wrap<i64>>(PhantomData)).implements());
    let _ = Plain::new("unused".to_string());
}
