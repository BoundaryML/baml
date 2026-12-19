function Quorum(n: int, m: int) -> TestRunner {
    if (n <= 0) {
        baml.sys.panic("testing.Quorum requires n > 0")
    } else if (m < 0 || m > n) {
        baml.sys.panic("testing.Quorum requires 0 <= m <= n")
    } else {
        null
    }

    return (run_once) -> TestReportThunk {
        () -> TestReport {
            let runs: RunReport[] = [];
            let passes = 0;
            for (let i = 0; i < n; i += 1) {
                let report = run_once();
                for (let run in report.runs) {
                    runs.push(run)
                }
                if (report.outcome == "pass") {
                    passes += 1;
                } else {
                    null
                }
            }
            let outcome: Outcome = if (passes >= m) { "pass" } else { "fail" };
            TestReport {
                outcome: outcome,
                runs: runs,
            }
        }
    };
}

function Retry(max_attempts: int) -> TestRunner {
    if (max_attempts <= 0) {
        baml.sys.panic("testing.Retry requires max_attempts > 0")
    } else {
        null
    }

    return (run_once) -> TestReportThunk {
        () -> TestReport {
            let runs: RunReport[] = [];
            let passed = false;
            let attempts = 0;
            while (attempts < max_attempts && !passed) {
                let report = run_once();
                attempts += 1;
                for (let run in report.runs) {
                    runs.push(run)
                }
                if (report.outcome == "pass") {
                    passed = true;
                } else {
                    null
                }
            }
            let outcome: Outcome = if (passed) { "pass" } else { "fail" };
            TestReport {
                outcome: outcome,
                runs: runs,
            }
        }
    };
}

function PassRate(threshold: float) -> TestSetRunner {
    if (threshold < 0.0 || threshold > 1.0) {
        baml.sys.panic("testing.PassRate requires 0.0 <= threshold <= 1.0")
    } else {
        null
    }

    return (children) -> TestSetReport {
        let report = root._run_children_parallel(children);
        let outcome: Outcome = if (report.total == 0) {
            "pass"
        } else if ((report.passed + 0.0) / (report.total + 0.0) >= threshold) {
            "pass"
        } else {
            "fail"
        };
        TestSetReport {
            outcome: outcome,
            passed: report.passed,
            failed: report.failed,
            total: report.total,
            failed_names: report.failed_names,
            results: report.results,
            result_names: report.result_names,
        }
    };
}

function Sequential() -> TestSetRunner {
    return (children) -> TestSetReport { root._run_children_sequential(children, false) };
}

function FailFast() -> TestSetRunner {
    return (children) -> TestSetReport { root._run_children_sequential(children, true) };
}

function _run_children_sequential(children: TestSetChild[], fail_fast: bool) -> TestSetReport {
    let named_results: _NamedChildReport[] = [];
    for (let index = 0; index < children.length(); index += 1) {
        let child = children[index];
        let run = child.test_run;
        let leaf = !child.is_container;
        if (leaf) {
            if (!run.schedule.admits(child.priority)) {
                continue;
            }
            run.acquire(child.name, child.priority);
            if (!(child.admit)()) {
                run.release();
                continue;
            }
        } else {
            if (run.schedule.priorities.length() > 0) {
                run.reserve(child.name, child.priority)
            } else {
                null
            }
            if (!(child.admit)()) {
                run.unreserve(child.name);
                continue;
            }
        }
        let report = (child.run)();
        let outcome = match (report) {
            let r: TestReport => r.outcome,
            let r: TestSetReport => r.outcome,
        };
        let stop = fail_fast && outcome != "pass" && outcome != "skip";
        if (leaf) {
            if (!stop && run.schedule.priorities.length() > 0) {
                if let parent: string = run.leaf_parents.get(child.name) {
                    for (let next = index + 1; next < children.length(); next += 1) {
                        if (run.schedule.admits(children[next].priority)) {
                            run.reserve(parent, children[next].priority);
                            break;
                        }
                    }
                }
            }
            run.release();
        }
        if (outcome == "skip") {
            continue;
        }
        named_results.push((child.name, report));
        if (stop) {
            return root._aggregate_reports(named_results);
        } else {
            null
        }
    }
    root._aggregate_reports(named_results)
}
