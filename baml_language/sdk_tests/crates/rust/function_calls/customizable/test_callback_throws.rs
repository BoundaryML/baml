use baml_sdk::baml_bridge::Error;
use baml_sdk::host_callable_tests::{
    IntOrCbError, IntOrString, callback_error_caught_sync, callback_error_replaced_sync,
    callback_error_rethrown_sync,
};

#[derive(Debug, Clone, PartialEq)]
struct Boom(String);

impl std::fmt::Display for Boom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for Boom {}

#[test]
fn test_callback_throws_caught_and_replaced_makes_the_function_infallible() {
    let cb = || Err::<i64, Boom>(Boom("boom".to_string()));
    let _: Result<i64, Error<std::convert::Infallible>> = callback_error_caught_sync(cb);
    assert_eq!(callback_error_caught_sync(cb).unwrap(), 0);
}

#[test]
fn test_callback_throws_caught_then_rethrown_value_is_the_replacement_union() {

    let err = callback_error_replaced_sync(|| 0).expect_err("throws 1");
    let Error::Thrown { value, .. } = err else {
        panic!("expected the int throw, got {err}");
    };
    assert!(matches!(*value, IntOrString::Int(1)), "{value:?}");

    let cb = || Err::<i64, Boom>(Boom("ignored".to_string()));
    let err = callback_error_replaced_sync(cb).expect_err("catch throws \"oops\"");
    let Error::Thrown { value, .. } = err else {
        panic!("expected the string throw, got {err}");
    };
    match &*value {
        IntOrString::String(s) => assert_eq!(s, "oops"),
        other => panic!("expected the string arm, got {other:?}"),
    }
}

#[test]
fn test_callback_throws_rethrown_carries_the_effect_param_into_the_error_union() {

    let err = callback_error_rethrown_sync(|| 0).expect_err("throws 1");
    let Error::Thrown { value, .. } = err else {
        panic!("expected the int throw, got {err}");
    };
    assert!(matches!(*value, IntOrCbError::Int(1)), "{value:?}");

    let raised = Boom("re-thrown".to_string());
    let cb = {
        let raised = raised.clone();
        move || Err::<i64, Boom>(raised.clone())
    };
    let err = callback_error_rethrown_sync(cb).expect_err("catch re-throws e");
    let Error::Thrown { value, .. } = err else {
        panic!("expected the re-thrown host error, got {err}");
    };
    let IntOrCbError::CbError(host) = &*value else {
        panic!("expected the CbError arm, got {value:?}");
    };
    assert_eq!(host.downcast_ref::<Boom>(), Some(&raised));
}
