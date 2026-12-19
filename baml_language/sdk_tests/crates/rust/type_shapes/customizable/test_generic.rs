#[test]
fn test_generic_generic() {
    use baml_sdk::generics::{TOrWrapperMarker, make_wrapper_methods_sync};

    let w = make_wrapper_methods_sync("hello".to_string()).unwrap();
    assert_eq!(
        w.get_value_or_marker_sync().unwrap(),
        TOrWrapperMarker::T("hello".to_string())
    );
}

#[test]
fn test_generic_generic_wrapper_get_value() {
    use baml_sdk::generics::make_wrapper_methods_sync;

    let w = make_wrapper_methods_sync("hello".to_string()).unwrap();
    assert_eq!(w.get_value_sync().unwrap(), "hello");
}
