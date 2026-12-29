// Report types for test execution results.

/// The outcome of a test or test-set run: `"pass"`, `"fail"`, or `"error"`;
/// `"skip"` for a test `--fail-fast` cut off before it started, which counts
/// neither as a pass nor as a failure.
type Outcome = "pass" | "fail" | "error" | "skip";

/// The result of a single test-function execution.
class RunReport {
    outcome: Outcome,
    duration_ms: int,
    message: string?,
    // TODO: extras map<string, unknown>
    // Commented out: Ty::Unknown is not handled by ty_to_field_type in
    // value_encode.rs, so deep-copying a TestReport for FFI panics when it
    // encounters the map's declared value type. Re-enable once the encoder
    // supports unknown (or we replace it with a concrete type like string).
}

/// The aggregated result of all runs for a single `test` block.
class TestReport {
    outcome: Outcome,
    runs: RunReport[],
    // TODO: extras map<string, unknown> — see RunReport comment
}

/// The aggregated result of all tests in a `testset` block.
class TestSetReport {
    outcome: Outcome,
    passed: int,
    failed: int,
    total: int,
    failed_names: string[],
    results: ChildReport[],
    // Parallel to `results` when produced by built-in runners. Optional so
    // existing custom TestSetRunner implementations remain source-compatible.
    result_names: string[]?,
    // TODO: extras map<string, unknown> — see RunReport comment
}

/// A report for a single child — either a `TestReport` or a `TestSetReport`.
type ChildReport = TestReport | TestSetReport;

/// (internal) A named child report used internally when aggregating testset children.
type _NamedChildReport = (string, ChildReport);

/// Runner type aliases — lambda transformers.
/// TestRunner wraps "run test once" into a new execution lambda.
type TestBody = () -> void throws unknown;

type TestSetBody = (mut TestCollector) -> void throws unknown;

type TestReportThunk = () -> TestReport throws never;

type TestSetReportThunk = () -> TestSetReport throws never;

type ChildReportThunk = () -> ChildReport throws never;

type TestRunner = (TestReportThunk) -> TestReportThunk throws never;

/// A named child of a testset. Runners decide when, and whether, to invoke it.
class TestSetChild {
    name: string,
    run: ChildReportThunk,
    // The run this child belongs to: its slots, deadline and schedule.
    test_run: _TestRun,
    // Whether `run` coordinates a nested testset (true) or executes one leaf
    // test body (false). The scheduler admits containers freely (they only
    // spawn and await) and gates leaves on the run's slots, which is what
    // keeps nesting deadlock-free: a container waiting on its children can
    // never be holding the slot those children need.
    is_container: bool,
    // (internal) How likely this child is to be affected by the change under
    // test, in [0, 1]; 0 without `baml test --since`. Built-in schedulers start
    // higher-priority children first.
    priority: float,
    // (internal) Whether the child may still start: false once `--fail-fast`
    // has cut the run off below its priority. Built-in schedulers leave a
    // refused child out of the report, and the CLI lists it as skipped. A
    // custom runner that calls `run` anyway gets a `"skip"` report back.
    admit: () -> bool throws never,
}

/// TestSetRunner receives lazy children and returns the aggregate report.
type TestSetRunner = (TestSetChild[]) -> TestSetReport throws never;

// --- Flat report type for the CLI test runner ---
//
// `TestRegistry.run_filtered` returns this already-aggregated, primitive-only
// shape so the Rust driver prints it directly instead of walking the nested,
// union-wrapped `TestReport | TestSetReport` tree across the FFI boundary.

/// Aggregated, already-flattened report returned to the CLI driver.
///
/// `outcome` is the aggregate verdict (honors testset runners). Counts are
/// leaf-level: `failed` = hard failures, `tolerated` = failing leaves whose
/// enclosing testset runner still passed (e.g. under `PassRate`), `passed` and
/// `total` as usual. `failed_names` are the hard-failure names; `messages` are
/// every failing run's message. The three name arrays partition selected leaf
/// IDs by their actual outcome after applying testset-runner tolerance.
class FlatTestReport {
    outcome: Outcome,
    passed: int,
    failed: int,
    tolerated: int,
    total: int,
    passed_names: string[],
    failed_names: string[],
    tolerated_names: string[],
    /// Per-leaf durations, parallel to the matching name array, when the
    /// executed child partition supplied them; EMPTY when the identities came
    /// from fallback selection/failure correlation (durations unknown there).
    /// `-1` marks an individual leaf with no measured run (an expansion
    /// failure sentinel). Consumers must treat a shorter-than-names array as
    /// "no duration for the tail", never index blindly.
    passed_ms: int[],
    failed_ms: int[],
    tolerated_ms: int[],
    messages: string[],
    /// Selected leaves that never ran: cut off by `--fail-fast`, or abandoned
    /// by a `FailFast` runner. Empty when the run's leaf identities are
    /// incomplete (an older custom runner), where it cannot be known.
    skipped_names: string[],
    /// Whether the available leaf identities account for every execution.
    skipped_names_known: bool,
    /// Priorities applied to registered leaves, keyed by their runtime IDs.
    priorities: map<string, float>,
}
