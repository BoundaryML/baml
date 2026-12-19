mod common;

use std::sync::Arc;

use bex_engine::{
    BexCallArg, BexEngine, BexExternalValue, CallId, EngineError, FunctionCallContextBuilder,
};
use common::compile_for_engine;
use sys_native::SysOpsExt;

fn make_engine(source: &str) -> Arc<BexEngine> {
    let snapshot = compile_for_engine(source);
    Arc::new(
        BexEngine::new(
            snapshot,
            std::sync::Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    )
}

async fn collect_tests(engine: &Arc<BexEngine>) -> Result<BexExternalValue, EngineError> {
    engine
        .call_function_bound_args(
            "testing.registry",
            vec![BexCallArg::OmittedDefault],
            FunctionCallContextBuilder::new(CallId::next()).build(),
            false,
        )
        .await
}

#[tokio::test]
async fn collect_tests_no_tests_returns_an_empty_registry() {
    let source = "";

    let engine = make_engine(source);
    let registry = collect_tests(&engine)
        .await
        .expect("collect_tests should succeed");

    let no_patterns = || BexExternalValue::Array {
        element_type: bex_engine::WireTy::string(),
        items: Vec::new(),
    };
    let names = engine
        .call_function(
            "testing.TestRegistry.list_filtered",
            vec![
                registry,
                no_patterns(),
                no_patterns(),
                no_patterns(),
                no_patterns(),
            ],
            FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await
        .expect("listing an empty registry succeeds");
    assert!(
        matches!(&names, BexExternalValue::Array { items, .. } if items.is_empty()),
        "expected no test names for an empty project, got: {names:?}"
    );
}

#[tokio::test]
async fn collect_tests_nested_testset_returns_handle() {
    let source = r#"
        testset "outer" {
            testset "inner" {
                test "deep" { null }
            }
        }
    "#;

    let engine = make_engine(source);
    let registry = collect_tests(&engine)
        .await
        .expect("collect_tests should succeed");

    assert!(
        matches!(registry, BexExternalValue::Handle(_)),
        "expected Handle for project with nested testsets, got: {registry:?}"
    );
}

async fn serialize_registry(
    engine: &Arc<BexEngine>,
    registry: BexExternalValue,
) -> Result<BexExternalValue, bex_engine::EngineError> {
    engine
        .call_function(
            "testing.TestRegistry.serialize",
            vec![registry],
            bex_engine::FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await
}

async fn expand_testset(
    engine: &Arc<BexEngine>,
    registry: BexExternalValue,
    name: &str,
) -> Result<BexExternalValue, bex_engine::EngineError> {
    engine
        .call_function(
            "testing.TestRegistry.expand_set",
            vec![registry, BexExternalValue::String(name.to_string().into())],
            bex_engine::FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await
}

async fn run_all_tests(
    engine: &Arc<BexEngine>,
    registry: BexExternalValue,
) -> Result<BexExternalValue, bex_engine::EngineError> {
    engine
        .call_function(
            "testing.TestRegistry.run_all",
            vec![registry],
            bex_engine::FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await
}

fn unwrap_union(value: &BexExternalValue) -> &BexExternalValue {
    match value {
        BexExternalValue::Union { value, .. } => unwrap_union(value),
        other => other,
    }
}

fn field<'a>(value: &'a BexExternalValue, name: &str) -> &'a BexExternalValue {
    let BexExternalValue::Instance { fields, .. } = unwrap_union(value) else {
        panic!("expected instance, got: {value:?}");
    };
    fields
        .get(name)
        .unwrap_or_else(|| panic!("expected field {name:?}, got: {value:?}"))
}

fn outcome(value: &BexExternalValue) -> &str {
    match unwrap_union(field(value, "outcome")) {
        BexExternalValue::String(outcome) => outcome.as_str(),
        other => panic!("expected string outcome, got: {other:?}"),
    }
}

fn int_field(value: &BexExternalValue, name: &str) -> i64 {
    match unwrap_union(field(value, name)) {
        BexExternalValue::Int(value) => *value,
        other => panic!("expected int field {name}, got: {other:?}"),
    }
}

#[tokio::test]
async fn serialize_registry_with_unexpanded_testsets() {
    let source = r#"
        test "top_test" { null }
        testset "lazy_suite" {
            test "inner" { null }
        }
    "#;

    let engine = make_engine(source);
    let registry = collect_tests(&engine)
        .await
        .expect("collect_tests should succeed");

    let serialized = serialize_registry(&engine, registry)
        .await
        .expect("serialize should succeed even with unexpanded testsets");
    assert!(
        !matches!(serialized, BexExternalValue::Null),
        "expected non-null serialized result, got: {serialized:?}"
    );
}

#[tokio::test]
async fn collect_tests_user_exact_file_full_lifecycle() {
    let source = r##"
        const GPT4o = openai.ResponsesClient.new(model = "gpt-4o");

        class Sentiment {
            feeling string @description("The detected sentiment")
            confidence float @description("Confidence score between 0 and 1")
            reasoning string @description("Brief explanation")
        }

        function ClassifySentiment(text: string) -> Sentiment {
            client: GPT4o
            prompt: `
                Classify the sentiment of the following text.
                ${ctx.output_format()}
                Text: ${text}
            `
        }

        testset "test" {
            let topics = ["happy", "sad"];
            for (let sentiments in topics) {
                testset sentiments {
                    let req = baml.http.fetch("http://localhost:8000/" + sentiments);
                    let data = req.text();
                    let tests = GenerateTests@spec(0, "").parse(data);
                    for (let ex in tests) {
                        test ex {
                            let result = ClassifySentiment("hi");
                            assert.equal(result.feeling, "positive");
                        }
                    }
                }
            }

            testset "vibes" {
                let topics = ["happy", "sad"];
                for (let sentiments in topics) {
                    testset sentiments {
                        let tests = GenerateTests(5, sentiments);
                        for (let ex in tests) {
                            test ex {
                                let result = ClassifySentiment("hi");
                                assert.equal(result.feeling, "positive");
                            }
                        }
                    }
                }
            }
        }

        function Foo() -> string | image {
            let x = "foo";
            let y = 2;
            for (let i = 0; i < y; i += 1) {
                x = "hi:  " + x
            }
            x
        }

        function ClassifySentiment2(text: string) -> string {
            client: GPT4o
            prompt: `classify ${text}`
        }

        function GenerateTests(count: int, topic: string) -> string[] {
            client: GPT4o
            prompt: `generate ${count} tests about ${topic}`
        }
    "##;

    let engine = make_engine(source);

    let registry = collect_tests(&engine)
        .await
        .expect("collect_tests should succeed");

    serialize_registry(&engine, registry.clone())
        .await
        .expect("serialize before expansion should succeed");

    expand_testset(&engine, registry.clone(), "root::test")
        .await
        .expect("expand 'test' should succeed");

    serialize_registry(&engine, registry.clone())
        .await
        .expect("serialize after expanding 'test' should succeed");

    expand_testset(&engine, registry.clone(), "root::test::vibes")
        .await
        .expect("expand 'root::test::vibes' should succeed");

    for name in &[
        "root::test::happy",
        "root::test::sad",
        "root::test::vibes::happy",
        "root::test::vibes::sad",
    ] {
        let result = expand_testset(&engine, registry.clone(), name).await;
        if let Err(e) = &result {
            let err_str = format!("{e}");
            assert!(
                !err_str.contains("expected variant, got any"),
                "BUG: enum variant not resolved for testset '{name}': {e}"
            );
        }
    }

    serialize_registry(&engine, registry)
        .await
        .expect("final serialize should succeed");
}

#[tokio::test]
async fn collect_tests_run_all_parallel_class_spreads_keep_local_slots_in_bounds() {
    let source = r#"
        class Options {
            value: int,
            registry: string?,
            hook: string?,
            observers: string[],
            dispatch: (int[]) -> int[] throws never,
        }

        function dispatch(values: int[]) -> int[] throws never {
            values
        }

        function defaults(
            value: int,
            callback: (int[]) -> int[] throws never,
            registry: string? = null,
            hook: string? = null,
            observers: string[] = [],
        ) -> Options {
            Options {
                value: value,
                registry: registry,
                hook: hook,
                observers: observers,
                dispatch: callback,
            }
        }

        test "spread 1" {
            let options = Options { ...defaults(1, dispatch), value: 11 };
            assert.equal((options.dispatch)([options.value]), [11]);
        }

        test "spread 2" {
            let options = Options { ...defaults(2, dispatch), value: 22 };
            assert.equal((options.dispatch)([options.value]), [22]);
        }

        test "spread 3" {
            let options = Options { ...defaults(3, dispatch), value: 33 };
            assert.equal((options.dispatch)([options.value]), [33]);
        }
    "#;

    let engine = make_engine(source);
    let registry = collect_tests(&engine)
        .await
        .expect("collect_tests should succeed");

    let report = run_all_tests(&engine, registry)
        .await
        .expect("parallel class-spread tests should keep local slots in bounds");
    assert_eq!(outcome(&report), "pass");
    assert_eq!(int_field(&report, "total"), 3);
}

async fn run_scheduled(
    engine: &Arc<BexEngine>,
    registry: BexExternalValue,
    priorities: &[(&str, f64)],
    fail_fast: &str,
    max_concurrency: i64,
) -> BexExternalValue {
    let strings = |items: Vec<BexExternalValue>| BexExternalValue::Array {
        element_type: bex_engine::WireTy::string(),
        items,
    };
    engine
        .call_function(
            "testing.TestRegistry.run_filtered",
            vec![
                registry,
                strings(Vec::new()),
                strings(Vec::new()),
                strings(Vec::new()),
                strings(Vec::new()),
                BexExternalValue::Int(max_concurrency),
                BexExternalValue::Int(0),
                strings(
                    priorities
                        .iter()
                        .map(|(name, _)| BexExternalValue::String((*name).into()))
                        .collect(),
                ),
                BexExternalValue::Array {
                    element_type: bex_engine::WireTy::Float,
                    items: priorities
                        .iter()
                        .map(|&(_, p)| BexExternalValue::Float(p))
                        .collect(),
                },
                BexExternalValue::String(fail_fast.into()),
                BexExternalValue::Float(0.5),
            ],
            bex_engine::FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await
        .expect("run_filtered should return a report")
}

fn names_field(value: &BexExternalValue, name: &str) -> Vec<String> {
    match unwrap_union(field(value, name)) {
        BexExternalValue::Array { items, .. } => items
            .iter()
            .map(|item| match unwrap_union(item) {
                BexExternalValue::String(s) => s.as_str().to_owned(),
                other => panic!("expected string in {name}, got: {other:?}"),
            })
            .collect(),
        other => panic!("expected array field {name}, got: {other:?}"),
    }
}

async fn scheduled(
    source: &str,
    priorities: &[(&str, f64)],
    fail_fast: &str,
    max_concurrency: i64,
) -> BexExternalValue {
    let engine = make_engine(source);
    let registry = collect_tests(&engine)
        .await
        .expect("collect_tests should succeed");
    run_scheduled(&engine, registry, priorities, fail_fast, max_concurrency).await
}

const ALL_FAIL: &str = r#"
    test "low" { assert.is_true(false) }
    test "mid" { assert.is_true(false) }
    testset "outer" {
        test "high" { assert.is_true(false) }
        testset "inner" {
            test "deep" { assert.is_true(false) }
        }
    }
"#;

#[tokio::test]
async fn run_filtered_starts_the_highest_priority_test_first() {
    for (top, priorities) in [
        (
            "root::outer::inner::deep",
            [
                ("root::low", 0.1),
                ("root::mid", 0.5),
                ("root::outer::high", 0.3),
                ("root::outer::inner::deep", 0.9),
            ],
        ),
        (
            "root::mid",
            [
                ("root::low", 0.1),
                ("root::mid", 0.8),
                ("root::outer::high", 0.3),
                ("root::outer::inner::deep", 0.2),
            ],
        ),
    ] {
        let report = scheduled(ALL_FAIL, &priorities, "immediate", 1).await;
        assert_eq!(names_field(&report, "failed_names"), [top], "{report:?}");
        let mut skipped = names_field(&report, "skipped_names");
        skipped.sort();
        let mut rest: Vec<String> = priorities
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .filter(|name| name != top)
            .collect();
        rest.sort();
        assert_eq!(skipped, rest, "{report:?}");
    }
}

#[tokio::test]
async fn run_filtered_tiered_cuts_below_the_ratio() {
    let report = scheduled(
        ALL_FAIL,
        &[
            ("root::low", 0.1),
            ("root::mid", 0.5),
            ("root::outer::high", 0.3),
            ("root::outer::inner::deep", 1.0),
        ],
        "tiered",
        1,
    )
    .await;
    let mut failed = names_field(&report, "failed_names");
    failed.sort();
    assert_eq!(
        failed,
        ["root::mid", "root::outer::inner::deep"],
        "{report:?}"
    );
    let mut skipped = names_field(&report, "skipped_names");
    skipped.sort();
    assert_eq!(skipped, ["root::low", "root::outer::high"], "{report:?}");
}

#[tokio::test]
async fn run_filtered_without_fail_fast_runs_everything() {
    let report = scheduled(ALL_FAIL, &[("root::outer::inner::deep", 1.0)], "off", 1).await;
    assert_eq!(int_field(&report, "failed"), 4, "{report:?}");
    assert!(
        names_field(&report, "skipped_names").is_empty(),
        "{report:?}"
    );
}

#[tokio::test]
async fn run_filtered_judges_a_runner_testset_by_its_verdict() {
    let source = |threshold: &str| {
        format!(
            r#"
            function slow() -> null {{
                baml.sys.sleep(baml.time.Duration.from_milliseconds(500));
                null
            }}
            testset "rated" with testing.PassRate({threshold}) {{
                test "a" {{ assert.is_true(false) }}
                test "b" {{ assert.is_true(true) }}
            }}
            test "after 1" {{ slow() }}
            test "after 2" {{ slow() }}
            test "after 3" {{ slow() }}
            "#
        )
    };
    let priorities = [
        ("root::rated::a", 0.9),
        ("root::rated::b", 0.9),
        ("root::after 1", 0.1),
        ("root::after 2", 0.1),
        ("root::after 3", 0.1),
    ];
    let tolerated = scheduled(&source("0.5"), &priorities, "immediate", 1).await;
    assert!(
        names_field(&tolerated, "skipped_names").is_empty(),
        "{tolerated:?}"
    );

    let failing = scheduled(&source("1.0"), &priorities, "immediate", 1).await;
    assert!(
        names_field(&failing, "skipped_names").len() >= 2,
        "{failing:?}"
    );
}

#[tokio::test]
async fn run_filtered_keeps_sequential_order() {
    let source = r#"
        testset "seq" with testing.Sequential() {
            test "first" { assert.is_true(true) }
            test "second" { assert.is_true(false) }
            test "third" { assert.is_true(true) }
        }
    "#;
    let report = scheduled(
        source,
        &[
            ("root::seq::first", 0.1),
            ("root::seq::second", 0.2),
            ("root::seq::third", 0.9),
        ],
        "immediate",
        1,
    )
    .await;
    assert_eq!(
        names_field(&report, "passed_names"),
        ["root::seq::first", "root::seq::third"],
        "{report:?}"
    );
    assert!(
        names_field(&report, "skipped_names").is_empty(),
        "{report:?}"
    );
}

#[tokio::test]
async fn run_filtered_keeps_a_reservation_for_a_nested_sequential_child() {
    let source = r#"
        class StartOrder {
            high_started: bool,
        }
        const Order = StartOrder { high_started: false };

        testset "outer" with testing.Sequential() {
            testset "inner" with (children: testing.TestSetChild[]) -> testing.TestSetReport {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(100));
                (testing.Sequential())(children)
            } {
                test "high" { Order.high_started = true; }
            }
        }
        test "low" { assert.is_true(Order.high_started) }
    "#;
    let report = scheduled(
        source,
        &[("root::outer::inner::high", 0.9), ("root::low", 0.5)],
        "off",
        1,
    )
    .await;
    assert_eq!(int_field(&report, "passed"), 2, "{report:?}");
}

#[tokio::test]
async fn run_filtered_keeps_the_next_sequential_leaf_ahead_of_lower_priority_waiters() {
    let source = r#"
        class StartOrder { second_finished: bool }
        const Order = StartOrder { second_finished: false };
        testset "seq" with testing.Sequential() {
            test ":first" {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(100));
            }
            test "second" { Order.second_finished = true; }
        }
        test "low" { assert.is_true(Order.second_finished) }
    "#;
    let report = scheduled(
        source,
        &[
            ("root::seq:::first", 1.0),
            ("root::seq::second", 0.9),
            ("root::low", 0.1),
        ],
        "immediate",
        1,
    )
    .await;
    assert_eq!(int_field(&report, "passed"), 3, "{report:?}");
}

#[tokio::test]
async fn run_filtered_loses_no_slot_to_a_throwing_test() {
    let source = r#"
        function boom() -> int throws string { throw "boom" }
        test "throws" { boom(); }
        test "fails" { assert.is_true(false) }
        testset "nested" {
            test "throws too" { boom(); }
            test "passes" { assert.is_true(true) }
        }
        test "passes" { assert.is_true(true) }
    "#;
    let report = scheduled(source, &[("root::fails", 0.5)], "off", 1).await;
    assert_eq!(int_field(&report, "total"), 5, "{report:?}");
    assert_eq!(int_field(&report, "passed"), 2, "{report:?}");
}

#[tokio::test]
async fn run_filtered_ranks_a_testset_by_its_leaves() {
    let source = r#"
        test "first" { assert.is_true(false) }
        test "same" { assert.is_true(true) }
        testset "same" {
            test "leaf" { assert.is_true(false) }
        }
    "#;
    let report = scheduled(
        source,
        &[("root::first", 1.0), ("root::same::leaf", 0.9)],
        "tiered",
        1,
    )
    .await;
    let mut failed = names_field(&report, "failed_names");
    failed.sort();
    assert_eq!(failed, ["root::first", "root::same::leaf"], "{report:?}");
    assert_eq!(
        names_field(&report, "skipped_names"),
        ["root::same"],
        "{report:?}"
    );
}

#[tokio::test]
async fn run_filtered_fails_fast_on_a_testset_that_cannot_expand() {
    let source = r#"
        testset "broken" {
            test "never" { assert.is_true(true) }
            baml.sys.panic("boom")
        }
        test "later" { assert.is_true(true) }
    "#;
    let report = scheduled(
        source,
        &[("root::broken::never", 0.9), ("root::later", 0.1)],
        "immediate",
        1,
    )
    .await;
    assert_eq!(
        names_field(&report, "skipped_names"),
        ["root::later"],
        "{report:?}"
    );
}

fn manual_runner(verdict: &str, wait_for_cutoff: bool) -> String {
    format!(
        r#"
        class ManualProgress {{ entered: bool, called_after_cutoff: bool }}
        const Progress = ManualProgress {{ entered: false, called_after_cutoff: false }};

        function wait_for_manual_runner() -> null {{
            while (!Progress.entered) {{
                baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
            }}
            null
        }}

        function manual_called_after_cutoff() -> bool {{ Progress.called_after_cutoff }}

        function Manual() -> testing.TestSetRunner {{
            (children) -> testing.TestSetReport {{
                Progress.entered = true;
                let results: testing.ChildReport[] = [];
                let names: string[] = [];
                for (let child in children) {{
                    if ({wait_for_cutoff}) {{
                        while (child.test_run.schedule.admits(child.priority)) {{
                            baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
                        }}
                        Progress.called_after_cutoff = true;
                    }}
                    results.push((child.run)());
                    names.push(child.name);
                }}
                testing.TestSetReport {{
                    outcome: "{verdict}",
                    passed: 0,
                    failed: 0,
                    total: 0,
                    failed_names: [],
                    results: results,
                    result_names: names,
                }}
            }}
        }}
        "#
    )
}

async fn scheduled_manual_cutoff(source: &str, child: &str) -> BexExternalValue {
    let engine = make_engine(source);
    let registry = collect_tests(&engine).await.expect("registry");
    let report = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        run_scheduled(
            &engine,
            registry,
            &[(child, 0.5), ("root::first", 1.0)],
            "immediate",
            2,
        ),
    )
    .await
    .expect("manual runner and failing leaf should both start");
    let called = engine
        .call_function(
            "manual_called_after_cutoff",
            vec![],
            bex_engine::FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await
        .expect("manual runner probe");
    assert!(matches!(called, BexExternalValue::Bool(true)), "{report:?}");
    report
}

#[tokio::test]
async fn run_filtered_skips_a_custom_runner_child_after_the_cutoff() {
    let source = format!(
        r#"{}
        testset "manual" with Manual() {{
            test "a" {{ assert.is_true(true) }}
        }}
        test "first" {{
            wait_for_manual_runner();
            assert.is_true(false)
        }}
        "#,
        manual_runner("pass", true)
    );
    let report = scheduled_manual_cutoff(&source, "root::manual::a").await;
    assert_eq!(
        names_field(&report, "failed_names"),
        ["root::first"],
        "{report:?}"
    );
    assert_eq!(
        names_field(&report, "passed_names"),
        Vec::<String>::new(),
        "{report:?}"
    );
    assert_eq!(
        names_field(&report, "skipped_names"),
        ["root::manual::a"],
        "{report:?}"
    );
}

#[tokio::test]
async fn run_filtered_names_skips_after_a_verdict_only_failure() {
    let source = format!(
        r#"{}
        testset "manual" with Manual() {{
            test "a" {{ assert.is_true(true) }}
        }}
        test "later" {{ assert.is_true(true) }}
        "#,
        manual_runner("fail", false)
    );
    let report = scheduled(
        &source,
        &[("root::manual::a", 0.9), ("root::later", 0.1)],
        "immediate",
        1,
    )
    .await;
    assert_eq!(int_field(&report, "failed"), 1, "{report:?}");
    assert_eq!(
        names_field(&report, "skipped_names"),
        ["root::later"],
        "{report:?}"
    );
}

#[tokio::test]
async fn run_filtered_sequential_testsets_share_the_slot_budget() {
    let source = r#"
        class RunningLeaves {
            count: int,
        }
        const Running = RunningLeaves { count: 0 };

        function slow() -> null {
            let active = baml.sync.atomic(Running, () -> int {
                Running.count += 1;
                Running.count
            });
            baml.sys.sleep(baml.time.Duration.from_milliseconds(100));
            baml.sync.atomic(Running, () -> null {
                Running.count -= 1;
                null
            });
            assert.equal(active, 1)
        }
        testset "one" with testing.Sequential() {
            test "a" { slow() }
            test "b" { slow() }
        }
        testset "two" with testing.Sequential() {
            test "c" { slow() }
            test "d" { slow() }
        }
    "#;
    let report = scheduled(source, &[], "off", 1).await;
    assert_eq!(int_field(&report, "passed"), 4, "{report:?}");
}

#[tokio::test]
async fn run_filtered_skips_a_custom_runner_testset_after_the_cutoff() {
    let source = format!(
        r#"{}
        function Boom() -> testing.TestSetRunner {{
            (children) -> testing.TestSetReport {{ baml.sys.panic("ran after the cutoff") }}
        }}
        testset "manual" with Manual() {{
            testset "inner" with Boom() {{
                test "a" {{ assert.is_true(true) }}
            }}
        }}
        test "first" {{
            wait_for_manual_runner();
            assert.is_true(false)
        }}
        "#,
        manual_runner("pass", true)
    );
    let report = scheduled_manual_cutoff(&source, "root::manual::inner::a").await;
    assert_eq!(int_field(&report, "tolerated"), 0, "{report:?}");
    assert_eq!(int_field(&report, "total"), 1, "{report:?}");
    assert_eq!(
        names_field(&report, "failed_names"),
        ["root::first"],
        "{report:?}"
    );
    assert_eq!(
        names_field(&report, "skipped_names"),
        ["root::manual::inner::a"],
        "{report:?}"
    );
}

#[tokio::test]
async fn run_filtered_ranks_a_test_under_a_computed_testset_name() {
    let source = r#"
        test "first" { assert.is_true(false) }
        testset `dyn ${1}` {
            test "inner" { assert.is_true(false) }
        }
        test "low" { assert.is_true(true) }
    "#;
    let report = scheduled(
        source,
        &[
            ("root::first", 1.0),
            ("root::*::inner", 0.9),
            ("root::low", 0.1),
        ],
        "tiered",
        1,
    )
    .await;
    let mut failed = names_field(&report, "failed_names");
    failed.sort();
    assert_eq!(failed, ["root::dyn 1::inner", "root::first"], "{report:?}");
    assert_eq!(
        names_field(&report, "skipped_names"),
        ["root::low"],
        "{report:?}"
    );
}
