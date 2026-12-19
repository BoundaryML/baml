mod common;

use std::sync::Arc;

use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use bex_external_types::WeakHeapRef;
use common::compile_for_engine;
use sys_native::SysOpsExt;

fn registry_source() -> &'static str {
    ""
}

#[tokio::test]
async fn registry_new_copy_objects_true_returns_instance() {
    let snapshot = compile_for_engine(registry_source());
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "testing.TestCollector.new",
            vec![BexExternalValue::String("".into())],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("testing.TestCollector.new should succeed");

    match &result {
        BexExternalValue::Instance {
            class_name, fields, ..
        } => {
            assert_eq!(
                class_name, "testing.TestCollector",
                "expected class_name 'testing.TestCollector', got '{class_name}'"
            );
            assert!(
                fields.contains_key("tests"),
                "expected 'tests' field in TestCollector instance"
            );
            assert!(
                fields.contains_key("testsets"),
                "expected 'testsets' field in TestCollector instance"
            );
            assert!(
                fields.contains_key("prefix"),
                "expected 'prefix' field in TestCollector instance"
            );
        }
        other => panic!("expected Instance for testing.TestCollector.new, got: {other:?}"),
    }
}

#[tokio::test]
async fn registry_new_copy_objects_false_returns_handle() {
    let snapshot = compile_for_engine(registry_source());
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "testing.TestCollector.new",
            vec![BexExternalValue::String("".into())],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            false,
        )
        .await
        .expect("testing.TestCollector.new should succeed");

    let BexExternalValue::Handle(handle) = &result else {
        panic!(
            "expected Handle for testing.TestCollector.new with copy_objects=false, got: {result:?}"
        );
    };
    let slab_key = handle.slab_key();

    let _stats = engine.collect_garbage().await;
    assert!(
        engine.heap().resolve_handle_ptr(slab_key).is_some(),
        "handle slab key must still resolve to a live HeapPtr after GC"
    );
}
