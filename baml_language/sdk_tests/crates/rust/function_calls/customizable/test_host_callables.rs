use baml_sdk::host_callable_tests::{
    Person, ValidationError, call_callback_with_optional_args_all_set_sync,
    call_callback_with_optional_args_all_unset_sync,
    call_callback_with_optional_args_partially_set_sync, call_int_callback_sync,
    call_repeatedly_sync, call_throwing_void_callback_sync, call_void_callback_sync,
    call_void_callback_three_args_sync, call_void_callback_two_args_sync, call_with_callback_sync,
    call_with_class_callback_sync, call_with_throwing_sync, call_with_two_args_sync,
    call_with_typed_throws_propagating_sync, call_with_typed_throws_sync, hof_sync,
    make_adder_sync, make_counter_sync, make_pair_builder_sync, make_void_callback_sync,
    make_void_forwarder_sync, two_cbs_sync,
};

#[derive(Debug, Clone, PartialEq)]
struct ValueError(String);

impl std::fmt::Display for ValueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ValueError {}

#[derive(Debug, Clone, PartialEq)]
struct KeyError(String);

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for KeyError {}

#[test]
fn test_host_callables_simple_sync_callable_returns_string() {
    let cb = |x: i64| format!("got {x}");

    let result = call_with_callback_sync(cb, 5).unwrap();
    assert_eq!(result, "got 5");
}

#[test]
fn test_host_callables_two_arg_callable_unpacks_positional_args() {
    let cb = |x: i64, prefix: String| format!("{prefix}:{x}");

    let result = call_with_two_args_sync(cb, 7, "answer".to_string()).unwrap();
    assert_eq!(result, "answer:7");
}

#[test]
fn test_host_callables_int_return_callable_round_trip() {
    let cb = |x: i64| x * 2;

    let result = call_int_callback_sync(cb, 21).unwrap();
    assert_eq!(result, 42);
}

#[test]
fn test_baml_closure_is_a_native_callable_with_host_language_arguments() {
    let add_ten = make_adder_sync(10).unwrap();
    assert_eq!(add_ten.call_sync((5,)).unwrap(), 15);
    assert_eq!(add_ten.call_sync((7,)).unwrap(), 17);
}

#[test]
fn test_baml_closure_decodes_multiple_args_and_structured_return_values() {
    let build = make_pair_builder_sync(30).unwrap();
    assert_eq!(
        build.call_sync((12, "Ada".to_string())).unwrap(),
        Person {
            name: "Ada".to_string(),
            age: 42,
        }
    );
    assert_eq!(
        build.call_sync((5, "Grace".to_string())).unwrap(),
        Person {
            name: "Grace".to_string(),
            age: 35,
        }
    );
}

#[test]
fn test_baml_closure_is_reusable_and_retains_mutable_captures() {
    let next_value = make_counter_sync(40).unwrap();
    assert_eq!(next_value.call_sync(()).unwrap(), 41);
    assert_eq!(next_value.call_sync(()).unwrap(), 42);
}

#[test]
fn test_host_callable_hof_receives_a_baml_closure() {
    let cb = |f: baml_sdk::baml_bridge::BamlFunction<(i64,), i64, std::convert::Infallible>| {
        let first = f
            .call_sync((41,))
            .expect("the BAML closure computes `x + 1`");
        let second = f.call_sync((1,)).expect("the BAML closure is reusable");
        first * 100 + second * 2
    };
    assert_eq!(hof_sync(cb).unwrap(), 4204);
}

#[test]
fn test_host_callable_two_cbs_callbacks_named_f_and_f_returns_both_run() {
    let result = two_cbs_sync(|x: i64| x * 10, |x: i64| x * 100).unwrap();
    assert_eq!(result, 210);
}

#[test]
fn test_host_callable_void_signatures() {
    use std::sync::{Arc, Mutex};

    let seen = Arc::new(Mutex::new(Vec::<String>::new()));

    let one = {
        let seen = Arc::clone(&seen);
        move |value: i64| seen.lock().unwrap().push(format!("{value}"))
    };
    assert_eq!(call_void_callback_sync(one, 1).unwrap(), 1);

    let two = {
        let seen = Arc::clone(&seen);
        move |value: i64, label: String| seen.lock().unwrap().push(format!("{value}:{label}"))
    };
    assert_eq!(
        call_void_callback_two_args_sync(two, 2, "two".to_string()).unwrap(),
        2
    );

    let three = {
        let seen = Arc::clone(&seen);
        move |value: i64, label: String, flag: bool| {
            seen.lock().unwrap().push(format!("{value}:{label}:{flag}"));
        }
    };
    assert_eq!(
        call_void_callback_three_args_sync(three, 3, "three".to_string(), true).unwrap(),
        3
    );

    call_throwing_void_callback_sync(|_value: i64| -> Result<(), ValueError> { Ok(()) }, 4)
        .unwrap();
    let raised = ValueError("void failed".to_string());
    let failing = {
        let raised = raised.clone();
        move |_value: i64| -> Result<(), ValueError> { Err(raised.clone()) }
    };
    let err = call_throwing_void_callback_sync(failing, 4).unwrap_err();
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = err else {
        panic!("expected the callback's error, got {err}");
    };
    assert_eq!(value.downcast_ref::<ValueError>(), Some(&raised));

    make_void_callback_sync().unwrap().call_sync(()).unwrap();

    let forwarded = {
        let seen = Arc::clone(&seen);
        move |value: i64, label: String| -> Result<(), ValueError> {
            seen.lock().unwrap().push(format!("{value}:{label}"));
            Ok(())
        }
    };
    let forward = make_void_forwarder_sync(forwarded).unwrap();
    forward.call_sync((5, "five".to_string())).unwrap();
    forward.call_sync((6, "six".to_string())).unwrap();

    assert_eq!(
        *seen.lock().unwrap(),
        ["1", "2:two", "3:three:true", "5:five", "6:six"]
    );
}

#[test]
fn test_host_callables_throwing_callable_round_trips_original_python_exception() {
    let raised = ValueError("nope".to_string());

    let cb = {
        let raised = raised.clone();
        move |_x: i64| -> Result<String, ValueError> { Err(raised.clone()) }
    };

    let err =
        call_with_callback_sync(cb, 1).expect_err("the host throw must surface to the caller");
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = err else {
        panic!("expected the opaque host throw as a HostCallable, got {err}");
    };
    let original = value
        .downcast_ref::<ValueError>()
        .expect("the original host error must round-trip");
    assert_eq!(original, &raised);
    assert_eq!(original.to_string(), "nope");
}

#[test]
fn test_host_callables_throwing_callable_keyerror_round_trips_with_identity() {
    let raised = KeyError("missing".to_string());

    let cb = {
        let raised = raised.clone();
        move |_x: i64| -> Result<String, KeyError> { Err(raised.clone()) }
    };

    let err =
        call_with_callback_sync(cb, 1).expect_err("the host throw must surface to the caller");
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = err else {
        panic!("expected the opaque host throw, got {err}");
    };
    assert_eq!(value.downcast_ref::<KeyError>(), Some(&raised));
}

#[test]
fn test_host_callables_throwing_callable_custom_python_exception_round_trips_with_identity() {
    #[derive(Debug, Clone, PartialEq)]
    struct MyDomainError {
        message: String,
        code: i64,
    }

    impl std::fmt::Display for MyDomainError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.message)
        }
    }

    impl std::error::Error for MyDomainError {}

    let raised = MyDomainError {
        message: "custom domain failure".to_string(),
        code: 42,
    };

    let cb = {
        let raised = raised.clone();
        move |_x: i64| -> Result<String, MyDomainError> { Err(raised.clone()) }
    };

    let err =
        call_with_callback_sync(cb, 1).expect_err("the host throw must surface to the caller");
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = err else {
        panic!("expected the opaque host throw, got {err}");
    };
    let original = value
        .downcast_ref::<MyDomainError>()
        .expect("the original host error must round-trip");
    assert_eq!(original, &raised);
    assert_eq!(original.code, 42);
}

#[test]
fn test_host_callables_throwing_callable_bamlerror_wrapping_codegenned_class_is_caught_in_baml() {
    let cb = |_x: i64| -> Result<String, ValidationError> {
        Err(ValidationError {
            code: 4,
            message: "bad shape".to_string(),
            fields: vec![
                "name".to_string(),
                "age".to_string(),
                "email".to_string(),
                "phone".to_string(),
            ],
        })
    };

    let result = call_with_typed_throws_sync(cb, 1).unwrap();
    assert_eq!(result, "caught: bad shape");
}

#[test]
fn test_host_callables_throwing_callable_bamlerror_propagates_back_with_typed_fields() {
    let raised = ValidationError {
        code: 7,
        message: "propagated through".to_string(),
        fields: vec!["x".to_string(), "y".to_string()],
    };

    let cb = {
        let raised = raised.clone();
        move |_x: i64| -> Result<String, ValidationError> { Err(raised.clone()) }
    };

    let err = call_with_typed_throws_propagating_sync(cb, 1)
        .expect_err("the uncaught typed throw must propagate to the caller");
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = err else {
        panic!("expected the typed throw, got {err}");
    };
    assert_eq!(value.code, 7);
    assert_eq!(value.message, "propagated through");
    assert_eq!(value.fields, ["x", "y"]);
}

#[test]
fn test_host_callables_throwing_async_callable_round_trips_original_python_exception() {
    let raised = ValueError("async nope".to_string());

    let cb = {
        let raised = raised.clone();
        move |_x: i64| {
            let raised = raised.clone();
            async move { Err::<String, ValueError>(raised) }
        }
    };

    let err =
        call_with_callback_sync(cb, 1).expect_err("the host throw must surface to the caller");
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = err else {
        panic!("expected the opaque host throw, got {err}");
    };
    assert_eq!(value.downcast_ref::<ValueError>(), Some(&raised));
}

#[test]
fn test_host_callables_multiple_throws_in_flight_do_not_collide_in_registry() {
    let raised_first = ValueError("first".to_string());
    let raised_second = ValueError("second".to_string());

    let cb_first = {
        let raised = raised_first.clone();
        move |_x: i64| -> Result<String, ValueError> { Err(raised.clone()) }
    };
    let cb_second = {
        let raised = raised_second.clone();
        move |_x: i64| -> Result<String, ValueError> { Err(raised.clone()) }
    };

    let err_first = call_with_callback_sync(cb_first, 1)
        .expect_err("the host throw must surface to the caller");
    let err_second = call_with_callback_sync(cb_second, 2)
        .expect_err("the host throw must surface to the caller");
    let (
        baml_sdk::baml_bridge::Error::Thrown { value: first, .. },
        baml_sdk::baml_bridge::Error::Thrown { value: second, .. },
    ) = (err_first, err_second)
    else {
        panic!("expected both opaque host throws");
    };
    assert_eq!(first.downcast_ref::<ValueError>(), Some(&raised_first));
    assert_eq!(second.downcast_ref::<ValueError>(), Some(&raised_second));
    assert_ne!(
        first.downcast_ref::<ValueError>(),
        second.downcast_ref::<ValueError>()
    );
}

#[test]
#[ignore = "host-callable release fires only when the engine GCs the Object::HostClosure on its heap; one BAML call rarely triggers the GC heuristic, so for now the callable leaks until the engine collects."]
fn test_host_callables_release_fires_on_drop_of_callable() {
    let state = std::sync::Arc::new(());
    let wr = std::sync::Arc::downgrade(&state);
    let cb = move |x: i64| {
        let _ = &state;
        x.to_string()
    };
    let result = call_with_callback_sync(cb, 3).unwrap();
    assert_eq!(result, "3");
    assert!(
        wr.upgrade().is_none(),
        "host callable should be released after BAML drops it"
    );
}

#[test]
fn test_host_callables_lambda_round_trip() {
    let result = call_with_callback_sync(|x: i64| format!("lambda-{x}"), 99).unwrap();
    assert_eq!(result, "lambda-99");
}

#[test]
fn test_host_callables_async_callable_runs_to_completion() {
    let cb = |x: i64| async move {
        std::future::ready(()).await;
        format!("async-{x}")
    };

    let result = call_with_callback_sync(cb, 4).unwrap();
    assert_eq!(result, "async-4");
}

#[test]
fn test_host_callables_multiple_callable_keys_are_distinct() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    let counter_a = Arc::new(AtomicI64::new(0));
    let counter_b = Arc::new(AtomicI64::new(0));

    let cb_a = {
        let counter = Arc::clone(&counter_a);
        move |x: i64| {
            counter.fetch_add(1, Ordering::SeqCst);
            format!("a:{x}")
        }
    };
    let cb_b = {
        let counter = Arc::clone(&counter_b);
        move |x: i64| {
            counter.fetch_add(1, Ordering::SeqCst);
            format!("b:{x}")
        }
    };

    assert_eq!(call_with_callback_sync(cb_a, 1).unwrap(), "a:1");
    assert_eq!(call_with_callback_sync(cb_b, 2).unwrap(), "b:2");
    assert_eq!(counter_a.load(Ordering::SeqCst), 1);
    assert_eq!(counter_b.load(Ordering::SeqCst), 1);
}

#[test]
fn test_host_callables_class_callback_round_trips_pydantic_model() {
    let cb = |p: Person| format!("{} is {}", p.name, p.age);

    let person = Person {
        name: "Ada".to_string(),
        age: 37,
    };
    let result = call_with_class_callback_sync(cb, person).unwrap();
    assert_eq!(result, "Ada is 37");
}

#[test]
fn test_host_callables_call_repeatedly_invokes_callback_n_times() {
    use std::sync::{Arc, Mutex};

    let invocations = Arc::new(Mutex::new(Vec::<i64>::new()));
    let cb = {
        let invocations = Arc::clone(&invocations);
        move |x: i64| {
            invocations.lock().unwrap().push(x);
            format!("item-{x}")
        }
    };

    let results = call_repeatedly_sync(cb, 5).unwrap();
    assert_eq!(
        results,
        (0..5).map(|i| format!("item-{i}")).collect::<Vec<_>>()
    );
    assert_eq!(*invocations.lock().unwrap(), (0..5).collect::<Vec<i64>>());
}

#[test]
fn test_host_callables_call_repeatedly_with_zero_n_returns_empty_list() {
    use std::sync::{Arc, Mutex};

    let invocations = Arc::new(Mutex::new(Vec::<i64>::new()));
    let cb = {
        let invocations = Arc::clone(&invocations);
        move |x: i64| {
            invocations.lock().unwrap().push(x);
            String::new()
        }
    };

    let results = call_repeatedly_sync(cb, 0).unwrap();
    assert_eq!(results, Vec::<String>::new());
    assert_eq!(*invocations.lock().unwrap(), Vec::<i64>::new());
}

#[test]
fn test_host_callables_call_with_throwing_in_baml_catches_host_callable_error() {

    #[derive(Debug)]
    struct RuntimeError(String);

    impl std::fmt::Display for RuntimeError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.0)
        }
    }

    impl std::error::Error for RuntimeError {}

    let cb = |_x: i64| -> Result<String, RuntimeError> {
        Err(RuntimeError("boom from host".to_string()))
    };

    let result = call_with_throwing_sync(cb, 1).unwrap();
    assert!(
        result.starts_with("caught:") && result.contains("RuntimeError"),
        "{result}"
    );
}

fn optional_args_cb(x: i64, y: Option<i64>, z: Option<i64>) -> i64 {
    x * 100 + y.unwrap_or(8) * 10 + z.unwrap_or(9)
}

#[test]
fn test_host_callables_optional_args_all_unset_apply_host_defaults() {
    assert_eq!(
        call_callback_with_optional_args_all_unset_sync(optional_args_cb, 5).unwrap(),
        [589]
    );
}

#[test]
fn test_host_callables_optional_args_partially_set_deliver_by_name() {
    assert_eq!(
        call_callback_with_optional_args_partially_set_sync(optional_args_cb, 5).unwrap(),
        [529, 583]
    );
}

#[test]
fn test_host_callables_optional_args_all_set_deliver_both() {
    assert_eq!(
        call_callback_with_optional_args_all_set_sync(optional_args_cb, 5).unwrap(),
        [523]
    );
}
