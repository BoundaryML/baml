test "enumerate is lazy, restarts its counter, and preserves nullable slots" {
    own values = baml.sync.Mutex.new<string?[]>(["a", null]);
    own enumerated = SharedArrayIter.new(values.clone()).enumerate();
    values.with((g) -> {
        g.push("c");
    });
    own pairs = enumerated.collect();
    assert.equal(pairs, [(0, "a"), (1, null), (2, "c")]);
    assert.is_true(reflect.Type.of_value(pairs[0]) == reflect.Type.of<(int, string?)>());
    assert.equal(SharedArrayIter.new(values.clone()).enumerate().take(1).collect(), [(0, "a")]);
    assert.equal("ab".enumerate().collect(), [(0, "a"), (1, "b")]);
    own cursor = [4, 5, 6].iter();
    cursor.next();
    assert.equal(cursor.enumerate().collect(), [(0, 5), (1, 6)]);
    own empty: int[] = [];
    assert.equal(empty.enumerate().collect().length(), 0)
}

test "enumerate errors do not spend a position" {
    own cursor = FlakyIterator.new([10, 20], 1).enumerate();
    assert.equal(cursor.next(), (0, 10));
    own caught = false;
    {
        cursor.next();
    } catch (e) {
        baml.errors.InvalidArgument => {
            caught = true;
        }
    };
    assert.is_true(caught);
    assert.equal(cursor.collect(), [(1, 20)])
}

test "zip is lazy and stops at the shorter side" {
    own left = baml.sync.Mutex.new([1, 2, 3]);
    own right: string?[] = ["a", null];
    own pairs = SharedArrayIter.new(left.clone()).zip(right.clone());
    left.with((g) -> {
        g[0] = 10;
    });
    assert.equal(pairs.collect(), [(10, "a"), (2, null)]);
    own empty: int[] = [];
    assert.equal(empty.clone().zip(own right).collect().length(), 0);
    assert.equal(SharedArrayIter.new(left.clone()).zip(own empty).collect().length(), 0);
    assert.equal([1].zip(["a", "b"]).collect(), [(1, "a")])
}

test "zip retains its left element across a right error" {
    own left_items = baml.sync.Mutex.new([1, 2, 3]);
    own pulled = baml.sync.Mutex.new(0);
    own pulled_cb = pulled.clone();
    own left = SharedArrayIter.new(left_items.clone()).map((x: int) -> int |own pulled_cb| {
        pulled_cb.with((g) -> {
        g += 1;
        x
        })
    });
    own pairs = left.zip(FlakyIterator.new([10, 20], 0));
    own caught = false;
    {
        pairs.next();
    } catch (e) {
        baml.errors.InvalidArgument => {
            caught = true;
        }
    };
    assert.is_true(caught);
    assert.equal(pairs.collect(), [(1, 10), (2, 20)]);
    pulled.with((g) -> {
    assert.equal(g, 3)
    })
}

test "zip propagates left errors before pulling the right side" {
    own right = [10, 20].iter();
    own pairs = FlakyIterator.new([1, 2], 0).zip(own right);
    own caught = false;
    {
        pairs.next();
    } catch (e) {
        baml.errors.InvalidArgument => {
            caught = true;
        }
    };
    assert.is_true(caught);
    assert.equal(pairs.collect(), [(1, 10), (2, 20)])
}

test "zip stays done after either non-fused source ends" {
    own left_ends = ResumableIterator.new([1, 2], 1).zip([10, 20]);
    assert.equal(left_ends.next(), (1, 10));
    assert.is_true(left_ends.next() is baml.iter.Done);
    assert.is_true(left_ends.next() is baml.iter.Done);
    own right_ends = [1, 2, 3].zip(ResumableIterator.new([10, 20], 1));
    assert.equal(right_ends.next(), (1, 10));
    assert.is_true(right_ends.next() is baml.iter.Done);
    assert.is_true(right_ends.next() is baml.iter.Done)
}

test "unzip preserves order, empty types, and nullable values" {
    own pairs: (string, int?)[] = [("a", null), ("b", 2)];
    own (own keys, own values) = baml.iter.unzip(own pairs);
    assert.equal(keys, ["a", "b"]);
    assert.equal(values, [null, 2]);
    assert.is_true(reflect.Type.of_value(values) == reflect.Type.of<int?[]>());
    assert.equal(baml.iter.unzip([1, 2].zip(["a", "b"])), ([1, 2], ["a", "b"]));
    own empty: (string, int)[] = [];
    own result = baml.iter.unzip(own empty);
    assert.equal(result.0.length(), 0);
    assert.is_true(reflect.Type.of_value(result) == reflect.Type.of<(string[], int[])>())
}

test "partition calls its predicate once and preserves order and nullable types" {
    own values: int?[] = [1, null, 2, null, 3];
    own calls = 0;
    own (own accepted, own rejected) = values.iter().partition((value: int?) -> bool |mut calls| {
        calls += 1;
        value != null
    });
    assert.equal(accepted, [1, 2, 3]);
    assert.equal(rejected, [null, null]);
    assert.equal(calls, 5);
    assert.is_true(reflect.Type.of_value(accepted) == reflect.Type.of<int?[]>());
    own empty: int[] = [];
    assert.equal(
        empty.iter().partition((x: int) -> bool {
            true
        }),
        ([], []),
    )
}

test "tuple consumers propagate source and predicate errors" {
    own caught = 0;
    {
        baml.iter.unzip(FlakyIterator.new([1], 0).enumerate());
    } catch (e) {
        baml.errors.InvalidArgument => {
            caught += 1;
        }
    };
    {
        FlakyIterator.new([1], 0).partition((x: int) -> bool {
            true
        });
    } catch (e) {
        baml.errors.InvalidArgument => {
            caught += 1;
        }
    };
    {
        [1].iter().partition((x: int) -> bool throws baml.errors.InvalidArgument {
            throw baml.errors.InvalidArgument { message: "predicate" }
        });
    } catch (e) {
        baml.errors.InvalidArgument => {
            caught += 1;
        }
    };
    assert.equal(caught, 3)
}

test "tuple item inference normalizes inherited associated types" {
    root.compiler.AssertCompiles(
        {
            "inherited.baml": `
                interface Source { type Item; }
                interface Derived requires Source<Item = Self.Item> { type Item; }
                function take_pair<A, B>(source: Source<Item = (A, B)>) -> int throws never { 0 }
                function existential(source: Derived<Item = (int, string)>) -> int throws never {
                    take_pair(source)
                }
                function bounded<S extends Derived<Item = (int, string)>>(source: S) -> int throws never {
                    take_pair(source)
                }
            `,
        },
    )
}

test "zip retains nullable left slots and both source error types" {
    own left: int?[] = [null, 1];
    own pairs = left.zip(["a", "b"]).collect();
    assert.equal(pairs, [(null, "a"), (1, "b")]);
    assert.is_true(reflect.Type.of_value(pairs[0]) == reflect.Type.of<(int?, string)>());
    own errors = [1].iter()
        .map((x: int) -> int throws string {
            throw "left"
        })
        .zip(FlakyIterator.new([10], 0));
    own caught = false;
    {
        errors.next();
    } catch (e) {
        string => {
            caught = true;
        },
        baml.errors.InvalidArgument => {},
    };
    assert.is_true(caught)
}
