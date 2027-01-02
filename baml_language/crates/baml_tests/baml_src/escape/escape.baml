// Arrays whose escape analysis differs, each grown well past the 8 KiB
// large-object threshold so storage is outgrown, copied and released many
// times. Native code pushes onto an array escape analysis proves
// thread-local without a lock and releases its outgrown storage at once;
// every other array takes the locked path. An array proven local to its
// function has its large storage released where a loop or a branch leaves it
// dead. Whatever path an array takes,
// its elements must survive each growth, including under GC stress.
//
// Every case is a no-argument `bool` helper asserted with `assert.is_true`.
// The corpus is one project, so every declaration carries an `Esc` / `esc_`
// prefix.

class EscPoint {
    x: int,
    y: int,
}

class EscHolder {
    mut items: int[],
}

// Each array ends at this length: 80 KiB of storage.
function esc_n() -> int {
    5000
}

// Sum of `0..n`.
function esc_triangle(n: int) -> int {
    n * (n - 1) / 2
}

function esc_ints_ok(xs: int[], n: int) -> bool {
    own sum = 0;
    for (borrow x in xs) {
        sum += x;
    }
    own ends = xs[0] == 0 && xs[n - 1] == n - 1 && xs[n / 2] == n / 2;
    xs.length() == n && sum == esc_triangle(n) && ends
}

// Never leaves this function: thread-local, and released once its loops end.
function esc_local_ints() -> bool {
    own xs: int[] = [];
    for (own i = 0; i < esc_n(); i += 1) {
        xs.push(i);
    }
    esc_ints_ok(xs, esc_n())
}

// Objects move during collections while their array's storage is replaced.
function esc_local_objects() -> bool {
    own points: EscPoint[] = [];
    for (own i = 0; i < esc_n(); i += 1) {
        points.push(EscPoint { x: i, y: i * 2 });
    }
    own ok = points.length() == esc_n();
    for (own i = 0; i < esc_n(); i += 1) {
        borrow p = points[i];
        ok = ok && p.x == i && p.y == i * 2;
    }
    ok
}

function esc_make(n: int) -> int[] {
    own xs: int[] = [];
    for (own i = 0; i < n; i += 1) {
        xs.push(i);
    }
    xs
}

// Allocated by a callee and returned: thread-local in the caller.
function esc_returned_then_grown() -> bool {
    own xs = esc_make(600);
    for (own i = 600; i < esc_n(); i += 1) {
        xs.push(i);
    }
    esc_ints_ok(xs, esc_n())
}

function esc_fill(mut xs: int[], from: int, to: int) -> int {
    for (own i = from; i < to; i += 1) {
        xs.push(i);
    }
    xs.length()
}

// Grown by a callee through its parameter, then by the caller.
function esc_grown_through_parameter() -> bool {
    own xs: int[] = [0];
    own len = esc_fill(mut xs, 1, esc_n() / 2);
    for (own i = esc_n() / 2; i < esc_n(); i += 1) {
        xs.push(i);
    }
    len == esc_n() / 2 && esc_ints_ok(xs, esc_n())
}

// Reached through a field of a local object.
function esc_grown_through_field() -> bool {
    own holder = EscHolder { items: [] };
    for (own i = 0; i < esc_n(); i += 1) {
        holder.items.push(i);
    }
    esc_ints_ok(holder.items, esc_n())
}

// The row is grown after the grid holds it: both names see every element.
function esc_aliased_row() -> bool {
    own grid: int[][] = [];
    own row: int[] = [];
    grid.push(own row);
    {
        borrow mut r = grid[0];
        for (own i = 0; i < esc_n(); i += 1) {
            r.push(i);
        }
    }
    borrow r = grid[0];
    grid.length() == 1 && esc_ints_ok(grid[0], esc_n()) && esc_ints_ok(r, esc_n())
}

// Many short-lived arrays, each outgrowing large storage and dropped.
function esc_many_temporaries() -> bool {
    own total = 0;
    for (own round = 0; round < 20; round += 1) {
        own xs: int[] = [];
        for (own i = 0; i < 2000; i += 1) {
            xs.push(i);
        }
        total += xs.length();
    }
    total == 40000
}

// Two names for one dead array: its storage is released once.
function esc_two_names_sum() -> int {
    own a = esc_make(esc_n());
    borrow b = a;
    a.length() + b.length()
}

function esc_two_names() -> bool {
    esc_two_names_sum() == 2 * esc_n()
}

function esc_sum_of_dead(n: int) -> int {
    own xs = esc_make(n);
    own sum = 0;
    for (borrow x in xs) {
        sum += x;
    }
    sum
}

// Each call's array is released when its last loop ends, and the next call's
// allocations reuse that memory.
function esc_released_each_call() -> bool {
    own ok = true;
    for (own round = 0; round < 30; round += 1) {
        ok = ok && esc_sum_of_dead(1000 + round) == esc_triangle(1000 + round);
    }
    ok
}

// `xs` is dead after the loop, but `ys` still names its array.
function esc_alias_outlives_loop() -> bool {
    own ys: int[] = [];
    {
        borrow mut xs = ys;
        for (own i = 0; i < esc_n(); i += 1) {
            xs.push(i);
        }
    }
    own other = esc_make(esc_n());
    esc_ints_ok(ys, esc_n()) && esc_ints_ok(other, esc_n())
}

// Each row is dead after its inner loop, but the grid still holds it.
function esc_rows_outlive_loop() -> bool {
    own grid: int[][] = [];
    for (own r = 0; r < 10; r += 1) {
        own row: int[] = [];
        grid.push(own row);
        borrow mut pushed = grid[r];
        for (own i = 0; i < 2000; i += 1) {
            pushed.push(i);
        }
    }
    own ok = grid.length() == 10;
    for (borrow row in grid) {
        ok = ok && esc_ints_ok(row, 2000);
    }
    ok
}

// `xs` is dead after the loop, but a field of a live object holds its array.
function esc_field_outlives_loop() -> bool {
    own holder = EscHolder { items: [] };
    {
        borrow mut xs = holder.items;
        for (own i = 0; i < esc_n(); i += 1) {
            xs.push(i);
        }
    }
    own other = esc_make(esc_n());
    esc_ints_ok(holder.items, esc_n()) && esc_ints_ok(other, esc_n())
}

// One branch reads the array, the other leaves it dead, each time around.
function esc_read_on_one_branch() -> bool {
    own sum = 0;
    for (own round = 0; round < 20; round += 1) {
        own xs: int[] = [];
        for (own i = 0; i < 2000; i += 1) {
            xs.push(i);
        }
        if (round % 2 == 0) {
            sum += xs[1999];
        } else {
            sum += 1;
        }
    }
    sum == 10 * 1999 + 10
}

// Elements taken from an array stay valid after the array is released.
function esc_element_outlives_array() -> bool {
    own last = EscPoint { x: 0, y: 0 };
    own points: EscPoint[] = [];
    for (own i = 0; i < esc_n(); i += 1) {
        points.push(EscPoint { x: i, y: i * 2 });
    }
    for (own p in points) {
        last = p;
    }
    own other = esc_make(esc_n());
    last.x == esc_n() - 1 && last.y == last.x * 2 && esc_ints_ok(other, esc_n())
}

function esc_wrap(n: int) -> EscHolder {
    own xs = esc_make(n);
    EscHolder { items: xs }
}

// Outlives its function through the returned object: never released.
function esc_escapes_through_result() -> bool {
    own holder = esc_wrap(esc_n());
    own other = esc_make(esc_n());
    esc_ints_ok(holder.items, esc_n()) && esc_ints_ok(other, esc_n())
}

function esc_maybe_large(make: bool) -> int {
    own xs: int[] = [];
    if (make) {
        xs = esc_make(esc_n());
    }
    borrow ys = xs;
    xs.length() + ys.length()
}

// Released whichever branch assigned the arrays.
function esc_assigned_on_one_path() -> bool {
    esc_maybe_large(true) == 2 * esc_n() && esc_maybe_large(false) == 0
}

class EscSharedHolder {
    mut items: baml.sync.Mutex<int[]>,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            EscSharedHolder { items: self.items.clone() }
        }
    }
}

// Recursion keeps the next two callees from being inlined, so the caller
// sees them only through their escape summaries.
function esc_items_of(h: EscSharedHolder, depth: int) -> baml.sync.Mutex<int[]> {
    if (depth > 0) {
        return esc_items_of(h, depth - 1);
    }
    h.items.clone()
}

function esc_fresh_into(mut h: EscSharedHolder, depth: int) -> baml.sync.Mutex<int[]> {
    if (depth > 0) {
        return esc_fresh_into(mut h, depth - 1);
    }
    own fresh = baml.sync.Mutex.new([]);
    h.items = fresh.clone();
    fresh
}

function esc_push_ones(xs: baml.sync.Mutex<int[]>, count: int) -> int {
    for (own i = 0; i < count; i += 1) {
        xs.with((g) -> {
        g.push(1);
        })
    }
    count
}

// In every case below, `mine` and `theirs` share one guarded array: another
// task pushes through the second handle while this function pushes through
// the first.

// The callee returns an array inside its argument.
function esc_shared_field_result() -> bool {
    own h = EscSharedHolder { items: baml.sync.Mutex.new([]) };
    own mine = esc_items_of(h, 3);
    own theirs = h.items.clone();
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

// The callee stores a fresh array into its argument and returns it.
function esc_shared_fresh_result() -> bool {
    own h = EscSharedHolder { items: baml.sync.Mutex.new([]) };
    own mine = esc_fresh_into(mut h, 3);
    own theirs = h.items.clone();
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

class EscNode {
    mut items: baml.sync.Mutex<int[]>,
    mut nested: baml.sync.Mutex<int[]>[],
}

// The fresh result holds one array at two depths.
function esc_make_two_depths(depth: int) -> EscNode {
    if (depth > 0) {
        return esc_make_two_depths(depth - 1);
    }
    own shared = baml.sync.Mutex.new([]);
    EscNode { items: shared.clone(), nested: [shared] }
}

// One fresh array is stored at two depths of the argument.
function esc_fill_two_depths(mut node: EscNode, depth: int) -> int {
    if (depth > 0) {
        return esc_fill_two_depths(mut node, depth - 1);
    }
    own shared = baml.sync.Mutex.new([]);
    node.items = shared.clone();
    node.nested.push(own shared);
    0
}

function esc_shared_two_depth_result() -> bool {
    own node = esc_make_two_depths(3);
    own mine = node.items.clone();
    own theirs = node.nested[0].clone();
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

function esc_shared_two_depth_argument() -> bool {
    own node = EscNode { items: baml.sync.Mutex.new([]), nested: [] };
    esc_fill_two_depths(mut node, 3);
    own mine = node.items.clone();
    own theirs = node.nested[0].clone();
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

class EscDeep {
    mut holder: EscSharedHolder,
    mut all: EscSharedHolder[],
}

class EscBox<T> {
    value: T,
}

class EscError {
    items: baml.sync.Mutex<int[]>,
}

global EscGlobal: baml.sync.Mutex<baml.sync.Mutex<int[]>> = baml.sync.Mutex.new(baml.sync.Mutex.new([]));

function esc_new_holder() -> EscSharedHolder {
    EscSharedHolder { items: baml.sync.Mutex.new([]) }
}

// An array inside one argument is stored into another, and the rotation
// moves each flow to the next pair of parameters.
function esc_rotate(mut a: EscSharedHolder, mut b: EscSharedHolder, mut c: EscSharedHolder, depth: int) -> int {
    if (depth > 0) {
        return esc_rotate(mut b, mut c, mut a, depth - 1);
    }
    a.items = b.items.clone();
    0
}

function esc_shared_between_arguments() -> bool {
    own a = esc_new_holder();
    own b = esc_new_holder();
    own c = esc_new_holder();
    esc_rotate(mut a, mut b, mut c, 1);
    own mine = b.items.clone();
    own theirs = c.items.clone();
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

// An object inside one argument is stored deeper inside another.
function esc_store_inner(mut a: EscDeep, b: EscDeep, depth: int) -> int {
    if (depth > 0) {
        return esc_store_inner(mut a, b, depth - 1);
    }
    a.all.push(b.holder.clone());
    0
}

function esc_shared_deep_argument() -> bool {
    own a = EscDeep { holder: esc_new_holder(), all: [] };
    own b = EscDeep { holder: esc_new_holder(), all: [] };
    esc_store_inner(mut a, b, 2);
    own mine = b.holder.items.clone();
    own theirs = a.all[0].items.clone();
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

// An argument itself is stored inside another.
function esc_store_whole(mut a: EscDeep, b: EscSharedHolder, depth: int) -> int {
    if (depth > 0) {
        return esc_store_whole(mut a, b, depth - 1);
    }
    a.all.push(b.clone());
    0
}

function esc_shared_stored_argument() -> bool {
    own a = EscDeep { holder: esc_new_holder(), all: [] };
    own b = esc_new_holder();
    esc_store_whole(mut a, b, 2);
    own mine = b.items.clone();
    own theirs = a.all[0].items.clone();
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

function esc_throw_items(h: EscSharedHolder, depth: int) -> int throws EscError {
    if (depth > 0) {
        return esc_throw_items(h, depth - 1);
    }
    throw EscError { items: h.items.clone() }
}

// The callee throws an array inside its argument.
function esc_shared_thrown() -> bool {
    own h = esc_new_holder();
    own theirs: baml.sync.Mutex<int[]> = baml.sync.Mutex.new([]);
    esc_throw_items(h, 2) catch (e) {
        own x: EscError => {
            theirs = x.items.clone();
            0
        }
    };
    own mine = h.items.clone();
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

function esc_box<T>(own value: T, depth: int) -> EscBox<T> {
    if (depth > 0) {
        return esc_box<T>(own value, depth - 1);
    }
    EscBox<T> { value: value }
}

// A generic callee wraps its argument in its result.
function esc_shared_generic() -> bool {
    own mine: baml.sync.Mutex<int[]> = baml.sync.Mutex.new([]);
    own theirs = esc_box<baml.sync.Mutex<int[]>>(mine.clone(), 2).value;
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

// A lambda keeps the element it is called with.
function esc_shared_lambda() -> bool {
    own grid: baml.sync.Mutex<int[]>[] = [baml.sync.Mutex.new([])];
    own holders = grid.map((row) -> EscSharedHolder { EscSharedHolder { items: row.clone() } });
    own mine = grid[0].clone();
    own theirs = holders[0].items.clone();
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

// A map hands out the value stored in it.
function esc_shared_map_value() -> bool {
    own mine: baml.sync.Mutex<int[]> = baml.sync.Mutex.new([]);
    own by_name: map<string, baml.sync.Mutex<int[]>> = {};
    by_name["a"] = mine.clone();
    own theirs: baml.sync.Mutex<int[]> = baml.sync.Mutex.new([]);
    for (own v in by_name.values()) {
        theirs = v.clone();
    }
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

function esc_global_items(depth: int) -> baml.sync.Mutex<int[]> {
    if (depth > 0) {
        return esc_global_items(depth - 1);
    }
    EscGlobal.with((g) -> {
    g.clone()
    })
}

// The callee returns an array a global holds.
function esc_shared_global() -> bool {
    EscGlobal.with((g) -> {
        g = baml.sync.Mutex.new([]);
    });
    own mine = esc_global_items(2);
    own theirs = EscGlobal.with((g) -> {
        g.clone()
    });
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

function esc_wrap_global(depth: int) -> EscSharedHolder {
    if (depth > 0) {
        return esc_wrap_global(depth - 1);
    }
    EscGlobal.with((g) -> {
    EscSharedHolder { items: g.clone() }
    })
}

// The fresh result holds an array a global holds.
function esc_shared_wrapped_global() -> bool {
    EscGlobal.with((g) -> {
        g = baml.sync.Mutex.new([]);
    });
    own mine = esc_wrap_global(2).items;
    own theirs = EscGlobal.with((g) -> {
        g.clone()
    });
    scope {
        own other = spawn { esc_push_ones(theirs, 200000) };
        for (own i = 0; i < 200000; i += 1) {
            mine.with((g) -> {
            g.push(1);
            })
        }
        await other;
    }
    mine.with((g) -> {
    g.length() == 400000
    })
}

// The items of the last key hashed: hashing a key shares them.
global EscHashed: baml.sync.Mutex<int[]> = baml.sync.Mutex.new([]);

class EscKey {
    id: int,
    items: int[],

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never { self.id == other.id }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            EscHashed.with((g) -> {
                g = self.items.clone();
            });
            self.id.hash(state);
        }
    }
}

// Looking a key up runs its `hash`, which keeps the key's array: the array
// outlives the loop. The map's values are numbers, not objects.
function esc_map_key_outlives_loop() -> bool {
    own counts: map<EscKey, int> = {};
    counts[EscKey { id: 1, items: [] }] = 1;
    own key = EscKey { id: 1, items: esc_make(esc_n()) };
    own total = 0;
    for (own i = 0; i < 3; i += 1) {
        total += counts[key];
    }
    EscHashed.with((hashed) -> {
    total == 3 && esc_ints_ok(hashed, esc_n())
    })
}

test "escape_local_ints" {
    assert.is_true(esc_local_ints())
}
test "escape_local_objects" {
    assert.is_true(esc_local_objects())
}
test "escape_returned_then_grown" {
    assert.is_true(esc_returned_then_grown())
}
test "escape_grown_through_parameter" {
    assert.is_true(esc_grown_through_parameter())
}
test "escape_grown_through_field" {
    assert.is_true(esc_grown_through_field())
}
test "escape_aliased_row" {
    assert.is_true(esc_aliased_row())
}
test "escape_many_temporaries" {
    assert.is_true(esc_many_temporaries())
}
test "escape_two_names" {
    assert.is_true(esc_two_names())
}
test "escape_released_each_call" {
    assert.is_true(esc_released_each_call())
}
test "escape_escapes_through_result" {
    assert.is_true(esc_escapes_through_result())
}
test "escape_assigned_on_one_path" {
    assert.is_true(esc_assigned_on_one_path())
}
test "escape_shared_field_result" {
    assert.is_true(esc_shared_field_result())
}
test "escape_shared_fresh_result" {
    assert.is_true(esc_shared_fresh_result())
}
test "escape_shared_two_depth_result" {
    assert.is_true(esc_shared_two_depth_result())
}
test "escape_shared_two_depth_argument" {
    assert.is_true(esc_shared_two_depth_argument())
}
test "escape_alias_outlives_loop" {
    assert.is_true(esc_alias_outlives_loop())
}
test "escape_rows_outlive_loop" {
    assert.is_true(esc_rows_outlive_loop())
}
test "escape_field_outlives_loop" {
    assert.is_true(esc_field_outlives_loop())
}
test "escape_read_on_one_branch" {
    assert.is_true(esc_read_on_one_branch())
}
test "escape_element_outlives_array" {
    assert.is_true(esc_element_outlives_array())
}
test "escape_shared_between_arguments" {
    assert.is_true(esc_shared_between_arguments())
}
test "escape_shared_deep_argument" {
    assert.is_true(esc_shared_deep_argument())
}
test "escape_shared_stored_argument" {
    assert.is_true(esc_shared_stored_argument())
}
test "escape_shared_thrown" {
    assert.is_true(esc_shared_thrown())
}
test "escape_shared_generic" {
    assert.is_true(esc_shared_generic())
}
test "escape_shared_lambda" {
    assert.is_true(esc_shared_lambda())
}
test "escape_shared_map_value" {
    assert.is_true(esc_shared_map_value())
}
test "escape_shared_global" {
    assert.is_true(esc_shared_global())
}
test "escape_shared_wrapped_global" {
    assert.is_true(esc_shared_wrapped_global())
}
test "escape_map_key_outlives_loop" {
    assert.is_true(esc_map_key_outlives_loop());
}
