mod common;

use std::sync::Arc;

use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use common::compile_for_engine;
use sys_native::SysOpsExt;

fn make_engine(source: &str) -> Arc<BexEngine> {
    let snapshot = compile_for_engine(source);
    Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    )
}

async fn call_main(engine: &Arc<BexEngine>) -> BexExternalValue {
    engine
        .call_function(
            "main",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("call should succeed")
}

#[tokio::test]
async fn active_futures_drains_after_awaited_sleep() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            42
        }
    "#;

    let engine = make_engine(source);
    assert_eq!(engine.active_future_count().await, 0);

    let result = call_main(&engine).await;
    assert_eq!(result, BexExternalValue::Int(42));
    assert_eq!(engine.active_future_count().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn future_state_race_under_multithread_stress() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            1
        }
    "#;

    let engine = make_engine(source);

    let mut handles = Vec::new();
    for _ in 0..32 {
        let engine = Arc::clone(&engine);
        handles.push(tokio::spawn(async move { call_main(&engine).await }));
    }
    for handle in handles {
        let value = handle.await.expect("task should not panic");
        assert_eq!(value, BexExternalValue::Int(1));
    }

    assert_eq!(engine.active_future_count().await, 0);
}

#[tokio::test]
async fn active_futures_drains_across_concurrent_calls() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            7
        }
    "#;

    let engine = make_engine(source);

    let mut handles = Vec::new();
    for _ in 0..8 {
        let engine = Arc::clone(&engine);
        handles.push(tokio::spawn(async move { call_main(&engine).await }));
    }
    for handle in handles {
        let value = handle.await.expect("task should not panic");
        assert_eq!(value, BexExternalValue::Int(7));
    }

    assert_eq!(engine.active_future_count().await, 0);
}
