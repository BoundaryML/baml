/// Creates a test runner that runs the body `n` times and passes when at
/// least `m` of those runs passed.
///
/// Every one of the `n` runs happens, even once `m` passes are in hand.
///
/// # Parameters
///
/// - `n`: how many times to run the body. Must be positive.
/// - `m`: how many of those runs must pass. Must be in `[0, n]`.
///
/// # Panics
///
/// - `baml.panics.UserPanic` if `n <= 0`, or `m` is outside `[0, n]`.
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
                    runs.push(move run)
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

/// Creates a test runner that retries a test up to `max_attempts` times.
/// Tests fail if there are no passes after `max_attempts` attempts.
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
                    runs.push(move run)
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

/// Creates a test runner that requires a pass rate of at least `threshold` to pass.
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

/// Creates a testset runner that runs children one at a time, in
/// registration order, instead of in parallel.
function Sequential() -> TestSetRunner {
    return (children) -> TestSetReport { root._run_children_sequential(children, false) };
}

/// Creates a testset runner that runs children in registration order and
/// abandons the testset at the first child that does not pass.
///
/// The children after it are never run, so they appear in no report.
function FailFast() -> TestSetRunner {
    return (children) -> TestSetReport { root._run_children_sequential(children, true) };
}

/// (internal)
function _run_children_sequential(children: TestSetChild[], fail_fast: bool) -> TestSetReport {
    let named_results: _NamedChildReport[] = [];
    for (let index = 0; index < children.length(); index += 1) {
        // A leaf holds one of the run's slots while it runs, as under the
        // parallel dispatcher, so `--max-concurrency` holds across testsets.
        let run = children[index].test_run.clone();
        let child_name = children[index].name;
        let child_priority = children[index].priority;
        let leaf = !children[index].is_container;
        if (leaf) {
            // Keep the parent's reservation until the leaf enters the queue.
            if (!run.schedule.admits(child_priority)) {
                continue;
            }
            run.acquire(child_name, child_priority);
            // The cutoff may have risen while this leaf waited for a slot.
            if (!(children[index].admit)()) {
                run.release();
                continue;
            }
        } else {
            // Transfer the reservation to the nested testset before it expands.
            if (run.schedule.priorities.length() > 0) {
                run.reserve(child_name, child_priority)
            } else {
                null
            }
            if (!(children[index].admit)()) {
                run.unreserve(child_name);
                continue;
            }
        }
        let report = (children[index].run)();
        let outcome = match (report) {
            let r: TestReport => r.outcome,
            let r: TestSetReport => r.outcome,
        };
        let stop = fail_fast && outcome != "pass" && outcome != "skip";
        if (leaf) {
            // Advertise the next eligible child while this leaf still holds
            // its slot. Its admission transfers or clears this reservation.
            if (!stop && run.schedule.priorities.length() > 0) {
                if let parent: string = run.leaf_parent(child_name) {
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
        named_results.push((child_name, report));
        if (stop) {
            return root._aggregate_reports(named_results);
        } else {
            null
        }
    }
    root._aggregate_reports(named_results)
}
