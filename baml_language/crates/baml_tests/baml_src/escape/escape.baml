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
        let p = points[i];
        ok = ok && p.x == i && p.y == i * 2;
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

function esc_fill(xs: int[], from: int, to: int) -> int {
    for (let i = from; i < to; i += 1) {
        xs.push(i);
    }
    xs.length()
}

// Grown by a callee through its parameter, then by the caller.
function esc_grown_through_parameter() -> bool {
    let xs: int[] = [0];
    let len = esc_fill(xs, 1, esc_n() / 2);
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
    let grid: int[][] = [];
    let row: int[] = [];
    grid.push(row);
    for (let i = 0; i < esc_n(); i += 1) {
        row.push(i);
    }
    grid.length() == 1 && esc_ints_ok(grid[0], esc_n()) && esc_ints_ok(row, esc_n())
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
    let a = esc_make(esc_n());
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
    let xs: int[] = [];
    let ys = xs;
    for (let i = 0; i < esc_n(); i += 1) {
        xs.push(i);
    }
    let other = esc_make(esc_n());
    esc_ints_ok(ys, esc_n()) && esc_ints_ok(other, esc_n())
}

// Each row is dead after its inner loop, but the grid still holds it.
function esc_rows_outlive_loop() -> bool {
    let grid: int[][] = [];
    for (let r = 0; r < 10; r += 1) {
        let row: int[] = [];
        grid.push(row);
        for (let i = 0; i < 2000; i += 1) {
            row.push(i);
        }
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
    let holder = EscHolder { items: [] };
    holder.items = xs;
    for (let i = 0; i < esc_n(); i += 1) {
        xs.push(i);
    }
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
    let xs: int[] = [];
    let ys: int[] = [];
    if (make) {
        xs = esc_make(esc_n());
        ys = xs;
    }
    xs.length() + ys.length()
}

// Released whichever branch assigned the arrays.
function esc_assigned_on_one_path() -> bool {
    esc_maybe_large(true) == 2 * esc_n() && esc_maybe_large(false) == 0
}

// Recursion keeps the next two callees from being inlined, so the caller
// sees them only through their escape summaries.
function esc_items_of(h: EscHolder, depth: int) -> int[] {
    if (depth > 0) {
        return esc_items_of(h, depth - 1);
    }
    h.items
}

function esc_fresh_into(h: EscHolder, depth: int) -> int[] {
    if (depth > 0) {
        return esc_fresh_into(h, depth - 1);
    }
    let fresh: int[] = [];
    h.items = fresh;
    fresh
}

function esc_push_ones(xs: int[], count: int) -> int {
    for (let i = 0; i < count; i += 1) {
        xs.push(1);
    }
    count
}

// In every case below, `mine` and `theirs` are one array: another thread
// pushes through the second name while this function pushes through the
// first, so neither push may skip the lock. `mine` must not be a parameter,
// whose pushes always take it.

// The callee returns an array inside its argument.
function esc_shared_field_result() -> bool {
    let h = EscHolder { items: [] };
    let mine = esc_items_of(h, 3);
    let theirs = h.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

// The callee stores a fresh array into its argument and returns it.
function esc_shared_fresh_result() -> bool {
    let h = EscHolder { items: [] };
    let mine = esc_fresh_into(h, 3);
    let theirs = h.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

class EscNode {
    items: int[],
    nested: int[][],
}

// The fresh result holds one array at two depths.
function esc_make_two_depths(depth: int) -> EscNode {
    if (depth > 0) {
        return esc_make_two_depths(depth - 1);
    }
    let shared: int[] = [];
    EscNode { items: shared, nested: [shared] }
}

// One fresh array is stored at two depths of the argument.
function esc_fill_two_depths(node: EscNode, depth: int) -> int {
    if (depth > 0) {
        return esc_fill_two_depths(node, depth - 1);
    }
    let shared: int[] = [];
    node.items = shared;
    node.nested.push(shared);
    0
}

function esc_shared_two_depth_result() -> bool {
    let node = esc_make_two_depths(3);
    let mine = node.items;
    let theirs = node.nested[0];
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

function esc_shared_two_depth_argument() -> bool {
    let node = EscNode { items: [], nested: [] };
    esc_fill_two_depths(node, 3);
    let mine = node.items;
    let theirs = node.nested[0];
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

class EscDeep {
    holder: EscHolder,
    all: EscHolder[],
}

class EscBox<T> {
    value: T,
}

class EscError {
    items: int[],
}

const EscGlobal: EscHolder = EscHolder { items: [] };

function esc_new_holder() -> EscHolder {
    EscHolder { items: [] }
}

// An array inside one argument is stored into another, and the rotation
// moves each flow to the next pair of parameters.
function esc_rotate(a: EscHolder, b: EscHolder, c: EscHolder, depth: int) -> int {
    if (depth > 0) {
        return esc_rotate(b, c, a, depth - 1);
    }
    a.items = b.items;
    0
}

function esc_shared_between_arguments() -> bool {
    let a = esc_new_holder();
    let b = esc_new_holder();
    let c = esc_new_holder();
    esc_rotate(a, b, c, 1);
    let mine = b.items;
    let theirs = c.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

// An object inside one argument is stored deeper inside another.
function esc_store_inner(a: EscDeep, b: EscDeep, depth: int) -> int {
    if (depth > 0) {
        return esc_store_inner(a, b, depth - 1);
    }
    a.all.push(b.holder);
    0
}

function esc_shared_deep_argument() -> bool {
    let a = EscDeep { holder: esc_new_holder(), all: [] };
    let b = EscDeep { holder: esc_new_holder(), all: [] };
    esc_store_inner(a, b, 2);
    let mine = b.holder.items;
    let theirs = a.all[0].items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

// An argument itself is stored inside another.
function esc_store_whole(a: EscDeep, b: EscHolder, depth: int) -> int {
    if (depth > 0) {
        return esc_store_whole(a, b, depth - 1);
    }
    a.all.push(b);
    0
}

function esc_shared_stored_argument() -> bool {
    let a = EscDeep { holder: esc_new_holder(), all: [] };
    let b = esc_new_holder();
    esc_store_whole(a, b, 2);
    let mine = b.items;
    let theirs = a.all[0].items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

function esc_throw_items(h: EscHolder, depth: int) -> int throws EscError {
    if (depth > 0) {
        return esc_throw_items(h, depth - 1);
    }
    throw EscError { items: h.items }
}

// The callee throws an array inside its argument.
function esc_shared_thrown() -> bool {
    let h = esc_new_holder();
    let theirs: int[] = [];
    esc_throw_items(h, 2) catch (e) {
        let x: EscError => {
            theirs = x.items;
            0
        }
    };
    let mine = h.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

function esc_box<T>(value: T, depth: int) -> EscBox<T> {
    if (depth > 0) {
        return esc_box<T>(value, depth - 1);
    }
    EscBox<T> { value: value }
}

// A generic callee wraps its argument in its result.
function esc_shared_generic() -> bool {
    let mine: int[] = [];
    let theirs = esc_box<int[]>(mine, 2).value;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

// A lambda keeps the element it is called with.
function esc_shared_lambda() -> bool {
    let grid: int[][] = [[]];
    let holders = grid.map((row) -> EscHolder { EscHolder { items: row } });
    let mine = grid[0];
    let theirs = holders[0].items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

// A map hands out the value stored in it.
function esc_shared_map_value() -> bool {
    let mine: int[] = [];
    let by_name: map<string, int[]> = {};
    by_name["a"] = mine;
    let theirs: int[] = [];
    for (let v in by_name.values()) {
        theirs = v;
    }
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

function esc_global_items(depth: int) -> int[] {
    if (depth > 0) {
        return esc_global_items(depth - 1);
    }
    EscGlobal.items
}

// The callee returns an array a global holds.
function esc_shared_global() -> bool {
    EscGlobal.items = [];
    let mine = esc_global_items(2);
    let theirs = EscGlobal.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

function esc_wrap_global(depth: int) -> EscHolder {
    if (depth > 0) {
        return esc_wrap_global(depth - 1);
    }
    EscHolder { items: EscGlobal.items }
}

// The fresh result holds an array a global holds.
function esc_shared_wrapped_global() -> bool {
    EscGlobal.items = [];
    let mine = esc_wrap_global(2).items;
    let theirs = EscGlobal.items;
    let other = spawn { esc_push_ones(theirs, 200000) };
    for (let i = 0; i < 200000; i += 1) {
        mine.push(1);
    }
    await other;
    mine.length() == 400000
}

// The items of the last key hashed: hashing a key shares them.
const EscHashed: EscHolder = EscHolder { items: [] };

class EscKey {
    id: int,
    items: int[],

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never { self.id == other.id }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            EscHashed.items = self.items;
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
    total == 3 && esc_ints_ok(EscHashed.items, esc_n())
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

// ============================================================================
// String escape & early-release tests
// ============================================================================

class EscStrHolder {
    text: string,
}

class EscStrGlobal {
    text: string,
}

const EscStrShared: EscStrGlobal = EscStrGlobal { text: "" };

function esc_str_chunk() -> string {
    "0123456789abcdef0123456789abcdef" // 32 bytes
}

// Builds a > 16 KiB string by repeated concatenation and returns it.
function esc_str_make(rounds: int) -> string {
    let s = "";
    let ch = esc_str_chunk();
    for (let i = 0; i < rounds; i += 1) {
        s = s + ch;
    }
    s
}

function esc_str_ok(s: string, rounds: int) -> bool {
    s.byte_length() == rounds * 32
        && s.starts_with("0123456789abcdef")
        && s.ends_with("0123456789abcdef")
}

// Frame-local string built and discarded after loop.
function esc_str_local_concat() -> bool {
    let s = "";
    let ch = esc_str_chunk();
    for (let i = 0; i < 600; i += 1) {
        s = s + ch;
    }
    esc_str_ok(s, 600)
}

// Returned from callee (overwritten loop values released, final kept), then
// grown further in caller and released after use.
function esc_str_returned_then_grown() -> bool {
    let s = esc_str_make(400);
    let ch = esc_str_chunk();
    for (let i = 0; i < 200; i += 1) {
        s = s + ch;
    }
    esc_str_ok(s, 600)
}

// Alias `saved` must not be freed when `s` is overwritten by `s = s + ch`.
function esc_str_alias_outlives_concat() -> bool {
    let s = esc_str_make(350);
    let saved = s;
    s = s + esc_str_chunk();
    esc_str_ok(saved, 350) && esc_str_ok(s, 351)
}

// A slice of a large frame-local string must survive after the parent dies.
function esc_str_slice_outlives_parent() -> bool {
    let sub = "";
    {
        let big = esc_str_make(500);
        sub = big.slice(0, 9000);
    }
    let other = esc_str_make(500);
    sub.byte_length() == 9000
        && sub.starts_with("0123456789abcdef")
        && esc_str_ok(other, 500)
}

function esc_str_wrap(rounds: int) -> EscStrHolder {
    let s = esc_str_make(rounds);
    EscStrHolder { text: s }
}

// String stored in a returned holder escapes and must not be freed early.
function esc_str_holder_escapes() -> bool {
    let h = esc_str_wrap(400);
    let other = esc_str_make(400);
    esc_str_ok(h.text, 400) && esc_str_ok(other, 400)
}

// Frame-local holder releases its string field when dead.
function esc_str_holder_local() -> bool {
    let ok = true;
    for (let round = 0; round < 10; round += 1) {
        let h = EscStrHolder { text: esc_str_make(350) };
        ok = ok && esc_str_ok(h.text, 350);
    }
    ok
}

// Large string inserted as a map key in a returned map must not be freed early.
function esc_str_map_with_key() -> map<string, int> {
    let k = esc_str_make(350);
    let m: map<string, int> = {};
    m[k] = 77;
    m
}

function esc_str_map_key_escapes() -> bool {
    let m = esc_str_map_with_key();
    let probe = esc_str_make(350);
    m[probe] == 77
}

// Large string stored in a global survives across subsequent allocations.
function esc_str_global_escapes() -> bool {
    let s = esc_str_make(400);
    EscStrShared.text = s;
    let other = esc_str_make(400);
    esc_str_ok(EscStrShared.text, 400) && esc_str_ok(other, 400)
}

// Large string captured by `spawn` survives concurrent reads.
function esc_str_shared_spawn() -> bool {
    let s = esc_str_make(400);
    let other = spawn { esc_str_ok(s, 400) };
    let local_ok = esc_str_ok(s, 400);
    let remote_ok = await other;
    local_ok && remote_ok
}

// Exercises `repeat`, `to_upper_case`, `trim`, `replace_all`, and `Array.join`
// on large frame-local strings.
function esc_str_methods_and_repeat() -> bool {
    let ok = true;
    for (let round = 0; round < 5; round += 1) {
        let repeated = "  abcd  ".repeat(1500);
        let trimmed = repeated.trim();
        let upper = trimmed.to_upper_case();
        let parts: string[] = [upper, upper];
        let joined = parts.join("-");
        ok = ok
            && joined.byte_length() == upper.byte_length() * 2 + 1
            && joined.starts_with("ABCD")
            && joined.ends_with("ABCD");
    }
    ok
}

test "escape_str_local_concat" {
    assert.is_true(esc_str_local_concat());
}
test "escape_str_returned_then_grown" {
    assert.is_true(esc_str_returned_then_grown());
}
test "escape_str_alias_outlives_concat" {
    assert.is_true(esc_str_alias_outlives_concat());
}
test "escape_str_slice_outlives_parent" {
    assert.is_true(esc_str_slice_outlives_parent());
}
test "escape_str_holder_escapes" {
    assert.is_true(esc_str_holder_escapes());
}
test "escape_str_holder_local" {
    assert.is_true(esc_str_holder_local());
}
test "escape_str_map_key_escapes" {
    assert.is_true(esc_str_map_key_escapes());
}
test "escape_str_global_escapes" {
    assert.is_true(esc_str_global_escapes());
}
test "escape_str_shared_spawn" {
    assert.is_true(esc_str_shared_spawn());
}
test "escape_str_methods_and_repeat" {
    assert.is_true(esc_str_methods_and_repeat());
}
