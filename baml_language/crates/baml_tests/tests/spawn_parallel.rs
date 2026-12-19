use std::{sync::Arc, time::Instant};

use baml_tests::engine::{OptLevel, compile_source_with_opt};
use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use sys_native::SysOpsExt;

#[tokio::test]
async fn spawn_three_sleeps_runs_in_parallel() {
    let program = compile_source_with_opt(
        r#"
        function nap() -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(200n));
            1
        }
        function main() -> int {
            let a = spawn { nap() };
            let b = spawn { nap() };
            let c = spawn { nap() };
            (await a) + (await b) + (await c)
        }
        "#,
        OptLevel::One,
    );
    let engine = Arc::new(
        BexEngine::new(program, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("engine"),
    );

    let started = Instant::now();
    let result = engine
        .call_function_bound_args(
            "user.main",
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;
    let elapsed = started.elapsed();

    assert_eq!(result, Ok(BexExternalValue::Int(3)));
    assert!(
        elapsed.as_millis() < 500,
        "expected parallel execution (~200ms); got {}ms",
        elapsed.as_millis(),
    );
}
