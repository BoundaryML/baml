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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_deadlock_between_gc_and_concurrent_schedule_future() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0n));
            1
        }
    "#;
    let engine = make_engine(source);

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let engine_for_gc = Arc::clone(&engine);
    let gc_task = tokio::spawn(async move {
        while !stop_clone.load(std::sync::atomic::Ordering::Relaxed) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            engine_for_gc.collect_garbage().await;
        }
    });

    let mut handles = Vec::new();
    for _ in 0..8 {
        let engine = Arc::clone(&engine);
        handles.push(tokio::spawn(async move {
            engine
                .call_function(
                    "main",
                    vec![],
                    FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                    true,
                )
                .await
        }));
    }

    let calls = async {
        for handle in handles {
            let result = handle.await.expect("call task panicked");
            assert_eq!(result.expect("call failed"), BexExternalValue::Int(1));
        }
    };

    tokio::time::timeout(std::time::Duration::from_secs(30), calls)
        .await
        .expect("calls did not complete in time — likely a GC vs. ScheduleFuture deadlock");

    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    gc_task.await.expect("gc task panicked");

    assert_eq!(engine.active_future_count().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gc_during_await_completes_promptly() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
            42
        }
    "#;
    let engine = make_engine(source);

    let engine_for_gc = Arc::clone(&engine);
    let gc_task = tokio::spawn(async move {
        for _ in 0..4 {
            engine_for_gc.collect_garbage().await;
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });

    let call = engine.call_function(
        "main",
        vec![],
        FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
        true,
    );
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), call)
        .await
        .expect("call did not complete — likely a GC vs. Await deadlock");
    assert_eq!(result.expect("call failed"), BexExternalValue::Int(42));

    gc_task.await.expect("gc task panicked");
}
