// Compile-time boundary tests for ownership rules (core scenarios).
// Migrated from baml_compiler2_borrowck/tests/bep110_boundaries.rs.

function compile_errors(source: string) -> reflect.Diagnostic[] throws never {
    root.compiler
        .CompileDiagnostics({ "main.baml": source })
        .filter((d) -> bool { d.severity == "error" })
}

function count_code(diags: reflect.Diagnostic[], code: string) -> int throws never {
    own count = 0;
    for (borrow d in diags) {
        if (d.code == code) {
            count += 1;
        }
    }
    count
}

function has_code(diags: reflect.Diagnostic[], code: string) -> bool throws never {
    for (borrow d in diags) {
        if (d.code == code) {
            return true;
        }
    }
    false
}

function has_code_and_message(diags: reflect.Diagnostic[], code: string, needle: string) -> bool
    throws never
{
    for (borrow d in diags) {
        if (d.code == code && d.message.includes(needle)) {
            return true;
        }
    }
    false
}

function count_code_and_message(diags: reflect.Diagnostic[], code: string, needle: string) -> int
    throws never
{
    own count = 0;
    for (borrow d in diags) {
        if (d.code == code && d.message.includes(needle)) {
            count += 1;
        }
    }
    count
}

test "generics, unknown, interfaces, and unions allow positive borrows" {
    root.compiler.AssertCompiles({ "main.baml": `
        interface Described {
            function desc(self) -> string throws never
        }

        class Log {
            mut lines: int[],
            implements Described {
                function desc(self) -> string throws never { "log" }
            }
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Box<T> {
            val: T,
            function get(self) -> T lends { self.val } throws never {
                lend self.val
            }
        }

        class Pair<T> {
            first: int[],
            val: T,
        }

        function print(a: unknown) -> void throws never {}

        function ok_generic_and_erased<T>(
            v: T,
            u: unknown,
            iface: Described,
            uv: int | Log,
            own prices: int[]
        ) -> void throws never {
            own log = Log { lines: [1] };

            // Borrowing T, unknown, interface, union int|Log, and Log into borrow structs succeeds.
            borrow p_t = Pair<T> { first: prices, val: v };
            borrow p_u = Pair<unknown> { first: prices, val: u };
            borrow p_i = Pair<Described> { first: prices, val: iface };
            borrow p_uv = Pair<int | Log> { first: prices, val: uv };
            borrow p_l = Pair<Log> { first: prices, val: log };
            print(p_t);
            print(p_u);
            print(p_i);
            print(p_uv);
            print(p_l);

            // NLL releases all borrows above after last use, so prices is writable again.
            prices.push(99);

            // Box<T>.get() lending generic T, unknown, and Log works via NLL.
            own b_log = Box<Log> { val: Log { lines: [2] } };
            borrow gl = b_log.get();
            print(gl.lines);

            borrow u_ref: unknown = log;
            borrow b_unk = Box<unknown> { val: u_ref };
            borrow gu = b_unk.get();
            print(gu);
        }
    ` })
}

test "owning drop-capable values inside borrow wrappers and closures compiles" {
    root.compiler.AssertCompiles({ "main.baml": `
        interface I {}

        class Log {
            mut lines: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Wrapper {
            first: int[],
            second: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Pair<T> {
            first: int[],
            val: T,
        }

        function make_t<T>(own x: T) -> T throws never { x }
        function make_unknown() -> unknown throws never { 1 }
        function make_log() -> Log throws never { Log { lines: [] } }
        function print(a: unknown) -> void throws never {}

        function ok_borrow_owns_may_drop<T>(
            own t: T,
            own u: unknown,
            own iface: I,
            own uv: int | Log,
            own prices: int[],
            own log_a: Log,
            own log_b: Log,
        ) -> void throws never {
            // 1. Owning generic T inside borrow struct
            borrow p1 = Pair<T> { first: prices, val: make_t(own t) };
            print(p1);

            // 2. Owning unknown inside borrow struct
            borrow p2 = Pair<unknown> { first: prices, val: make_unknown() };
            print(p2);

            // 3. Owning interface inside borrow struct
            borrow p3 = Pair<I> { first: prices, val: own iface };
            print(p3);

            // 4. Owning union int | Log inside borrow struct
            borrow p4 = Pair<int | Log> { first: prices, val: own uv };
            print(p4);

            // 5. Owning concrete Log inside borrow struct
            borrow p5 = Pair<Log> { first: prices, val: make_log() };
            print(p5);

            // 6. Constructing a baml.Drop class under borrow with frozen borrowed or owned fields
            borrow y1 = Wrapper { first: [], second: [] };
            print(y1);
            borrow y2 = Wrapper { first: prices, second: [] };
            print(y2);

            // 7. Owning Drop inside borrow list, map, tuple, and borrowing closure
            borrow xs = [own log_a, make_log()];
            print(xs);
            borrow m = { "a": make_log() };
            print(m);
            borrow tup = (make_log(), prices);
            print(tup);
            borrow f = () -> |own log_b| { print(log_b); print(prices); };
            f();
        }
    ` })
}

test "unnamed owned drop-capable temporary projections are rejected" {
    own diags = compile_errors(`
        class Log {
            mut lines: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Holder<T> {
            field: T,
        }

        class AnyHolder {
            field: unknown,
        }

        function open_log() -> Log throws never { Log { lines: [1] } }
        function make_holder<T>(own v: T) -> Holder<T> throws never { Holder { field: v } }
        function make_any(own u: unknown) -> AnyHolder throws never { AnyHolder { field: u } }
        function print(a: unknown) -> void throws never {}

        function bad_unnamed_temps<T>(own v: T, own u: unknown) -> void throws never {
            borrow l = open_log().lines;
            print(l);

            borrow x = make_holder(own v).field;
            print(x);

            borrow y = make_any(own u).field;
            print(y);
        }
    `);
    // 3 BorrowOfTemporary (E0231) errors: Log, Holder<T>, AnyHolder
    assert.equal(count_code(diags, "E0231"), 3);
}

test "borrowed or mut values into user struct mut fields are rejected" {
    own diags = compile_errors(`
        class Writer {
            mut list: int[],
            mut at: int,
        }

        function print(a: unknown) -> void throws never {}

        function bad_mut_struct_fields(own prices: int[]) -> void throws never {
            borrow w1 = Writer { list: prices, at: 0 };
            print(w1);

            borrow mut w2 = Writer { list: mut prices, at: 0 };
            print(w2);
        }
    `);
    // 2 ViewMutFromShared (E0219) errors
    assert.equal(count_code(diags, "E0219"), 2);
}

test "pure lend rejects local owned values and conflicting defers" {
    own diags = compile_errors(`
        class Cart {
            mut items: int[],
            mut customer: string,
        }

        function print(a: unknown) -> void throws never {}

        // 1. Lending a local own value even with lends {} is rejected
        function bad_lend_local_empty() -> int[] lends { } throws never {
            own xs = [1, 2];
            lend xs
        }

        // 2. Lending a field of a local own value is rejected
        function bad_lend_local_field() -> int[] lends { } throws never {
            own cart = Cart { items: [1], customer: "Ada" };
            lend cart.items
        }

        // 3. Conflicting defer mutating a read-lent place is rejected
        function bad_defer_writes_lent_read(mut cart: Cart) -> int lends { cart.items } throws never {
            defer { cart.items.push(9); }
            lend cart.items[0]
        }

        // 4. Conflicting defer reading a mut-lent place is rejected
        function bad_defer_reads_lent_mut(mut cart: Cart) -> int[] lends mut { mut cart.items } throws never {
            defer { print(cart.items.length()); }
            lend cart.items
        }
    `);
    // 2 BorrowEscapesScope (E0230) errors for local own lends
    assert.equal(count_code(diags, "E0230"), 2);
    // DeferInLendConflict (E0233) for defer mutating read-lent place
    assert.is_true(
        has_code_and_message(diags, "E0233", "`cart.items` is lent to the `lend` result"),
    );
    // DeferInLendConflict (E0233) for defer reading mut-lent place
    assert.is_true(
        has_code_and_message(diags, "E0233", "is lent to the `lend` result for change"),
    );
}

test "non-escaping once callbacks with mutex and semaphore boundaries" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Log {
            tag: string,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        function consume(own l: Log) -> void throws never {}

        function with_generic<T, R, E>(
            m: baml.sync.Mutex<T>,
            f: once (mut T) -> R throws E
        ) -> R throws E {
            m.with(f)
        }

        function ok_mutex_and_sem<T>(
            m_int: baml.sync.Mutex<int>,
            m_t: baml.sync.Mutex<T[]>,
            sem: baml.sync.Semaphore,
            own item: T,
            own log: Log
        ) -> int throws never {
            own moved = 0;
            m_int.with((n) -> { n += 1; });
            with_generic(m_t, (xs) -> |own item, mut moved| {
                xs.push(own item);
                moved += 1;
            });
            sem.with(() -> |own log, mut moved| {
                consume(own log);
                moved += 1;
                moved
            })
        }
    ` });

    own bad_diags = compile_errors(`
        function forward(f: once () -> void throws never) -> void throws never { f(); }
        function take_own(own f: once () -> void throws never) -> void throws never { f(); }

        function bad_once_escape(f: once () -> void throws never) -> void throws never {
            take_own(own f);
        }

        function bad_once_double(f: once () -> void throws never) -> void throws never {
            forward(f);
            forward(f);
        }
    `);
    // MoveOfBorrowedValue (E0209) when escaping bare once param
    assert.is_true(has_code(bad_diags, "E0209"));
    // UseAfterMove (E0206) when consuming bare once param twice
    assert.is_true(has_code(bad_diags, "E0206"));
}

test "receiver and index base stay live across branching arguments" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Foo {
            x: int,
            function ping(self, v: float) -> void throws never {
                own _ = v;
            }
        }

        function case1_match_if_arg(opt: Foo?, flag: bool) -> void throws never {
            match (opt) {
                borrow f: Foo => {
                    f.ping(if (flag) { 1.0 } else { 2.0 });
                }
                null => {}
            }
        }

        function case2_borrow_local_if_arg(foo: Foo, flag: bool) -> void throws never {
            borrow f = foo;
            f.ping(if (flag) { 1.0 } else { 2.0 });
        }

        function case3_borrow_index_if_expr(xs: int[], flag: bool) -> int throws never {
            borrow arr = xs;
            arr[if (flag) { 0 } else { 1 }]
        }

        function case4_borrow_mut_index_if_assign(mut xs: int[], flag: bool) -> void throws never {
            borrow mut arr = xs;
            arr[if (flag) { 0 } else { 1 }] = 42;
        }
    ` })
}

test "mutually recursive union drop check distinguishes generic instantiations" {
    own diags = compile_errors(`
        class Log {
            tag: string,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        class Wrap<T> { val: T }
        class Leaf { v: int }
        class N01 { l: Ast, r: Ast }
        class N02 { l: Ast, r: Ast }
        class N03 { l: Ast, r: Ast }
        class N04 { l: Ast, r: Ast }
        class N05 { l: Ast, r: Ast }
        class N06 { l: Ast, r: Ast }
        class N07 { l: Ast, r: Ast }
        class N08 { l: Ast, r: Ast }
        class N09 { l: Ast, r: Ast }
        class N10 { l: Ast, r: Ast }
        class N11 { l: Ast, r: Ast }
        class N12 { l: Ast, r: Ast }
        type Ast = Leaf | N01 | N02 | N03 | N04 | N05 | N06 | N07 | N08 | N09 | N10 | N11 | N12;
        class View { a: Ast, w: Wrap<int> }
        class BadView { ok: Wrap<int>, bad: Wrap<Log> }
        function make_view() -> View throws never {
            View { a: N01 { l: Leaf { v: 1 }, r: Leaf { v: 2 } }, w: Wrap { val: 7 } }
        }
        function make_bad_view() -> BadView throws never {
            BadView { ok: Wrap { val: 1 }, bad: Wrap { val: Log { tag: "x" } } }
        }
        function print(a: unknown) -> void throws never {}

        function ok_recursive_view(x: Ast) -> int throws never {
            borrow v = make_view().a;
            borrow _ = x;
            print(v);
            1
        }

        function bad_distinct_generic_instantiation() -> void throws never {
            borrow _v = make_bad_view().ok;
        }
    `);
    // Exactly 1 BorrowOfTemporary (E0231) error for Wrap<Log> in unnamed BadView
    assert.equal(diags.length(), 1);
    assert.equal(diags[0].code, "E0231");
}

test "lend, branch joins, capture aliasing, and view boundaries" {
    // 1. Lending a projection into a local borrow allocation is rejected (BorrowEscapesScope, E0230).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Item { name: string }
            function bad_lend_local_alloc() -> Item lends { } throws never {
                borrow xs = [Item { name: "a" }];
                lend xs[0]
            }
        ` },
        "E0230",
    );

    // 2. Branch join rejects mixed fresh owned Drop + existing borrow under borrow,
    //    rejects unnamed Drop part in one branch, and accepts non-Drop fresh + borrow.
    own branch_diags = compile_errors(`
        class Log {
            lines: string[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        class Box { v: int }
        function open_log() -> Log throws never { Log { lines: [] } }
        function print(a: unknown) -> void throws never {}

        function ok_non_drop_branch(flag: bool, existing: Box) -> void throws never {
            borrow b = if (flag) { Box { v: 1 } } else { existing };
            print(b);
        }

        function bad_drop_branch(flag: bool, existing: Log) -> void throws never {
            borrow l = if (flag) { open_log() } else { existing };
            print(l);
        }

        function ok_view_drop_branch(flag: bool, existing: Log) -> void throws never {
            borrow l = if (flag) { Log { lines: [] } } else { existing };
            print(l);
        }

        function bad_unnamed_part_branch(flag: bool, existing: string[]) -> void throws never {
            borrow xs = if (flag) { open_log().lines } else { existing };
            print(xs);
        }
    `);
    // DropClassWithBorrow (E0222) and BorrowOfTemporary (E0231), 2 errors total
    assert.is_true(has_code(branch_diags, "E0222"));
    assert.is_true(has_code(branch_diags, "E0231"));
    assert.equal(branch_diags.length(), 2);

    // 3. Same-list closure capture aliasing rejected; disjoint fields accepted.
    own cap_diags = compile_errors(`
        class Pair { mut a: int[], mut b: int[] }
        function ok_disjoint(own p: Pair) -> void throws never {
            borrow mut f = () -> |mut p.a, mut p.b| {
                p.a.push(1);
                p.b.push(2);
            };
            f();
        }
        function bad_dup_mut(own x: int[]) -> void throws never {
            borrow mut f = () -> |mut x, mut x| { x.push(1); };
            f();
        }
        function bad_overlap_mut(own p: Pair) -> void throws never {
            borrow mut f = () -> |mut p.a, mut p| { p.a.push(1); };
            f();
        }
        function bad_mut_and_look(own p: Pair) -> void throws never {
            borrow mut f = () -> |mut p, p| { p.a.push(1); };
            f();
        }
        function bad_mut_and_own(own x: int[]) -> void throws never {
            borrow mut f = () -> |mut x, own x| { x.push(1); };
            f();
        }
    `);
    assert.is_true(cap_diags.length() >= 4);

    // 4. |mut c.a| cannot bypass capture restrictions via { c.b } block tail (CaptureNeedsMutMark, E0234).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Pair { mut a: int[], mut b: int[] }
            function bad_bypass(own p: Pair) -> void throws never {
                borrow mut f = () -> |mut p.a| {
                    borrow mut r = { p.b };
                    r.push(1);
                };
                f();
            }
        ` },
        "E0234",
    );

    // 5. Views: borrow mut tuple rejects borrowed non-Copy elements (MutableListWithBorrow, E0220);
    //    borrowed if works in view struct fields; object spread overriding a mut-borrowed field succeeds.
    own views_diags = compile_errors(`
        class Pair { mut a: int[], b: int[] }
        class View { items: int[] }
        function print(a: unknown) -> void throws never {}

        function ok_view_if_and_spread(flag: bool, own x: int[], own y: int[], own p: Pair) -> void throws never {
            borrow v = View { items: if (flag) { x } else { y } };
            print(v);
            borrow mut ra = p.a;
            borrow p2 = Pair { ...p, a: own [9] };
            ra.push(1);
            print(p2);
        }

        function bad_mut_tuple(own x: int[]) -> void throws never {
            borrow mut t = (x, 1);
            print(t);
        }
    `);
    assert.equal(views_diags.length(), 1);
    assert.equal(views_diags[0].code, "E0220");
}

test "null-coalesce, optional call, catch, let-else, loops, and calls ownership boundaries" {
    own diags = compile_errors(`
        class Box { mut v: int }
        class Log {
            tag: string,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        class Cart { mut items: int[], customer: string }
        type SharedFn = () -> void throws never;
        function takes_int(n: int) -> void throws never {}
        function takes_look(b: Box) -> void throws never {}
        function takes_shared_fn(f: SharedFn) -> void throws never { f(); }
        function takes_reflect_shared(f: reflect.SharedFunction) -> void throws never { print(f); }
        function consume_box(own b: Box) -> Box? throws never { b }
        function may_fail() -> Box throws string { throw "err"; }
        function open_log() -> Log throws never { Log { tag: "x" } }
        function print(a: unknown) -> void throws never {}

        // 1. Null-coalesce in own rejects borrowed LHS
        function bad_null_coalesce_own(b: Box?) -> Box throws never {
            own x = b ?? Box { v: 1 };
            x
        }

        // 2. OptionalCall enforces own / Once
        function bad_optional_call_once(own f: (once () -> void throws never)?) -> void throws never {
            f?.();
            f?.();
        }

        // 3. TypeAlias and reflect.SharedFunction reject Once closures
        function bad_alias_fn(own x: int[], own y: int[]) -> void throws never {
            takes_shared_fn(() -> |own x| { drop x; });
            takes_reflect_shared(() -> |own y| { drop y; });
        }

        // 4. catch arm moves outer own variable
        function bad_catch_move(own fallback: Box) -> void throws never {
            own _res = may_fail() catch (e) {
                _ => fallback,
            };
            print(fallback);
        }

        // 5. let ... else sees moves made during init, while preserving place liveness on mismatch
        function ok_let_else_place(own x: Box?) -> Box? throws never {
            own b: Box = x else {
                return x;
            };
            b
        }
        function bad_let_else_init_move(own x: Box) -> void throws never {
            own b: Box = consume_box(own x) else {
                print(x);
                return;
            };
            print(b);
        }

        // 6. C-style for with single continue still checks step
        function bad_for_continue_step(own x: Box) -> void throws never {
            for (own i = 0; i < 3; i = { own _ = x; i + 1 }) {
                continue;
            }
        }

        // 7. for pattern destructuring checks frozen fields & BorrowNamedArrayRest
        function bad_for_patterns(mut carts: Cart[], matrix: int[][]) -> void throws never {
            for (borrow mut Cart { customer } in carts) {
                print(customer);
            }
            for (borrow [first, ..rest] in matrix) {
                print(first);
            }
        }

        // 8. Binding an owned Drop return value with borrow is rejected; mut on Look param rejected
        function bad_call_arg_leaks_and_mut_look(own b: Box) -> void throws never {
            takes_int({
                borrow bad = open_log();
                print(bad);
                1
            });
            takes_look(mut b);
        }
    `);

    // MoveOfBorrowedValue (E0209), UseAfterMove (E0206), MutateFrozenField (E0213),
    // BorrowNamedArrayRest (E0224), DropClassWithBorrow (E0222), InvalidOwnershipMark (E0218)
    assert.is_true(has_code(diags, "E0209"));
    assert.is_true(has_code(diags, "E0206"));
    assert.is_true(has_code(diags, "E0213"));
    assert.is_true(has_code(diags, "E0224"));
    assert.is_true(has_code(diags, "E0222"));
    assert.is_true(has_code(diags, "E0218"));

    // Positive control: let-else place liveness compiles cleanly on its own
    root.compiler.AssertCompiles({ "main.baml": `
        class Box { mut v: int }
        function ok_let_else_place(own x: Box?) -> Box? throws never {
            own b: Box = x else {
                return x;
            };
            b
        }
    ` });

    // Both TypeAlias and reflect.SharedFunction reject once closures at compile time
    own alias_diags = compile_errors(`
        type SharedFn = () -> void throws never;
        function print(a: unknown) -> void throws never {}
        function takes_shared_fn(f: SharedFn) -> void throws never { f(); }
        function takes_reflect_shared(f: reflect.SharedFunction) -> void throws never { print(f); }
        function bad_alias_fn(own x: int[], own y: int[]) -> void throws never {
            takes_shared_fn(() -> |own x| { drop x; });
            takes_reflect_shared(() -> |own y| { drop y; });
        }
    `);
    assert.equal(alias_diags.length(), 2);
}

test "explicit match scrutinee ownership modes" {
    // 1. Positive cases covering all 3 match header modes, downgrades, struct shorthand, and list destructuring.
    root.compiler.AssertCompiles({ "main.baml": `
        class Circle { mut points: int[] }
        class Square { mut sides: int[] }
        class Boxed { mut items: int[], tag: string }
        class Log {
            lines: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        function print(a: unknown) -> void throws never {}

        function ok_match_modes(
            own shape: Circle | Square,
            own shape2: Circle | Square,
            own b1: Boxed,
            own b2: Boxed,
            own list: int[][],
            own log: Log,
        ) -> void throws never {
            // Default match (x) / match (borrow x): read-only borrow, shorthand defaults to borrow.
            match (shape) {
                borrow c: Circle => { print(c.points); },
                borrow s: Square => { print(s.sides); },
            }
            match (borrow shape) {
                Circle { points } => { print(points); },
                Square { sides } => { print(sides); },
            }
            print(shape);

            // match (borrow mut x): borrow mut and borrow arms allowed; struct shorthand defaults to borrow.
            match (borrow mut shape2) {
                borrow mut c: Circle => { c.points.push(2); },
                borrow s: Square => { print(s.sides); },
            }
            print(shape2);

            match (borrow mut b1) {
                Boxed { items: borrow mut items, tag } => {
                    items.push(9);
                    print(tag);
                }
            }
            print(b1);

            // match (own x): struct shorthand defaults to own (when class has no drop).
            match (own b2) {
                Boxed { items, tag } => {
                    items.push(1);
                    print(items);
                    print(tag);
                }
            }

            // match (own list): [own first, ..own rest] moves elements and rest list.
            match (own list) {
                [own first, ..own rest] => {
                    first.push(1);
                    print(first);
                    print(rest);
                },
                own empty => { print(empty); },
            }

            // match (own log) with explicit borrow fields does not take Drop class apart.
            match (own log) {
                Log { lines: borrow lines } => { print(lines); }
            }
        }
    ` });

    // 2. Negative: upgrade rejection
    own bad_upgrades = compile_errors(`
        class Circle { mut points: int[] }
        class Square { mut sides: int[] }
        function print(a: unknown) -> void throws never {}

        function bad_own_in_default_match(own s: Circle | Square) -> void throws never {
            match (s) {
                own c: Circle => { print(c); },
                _ => {},
            }
        }

        function bad_mut_in_default_match(own s: Circle | Square) -> void throws never {
            match (s) {
                borrow mut c: Circle => { c.points.push(1); },
                _ => {},
            }
        }

        function bad_own_in_mut_match(own s: Circle | Square) -> void throws never {
            match (borrow mut s) {
                own c: Circle => { print(c); },
                _ => {},
            }
        }

        function bad_mut_match_on_shared(s: Circle | Square) -> void throws never {
            match (borrow mut s) {
                borrow mut c: Circle => { c.points.push(1); },
                _ => {},
            }
        }
    `);
    // 2 MoveOfBorrowedValue (E0209) and >= 2 MutateThroughSharedBorrow (E0212)
    assert.equal(count_code(bad_upgrades, "E0209"), 2);
    assert.is_true(count_code(bad_upgrades, "E0212") >= 2);

    // 3. Negative: match (own x) consumes x upfront, struct shorthand in borrow mut defaults to borrow,
    //    and Drop class shorthand in match (own log) is rejected with DestructureDropClass (E0223).
    own bad_own_and_shorthand = compile_errors(`
        class Boxed { mut items: int[] }
        class Log {
            lines: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        function print(a: unknown) -> void throws never {}

        function bad_use_x_in_wildcard_and_after(own x: Boxed) -> void throws never {
            match (own x) {
                _ => { print(x); }
            }
            print(x);
        }

        function bad_use_x_in_borrow_arm(own x: Boxed) -> void throws never {
            match (own x) {
                borrow b => {
                    print(b);
                    print(x);
                }
            }
        }

        function bad_mutate_shorthand_in_mut_match(own b: Boxed) -> void throws never {
            match (borrow mut b) {
                Boxed { items } => {
                    items.push(1);
                }
            }
        }

        function bad_drop_shorthand_in_own_match(own log: Log) -> void throws never {
            match (own log) {
                Log { lines } => { print(lines); }
            }
        }
    `);
    // 3 UseAfterMove (E0206), MutateThroughSharedBorrow (E0212), DestructureDropClass (E0223)
    assert.equal(count_code(bad_own_and_shorthand, "E0206"), 3);
    assert.is_true(has_code(bad_own_and_shorthand, "E0212"));
    assert.is_true(has_code(bad_own_and_shorthand, "E0223"));
}

test "global_spawn returns void and cannot be awaited" {
    root.compiler.AssertCompiles({ "main.baml": `
        function print(a: unknown) -> void throws never {}

        function ok_global_spawn(own prices: int[]) -> void throws never {
            own _: null = global_spawn |own prices| {
                print(prices);
            };
        }
    ` });

    root.compiler.AssertHasCode(
        { "main.baml": `
            function bad_await_global_spawn(own prices: int[]) -> int throws never {
                await global_spawn |own prices| { prices.length() }
            }
        ` },
        "E0001",
    );
}

test "bare mut in destructuring and match patterns is rejected" {
    own diags = compile_errors(`
        class Point { mut x: int, mut y: int }
        function print(a: unknown) -> void throws never {}

        function bad_bare_mut_patterns(
            own xs: int[],
            own p: Point,
            own pts: Point[],
            own v: Point,
        ) -> void throws never {
            borrow [mut first, ..] = xs;
            print(first);

            borrow Point { mut x, y } = p;
            print(x);
            print(y);

            match (borrow mut v) {
                mut m => { m.x = 1; }
            }

            for (borrow Point { mut x, y } in pts) {
                x = 2;
                print(y);
            }
        }
    `);
    // 4 InvalidOwnershipMark (E0218) errors mentioning "borrow mut"
    assert.equal(count_code_and_message(diags, "E0218", "borrow mut"), 4);
}
