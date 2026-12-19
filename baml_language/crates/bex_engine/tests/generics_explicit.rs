mod common;

use std::sync::Arc;

use bex_engine::{BexEngine, BexExternalValue, EngineError, FunctionCallContextBuilder};
use common::compile_for_engine;
use sys_native::SysOpsExt;

async fn call_named(
    source: &str,
    function: &str,
    args: Vec<BexExternalValue>,
    type_args: Vec<(String, bex_external_types::WireTy)>,
) -> Result<BexExternalValue, EngineError> {
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );
    engine
        .call_function(
            function,
            args,
            FunctionCallContextBuilder::new(sys_types::CallId::next())
                .with_type_args(type_args.into_iter().collect())
                .build(),
            true,
        )
        .await
}

#[tokio::test]
async fn inbound_named_binding_threads_to_reflect() {
    let source = r#"
        function one_type_arg<T>() -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let out = call_named(
        source,
        "one_type_arg",
        vec![],
        vec![("T".to_string(), bex_external_types::WireTy::int())],
    )
    .await
    .unwrap();
    assert_eq!(out, BexExternalValue::String("int".into()));
}

#[tokio::test]
async fn inbound_missing_binding_rejected() {
    let source = r#"
        function one_type_arg<T>() -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let err = call_named(source, "one_type_arg", vec![], vec![])
        .await
        .expect_err("missing _types binding must be rejected");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "expected TypeMismatch, got {err:?}"
    );
}

#[tokio::test]
async fn inbound_instance_arg_lands_class_type_args() {
    let source = r#"
        class Box<T> { v T }
        function takes_box<T>(b: Box<T>) -> int {
            if (b is Box<T>) { 1 } else { 0 }
        }
        function main() -> int { 0 }
    "#;
    let arg = BexExternalValue::instance_generic(
        "Box",
        vec![bex_external_types::WireTy::int()],
        indexmap::IndexMap::from_iter([("v", BexExternalValue::Int(5))]),
    );
    let out = call_named(
        source,
        "takes_box",
        vec![arg],
        vec![("T".to_string(), bex_external_types::WireTy::int())],
    )
    .await
    .unwrap();
    assert_eq!(out, BexExternalValue::Int(1));
}

#[tokio::test]
async fn inbound_instance_arg_wrong_type_args_rejected() {
    let source = r#"
        class Box<T> { v T }
        function takes_box<T>(b: Box<T>) -> int { 1 }
        function main() -> int { 0 }
    "#;
    let arg = BexExternalValue::instance_generic(
        "Box",
        vec![bex_external_types::WireTy::string()],
        indexmap::IndexMap::from_iter([("v", BexExternalValue::String("hi".into()))]),
    );
    let err = call_named(
        source,
        "takes_box",
        vec![arg],
        vec![("T".to_string(), bex_external_types::WireTy::int())],
    )
    .await
    .expect_err("Box<string> arg against Box<int> param must be rejected");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "expected TypeMismatch, got {err:?}"
    );
}

#[tokio::test]
async fn inbound_instance_arg_missing_type_args_is_refused() {
    let source = r#"
        class Box<T> { v T }
        function takes_box<T>(b: Box<T>) -> int { 1 }
        function main() -> int { 0 }
    "#;
    let arg = BexExternalValue::instance(
        "Box",
        indexmap::IndexMap::from_iter([("v", BexExternalValue::Int(5))]),
    );
    let err = call_named(
        source,
        "takes_box",
        vec![arg],
        vec![("T".to_string(), bex_external_types::WireTy::int())],
    )
    .await
    .expect_err("an instance of a generic class states its type arguments");
    assert!(
        matches!(&err, EngineError::TypeMismatch { message } if message.contains("takes 1 type argument(s), 0 were stated")),
        "{err:?}"
    );
}

#[tokio::test]
async fn inbound_instance_arg_wrong_arity_rejected() {
    let source = r#"
        class Box<T> { v T }
        function takes_box<T>(b: Box<T>) -> int { 1 }
        function main() -> int { 0 }
    "#;
    let arg = BexExternalValue::instance_generic(
        "Box",
        vec![
            bex_external_types::WireTy::int(),
            bex_external_types::WireTy::int(),
        ],
        indexmap::IndexMap::from_iter([("v", BexExternalValue::Int(5))]),
    );
    let err = call_named(
        source,
        "takes_box",
        vec![arg],
        vec![("T".to_string(), bex_external_types::WireTy::int())],
    )
    .await
    .expect_err("a two-arg Box against Box<int> must be rejected");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "expected TypeMismatch, got {err:?}"
    );
}

#[tokio::test]
async fn inbound_map_is_not_an_instance_of_a_class() {
    let source = r#"
        class Box<T> { v T }
        function takes_box<T>(b: Box<T>) -> int { 1 }
        function main() -> int { 0 }
    "#;
    let fields = indexmap::IndexMap::from_iter([("v".to_string(), BexExternalValue::Int(5))]);
    let map = BexExternalValue::Map {
        key_type: bex_external_types::WireTy::string(),
        value_type: bex_external_types::WireTy::int(),
        entries: fields,
    };
    let err = call_named(
        source,
        "takes_box",
        vec![map],
        vec![("T".to_string(), bex_external_types::WireTy::int())],
    )
    .await
    .expect_err("a map is not an instance of a class");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "expected TypeMismatch, got {err:?}"
    );
}
