

function tc_lt(a: (int, string), b: (int, string)) -> bool {
    a < b
}

test "tuple_lt_decides_on_first_unequal_slot" {
    assert.is_true(tc_lt((1, "z"), (2, "a")))
    assert.is_true(tc_lt((1, "a"), (1, "b")))
    assert.is_true(!tc_lt((1, "b"), (1, "a")))
    assert.is_true(!tc_lt((1, "a"), (1, "a")))
}

function tc_ops() -> bool[] {
    own a = (1, 2.5, true);
    own b = (1, 2.5, false);
    [a > b, a >= b, a <= b, b < a, a >= a, a <= a, a > a]
}

test "tuple_ordering_operators" {
    assert.equal(tc_ops(), [true, true, false, true, true, true, false])
}

function tc_cmp(a: (string, int), b: (string, int)) -> baml.ops.Ordering {
    a.cmp(b)
}

test "tuple_cmp_method" {
    assert.is_true(tc_cmp(("a", 1), ("a", 2)) == baml.ops.Ordering.Less)
    assert.is_true(tc_cmp(("b", 1), ("a", 2)) == baml.ops.Ordering.Greater)
    assert.is_true(tc_cmp(("a", 2), ("a", 2)) == baml.ops.Ordering.Equal)
}

function tc_singleton(a: (int,), b: (int,)) -> bool {
    a < b
}

function tc_wide() -> bool {
    (1, 2, 3, 4, 5, 6, 7, 8, 9) < (1, 2, 3, 4, 5, 6, 7, 8, 10)
}

test "tuple_ordering_every_arity" {
    assert.is_true(tc_singleton((1,), (2,)))
    assert.is_true(!tc_singleton((2,), (2,)))
    assert.is_true(tc_wide())
}


function tc_nested(a: ((int, string), bool), b: ((int, string), bool)) -> bool {
    a < b
}

test "nested_tuple_ordering" {
    assert.is_true(tc_nested(((1, "a"), true), ((1, "b"), false)))
    assert.is_true(tc_nested(((1, "a"), false), ((1, "a"), true)))
    assert.is_true(!tc_nested(((2, "a"), false), ((1, "z"), true)))
}


class TcRank {
    rank: int
    label: string
    implements baml.Clone {}
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.rank == other.rank
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.rank.hash(state)
        }
    }
    implements baml.ops.Compare {
        function cmp(self, other: Self) -> baml.ops.Ordering throws never {
            other.rank.cmp(self.rank)
        }
    }
}

function tc_custom_lt() -> bool[] {
    own high = TcRank { rank: 9, label: "a" };
    own low = TcRank { rank: 1, label: "z" };
    own same = TcRank { rank: 9, label: "other" };
    [
        (high.clone(), 0) < (low.clone(), 0),
        (low, 0) < (high.clone(), 0),
        (high.clone(), 0) < (same.clone(), 1),
        (high, 1) < (same, 0),
    ]
}

test "tuple_ordering_honors_custom_slot_compare" {
    assert.equal(tc_custom_lt(), [true, false, true, false])
}

function tc_nested_custom() -> baml.ops.Ordering {
    own a = (1, (TcRank { rank: 1, label: "a" }, "x"));
    own b = (1, (TcRank { rank: 2, label: "b" }, "a"));
    a.cmp(b)
}

test "nested_tuple_ordering_honors_custom_slot_compare" {
    assert.is_true(tc_nested_custom() == baml.ops.Ordering.Greater)
}


function tc_max<T extends baml.ops.Compare>(own a: T, own b: T) -> T {
    if (a < b) { b } else { a }
}

test "tuple_satisfies_compare_bound" {
    assert.equal(tc_max((1, "b"), (1, "a")), (1, "b"))
    assert.equal(tc_max(((0,), 2), ((1,), 0)), ((1,), 0))
}

function tc_pair_lt<A extends baml.ops.Compare, B extends baml.ops.Compare>(
    a: (A, B),
    b: (A, B),
) -> bool {
    a < b
}

function tc_pair_max<A extends baml.ops.Compare, B extends baml.ops.Compare>(
    own a: (A, B),
    own b: (A, B),
) -> (A, B) {
    tc_max(own a, own b)
}

test "slot_bounds_prove_tuple_compare" {
    assert.is_true(tc_pair_lt((1, "a"), (1, "b")))
    assert.is_true(!tc_pair_lt(("b", 1.0), ("a", 2.0)))
    assert.equal(tc_pair_max((2, "a"), (1, "z")), (2, "a"))
}

function tc_sorted() -> (int, string)[] {
    own xs = [(2, "a"), (1, "z"), (1, "b")];
    xs.sort();
    xs
}

test "tuples_sort_lexicographically" {
    assert.equal(tc_sorted(), [(1, "b"), (1, "z"), (2, "a")])
}


function tc_search() -> (bool, int?, int?) {
    own xs = [(1, 2), (3, 4), (1, 2)];
    (xs.includes((1, 2)), xs.index_of((1, 2)), xs.last_index_of((1, 2)))
}

test "list_search_finds_equal_tuples" {
    assert.equal(tc_search(), (true, 0, 2))
}

function tc_search_miss() -> (bool, int?) {
    own xs = [(1, 2)];
    (xs.includes((2, 1)), xs.index_of((1, 3)))
}

test "list_search_misses_unequal_tuples" {
    assert.equal(tc_search_miss(), (false, null))
}

function tc_search_nested() -> bool {
    [(1, [2, 3])].includes((1, [2, 3]))
}

test "list_search_compares_nested_contents" {
    assert.is_true(tc_search_nested())
}

function tc_search_custom() -> (bool, int?) {
    own xs = [(TcRank { rank: 1, label: "a" }, 0), (TcRank { rank: 2, label: "b" }, 0)];
    own probe = (TcRank { rank: 2, label: "different" }, 0);
    (xs.includes(probe), xs.index_of(probe))
}

test "list_search_honors_slot_equals_override" {
    assert.equal(tc_search_custom(), (true, 1))
}

function tc_compile_rejects_move(source: string) -> bool {
    {
        own _ = reflect.Package.compile({ "main.baml": source });
        false
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics.some((d) -> bool {
            d.message.includes("was given to")
        }),
        _ => false,
    }
}

test "list_search_terminates_on_cycles" {
    // Under ownership, constructing a cyclic owned graph through a tuple is
    // rejected at compile time.
    assert.is_true(tc_compile_rejects_move(`
        class TcNode {
            next: (int, TcNode[])
        }
        function tc_cyclic_node() -> TcNode throws never {
            own children: TcNode[] = [];
            own node = TcNode { next: (1, children) };
            children.push(own node);
            node
        }
    `))
}

test "string_rendering_terminates_on_cycles_through_tuples" {
    assert.is_true(tc_compile_rejects_move(`
        class TcNode {
            next: (int, TcNode[])
        }
        function tc_render_cyclic() -> string throws never {
            own children: TcNode[] = [];
            own node = TcNode { next: (1, children) };
            children.push(own node);
            string.from(node)
        }
    `))
}

test "override_rendering_terminates_on_cycles_through_tuples" {
    assert.is_true(tc_compile_rejects_move(`
        class TcShown {
            items: (int, TcShown[])
            implements baml.ToString {
                function to_string(self) -> string throws never {
                    "shown"
                }
            }
        }
        class TcHolder {
            shown: TcShown
            loop: (string, TcHolder[])
        }
        function tc_render_cyclic_override() -> string throws never {
            own holders: TcHolder[] = [];
            own holder = TcHolder { shown: TcShown { items: (0, []) }, loop: ("x", holders) };
            holders.push(own holder);
            string.from((holder, holder.shown))
        }
    `))
}

function tc_render_shared() -> string {
    own shared = [1];
    borrow pair = (shared, shared);
    string.from(pair)
}

test "string_rendering_repeats_shared_values" {
    assert.equal(tc_render_shared(), "([1], [1])")
}
