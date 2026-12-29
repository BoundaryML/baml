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
    items: int[],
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
    let sum = 0;
    for (let x in xs) {
        sum += x;
    }
    let ends = xs[0] == 0 && xs[n - 1] == n - 1 && xs[n / 2] == n / 2;
    xs.length() == n && sum == esc_triangle(n) && ends
}

// Never leaves this function: thread-local, and released once its loops end.
function esc_local_ints() -> bool {
    let xs: int[] = [];
    for (let i = 0; i < esc_n(); i += 1) {
        xs.push(i);
    }
    esc_ints_ok(xs, esc_n())
}

// Objects move during collections while their array's storage is replaced.
function esc_local_objects() -> bool {
    let points: EscPoint[] = [];
    for (let i = 0; i < esc_n(); i += 1) {
        points.push(EscPoint { x: i, y: i * 2 });
    }
    let ok = points.length() == esc_n();
    for (let i = 0; i < esc_n(); i += 1) {
        ok = ok && points[i].x == i && points[i].y == i * 2;
    }
    ok
}

function esc_make(n: int) -> int[] {
    let xs: int[] = [];
    for (let i = 0; i < n; i += 1) {
        xs.push(i);
    }
    xs
}

// Allocated by a callee and returned: thread-local in the caller.
function esc_returned_then_grown() -> bool {
    let xs = esc_make(600);
    for (let i = 600; i < esc_n(); i += 1) {
        xs.push(i);
    }
    esc_ints_ok(xs, esc_n())
}

function esc_fill(mut xs: int[], from: int, to: int) -> int {
    for (let i = from; i < to; i += 1) {
        xs.push(i);
    }
    xs.length()
}

// Grown by a callee through its parameter, then by the caller.
function esc_grown_through_parameter() -> bool {
    let xs: int[] = [0];
    let len = esc_fill(mut xs, 1, esc_n() / 2);
    for (let i = esc_n() / 2; i < esc_n(); i += 1) {
        xs.push(i);
    }
    len == esc_n() / 2 && esc_ints_ok(xs, esc_n())
}

// Reached through a field of a local object.
function esc_grown_through_field() -> bool {
    let holder = EscHolder { items: [] };
    for (let i = 0; i < esc_n(); i += 1) {
        holder.items.push(i);
    }
    esc_ints_ok(holder.items, esc_n())
}

// The row is grown after the grid holds it: both names see every element.
function esc_aliased_row() -> bool {
    let grid: baml.sync.Mutex<int[]>[] = [];
    let row = baml.sync.Mutex.new<int[]>([]);
    grid.push(row);
    row.with((mut xs) -> {
        for (let i = 0; i < esc_n(); i += 1) {
            xs.push(i);
        }
    });
    grid.length() == 1
        && grid[0].with((mut xs) -> { esc_ints_ok(xs, esc_n()) })
        && row.with((mut xs) -> { esc_ints_ok(xs, esc_n()) })
}

// Many short-lived arrays, each outgrowing large storage and dropped.
function esc_many_temporaries() -> bool {
    let total = 0;
    for (let round = 0; round < 20; round += 1) {
        let xs: int[] = [];
        for (let i = 0; i < 2000; i += 1) {
            xs.push(i);
        }
        total += xs.length();
    }
    total == 40000
}

// Two names for one dead array: its storage is released once.
function esc_two_names_sum() -> int {
    let a = esc_make(esc_n()).readonly();
    let b = a;
    a.length() + b.length()
}

function esc_two_names() -> bool {
    esc_two_names_sum() == 2 * esc_n()
}

function esc_sum_of_dead(n: int) -> int {
    let xs = esc_make(n);
    let sum = 0;
    for (let x in xs) {
        sum += x;
    }
    sum
}

// Each call's array is released when its last loop ends, and the next call's
// allocations reuse that memory.
function esc_released_each_call() -> bool {
    let ok = true;
    for (let round = 0; round < 30; round += 1) {
        ok = ok && esc_sum_of_dead(1000 + round) == esc_triangle(1000 + round);
    }
    ok
}

// `xs` is dead after the loop, but `ys` still names its array.
function esc_alias_outlives_loop() -> bool {
    let xs = baml.sync.Mutex.new<int[]>([]);
    let ys = xs;
    xs.with((mut arr) -> {
        for (let i = 0; i < esc_n(); i += 1) {
            arr.push(i);
        }
    });
    let other = esc_make(esc_n());
    ys.with((mut arr) -> { esc_ints_ok(arr, esc_n()) }) && esc_ints_ok(other, esc_n())
}

// Each row is dead after its inner loop, but the grid still holds it.
function esc_rows_outlive_loop() -> bool {
    let grid: int[][] = [];
    for (let r = 0; r < 10; r += 1) {
        let row: int[] = [];
        for (let i = 0; i < 2000; i += 1) {
            row.push(i);
        }
        grid.push(move row);
    }
    let ok = grid.length() == 10;
    for (let row in grid) {
        ok = ok && esc_ints_ok(row, 2000);
    }
    ok
}

// `xs` is dead after the loop, but a field of a live object holds its array.
function esc_field_outlives_loop() -> bool {
    let xs: int[] = [];
    for (let i = 0; i < esc_n(); i += 1) {
        xs.push(i);
    }
    let holder = EscHolder { items: [] };
    holder.items = xs;
    let other = esc_make(esc_n());
    esc_ints_ok(holder.items, esc_n()) && esc_ints_ok(other, esc_n())
}

// One branch reads the array, the other leaves it dead, each time around.
function esc_read_on_one_branch() -> bool {
    let sum = 0;
    for (let round = 0; round < 20; round += 1) {
        let xs: int[] = [];
        for (let i = 0; i < 2000; i += 1) {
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
    let last = EscPoint { x: 0, y: 0 };
    let points: EscPoint[] = [];
    for (let i = 0; i < esc_n(); i += 1) {
        points.push(EscPoint { x: i, y: i * 2 });
    }
    for (let p in points) {
        last = p;
    }
    let other = esc_make(esc_n());
    last.x == esc_n() - 1 && last.y == last.x * 2 && esc_ints_ok(other, esc_n())
}

function esc_wrap(n: int) -> EscHolder {
    let xs = esc_make(n);
    EscHolder { items: xs }
}

// Outlives its function through the returned object: never released.
function esc_escapes_through_result() -> bool {
    let holder = esc_wrap(esc_n());
    let other = esc_make(esc_n());
    esc_ints_ok(holder.items, esc_n()) && esc_ints_ok(other, esc_n())
}

function esc_maybe_large(make: bool) -> int {
    let empty: int[] = [];
    let xs = empty.readonly();
    let ys = xs;
    if (make) {
        xs = esc_make(esc_n()).readonly();
        ys = xs;
    }
    xs.length() + ys.length()
}

// Released whichever branch assigned the arrays.
function esc_assigned_on_one_path() -> bool {
    esc_maybe_large(true) == 2 * esc_n() && esc_maybe_large(false) == 0
}

type EscSharedInts = baml.sync.Mutex<int[]>;

class EscSharedHolder {
    items: EscSharedInts,
}

// Recursion keeps the next two callees from being inlined, so the caller
// sees them only through their escape summaries.
function esc_items_of(h: EscSharedHolder, depth: int) -> EscSharedInts {
    if (depth > 0) {
        return esc_items_of(h, depth - 1);
    }
    h.items
}

function esc_fresh_into(mut h: EscSharedHolder, depth: int) -> EscSharedInts {
    if (depth > 0) {
        return esc_fresh_into(mut h, depth - 1);
    }
    let fresh = baml.sync.Mutex.new<int[]>([]);
    h.items = fresh;
    fresh
}

function esc_push_ones(xs: EscSharedInts, count: int) -> int {
    let remaining = count;
    while (remaining > 0) {
        let batch = if (remaining > 1000) { 1000 } else { remaining };
        xs.with((mut arr) -> {
            for (let i = 0; i < batch; i += 1) {
                arr.push(1);
            }
        });
        remaining -= batch;
    }
    count
}

// In every case below, `mine` and `theirs` are one array: another thread
// pushes through the second name while this function pushes through the
// first, so neither push may skip the lock. `mine` must not be a parameter,
// whose pushes always take it.

// The callee returns an array inside its argument.
function esc_shared_field_result() -> bool {
    let h = EscSharedHolder { items: baml.sync.Mutex.new<int[]>([]) };
    let mine = esc_items_of(h, 3);
    let theirs = h.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

// The callee stores a fresh array into its argument and returns it.
function esc_shared_fresh_result() -> bool {
    let h = EscSharedHolder { items: baml.sync.Mutex.new<int[]>([]) };
    let mine = esc_fresh_into(mut h, 3);
    let theirs = h.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

class EscNode {
    items: EscSharedInts,
    nested: EscSharedInts[],
}

// The fresh result holds one array at two depths.
function esc_make_two_depths(depth: int) -> EscNode {
    if (depth > 0) {
        return esc_make_two_depths(depth - 1);
    }
    let shared = baml.sync.Mutex.new<int[]>([]);
    EscNode { items: shared, nested: [shared] }
}

// One fresh array is stored at two depths of the argument.
function esc_fill_two_depths(mut node: EscNode, depth: int) -> int {
    if (depth > 0) {
        return esc_fill_two_depths(mut node, depth - 1);
    }
    let shared = baml.sync.Mutex.new<int[]>([]);
    node.items = shared;
    node.nested.push(shared);
    0
}

function esc_shared_two_depth_result() -> bool {
    let node = esc_make_two_depths(3);
    let mine = node.items;
    let theirs = node.nested[0];
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

function esc_shared_two_depth_argument() -> bool {
    let node = EscNode { items: baml.sync.Mutex.new<int[]>([]), nested: [] };
    esc_fill_two_depths(mut node, 3);
    let mine = node.items;
    let theirs = node.nested[0];
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

class EscDeep {
    holder: EscSharedHolder,
    all: EscSharedHolder[],
}

class EscBox<T> {
    value: T,
}

class EscError {
    items: EscSharedInts,
}

const EscGlobal: EscSharedHolder = EscSharedHolder { items: baml.sync.Mutex.new<int[]>([]) };
const EscWrappedGlobal: EscSharedHolder = EscSharedHolder { items: baml.sync.Mutex.new<int[]>([]) };

function esc_new_holder() -> EscSharedHolder {
    EscSharedHolder { items: baml.sync.Mutex.new<int[]>([]) }
}

// An array inside one argument is stored into another, and the rotation
// moves each flow to the next pair of parameters.
function esc_rotate(mut a: EscSharedHolder, mut b: EscSharedHolder, mut c: EscSharedHolder, depth: int) -> int {
    if (depth > 0) {
        return esc_rotate(mut b, mut c, mut a, depth - 1);
    }
    a.items = b.items;
    0
}

function esc_shared_between_arguments() -> bool {
    let a = esc_new_holder();
    let b = esc_new_holder();
    let c = esc_new_holder();
    esc_rotate(mut a, mut b, mut c, 1);
    let mine = b.items;
    let theirs = c.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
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
    let a = EscDeep { holder: esc_new_holder(), all: [] };
    let b = EscDeep { holder: esc_new_holder(), all: [] };
    esc_store_inner(mut a, b, 2);
    let mine = b.holder.items;
    let theirs = a.all[0].items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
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
    let a = EscDeep { holder: esc_new_holder(), all: [] };
    let b = esc_new_holder();
    esc_store_whole(mut a, b, 2);
    let mine = b.items;
    let theirs = a.all[0].items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

function esc_throw_items(h: EscSharedHolder, depth: int) -> int throws EscError {
    if (depth > 0) {
        return esc_throw_items(h, depth - 1);
    }
    throw EscError { items: h.items }
}

// The callee throws an array inside its argument.
function esc_shared_thrown() -> bool {
    let h = esc_new_holder();
    let theirs = baml.sync.Mutex.new<int[]>([]);
    esc_throw_items(h, 2) catch (e) {
        let x: EscError => {
            theirs = x.items;
            0
        }
    };
    let mine = h.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

function esc_box<T>(move value: T, depth: int) -> EscBox<T> {
    if (depth > 0) {
        return esc_box<T>(move value, depth - 1);
    }
    EscBox<T> { value: value }
}

// A generic callee wraps its argument in its result.
function esc_shared_generic() -> bool {
    let mine = baml.sync.Mutex.new<int[]>([]);
    let theirs = esc_box<EscSharedInts>(mine, 2).value;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

// A lambda keeps the element it is called with.
function esc_shared_lambda() -> bool {
    let grid: EscSharedInts[] = [baml.sync.Mutex.new<int[]>([])];
    let holders = grid.map((row) -> EscSharedHolder { EscSharedHolder { items: row } });
    let mine = grid[0];
    let theirs = holders[0].items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

// A map hands out the value stored in it.
function esc_shared_map_value() -> bool {
    let mine = baml.sync.Mutex.new<int[]>([]);
    let by_name: map<string, EscSharedInts> = {};
    by_name["a"] = mine;
    let theirs = baml.sync.Mutex.new<int[]>([]);
    for (let v in by_name.values()) {
        theirs = v;
    }
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

function esc_global_items(depth: int) -> EscSharedInts {
    if (depth > 0) {
        return esc_global_items(depth - 1);
    }
    EscGlobal.items
}

// The callee returns an array a global holds.
function esc_shared_global() -> bool {
    EscGlobal.items.set([]);
    let mine = esc_global_items(2);
    let theirs = EscGlobal.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

function esc_wrap_global(depth: int) -> EscSharedHolder {
    if (depth > 0) {
        return esc_wrap_global(depth - 1);
    }
    EscSharedHolder { items: EscWrappedGlobal.items }
}

// The fresh result holds an array a global holds.
function esc_shared_wrapped_global() -> bool {
    EscWrappedGlobal.items.set([]);
    let mine = esc_wrap_global(2).items;
    let theirs = EscWrappedGlobal.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    esc_push_ones(mine, 200000);
    await other;
    mine.with((mut arr) -> { arr.length() }) == 400000
}

// The items of the last key hashed: hashing a key shares them.
const EscHashed: baml.sync.Mutex<int[]> = baml.sync.Mutex.new([]);

class EscKey {
    id: int,
    items: int[],

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never { self.id == other.id }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            EscHashed.set(self.items.clone());
            self.id.hash(state);
        }
    }
}

// Looking a key up runs its `hash`, which keeps the key's array: the array
// outlives the loop. The map's values are numbers, not objects.
function esc_map_key_outlives_loop() -> bool {
    let counts: map<EscKey, int> = {};
    counts[EscKey { id: 1, items: [] }] = 1;
    let key = EscKey { id: 1, items: esc_make(esc_n()) };
    let total = 0;
    for (let i = 0; i < 3; i += 1) {
        total += counts[key];
    }
    total == 3 && EscHashed.with((mut xs) -> { esc_ints_ok(xs, esc_n()) })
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
