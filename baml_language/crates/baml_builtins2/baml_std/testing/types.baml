type Outcome = "pass" | "fail" | "error" | "skip";

class RunReport {
    outcome: Outcome,
    duration_ms: int,
    message: string?,
}

class TestReport {
    outcome: Outcome,
    runs: RunReport[],
}

class TestSetReport {
    outcome: Outcome,
    passed: int,
    failed: int,
    total: int,
    failed_names: string[],
    results: ChildReport[],
    result_names: string[]?,
}

type ChildReport = TestReport | TestSetReport;

type _NamedChildReport = (string, ChildReport);

type TestBody = () -> void throws unknown;

type TestSetBody = (TestCollector) -> void throws unknown;

type TestReportThunk = () -> TestReport throws never;

type TestSetReportThunk = () -> TestSetReport throws never;

type ChildReportThunk = () -> ChildReport throws never;

type TestRunner = (TestReportThunk) -> TestReportThunk throws never;

class TestSetChild {
    name: string,
    run: ChildReportThunk,
    test_run: _TestRun,
    is_container: bool,
    priority: float,
    admit: () -> bool throws never,
}

type TestSetRunner = (TestSetChild[]) -> TestSetReport throws never;

class FlatTestReport {
    outcome: Outcome,
    passed: int,
    failed: int,
    tolerated: int,
    total: int,
    passed_names: string[],
    failed_names: string[],
    tolerated_names: string[],
    passed_ms: int[],
    failed_ms: int[],
    tolerated_ms: int[],
    messages: string[],
    skipped_names: string[],
    skipped_names_known: bool,
    priorities: map<string, float>,
}
