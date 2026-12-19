use std::time::{Duration, Instant};

use baml_tests::engine::{IndexMap, OptLevel, compile_source_with_opt, run_compiled};
use bex_engine::BexExternalValue;

#[tokio::test]
async fn parent_throw_cancels_running_children() {
    let program = compile_source_with_opt(
        r#"
        function main() -> int throws baml.errors.Io {
            // Spawn a long-running child. The cascade should fire its
            // cancel token when main throws below.
            let _ = spawn { baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n)); 42 };
            throw baml.errors.Io { message: "parent boom" }
        }
        "#,
        OptLevel::One,
    );
    let started = Instant::now();
    let output = run_compiled(program, "main", IndexMap::new(), false).await;
    let elapsed = started.elapsed();

    let err = output.result.expect_err("expected Io throw from parent");
    let msg = format!("{err:?}");
    assert!(msg.contains("baml.errors.Io"), "got {msg}");

    assert!(
        elapsed < Duration::from_secs(5),
        "parent-throw call took {}ms (expected <5s — cascade missing?)",
        elapsed.as_millis(),
    );
}

#[tokio::test]
async fn never_awaited_spawn_error_does_not_replace_call_result() {
    let program = compile_source_with_opt(
        r#"
        function main() -> string {
            let f = spawn { throw baml.errors.Io { message: "boom" } };
            baml.sys.sleep(baml.time.Duration.from_milliseconds(250n));
            "done"
        }
        "#,
        OptLevel::One,
    );
    let output = run_compiled(program, "main", IndexMap::new(), false).await;
    let value = output
        .result
        .expect("unobserved spawn error must not replace the call result");
    assert_eq!(value, BexExternalValue::String("done".into()));
}

#[tokio::test]
async fn never_awaited_detached_spawn_error_does_not_replace_call_result() {
    let program = compile_source_with_opt(
        r#"
        function main() -> string {
            let f = spawn with baml.spawn.Root.new() {
                throw baml.errors.Io { message: "boom" }
            };
            baml.sys.sleep(baml.time.Duration.from_milliseconds(250n));
            "done"
        }
        "#,
        OptLevel::One,
    );
    let output = run_compiled(program, "main", IndexMap::new(), false).await;
    let value = output
        .result
        .expect("detached spawn error must not replace the call result");
    assert_eq!(value, BexExternalValue::String("done".into()));
}

#[tokio::test]
async fn racing_never_awaited_spawn_error_does_not_replace_call_result() {
    let program = compile_source_with_opt(
        r#"
        function main() -> string {
            let f = spawn { throw baml.errors.Io { message: "boom" } };
            "done"
        }
        "#,
        OptLevel::One,
    );
    let output = run_compiled(program, "main", IndexMap::new(), false).await;
    let value = output
        .result
        .expect("racing spawn error must not replace the call result");
    assert_eq!(value, BexExternalValue::String("done".into()));
}

#[tokio::test]
async fn detached_infinite_spawn_does_not_block_root_completion() {
    let program = compile_source_with_opt(
        r#"
        function main() -> string {
            let f = spawn with baml.spawn.Root.new() {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(600000n));
                "never"
            };
            "done"
        }
        "#,
        OptLevel::One,
    );
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        run_compiled(program, "main", IndexMap::new(), false),
    )
    .await
    .expect("detached infinite spawn must not block root completion (B-650 sdk hang)");
    let value = output
        .result
        .expect("root should return cleanly without waiting on the detached spawn");
    let BexExternalValue::String(s) = value else {
        panic!("expected String, got {value:?}");
    };
    assert_eq!(s.to_string(), "done");
}

#[tokio::test]
async fn never_awaited_delayed_throw_does_not_replace_call_result() {
    let program = compile_source_with_opt(
        r#"
        function main() -> string {
            let f = spawn {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(200n));
                throw baml.errors.Io { message: "boom" }
            };
            "done"
        }
        "#,
        OptLevel::One,
    );
    let output = run_compiled(program, "main", IndexMap::new(), false).await;
    let value = output
        .result
        .expect("delayed spawn error must not replace the call result");
    assert_eq!(value, BexExternalValue::String("done".into()));
}

#[tokio::test]
async fn detached_delayed_throw_is_not_waited_and_root_returns_cleanly() {
    let program = compile_source_with_opt(
        r#"
        function main() -> string {
            let f = spawn with baml.spawn.Root.new() {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(200n));
                throw baml.errors.Io { message: "boom" }
            };
            "done"
        }
        "#,
        OptLevel::One,
    );
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        run_compiled(program, "main", IndexMap::new(), false),
    )
    .await
    .expect("detached delayed throw must not block the root (B-650 detach exemption)");
    let value = output
        .result
        .expect("root should return cleanly; the detached delayed throw is not waited-for");
    let BexExternalValue::String(s) = value else {
        panic!("expected String, got {value:?}");
    };
    assert_eq!(s.to_string(), "done");
}
