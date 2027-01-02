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
function expect_children(own leaves: string[]) -> testing.TestSetRunner {
    (children) -> testing.TestSetReport |own leaves| {
        own report = (testing.Sequential())(children);
        own names: string[] = [];
        for (borrow child in children) {
            own segments = child.name.split("::");
            names.push(segments[segments.length() - 1]);
        }
        if (names == leaves) {
            report
        } else {
            own testing.TestSetReport {
                passed,
                failed,
                total,
                failed_names,
                results,
                result_names,
            } = report;
            testing.TestSetReport {
                outcome: "fail",
                passed,
                failed,
                total,
                failed_names,
                results,
                result_names,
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
    for (borrow case in ["a", "b", "c"]) {
        test "check" {
            assert.equal(case.length(), 1)
        }
    }
}

// The same, iterating a `let`-bound array.
testset "for over a let" with expect_children(["check", "check#2", "check#3"]) {
    own cases: string[] = ["a", "b", "c"];
    for (borrow case in cases) {
        test "check" {
            assert.equal(case.length(), 1)
        }
    }
}

// A loop variable can name the test it registers, and each test sees its own
// iteration's value.
testset "loop variable as name" with expect_children(["a", "b"]) {
    own items: string[] = ["a", "b"];
    for (borrow item in items) {
        test item {
            assert.is_true(item == "a" || item == "b")
        }
    }
}

// Indexing a `let`-bound array works both in a test's name and in its body.
testset "indexed let" with expect_children(["case: a"]) {
    own cases: string[] = ["a", "b", "c"];
    own first = cases[0];
    test "case: " + cases[0] {
        assert.equal(first, "a")
    }
}

// A `while` condition reads `let` bindings, and the loop registers one test per
// iteration.
testset "while over a let" with expect_children(["item", "item#2", "item#3"]) {
    own names: string[] = ["x", "y", "z"];
    own i = 0;
    while (i < names.length()) {
        test "item" {
            assert.is_true(true)
        }
        i += 1;
    }
}

// `let` bindings concatenate into a test name.
testset "let concat name" with expect_children(["hello_world"]) {
    own prefix = "hello";
    own suffix = "world";
    test prefix + "_" + suffix {
        assert.is_true(true)
    }
}

// An `if` on a `let`-bound condition decides whether a test is registered.
testset "if on a let" with expect_children(["gated"]) {
    own enabled = true;
    if (enabled) {
        test "gated" {
            assert.is_true(true)
        }
    }
}

// A loop variable names a nested testset; each nested set expands in turn and
// its test sees that iteration's value.
testset "nested testset per iteration" with expect_children(["alpha", "beta"]) {
    own items: string[] = ["alpha", "beta"];
    for (borrow item in items) {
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
    own topics: string[] = ["happy", "sad"];
    for (borrow topic in topics) {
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
    own base: int = 10;
    own v: string = "outer";

    test "capture" {
        own x: int = base + 1;
        assert.equal(x, 11);
    }

    test "shadow" {
        own v: string = "inner";
        assert.equal(v, "inner");
    }

    test "ref_outer" {
        assert.equal(v, "outer");
    }
}
