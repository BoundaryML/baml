// A testset body is ordinary code that runs when the testset expands: `let`,
// `for`, `while` and `if` decide which tests and nested testsets it registers,
// and a test's name may be any string expression. Expanding a set and running
// what it registered must both succeed, and every registered test must see the
// bindings of the iteration that registered it.
//
// The names a testset registered are checked by its runner, `expect_children`,
// since a runner is the only code that sees them.

/// Runs the children one at a time, in registration order, and fails the
/// testset unless their names are exactly `leaves`, in that order.
///
/// A registered name is qualified by the testsets around it, so only its last
/// segment is compared.
function expect_children(leaves: string[]) -> testing.TestSetRunner {
    (children) -> testing.TestSetReport {
        let report = (testing.Sequential())(children);
        let names: string[] = [];
        for (let child in children) {
            let segments = child.name.split("::");
            names.push(segments[segments.length() - 1]);
        }
        if (names == leaves) {
            report
        } else {
            testing.TestSetReport {
                outcome: "fail",
                passed: report.passed,
                failed: report.failed,
                total: report.total,
                failed_names: report.failed_names,
                results: report.results,
                result_names: report.result_names,
            }
        }
    }
}

// A test name may be a computed expression, not only a literal.
testset "computed name" with expect_children(["case_a"]) {
    test "case_" + "a" {
        null
    }
}

// A `for` over an array literal registers one test per element; repeated names
// are numbered.
testset "for over a literal" with expect_children(["check", "check#2", "check#3"]) {
    for (let case in ["a", "b", "c"]) {
        test "check" {
            assert.equal(case.length(), 1)
        }
    }
}

// The same, iterating a `let`-bound array.
testset "for over a let" with expect_children(["check", "check#2", "check#3"]) {
    let cases: string[] = ["a", "b", "c"];
    for (let case in cases) {
        test "check" {
            assert.equal(case.length(), 1)
        }
    }
}

// A loop variable can name the test it registers, and each test sees its own
// iteration's value.
testset "loop variable as name" with expect_children(["a", "b"]) {
    let items: string[] = ["a", "b"];
    for (let item in items) {
        test item {
            assert.is_true(item == "a" || item == "b")
        }
    }
}

// Indexing a `let`-bound array works both in a test's name and in its body.
testset "indexed let" with expect_children(["case: a"]) {
    let cases: string[] = ["a", "b", "c"];
    test "case: " + cases[0] {
        assert.equal(cases[0], "a")
    }
}

// A `while` condition reads `let` bindings, and the loop registers one test per
// iteration.
testset "while over a let" with expect_children(["item", "item#2", "item#3"]) {
    let names: string[] = ["x", "y", "z"];
    let i = 0;
    while (i < names.length()) {
        test "item" {
            assert.is_true(true)
        }
        i += 1;
    }
}

// `let` bindings concatenate into a test name.
testset "let concat name" with expect_children(["hello_world"]) {
    let prefix = "hello";
    let suffix = "world";
    test prefix + "_" + suffix {
        assert.is_true(true)
    }
}

// An `if` on a `let`-bound condition decides whether a test is registered.
testset "if on a let" with expect_children(["gated"]) {
    let enabled = true;
    if (enabled) {
        test "gated" {
            assert.is_true(true)
        }
    }
}

// A loop variable names a nested testset; each nested set expands in turn and
// its test sees that iteration's value.
testset "nested testset per iteration" with expect_children(["alpha", "beta"]) {
    let items: string[] = ["alpha", "beta"];
    for (let item in items) {
        testset item with expect_children(["check"]) {
            test "check" {
                assert.is_true(item == "alpha" || item == "beta")
            }
        }
    }
}

// The nested testset's test name is computed from the loop variable, so the
// inner runner pins which iteration registered it.
testset "nested concat names" with expect_children(["happy", "sad"]) {
    let topics: string[] = ["happy", "sad"];
    for (let topic in topics) {
        testset topic with expect_children(["basic " + topic]) {
            test "basic " + topic {
                assert.is_true(topic == "happy" || topic == "sad")
            }
        }
    }
}

// Tests capture the testset's `let` bindings; a test's own `let` shadows one of
// the same name without changing what a sibling sees.
testset "let capture and shadowing" {
    let base: int = 10;
    let v: string = "outer";

    test "capture" {
        let x: int = base + 1;
        assert.equal(x, 11);
    }

    test "shadow" {
        let v: string = "inner";
        assert.equal(v, "inner");
    }

    test "ref_outer" {
        assert.equal(v, "outer");
    }
}
