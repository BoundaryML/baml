mod common;

use std::sync::Arc;

use bex_engine::{
    BexEngine, BexExternalValue, CANCELLED_PANIC_CLASS, CancellationToken, EngineError,
    FunctionCallContextBuilder,
};
use common::compile_for_engine;
use sys_native::SysOpsExt;

#[track_caller]
fn assert_cancelled<T: std::fmt::Debug>(result: &Result<T, EngineError>) {
    match result {
        Err(EngineError::UnhandledThrow { value, .. }) => match value.as_ref() {
            BexExternalValue::Instance { class_name, .. } => {
                assert_eq!(
                    class_name, CANCELLED_PANIC_CLASS,
                    "expected {CANCELLED_PANIC_CLASS} panic, got class {class_name}"
                );
            }
            other => panic!("expected panic Instance, got {other:?}"),
        },
        other => panic!("expected UnhandledThrow({CANCELLED_PANIC_CLASS}), got {other:?}"),
    }
}

#[tokio::test]
async fn cancel_before_call_returns_cancelled() {
    let source = r#"
        function main() -> int {
            42
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let cancel = CancellationToken::new();
    cancel.cancel();

    let result = engine
        .call_function(
            "main",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next())
                .with_cancel_token(cancel)
                .build(),
            true,
        )
        .await;

    assert_cancelled(&result);
}

#[tokio::test]
async fn cancel_during_sleep_returns_promptly() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10000n));
            42
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();

    let start = std::time::Instant::now();

    let handle = tokio::spawn({
        let engine = Arc::clone(&engine);
        async move {
            engine
                .call_function(
                    "main",
                    vec![],
                    FunctionCallContextBuilder::new(sys_types::CallId::next())
                        .with_cancel_token(cancel_clone)
                        .build(),
                    true,
                )
                .await
        }
    });

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    cancel.cancel();

    let result = handle.await.expect("task panicked");
    let elapsed = start.elapsed();

    assert_cancelled(&result);
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "Cancel took too long: {elapsed:?} (expected < 2s)"
    );
}

#[tokio::test]
async fn cancel_during_http_returns_promptly() {
    let mock_server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path("/slow"))
        .respond_with(
            wiremock::ResponseTemplate::new(200)
                .set_body_string("done")
                .set_delay(std::time::Duration::from_secs(10)),
        )
        .mount(&mock_server)
        .await;

    let source = format!(
        r#"
        function main() -> string {{
            let response = baml.http.fetch("{}/slow");
            response.text()
        }}
        "#,
        mock_server.uri()
    );

    let snapshot = compile_for_engine(&source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();

    let start = std::time::Instant::now();

    let handle = tokio::spawn({
        let engine = Arc::clone(&engine);
        async move {
            engine
                .call_function(
                    "main",
                    vec![],
                    FunctionCallContextBuilder::new(sys_types::CallId::next())
                        .with_cancel_token(cancel_clone)
                        .build(),
                    true,
                )
                .await
        }
    });

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    cancel.cancel();

    let result = handle.await.expect("task panicked");
    let elapsed = start.elapsed();

    assert_cancelled(&result);
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "Cancel took too long: {elapsed:?} (expected < 2s)"
    );
}

#[tokio::test]
async fn selective_cancellation_only_affects_target() {
    let source = r#"
        function slow() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(5000n));
            1
        }

        function fast() -> int {
            2
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let cancel_slow = CancellationToken::new();
    let cancel_fast = CancellationToken::new();

    let handle_slow = tokio::spawn({
        let engine = Arc::clone(&engine);
        let cancel = cancel_slow.clone();
        async move {
            engine
                .call_function(
                    "slow",
                    vec![],
                    FunctionCallContextBuilder::new(sys_types::CallId::next())
                        .with_cancel_token(cancel)
                        .build(),
                    true,
                )
                .await
        }
    });

    let handle_fast = tokio::spawn({
        let engine = Arc::clone(&engine);
        let cancel = cancel_fast.clone();
        async move {
            engine
                .call_function(
                    "fast",
                    vec![],
                    FunctionCallContextBuilder::new(sys_types::CallId::next())
                        .with_cancel_token(cancel)
                        .build(),
                    true,
                )
                .await
        }
    });

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    cancel_slow.cancel();

    let result_slow = handle_slow.await.expect("task panicked");
    let result_fast = handle_fast.await.expect("task panicked");

    assert_cancelled(&result_slow);
    assert_eq!(
        result_fast.expect("fast call failed"),
        BexExternalValue::Int(2),
        "Fast call should complete normally"
    );
}

#[tokio::test]
async fn cancel_interrupts_sequential_sleeps() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(100n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(100n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10000n));
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10000n));
            42
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();

    let start = std::time::Instant::now();

    let handle = tokio::spawn({
        let engine = Arc::clone(&engine);
        async move {
            engine
                .call_function(
                    "main",
                    vec![],
                    FunctionCallContextBuilder::new(sys_types::CallId::next())
                        .with_cancel_token(cancel_clone)
                        .build(),
                    true,
                )
                .await
        }
    });

    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    cancel.cancel();

    let result = handle.await.expect("task panicked");
    let elapsed = start.elapsed();

    assert_cancelled(&result);
    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "Cancel took too long: {elapsed:?} (expected < 3s)"
    );
}

#[tokio::test]
async fn cancel_is_idempotent() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10000n));
            42
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();

    let handle = tokio::spawn({
        let engine = Arc::clone(&engine);
        async move {
            engine
                .call_function(
                    "main",
                    vec![],
                    FunctionCallContextBuilder::new(sys_types::CallId::next())
                        .with_cancel_token(cancel_clone)
                        .build(),
                    true,
                )
                .await
        }
    });

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    cancel.cancel();
    cancel.cancel();
    cancel.cancel();

    let result = handle.await.expect("task panicked");
    assert_cancelled(&result);
}

#[tokio::test]
async fn cancel_function_call_by_id_actually_cancels() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10000n));
            42
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let call_id = sys_types::CallId::next();
    let start = std::time::Instant::now();

    let handle = tokio::spawn({
        let engine = Arc::clone(&engine);
        async move {
            engine
                .call_function(
                    "main",
                    vec![],
                    FunctionCallContextBuilder::new(call_id).build(),
                    true,
                )
                .await
        }
    });

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    engine
        .cancel_function_call(call_id)
        .expect("call_id should be registered while the call is in flight");

    let result = handle.await.expect("task panicked");
    let elapsed = start.elapsed();

    assert_cancelled(&result);
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "cancel_function_call took too long: {elapsed:?} (expected < 2s)"
    );

    assert!(engine.cancel_function_call(call_id).is_ok());
}

#[tokio::test]
async fn cancel_function_call_by_id_before_registration_pre_cancels() {
    let source = r#"
        function main() -> int {
            7
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let call_id = sys_types::CallId::next();
    engine
        .cancel_function_call(call_id)
        .expect("unknown call_id should be reserved as pre-cancelled");

    let result = engine
        .call_function(
            "main",
            vec![],
            FunctionCallContextBuilder::new(call_id).build(),
            true,
        )
        .await;

    assert_cancelled(&result);
}

#[tokio::test]
async fn shutdown_ignores_pre_cancelled_call_that_never_started() {
    let source = r#"
        function main() -> int {
            7
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    engine
        .cancel_function_call(sys_types::CallId::next())
        .expect("unknown call_id should be reserved as pre-cancelled");

    tokio::time::timeout(std::time::Duration::from_secs(1), engine.shutdown())
        .await
        .expect("shutdown should not wait for a call that never started");
}

#[tokio::test]
async fn duplicate_call_id_is_rejected() {
    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(500n));
            7
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let shared_id = sys_types::CallId::next();
    let first = tokio::spawn({
        let engine = Arc::clone(&engine);
        async move {
            engine
                .call_function(
                    "main",
                    vec![],
                    FunctionCallContextBuilder::new(shared_id).build(),
                    true,
                )
                .await
        }
    });

    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let second_result = engine
        .call_function(
            "main",
            vec![],
            FunctionCallContextBuilder::new(shared_id).build(),
            true,
        )
        .await;
    assert!(
        matches!(second_result, Err(EngineError::DuplicateCallId { .. })),
        "expected DuplicateCallId, got {second_result:?}"
    );

    let first_result = first.await.expect("task panicked");
    assert_eq!(
        first_result.expect("first call failed"),
        BexExternalValue::Int(7)
    );
}

#[tokio::test]
async fn cancelled_panic_shape_equivalence() {
    use bex_engine::cancelled_unhandled_throw;
    use indexmap::IndexMap;

    fn extract_instance(v: &BexExternalValue) -> (&str, &IndexMap<String, BexExternalValue>) {
        match v {
            BexExternalValue::Instance {
                class_name, fields, ..
            } => (class_name.as_str(), fields),
            other => panic!("expected Instance, got {other:?}"),
        }
    }

    let synthesized = cancelled_unhandled_throw();
    let synthesized_value = match synthesized {
        EngineError::UnhandledThrow { value, .. } => *value,
        other => panic!("cancelled_unhandled_throw returned non-UnhandledThrow: {other:?}"),
    };

    let source = r#"
        function main() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(5000n));
            42
        }
    "#;
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );

    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();
    let handle = tokio::spawn({
        let engine = Arc::clone(&engine);
        async move {
            engine
                .call_function(
                    "main",
                    vec![],
                    FunctionCallContextBuilder::new(sys_types::CallId::next())
                        .with_cancel_token(cancel_clone)
                        .build(),
                    true,
                )
                .await
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    cancel.cancel();
    let vm_result = handle.await.expect("task panicked");
    let vm_value = match vm_result {
        Err(EngineError::UnhandledThrow { value, .. }) => *value,
        other => panic!("expected UnhandledThrow from VM Await, got {other:?}"),
    };

    let (s_class, s_fields) = extract_instance(&synthesized_value);
    let (v_class, v_fields) = extract_instance(&vm_value);

    assert_eq!(s_class, CANCELLED_PANIC_CLASS);
    assert_eq!(v_class, CANCELLED_PANIC_CLASS);
    assert_eq!(s_fields.len(), v_fields.len(), "field count must match");
    for (s_key, s_val) in s_fields {
        let v_val = v_fields
            .get(s_key)
            .unwrap_or_else(|| panic!("VM panic missing field {s_key}"));
        assert_eq!(s_val, v_val, "field {s_key} differs");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn linked_tokens_do_not_outlive_their_spawns() {
    let source = r#"
        function main(n: int) -> int {
            let shared = baml.spawn.CancelToken.new();
            let total = 0;
            for (let i = 0; i < n; i += 1) {
                let direct = spawn with shared { 1 };
                total += await direct;
                let composite = baml.spawn.CancelToken.any([shared]);
                let through_any = spawn with composite { 1 };
                total += await through_any;
                total += baml.future.with_timeout(
                    baml.time.Duration.from_seconds(60n),
                    () -> int { 1 },
                );
            }
            total
        }
    "#;
    let engine = Arc::new(
        BexEngine::new(
            compile_for_engine(source),
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );
    let call = |n: i64| {
        let engine = Arc::clone(&engine);
        async move {
            engine
                .call_function(
                    "main",
                    vec![BexExternalValue::Int(n)],
                    FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                    true,
                )
                .await
                .expect("main completes")
        }
    };
    call(1).await;
    let metrics = tokio::runtime::Handle::current().metrics();
    let baseline = metrics.num_alive_tasks();

    let iterations = 200;
    assert_eq!(
        call(iterations).await,
        BexExternalValue::Int(3 * iterations)
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut alive = metrics.num_alive_tasks();
    while alive > baseline && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        alive = metrics.num_alive_tasks();
    }
    assert!(
        alive <= baseline,
        "{} tasks outlived {} completed linkings",
        alive - baseline,
        3 * iterations,
    );
}
