// The built-in test runners and the `with` clause that attaches them.
//
// Nothing else in the repository uses that clause, so this fixture is the only
// coverage for the whole path: the parser's contextual `with`, the runner
// argument the compiler synthesizes into `register_test`/`register_test_set`,
// and the five runners in `baml_std/testing/runners.baml`.
//
// A runner is only interesting when the thing it wraps FAILS, so the failing
// cases are asserted through `expect_fail` / `expect_set_fail`, which invert
// the verdict. That pins the failure without failing the suite.

/// Inverts a test's verdict: it passes if and only if its body fails.
///
/// Pass `inner` to wrap another runner first — that is how a test asserts the
/// inner runner reported failure, and it exercises runner composition.
function expect_fail(own inner: testing.TestRunner? = null) -> testing.TestRunner {
    (own run_once) -> testing.TestReportThunk |own inner| {
        own wrapped = if borrow runner: testing.TestRunner = inner {
            runner(own run_once)
        } else {
            run_once
        };
        () -> testing.TestReport |own wrapped| {
            own testing.TestReport { outcome, runs } = wrapped();
            own inverted: testing.Outcome = if (outcome == "pass") {
                "fail"
            } else {
                "pass"
            };
            testing.TestReport { outcome: inverted, runs: own runs }
        }
    }
}

/// Inverts a testset runner's verdict, and requires that it ran exactly
/// `ran` children.
///
/// The child count is the only way to observe that a runner stopped early, so
/// it is checked here rather than asserted: a mismatch has to surface as a
/// failing testset, because a `TestSetRunner` is `throws never`.
function expect_set_fail(own inner: testing.TestSetRunner, ran: int) -> testing.TestSetRunner {
    (children) -> testing.TestSetReport |own inner| {
        own testing.TestSetReport {
            outcome,
            passed,
            failed,
            total,
            failed_names,
            results,
            result_names,
        } = inner(children);
        own inverted: testing.Outcome = if (outcome != "pass" && results.length() == ran) {
            "pass"
        } else {
            "fail"
        };
        testing.TestSetReport {
            outcome: inverted,
            passed: passed,
            failed: failed,
            total: total,
            failed_names: own failed_names,
            results: own results,
            result_names: own result_names,
        }
    }
}

testset "retry" with testing.Sequential() {
    own attempts = baml.sync.Mutex.new(0);

    test "passes once an attempt succeeds" with testing.Retry(3) {
        attempts.with((a) -> {
        a += 1;
        assert.is_true(a >= 3);
        })
    }

    test "stopped retrying at the first pass" {
        attempts.with((a) -> {
        assert.equal(a, 3);
        })
    }
}

testset "retry exhausted" with testing.Sequential() {
    own tries = baml.sync.Mutex.new(0);

    test "fails after max_attempts" with expect_fail(inner = testing.Retry(2)) {
        tries.with((t) -> {
        t += 1;
        assert.is_true(false);
        })
    }

    test "ran exactly max_attempts times" {
        tries.with((t) -> {
        assert.equal(t, 2);
        })
    }
}

// `Quorum(n, m)` runs the body `n` times and passes when at least `m` of those
// runs passed — n is the run count, m the required passes.
testset "quorum" with testing.Sequential() {
    own runs = baml.sync.Mutex.new(0);

    test "passes when enough runs pass" with testing.Quorum(3, 2) {
        runs.with((r) -> {
        r += 1;
        // Fails only on the third run, leaving 2 passes out of 3.
        assert.is_true(r != 3);
        })
    }

    test "ran every run, not just until the quorum was met" {
        runs.with((r) -> {
        assert.equal(r, 3);
        })
    }
}

testset "quorum shortfall" with testing.Sequential() {
    own runs = baml.sync.Mutex.new(0);

    test "fails when too few runs pass" with expect_fail(inner = testing.Quorum(3, 3)) {
        runs.with((r) -> {
        r += 1;
        assert.is_true(r != 2);
        })
    }

    test "still ran the full count" {
        runs.with((r) -> {
        assert.equal(r, 3);
        })
    }
}

// One failing leaf out of two is exactly the 0.5 threshold, so the testset
// passes and the failure is tolerated rather than propagated.
testset "pass rate tolerates a minority" with testing.PassRate(0.5) {
    test "passes" {
        null
    }

    test "fails but is tolerated" {
        assert.is_true(false);
    }
}

// One passing leaf out of three is below a 0.7 threshold, so the testset fails
// after running every child.
testset "pass rate fails below its threshold" with expect_set_fail(testing.PassRate(0.7), 3) {
    test "passes" {
        null
    }

    test "fails once" {
        assert.is_true(false);
    }

    test "fails twice" {
        assert.is_true(false);
    }
}

// FailFast must abandon the testset at the first non-passing child, so exactly
// one child report comes back even though two were registered.
testset "fail fast stops at the first failure" with expect_set_fail(testing.FailFast(), 1) {
    test "fails first" {
        assert.is_true(false);
    }

    test "must not run" {
        null
    }
}

// Sequential runs children in registration order; each child records itself and
// the last one checks the sequence.
testset "sequential preserves order" with testing.Sequential() {
    own order: baml.sync.Mutex<string[]> = baml.sync.Mutex.new([]);

    test "first" {
        order.with((o) -> {
        o.push("first");
        })
    }

    test "second" {
        order.with((o) -> {
        o.push("second");
        })
    }

    test "third sees the two before it" {
        order.with((o) -> {
        assert.equal(o.join(","), "first,second");
        })
    }
}

// A body that throws a declared error fails its test rather than escaping the
// runner.
function throw_boom() -> void throws string {
    throw "boom"
}

test "a typed throw fails the test" with expect_fail() {
    throw_boom()
}
