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

    return (own run_once) -> TestReportThunk {
        () -> TestReport |own run_once| {
            own all_runs: RunReport[] = [];
            own passes = 0;
            for (own i = 0; i < n; i += 1) {
                own TestReport { outcome, runs } = run_once();
                for (own run in runs) {
                    all_runs.push(own run)
                }
                if (outcome == "pass") {
                    passes += 1;
                } else {
                    null
                }
            }
            own final_outcome: Outcome = if (passes >= m) { "pass" } else { "fail" };
            TestReport {
                outcome: final_outcome,
                runs: own all_runs,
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

    return (own run_once) -> TestReportThunk {
        () -> TestReport |own run_once| {
            own all_runs: RunReport[] = [];
            own passed = false;
            own attempts = 0;
            while (attempts < max_attempts && !passed) {
                own TestReport { outcome, runs } = run_once();
                attempts += 1;
                for (own run in runs) {
                    all_runs.push(own run)
                }
                if (outcome == "pass") {
                    passed = true;
                } else {
                    null
                }
            }
            own final_outcome: Outcome = if (passed) { "pass" } else { "fail" };
            TestReport {
                outcome: final_outcome,
                runs: own all_runs,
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
        own TestSetReport {
            outcome: _,
            passed,
            failed,
            total,
            failed_names,
            results,
            result_names,
        } = root._run_children_parallel(children);
        own outcome: Outcome = if (total == 0) {
            "pass"
        } else if ((passed + 0.0) / (total + 0.0) >= threshold) {
            "pass"
        } else {
            "fail"
        };
        TestSetReport {
            outcome: outcome,
            passed: passed,
            failed: failed,
            total: total,
            failed_names: own failed_names,
            results: own results,
            result_names: own result_names,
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

function _run_children_sequential(children: TestSetChild[], fail_fast: bool) -> TestSetReport {
    own named_results: _NamedChildReport[] = [];
    for (own i = 0; i < children.length(); i += 1) {
        borrow child = children[i];
        // A leaf holds one of the run's slots while it runs, as under the
        // parallel dispatcher, so `--max-concurrency` holds across testsets.
        borrow run = child.test_run;
        own leaf = !child.is_container;
        if (leaf) {
            if (!run.schedule.admits()) {
                continue;
            }
            run.acquire();
            // `--fail-fast` may have fired while this leaf waited for a slot.
            if (!(child.admit)()) {
                run.release();
                continue;
            }
        } else if (!(child.admit)()) {
            continue;
        }
        own report = (child.run)();
        own outcome = match (report) {
            borrow r: TestReport => r.outcome,
            borrow r: TestSetReport => r.outcome,
        };
        own stop = fail_fast && outcome != "pass" && outcome != "skip";
        if (leaf) {
            run.release();
        }
        if (outcome == "skip") {
            continue;
        }
        named_results.push((child.name, report));
        if (stop) {
            return root._aggregate_reports(own named_results);
        } else {
            null
        }
    }
    root._aggregate_reports(own named_results)
}
