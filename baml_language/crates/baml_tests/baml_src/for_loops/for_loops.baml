// Unified tests for for-in loops and C-style for loops.
//
// Converted from crates/baml_tests/tests/for_loops.rs. Each Rust test becomes
// a `test` block. Because loop bodies accumulate into locals (which are boxed in
// the test-block VM), all loop logic lives in top-level helper functions whose
// call results compare correctly against literals.
//
// Skipped (ignored upstream):
//   - c_for_with_break_continue: #[ignore = "compiler2: C-style for condition evaluated with TypeError"]
//   - c_for_only_condition:      #[ignore = "compiler2: C-style for loop uses SysOp where Callable expected"]
//   - c_for_endless_break:       #[ignore = "compiler2: C-style for loop uses SysOp where Callable expected"]

// ── for_loop_sum ──────────────────────────────────────────────────────────────

function for_loops_sum(xs: int[]) -> int {
    own result = 0;

    for (borrow x in xs) {
        result += x;
    }

    result
}

test "for_loop_sum" {
    assert.equal(for_loops_sum([1, 2, 3, 4]), 10)
}

// ── for_loop_with_break ───────────────────────────────────────────────────────

function for_loops_for_with_break(xs: int[]) -> int {
    own result = 0;

    for (borrow x in xs) {
        if (x > 10) {
            break;
        }
        result += x;
    }

    result
}

test "for_loop_with_break" {
    assert.equal(for_loops_for_with_break([3, 4, 11, 100]), 7)
}

// ── for_loop_with_continue ────────────────────────────────────────────────────

function for_loops_for_with_continue(xs: int[]) -> int {
    own result = 0;

    for (borrow x in xs) {
        if (x > 10) {
            continue;
        }
        result += x;
    }

    result
}

test "for_loop_with_continue" {
    assert.equal(for_loops_for_with_continue([5, 20, 6]), 11)
}

// ── for_loop_nested ───────────────────────────────────────────────────────────

function for_loops_nested_for(arr_a: int[], arr_b: int[]) -> int {
    own result = 0;

    for (borrow a in arr_a) {
        for (borrow b in arr_b) {
            result += a * b;
        }
    }

    result
}

test "for_loop_nested" {
    assert.equal(for_loops_nested_for([1, 2], [3, 4]), 21)
}

// ── c_for_sum_to_ten ──────────────────────────────────────────────────────────

function for_loops_c_for_sum_to_ten() -> int {
    own s = 0;

    for (own i = 1; i <= 10; i += 1) {
        s += i;
    }

    s
}

test "c_for_sum_to_ten" {
    assert.equal(for_loops_c_for_sum_to_ten(), 55)
}

// ── c_for_with_break_continue ────────────────────────────────────────────────
//
// BUG: UserPanic("parse error") — C-style for with an empty condition slot
// (`for (init;; step)`) compiles but panics at runtime: the empty condition
// is lowered as `baml.sys.panic("parse error")`.
//
// function c_for_with_break_continue() -> int {
//     let s = 0;
//
//     for (let i = 0; ; s += i) {
//         i += 1;
//         if (i > 10) {
//             let x = 0;
//             break;
//         }
//         if (i == 5) {
//             continue;
//         }
//     }
//
//     s
// }
//
// test "c_for_with_break_continue" {
//     assert.equal(c_for_with_break_continue(), 55)
// }

// ── c_for_only_condition ──────────────────────────────────────────────────────
//
// BUG: UserPanic("missing statement") — C-style for with empty init and step
// (`for (; cond;)`) throws UserPanic("missing statement") at runtime.
//
// function c_for_only_condition() -> int {
//     let s = 0;
//
//     for (; false;) {
//     }
//
//     s
// }
//
// test "c_for_only_condition" {
//     assert.equal(c_for_only_condition(), 0)
// }

// ── c_for_endless_break ───────────────────────────────────────────────────────
//
// BUG: UserPanic("missing statement") — C-style for with all slots empty
// (`for (;;)`) throws UserPanic("missing statement") at runtime.
//
// function c_for_endless_break() -> int {
//     let s = 0;
//
//     for (;;) {
//         break;
//     }
//
//     s
// }
//
// test "c_for_endless_break" {
//     assert.equal(c_for_endless_break(), 0)
// }

// ── for_loop_over_let_variable ────────────────────────────────────────────────

function for_loops_sum_let_var() -> int {
    own xs = [1, 2, 3];
    own sum = 0;

    for (borrow x in xs) {
        sum += x;
    }

    sum
}

test "for_loop_over_let_variable" {
    assert.equal(for_loops_sum_let_var(), 6)
}

// ── for_loop_over_let_variable_no_parens ──────────────────────────────────────

function for_loops_sum_let_var_no_parens() -> int {
    own xs = [10, 20, 30];
    own sum = 0;

    for own x in xs {
        sum += x;
    }

    sum
}

test "for_loop_over_let_variable_no_parens" {
    assert.equal(for_loops_sum_let_var_no_parens(), 60)
}

// ── for_loop_final_if_without_semicolon_can_return ────────────────────────────

function for_loops_first_even(xs: int[]) -> int {
    for (borrow x in xs) {
        if (x % 2 == 0) {
            return x;
        }
    }

    -1
}

test "for_loop_final_if_without_semicolon_can_return" {
    assert.equal(for_loops_first_even([1, 3, 4, 7]), 4)
}

// ── for_loop_final_if_else_without_semicolon_can_mutate ──────────────────────

function for_loops_render(xs: string[]) -> string {
    own result = "";

    for (borrow x in xs) {
        if (x == "") {
            result += ".";
        } else {
            result += x;
        }
    }

    result
}

test "for_loop_final_if_else_without_semicolon_can_mutate" {
    assert.equal(for_loops_render(["x", "", "o"]), "x.o")
}

// ── nested_for_loop_final_if_without_semicolon_can_return ────────────────────

function for_loops_has_empty_cell(grid: string[][]) -> bool {
    for (borrow row in grid) {
        for (borrow cell in row) {
            if (cell == "") {
                return true;
            }
        }
    }

    false
}

test "nested_for_loop_final_if_without_semicolon_can_return" {
    assert.is_true(for_loops_has_empty_cell([["x", "o"], ["", "x"]]))
}

// ── for_loop_joined_map_arm (B-1576) ─────────────────────────────────────────
//
// Regression: an `if`/`else` binding whose arms are a plain array and an
// `Array.map` lambda joins while the map's element var is still unsolved,
// so the binding records a syntactic union of lists. The for-loop's element
// demand must judge the canonical spelling once forcing grounds it; 0.17.0
// aborted here (an `Error` element with zero diagnostics reached runtime
// lowering) while 0.16.0 compiled. Sum in the body so the element must be
// `int`, not a leftover projection.

function for_loops_joined_map_arm(xs: int[], b: bool) -> int {
    own ys = if (b) {
        [0]
    } else {
        xs.map((x: int) -> int {
            x + 1
        })
    };
    own n = 0;

    for (borrow y in ys) {
        n = n + y;
    }

    n
}

test "for_loop_joined_map_arm_plain_branch" {
    assert.equal(for_loops_joined_map_arm([1, 2, 3], true), 0)
}

test "for_loop_joined_map_arm_map_branch" {
    assert.equal(for_loops_joined_map_arm([1, 2, 3], false), 9)
}

// Arm order flipped: the map arm joins first, the ground arm second.

function for_loops_joined_map_arm_first(xs: int[], b: bool) -> int {
    own ys = if (b) {
        xs.map((x: int) -> int {
            x + 1
        })
    } else {
        [0]
    };
    own n = 0;

    for (borrow y in ys) {
        n = n + y;
    }

    n
}

test "for_loop_joined_map_arm_first" {
    assert.equal(for_loops_joined_map_arm_first([1, 2, 3], true), 9)
}

// Both arms are map lambdas: two element vars join, neither ground.

function for_loops_joined_both_map_arms(xs: int[], b: bool) -> int {
    own ys = if (b) {
        xs.map((x: int) -> int {
            x * 2
        })
    } else {
        xs.map((x: int) -> int {
            x + 1
        })
    };
    own n = 0;

    for (borrow y in ys) {
        n = n + y;
    }

    n
}

test "for_loop_joined_both_map_arms" {
    assert.equal(for_loops_joined_both_map_arms([1, 2, 3], true), 12)
}

// ── for_loop_generic_iterable_bound (B-1576) ─────────────────────────────────
//
// The same abort hit every `for` over a `T extends baml.iter.Iterable`
// collection: the element is the rigid projection `(T as Iterable).Item`,
// which the runtime carries for per-receiver dispatch - it must not be
// erased to an error for being irreducible at compile time.

function for_loops_count_bounded<T extends baml.iter.Iterable>(own c: T) -> int {
    own n = 0;

    for (borrow y in c) {
        n = n + 1;
    }

    n
}

test "for_loop_generic_iterable_bound_over_list" {
    assert.equal(for_loops_count_bounded([5, 6, 7]), 3)
}

test "for_loop_generic_iterable_bound_over_string" {
    assert.equal(for_loops_count_bounded("abc"), 3)
}

// ── C-style header bindings are per-iteration ─────────────────────────────────
//
// `for (let i = …; cond; step)` gives `i` a fresh cell at the top of the step,
// carrying its value: a closure made in one iteration keeps that iteration's
// `i` while the step advances the next one's (JS and Go semantics).

function for_loops_c_style_header_capture() -> int[] {
    own fs: (() -> int throws never)[] = [];
    for (own i = 1; i <= 3; i += 1) {
        fs.push(() -> int { i })
    }
    own out: int[] = [];
    for (borrow f in fs) { out.push(f()) }
    out
}

test "c_for_header_binding_per_iteration" {
    assert.equal(for_loops_c_style_header_capture(), [1, 2, 3])
}

// `continue` targets the step, so a skipped tail still gets its own cell.
function for_loops_c_style_header_capture_continue() -> int[] {
    own fs: (() -> int throws never)[] = [];
    for (own i = 1; i <= 4; i += 1) {
        if (i == 2) { continue }
        fs.push(() -> int { i })
    }
    own out: int[] = [];
    for (borrow f in fs) { out.push(f()) }
    out
}

test "c_for_header_binding_per_iteration_continue" {
    assert.equal(for_loops_c_style_header_capture_continue(), [1, 3, 4])
}

// A write in the body lands in the current iteration's cell; the step then
// advances the next iteration's copy. Closures see 1, 3, 5, as in JS.
function for_loops_c_style_header_capture_body_writes() -> int[] {
    own fs: (() -> int throws never)[] = [];
    for (own i = 0; i < 6; i += 1) {
        fs.push(() -> int { i });
        i += 1
    }
    own out: int[] = [];
    for (borrow f in fs) { out.push(f()) }
    out
}

test "c_for_header_binding_per_iteration_body_writes" {
    assert.equal(for_loops_c_style_header_capture_body_writes(), [1, 3, 5])
}

// A union of collections: the loop runs whichever one the value is.
function for_loops_pick(b: bool) -> int[] | string[] {
    if (b) { [1, 2] } else { ["a"] }
}

function for_loops_count_union(b: bool) -> int {
    own n = 0;
    for (borrow x in for_loops_pick(b)) {
        n += 1;
    }
    n
}

function for_loops_render_union(b: bool) -> string {
    own out = "";
    for (borrow x in for_loops_pick(b)) {
        match (x) {
            borrow i: int => { out = out + "i" + i.to_string(); }
            borrow s: string => { out = out + "s" + s; }
            _ => { out = out + "?"; }
        }
    }
    out
}

test "for_loop_over_a_union_of_arrays" {
    assert.equal(for_loops_count_union(true), 2);
    assert.equal(for_loops_count_union(false), 1);
    assert.equal(for_loops_render_union(true), "i1i2");
    assert.equal(for_loops_render_union(false), "sa")
}

class ForLoopsPair<T> {
    a: T
    b: T
    implements baml.iter.Iterable {
        type Item = T
        function iter(own self) -> baml.iter.Iterator<Item = T, Error = never> throws never {
            own ForLoopsPair<T> { a, b } = self;
            [a, b].iter()
        }
    }
}

type ForLoopsSource = ForLoopsPair<string> | string[];

function for_loops_join_alias(own source: ForLoopsSource) -> string {
    own out = "";
    for (borrow s in source) {
        match (s) {
            borrow s: string => { out = out + s; }
            _ => { out = out + "?"; }
        }
    }
    out
}

test "for_loop_over_an_aliased_union_of_a_class_and_an_array" {
    assert.equal(for_loops_join_alias(ForLoopsPair { a: "x", b: "y" }), "xy");
    assert.equal(for_loops_join_alias(["p", "q", "r"]), "pqr")
}

function list_or_set(b: bool) -> int[] | baml.Set<int> {
  if (b) { [1, 2] } else { own s = baml.Set.new<int>(); s.add(5); s }
}
function count_list_or_set(b: bool) -> int {
  own n = 0;
  for (borrow x in list_or_set(b)) { n += 1; }
  n
}
test "for_loop_over_a_union_of_a_list_and_a_set" {
  assert.equal(count_list_or_set(true), 2);
  assert.equal(count_list_or_set(false), 1)
}

// A loop's binding starts after its collection: `rows` there is the function,
// also where it is passed as a value.
function rows() -> int[] { [1, 2, 3] }

function for_loops_call(source: () -> int[] throws never) -> int[] { source() }

function for_loops_first(source: () -> int[] throws never) -> int { source()[0] }

function for_loops_collection_names_shadowed_function() -> int {
    own sum = 0;
    for (borrow rows in for_loops_call(rows)) {
        sum += rows
    }
    sum
}

function for_loops_while_let_names_shadowed_function() -> int {
    while own rows: int = for_loops_first(rows) {
        return rows
    }
    0
}

test "for_collection_names_shadowed_function" {
    assert.equal(for_loops_collection_names_shadowed_function(), 6)
}

test "while_let_scrutinee_names_shadowed_function" {
    assert.equal(for_loops_while_let_names_shadowed_function(), 1)
}
