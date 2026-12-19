mod common;

use std::sync::Arc;

use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use common::compile_for_engine;
use sys_native::SysOpsExt;

#[tokio::test]
async fn test_handle_prevents_gc_collection() {
    let source = r#"
        function return_string() -> string {
            "hello world"
        }
        function echo_string(s: string) -> string {
            s
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .unwrap(),
    );

    let result = engine
        .call_function(
            "return_string",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();
    assert!(
        matches!(result, BexExternalValue::String(_)),
        "Expected String, got {result:?}"
    );

    let _stats = engine.collect_garbage().await;

    assert_eq!(
        result.clone(),
        BexExternalValue::String("hello world".to_string().into())
    );

    let echoed = engine
        .call_function(
            "echo_string",
            vec![result],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();
    assert_eq!(
        echoed,
        BexExternalValue::String("hello world".to_string().into()),
        "Engine must round-trip the string correctly after GC"
    );
}

#[tokio::test]
async fn test_array_preserved_through_gc() {
    let source = r#"
        function return_array() -> string[] {
            let items = ["a", "b", "c", "d", "e"];
            items
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .unwrap(),
    );

    let result = engine
        .call_function(
            "return_array",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();
    assert!(
        matches!(result, BexExternalValue::Array { .. }),
        "Expected Array, got {result:?}"
    );

    let _stats = engine.collect_garbage().await;

    match result {
        BexExternalValue::Array { items, .. } => {
            assert_eq!(items.len(), 5);
            assert_eq!(items[0], BexExternalValue::String("a".to_string().into()));
            assert_eq!(items[4], BexExternalValue::String("e".to_string().into()));
        }
        other => panic!("Expected array, got: {other:?}"),
    }
}

#[tokio::test]
async fn test_gc_updates_forwarding_pointers() {
    let source = r#"
        function create_objects() -> string[] {
            let a = "first";
            let b = "second";
            let c = "third";
            let arr = [a, b, c];
            arr
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .unwrap(),
    );

    let result = engine
        .call_function(
            "create_objects",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();

    for _ in 0..3 {
        let _stats = engine.collect_garbage().await;
    }

    match result {
        BexExternalValue::Array { items, .. } => {
            assert_eq!(items.len(), 3);
            assert_eq!(
                items[0],
                BexExternalValue::String("first".to_string().into())
            );
            assert_eq!(
                items[1],
                BexExternalValue::String("second".to_string().into())
            );
            assert_eq!(
                items[2],
                BexExternalValue::String("third".to_string().into())
            );
        }
        other => panic!("Expected array, got: {other:?}"),
    }
}

#[tokio::test]
async fn test_multiple_handles_survive_gc() {
    let source = r#"
        function make_string(s: string) -> string {
            s
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .unwrap(),
    );

    let h1 = engine
        .call_function(
            "make_string",
            vec!["hello".into()],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();
    let h2 = engine
        .call_function(
            "make_string",
            vec!["world".into()],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();
    let h3 = engine
        .call_function(
            "make_string",
            vec!["test".into()],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();

    let _stats = engine.collect_garbage().await;

    assert_eq!(h1, BexExternalValue::String("hello".to_string().into()));
    assert_eq!(h2, BexExternalValue::String("world".to_string().into()));
    assert_eq!(h3, BexExternalValue::String("test".to_string().into()));
}

#[tokio::test]
async fn test_gc_with_nested_class_instances() {
    let source = r#"
        class Inner {
            value int
        }
        class Outer {
            inner Inner
            name string
        }
        function make_nested() -> Outer {
            Outer { inner: Inner { value: 42 }, name: "outer" }
        }
        function get_inner_value(o: Outer) -> int {
            o.inner.value
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = std::sync::Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .unwrap(),
    );

    let outer = engine
        .call_function(
            "user.make_nested",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();

    let _stats = engine.collect_garbage().await;

    let result = engine
        .call_function(
            "user.get_inner_value",
            vec![outer],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();

    assert_eq!(result, BexExternalValue::Int(42));
}

#[tokio::test]
async fn test_gc_with_enum_variant_round_trip() {
    let source = r#"
        enum Color {
            Red
            Green
            Blue
        }
        function make_color() -> Color {
            Color.Green
        }
        function echo_color(c: Color) -> Color {
            c
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = std::sync::Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .unwrap(),
    );

    let color = engine
        .call_function(
            "user.make_color",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();

    let _stats = engine.collect_garbage().await;

    let echoed = engine
        .call_function(
            "user.echo_color",
            vec![color.clone()],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap();

    assert_eq!(echoed, color);
}
