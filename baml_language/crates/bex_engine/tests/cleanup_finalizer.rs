//! BEP-042 / BEP-093: GC-triggered `baml.Cleanup` finalization.
//!
//! When an instance of a class implementing `baml.Cleanup` becomes
//! unreachable, the collector keeps it alive for the collection, runs its
//! `cleanup`, and reclaims it on a later cycle. These tests force a collection
//! (`engine.collect_garbage`) and observe the finalizer's side effect through a
//! shared array the test roots with a handle.

mod common;

use std::sync::Arc;

use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use common::compile_for_engine;
use sys_native::SysOpsExt;

// `Resource.cleanup` appends a marker to its `log` field. The test roots the
// log array (a handle keeps it alive across GC) and aliases it into a `Resource`
// that is left to become garbage, so the number of markers observed after a
// collection is exactly how many times `cleanup` ran.
const SOURCE: &str = r#"
class Resource {
  log string[]
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      self.log.push("cleaned");
    }
  }
}
function make_log() -> string[] { [] }
function make_resource(log: string[]) -> Resource { Resource { log: log } }
function read_log(log: string[]) -> string[] { log }

class Crate<T> {
  log string[]
  item T
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      self.log.push("crate");
    }
  }
}
function make_crate(log: string[]) -> Crate<int> { Crate { log: log, item: 7 } }
"#;

fn engine() -> Arc<BexEngine> {
    Arc::new(
        BexEngine::new(
            compile_for_engine(SOURCE),
            Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .unwrap(),
    )
}

fn ctx() -> bex_engine::FunctionCallContext {
    FunctionCallContextBuilder::new(sys_types::CallId::next()).build()
}

#[track_caller]
fn expect_strings(v: &BexExternalValue) -> Vec<String> {
    match v {
        BexExternalValue::Array { items, .. } => items
            .iter()
            .map(|it| match it {
                BexExternalValue::String(s) => s.to_string(),
                other => panic!("expected String element, got {other:?}"),
            })
            .collect(),
        other => panic!("expected Array, got {other:?}"),
    }
}

#[tokio::test]
async fn cleanup_runs_when_instance_is_collected() {
    let engine = engine();

    // A handle to a shared log array — keeps it alive (a GC root) for the test.
    let log = engine
        .call_function("make_log", vec![], ctx(), /* copy_objects = */ false)
        .await
        .unwrap();
    assert!(
        matches!(log, BexExternalValue::Handle(_)),
        "expected a Handle"
    );

    // Create a `Resource` aliasing the log; hold it by handle so it is a real,
    // rooted allocation (not optimized away).
    let resource = engine
        .call_function("make_resource", vec![log.clone()], ctx(), false)
        .await
        .unwrap();
    assert!(matches!(resource, BexExternalValue::Handle(_)));

    // Before any collection, the finalizer has not run.
    let before = engine
        .call_function("read_log", vec![log.clone()], ctx(), true)
        .await
        .unwrap();
    assert_eq!(expect_strings(&before), Vec::<String>::new());

    // Drop the only root to the `Resource` — it is now garbage (the log survives
    // via the test's separate handle).
    drop(resource);

    // Collect: the unreachable `Resource` is finalized, pushing to the log.
    engine.collect_garbage().await;

    let after = engine
        .call_function("read_log", vec![log], ctx(), true)
        .await
        .unwrap();
    assert_eq!(expect_strings(&after), vec!["cleaned"]);
}

#[tokio::test]
async fn gc_runs_cleanup_at_most_once_across_repeated_collections() {
    // Once GC finalizes an unreachable instance, subsequent collections must
    // not re-run `cleanup` — the marker count stays at 1, not 2.
    let engine = engine();

    let log = engine
        .call_function("make_log", vec![], ctx(), false)
        .await
        .unwrap();

    let resource = engine
        .call_function("make_resource", vec![log.clone()], ctx(), false)
        .await
        .unwrap();

    drop(resource);
    engine.collect_garbage().await;
    engine.collect_garbage().await;

    let after = engine
        .call_function("read_log", vec![log], ctx(), true)
        .await
        .unwrap();
    assert_eq!(expect_strings(&after), vec!["cleaned"]);
}

#[tokio::test]
async fn cleanup_runs_for_an_instance_of_a_generic_class() {
    // The finalizer is the class's own method, reached through the instance;
    // the class's type arguments ride on the instance, not on any name.
    let engine = engine();

    let log = engine
        .call_function("make_log", vec![], ctx(), false)
        .await
        .unwrap();
    let boxed = engine
        .call_function("make_crate", vec![log.clone()], ctx(), false)
        .await
        .unwrap();
    assert!(matches!(boxed, BexExternalValue::Handle(_)));

    drop(boxed);
    engine.collect_garbage().await;

    let after = engine
        .call_function("read_log", vec![log], ctx(), true)
        .await
        .unwrap();
    assert_eq!(expect_strings(&after), vec!["crate"]);
}

/// An instance that survives collections is moved by each one, and the
/// collector's finalizable list follows it. Once dead, it is finalized
/// exactly once.
#[tokio::test]
async fn cleanup_runs_once_for_an_instance_that_survived_collections() {
    let engine = engine();
    let log = engine
        .call_function("make_log", vec![], ctx(), false)
        .await
        .unwrap();
    let resource = engine
        .call_function("make_resource", vec![log.clone()], ctx(), false)
        .await
        .unwrap();

    for _ in 0..3 {
        engine.collect_garbage().await;
    }
    let while_held = engine
        .call_function("read_log", vec![log.clone()], ctx(), true)
        .await
        .unwrap();
    assert_eq!(expect_strings(&while_held), Vec::<String>::new());

    drop(resource);
    engine.collect_garbage().await;
    engine.collect_garbage().await;
    let after = engine
        .call_function("read_log", vec![log], ctx(), true)
        .await
        .unwrap();
    assert_eq!(expect_strings(&after), vec!["cleaned"]);
}

#[tokio::test]
async fn concurrent_collect_garbage_waits_for_in_flight_finalizers() {
    let source = r#"
class SlowResource {
  log string[]
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      baml.sys.sleep(baml.time.Duration.from_milliseconds(15));
      self.log.push("cleaned");
    }
  }
}
function abandon_slow(log: string[]) -> void throws never {
  let _r = SlowResource { log: log };
}
function drop_and_collect() -> string[] {
  let log: string[] = [];
  abandon_slow(log);
  baml.sys.collect_garbage();
  log
}
"#;
    let engine = Arc::new(
        BexEngine::new(
            compile_for_engine(source),
            Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .unwrap(),
    );
    let mut handles = Vec::new();
    for _ in 0..8 {
        let eng = Arc::clone(&engine);
        handles.push(tokio::spawn(async move {
            eng.call_function("drop_and_collect", vec![], ctx(), true)
                .await
                .unwrap()
        }));
    }
    for handle in handles {
        let out = handle.await.unwrap();
        assert_eq!(expect_strings(&out), vec!["cleaned"]);
    }
}

#[tokio::test]
async fn reentrant_collect_garbage_in_cleanup_and_spawn_does_not_deadlock() {
    let source = r#"
class Inner {
  log string[]
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      self.log.push("inner");
    }
  }
}
function abandon_inner(log: string[]) -> void throws never {
  let _i = Inner { log: log };
}
class Outer {
  log string[]
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      self.log.push("outer_start");
      baml.sys.collect_garbage();
      let child = spawn {
        abandon_inner(self.log);
        baml.sys.collect_garbage();
      };
      await child;
      self.log.push("outer_end");
    }
  }
}
function abandon_outer(log: string[]) -> void throws never {
  let _o = Outer { log: log };
}
function run() -> string[] {
  let log: string[] = [];
  // Two in one collection: neither may wait for the other.
  abandon_outer(log);
  abandon_outer(log);
  baml.sys.collect_garbage();
  log
}
"#;
    let engine = Arc::new(
        BexEngine::new(
            compile_for_engine(source),
            Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .unwrap(),
    );
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        engine.call_function("run", vec![], ctx(), true),
    )
    .await
    .expect("re-entrant collect_garbage deadlocked")
    .unwrap();
    assert_eq!(
        expect_strings(&out),
        ["outer_start", "inner", "outer_end"].repeat(2)
    );
}
