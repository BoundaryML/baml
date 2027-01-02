// Compile-time boundary tests for ownership rules (advanced scenarios:
// exclusive drop wrappers, drop(last self), mut borrow invariance,
// branching views, dynamic call args, kept lends, pre-spread, slot refs,
// bound methods, virtual fields, and once/spawn/lend boundaries).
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

function slot_ref_prelude() -> string throws never {
    `
        class Ticket {
            mut id: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Box {
            mut v: int,
        }

        class Textures {
            mut walls: int[],
        }

        class Game {
            mut enemies: Ticket[],
            mut textures: Textures,
            mut zbuf: int[],
            mut hit_marker: float,
        }

        function use_int(x: int) -> void throws never {}
        function use_ticket(t: Ticket) -> void throws never {}
    `
}

function bound_method_prelude() -> string throws never {
    `
        class Ticket {
            id: int,
            function peek(self) -> int throws never {
                self.id
            }
            function consume(own self) -> int throws never {
                self.id
            }
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        interface Counter {
            mut count: int,
        }

        function use_counter(c: Counter) -> void throws never {}
    `
}

function once_spawn_lend_prelude() -> string throws never {
    `
        class Ticket {
            id: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class FrozenHolder {
            frozen: int,
            mut writable: int,
        }

        function use_ticket(t: Ticket) -> void throws never {}
    `
}

test "inline call arg drop class allows frozen borrows and rejects mut fields" {
    own diags = compile_errors(`
        class DropWithFrozenField {
            data: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        class DropWithTwoFields {
            id: int,
            data: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        class DropWithMutField {
            mut data: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        function inspect(d: DropWithFrozenField) -> void throws never {}
        function inspect2(d: DropWithTwoFields) -> void throws never {}
        function inspect_mut(d: DropWithMutField) -> void throws never {}

        function ok_inline_drop_borrows(
            own prices: int[],
            other: DropWithTwoFields,
            own prices2: int[],
            own prices3: int[],
        ) -> void throws never {
            // Owned fields, borrowed frozen fields, and frozen spreads are all allowed.
            inspect(DropWithFrozenField { data: own prices });
            inspect(DropWithFrozenField { data: prices2 });
            inspect2(DropWithTwoFields { ...other, data: own prices3 });
            inspect2(DropWithTwoFields { ...other });
        }

        function bad_inline_drop_mut_fields(
            own prices: int[],
            own prices2: int[],
            other: DropWithMutField,
        ) -> void throws never {
            // Borrowed value into mut field on a Drop class -> ViewMutFromShared (E0219)
            inspect_mut(DropWithMutField { data: prices });
            // mut pass into a struct field -> ViewMutFromShared (E0219)
            inspect(DropWithFrozenField { data: mut prices2 });
            // Spread of a mut field -> ViewMutFromShared (E0219)
            inspect_mut(DropWithMutField { ...other });
        }
    `);
    assert.equal(count_code(diags, "E0219"), 3);
    assert.equal(diags.length(), 3);
}

test "exclusive drop wrappers and lends" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Ticket {
            id: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Holder {
            ticket: Ticket,
            mut count: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {
                    self.count = 0;
                    print(self.ticket.id);
                }
            }
        }

        class Pair2 {
            a: Ticket,
            b: Ticket,
        }

        class Cursor<T> {
            items: T[],
            mut current: T?,
        }

        class UnknownWrap {
            item: unknown,
            mut tag: int,
        }

        function print(a: unknown) -> void throws never {}
        function inspect_pair(p: Pair2) -> void throws never { print(p.a.id); }

        function make_holder(t: Ticket) -> Holder lends { t } throws never {
            borrow h = Holder { ticket: t, count: 0 };
            lend h
        }

        function get_or_make(existing: Holder, t: Ticket, fresh: bool) -> Holder lends { existing, t } throws never {
            if (fresh) {
                borrow h = Holder { ticket: t, count: 0 };
                lend h
            } else {
                lend existing
            }
        }

        function make_cursor<T>(xs: T[], own init: T?) -> Cursor<T> lends mut { xs } throws never {
            borrow mut c = Cursor<T> { items: xs, current: own init };
            lend c
        }

        function make_unknown_wrap(u: unknown) -> UnknownWrap lends mut { u } throws never {
            borrow mut w = UnknownWrap { item: u, tag: 1 };
            lend w
        }

        function ok_all_clean_c1<T>(mut xs: T[], own init: T?, own extra: T, u: unknown) -> void throws never {
            own t1 = Ticket { id: 1 };
            own t2 = Ticket { id: 2 };
            own existing = Holder { ticket: Ticket { id: 3 }, count: 10 };

            // 1. Holder under borrow and lend
            borrow h = Holder { ticket: t1, count: 0 };
            print(h.count);
            // NLL released h, so t1 is usable again.
            print(t1.id);

            borrow h2 = make_holder(t1);
            print(h2.count);

            // 2. Branching get_or_make between lend h and lend existing
            borrow h3 = get_or_make(existing, t1, true);
            print(h3.count);

            // 3. Unnamed lends projection extends via NLL
            borrow c = make_holder(t1).count;
            print(c);

            // 4. Pair2 under borrow and inline call arg with mixed borrow + own Drop
            borrow p = Pair2 { a: t1, b: own t2 };
            print(p.a.id);
            inspect_pair(Pair2 { a: t1, b: Ticket { id: 4 } });

            // 5. Generic Cursor<T> and unknown wrappers under borrow mut and lend
            borrow mut cur = make_cursor(xs, own init);
            print(cur.items.length());
            xs.push(own extra);

            borrow mut uw = make_unknown_wrap(u);
            uw.tag += 1;
            print(uw.tag);
        }
    ` });

    own bad_diags = compile_errors(`
        class Ticket {
            id: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        class Holder {
            ticket: Ticket,
            mut count: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        class Wrapper {
            mut first: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never { self.first = []; }
            }
        }
        class Log {
            mut lines: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }
        function open_log() -> Log throws never { Log { lines: [] } }
        function print(a: unknown) -> void throws never {}

        function bad_wrapper_mut_field(a: int[]) -> void throws never {
            borrow w = Wrapper { first: a };
            print(w);
        }

        function bad_destructure_holder(own h: Holder) -> void throws never {
            own Holder { ticket, count } = h;
            print(ticket);
            print(count);
        }

        function bad_lend_local_own() -> Ticket lends { } throws never {
            own t = Ticket { id: 1 };
            lend t
        }

        function bad_unnamed_open_log() -> void throws never {
            borrow lines = open_log().lines;
            print(lines);
        }
    `);
    // ViewMutFromShared (E0219), DestructureDropClass (E0223),
    // BorrowEscapesScope (E0230), BorrowOfTemporary (E0231)
    assert.is_true(has_code(bad_diags, "E0219"));
    assert.is_true(has_code(bad_diags, "E0223"));
    assert.is_true(has_code(bad_diags, "E0230"));
    assert.is_true(has_code(bad_diags, "E0231"));
    assert.equal(bad_diags.length(), 4);
}

test "drop(last self) field access and self escape rules" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Ticket {
            id: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class GoodDrop {
            frozen_ticket: Ticket,
            frozen_list: int[],
            mut mut_count: int,
            mut mut_list: int[],

            implements baml.Drop {
                function drop(last self) -> void throws never {
                    // Frozen fields: read / borrow OK
                    borrow r = self.frozen_ticket;
                    print(r.id);
                    print(self.frozen_list.length());

                    // mut fields: mutate, push, take_all, overwrite all OK
                    self.mut_count = 0;
                    self.mut_list.push(99);
                    own old = self.mut_list.take_all();
                    print(old);
                    self.mut_list = [1, 2];
                }
            }
        }

        function print(a: unknown) -> void throws never {}
    ` });

    own bad_diags = compile_errors(`
        class Ticket {
            id: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class BadFrozenMutate {
            frozen_list: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {
                    self.frozen_list.push(1);
                }
            }
        }

        class BadFrozenReassign {
            frozen_list: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {
                    self.frozen_list = [];
                }
            }
        }

        class BadFrozenTakeAll {
            frozen_list: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {
                    own old = self.frozen_list.take_all();
                    print(old);
                }
            }
        }

        class BadFrozenMove {
            frozen_ticket: Ticket,
            implements baml.Drop {
                function drop(last self) -> void throws never {
                    own x = self.frozen_ticket;
                    print(x);
                }
            }
        }

        class BadMutFieldMove {
            mut mut_list: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {
                    own x = self.mut_list;
                    print(x);
                }
            }
        }

        class BadLastSelfEscape {
            mut count: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {
                    own kept = self;
                    print(kept);
                }
            }
        }

        class BadLastSelfOverwrite {
            mut count: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {
                    self = BadLastSelfOverwrite { count: 0 };
                }
            }
        }

        function print(a: unknown) -> void throws never {}
    `);
    // 3 MutateFrozenField (E0213), 2 MoveOfPartialValue (E0210), 2 MoveOfLastSelf (E0211)
    assert.equal(count_code(bad_diags, "E0213"), 3);
    assert.equal(count_code(bad_diags, "E0210"), 2);
    assert.equal(count_code(bad_diags, "E0211"), 2);
    assert.equal(bad_diags.length(), 7);
}

test "borrow mut unknown invariance is enforced across binding forms" {
    // 1. match arm widening int to borrow mut unknown is rejected (MutBorrowTypeMismatch, E0236)
    root.compiler.AssertHasCode(
        { "main.baml": `
            function bad_match_unknown() -> void throws never {
                own n: int = 1;
                match (borrow mut n) {
                    borrow mut u: unknown => { u = "oops"; }
                }
            }
        ` },
        "E0236",
    );

    // 2. if-let widening int to borrow mut unknown is rejected (MutBorrowTypeMismatch, E0236)
    root.compiler.AssertHasCode(
        { "main.baml": `
            function bad_if_let_unknown() -> void throws never {
                own n: int = 1;
                if (borrow mut u: unknown = n) {
                    u = "oops";
                }
            }
        ` },
        "E0236",
    );

    // 3. let widening int to borrow mut unknown is rejected (MutBorrowTypeMismatch, E0236)
    root.compiler.AssertHasCode(
        { "main.baml": `
            function bad_let_unknown() -> void throws never {
                own n: int = 1;
                borrow mut u: unknown = n;
                u = "oops";
            }
        ` },
        "E0236",
    );

    // 4. let-else widening int to borrow mut unknown is rejected (MutBorrowTypeMismatch, E0236)
    root.compiler.AssertHasCode(
        { "main.baml": `
            function bad_let_else_unknown() -> void throws never {
                own n: int = 1;
                borrow mut u: unknown = n else { return; };
                u = "oops";
            }
        ` },
        "E0236",
    );

    // Positive control: borrow mut v: unknown IS allowed when scrutinee is already unknown,
    // and narrowing unknown -> int under borrow mut is sound.
    root.compiler.AssertCompiles({ "main.baml": `
        function ok_unknown_scrutinee() -> void throws never {
            own u: unknown = 1;
            match (borrow mut u) {
                borrow mut v: unknown => { v = "ok"; }
            }
            match (borrow mut u) {
                borrow mut n: int => { n = 2; }
                _ => {}
            }
        }
    ` });
}

test "dynamic call arguments with borrows, views, and closures compile" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Zip {
            first: int[],
            second: int[],
        }

        class Box {
            val: int[],
        }

        function shorter(a: int[], b: int[]) -> int[] lends { a, b } throws never {
            if (a.length() <= b.length()) {
                lend a
            } else {
                lend b
            }
        }

        function test_dynamic_args(f: reflect.SharedFunction, own prices: int[], n: int) -> void {
            f(n);
            f(prices);
            f(shorter(prices, prices));
            f(Zip { first: prices, second: prices });
            f(Box { val: [1] });
            f(() -> { prices.length() });
            f(() -> { 42 });
        }
    ` })
}

test "binding kept lends expressions across projection paths compiles" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Inner {
            data: int[],
        }

        class Holder {
            data: int[],
            inner: Inner,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Pair {
            a: int[],
            b: int,
        }

        function print(a: unknown) -> void throws never {}

        function make_holder(xs: int[]) -> Holder lends { xs } throws never {
            borrow h = Holder { data: xs, inner: Inner { data: xs } };
            lend h
        }

        function make_opt_holder(xs: int[], flag: bool) -> Holder? lends { xs } throws never {
            if (flag) {
                borrow h = Holder { data: xs, inner: Inner { data: xs } };
                lend h
            } else {
                lend null
            }
        }

        function make_list(xs: int[]) -> Holder[] lends { xs } throws never {
            borrow ls = [Holder { data: xs, inner: Inner { data: xs } }];
            lend ls
        }

        function make_pair(xs: int[]) -> Pair lends { xs } throws never {
            borrow p = Pair { a: xs, b: 1 };
            lend p
        }

        function test_kept_lends(own xs: int[], flag: bool) -> void throws never {
            borrow d1 = make_holder(xs).data;
            print(d1);

            borrow d2 = make_holder(xs).inner.data;
            print(d2);

            borrow d3 = make_list(xs)[0];
            print(d3);

            borrow d4 = (if (flag) { make_holder(xs) } else { make_holder(xs) }).data;
            print(d4);

            borrow d5 = if (flag) { make_holder(xs).data } else { make_holder(xs).data };
            print(d5);

            borrow d6 = make_opt_holder(xs, flag)?.data;
            print(d6);

            borrow (borrow d7, _) = (make_holder(xs).data, 1);
            print(d7);

            borrow Pair { a } = make_pair(xs);
            print(a);

            // After NLL releases all bindings above, xs is unlocked.
            xs.push(42);
        }
    ` })
}

test "branching views under borrow compile and lock sources while live" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Ticket {
            mut id: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Holder {
            ticket: Ticket,
            count: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        function print(a: unknown) -> void throws never {}

        function test_branching_views(
            own t: Ticket,
            opt: Holder?,
            existing: Holder,
            cond: bool,
            k: int
        ) -> void throws never {
            borrow h1 = opt ?? Holder { ticket: t, count: 1 };
            print(h1.count);

            borrow h2 = if (cond) { Holder { ticket: t, count: 1 } } else { existing };
            print(h2.count);

            borrow h3 = match (k) {
                0 => Holder { ticket: t, count: 1 },
                _ => existing,
            };
            print(h3.count);

            // After NLL releases h1, h2, h3, t is unlocked.
            t.id = 99;
        }
    ` });

    // Mutating t while h1 is still live must fail with WriteOfBorrowedValue (E0215).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Ticket {
                mut id: int,
                implements baml.Drop {
                    function drop(last self) -> void throws never {}
                }
            }
            class Holder { ticket: Ticket, count: int }
            function print(a: unknown) -> void throws never {}

            function bad_mutate_while_branch_view_live(own t: Ticket, opt: Holder?) -> void throws never {
                borrow h1 = opt ?? Holder { ticket: t, count: 1 };
                t.id = 5;
                print(h1.count);
            }
        ` },
        "E0215",
    );
}

test "structural borrow views, view elements, and short-circuit NLL compile" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Ticket {
            mut id: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Holder {
            ticket: Ticket,
            count: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        class Pair {
            a: Ticket,
            b: int[],
        }

        function print(a: unknown) -> void throws never {}

        function test_8a_structural(own x: int[]) -> void throws never {
            borrow (borrow a, borrow b) = (Ticket { id: 1 }, x);
            print(a.id);
            print(b);
            x.push(1);

            borrow Pair { a: borrow pa, b: borrow pb } = Pair { a: Ticket { id: 2 }, b: x };
            print(pa.id);
            print(pb);
            x.push(2);
        }

        function test_8b_view_elems(own t1: Ticket, opt: Ticket?) -> void throws never {
            borrow h1 = Holder { ticket: (t1), count: 0 };
            print(h1.count);

            borrow h2 = Holder { ticket: { t1 }, count: 0 };
            print(h2.count);

            borrow h3 = Holder { ticket: opt ?? t1, count: 0 };
            print(h3.count);

            borrow h4 = Holder { ticket: opt ?? Ticket { id: 2 }, count: 0 };
            print(h4.count);

            borrow h5 = Holder { ticket: Ticket { id: 1 }, count: 0 };
            print(h5.count);

            t1.id = 77;
        }

        function test_8c_short_circuit(own t: Ticket, cond: bool, opt_int: int?) -> void throws never {
            borrow h1 = Holder { ticket: t, count: 0 };
            own ok1 = cond && { print(h1.count); true };
            t.id = 1;
            print(ok1);

            borrow h2 = Holder { ticket: t, count: 0 };
            own ok2 = cond || { print(h2.count); false };
            t.id = 2;
            print(ok2);

            borrow h3 = Holder { ticket: t, count: 0 };
            own v3 = opt_int ?? h3.count;
            t.id = 3;
            print(v3);
        }
    ` })
}

test "pre-spread into drop class is rejected for owned and view literals" {
    own diags = compile_errors(`
        class Log {
            mut lines: int[],
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        function bad_pre_spread_owned() -> void throws never {
            own log = Log { lines: [1] };
            own c = Log { lines: [], ...log };
            let _ = c;
        }

        function bad_pre_spread_view() -> void throws never {
            own log = Log { lines: [1] };
            borrow c = Log { lines: [], ...log };
            let _ = c;
        }
    `);
    // DestructureDropClass (E0223) and ViewMutFromShared (E0219)
    assert.is_true(has_code(diags, "E0223"));
    assert.is_true(has_code(diags, "E0219"));
}

test "mutable parameter borrows enforce aliasing and allow field-disjoint access" {
    // (a) Overlapping mutable borrows on a mut param -> WriteOfBorrowedValue (E0215).
    root.compiler.AssertHasCode(
        { "main.baml": slot_ref_prelude() + `
            function bad_overlapping_mut(mut b: Box) -> void throws never {
                borrow mut r1 = b.v;
                borrow mut r2 = b.v;
                r1 = 1;
                r2 = 2;
            }
        ` },
        "E0215",
    );

    // (b) Mutation of mut array param while element is borrowed -> WriteOfBorrowedValue (E0215).
    root.compiler.AssertHasCode(
        { "main.baml": slot_ref_prelude() + `
            function bad_clear_while_borrowed(mut a: Ticket[]) -> void throws never {
                borrow r = a[0];
                a.clear();
                use_ticket(r);
            }
        ` },
        "E0215",
    );

    // (c) Concurrent spawn writing mut param without |mut b| -> MutateThroughSharedBorrow (E0212).
    root.compiler.AssertHasCode(
        { "main.baml": slot_ref_prelude() + `
            function bad_concurrent_spawn(mut b: Box) -> void throws never {
                scope {
                    spawn { b.v = 1; };
                    spawn { b.v = 2; };
                };
            }
        ` },
        "E0212",
    );

    // (d) Field-disjoint borrows on mut g: Game -> ACCEPTED.
    root.compiler.AssertCompiles({ "main.baml": slot_ref_prelude() + `
        function good_disjoint_fields(mut g: Game, best_idx: int) -> void throws never {
            borrow mut target = g.enemies[best_idx];
            g.hit_marker = 0.18;
            g.zbuf.push(1);
            target.id = 42;

            borrow walls = g.textures.walls;
            borrow mut zbuf = g.zbuf;
            zbuf.push(walls.length());

            for (borrow mut e in g.enemies) {
                g.hit_marker = 0.5;
                e.id = e.id + 1;
            }
        }
    ` });

    // (e) Conflicting same-field mutation while borrow mut target = g.enemies[i] is live -> WriteOfBorrowedValue (E0215).
    root.compiler.AssertHasCode(
        { "main.baml": slot_ref_prelude() + `
            function bad_same_field_push_while_elem_borrowed(mut g: Game, best_idx: int) -> void throws never {
                borrow mut target = g.enemies[best_idx];
                g.enemies.push(Ticket { id: 99 });
                target.id = 42;
            }
        ` },
        "E0215",
    );
}

test "bound methods and virtual interface field stores enforce ownership" {
    // Returning a borrowing bound method -> OwnValueContainsBorrow (E0221).
    root.compiler.AssertHasCode(
        { "main.baml": bound_method_prelude() + `
            function bad_return_bound_method() -> () -> int throws never {
                own t = Ticket { id: 1 };
                return t.peek;
            }
        ` },
        "E0221",
    );

    // Dropping receiver while bound method is live -> DropOfBorrowedValue (E0216).
    root.compiler.AssertHasCode(
        { "main.baml": bound_method_prelude() + `
            function bad_drop_while_bound_method_live() -> int throws never {
                own t = Ticket { id: 1 };
                let f = t.peek;
                drop t;
                f()
            }
        ` },
        "E0216",
    );

    // Calling own self bound method twice -> UseAfterMove (E0206).
    root.compiler.AssertHasCode(
        { "main.baml": bound_method_prelude() + `
            function bad_double_call_own_bound_method() -> int throws never {
                own t = Ticket { id: 1 };
                own f = t.consume;
                let a = f();
                let b = f();
                a + b
            }
        ` },
        "E0206",
    );

    // Virtual field store on shared interface param -> MutateThroughSharedBorrow (E0212).
    root.compiler.AssertHasCode(
        { "main.baml": bound_method_prelude() + `
            function bad_virtual_store_shared(c: Counter) -> void throws never {
                c.count = 999;
            }
        ` },
        "E0212",
    );

    // Virtual field store while interface is borrowed -> WriteOfBorrowedValue (E0215).
    root.compiler.AssertHasCode(
        { "main.baml": bound_method_prelude() + `
            function bad_virtual_store_while_borrowed(mut c: Counter) -> void throws never {
                borrow r = c;
                c.count = 999;
                use_counter(r);
            }
        ` },
        "E0215",
    );

    // Valid virtual field store on mut interface -> ACCEPTED.
    root.compiler.AssertCompiles({ "main.baml": bound_method_prelude() + `
        function good_virtual_store(mut c: Counter) -> void throws never {
            c.count = 999;
        }
    ` });
}

test "once captures, spawn reborrows, lend with defer and scope, indexed frozen fields, rest patterns, and AnyFunction" {
    // Shared closure calling Look-captured once closure -> MoveOfBorrowedValue (E0209).
    root.compiler.AssertHasCode(
        { "main.baml": once_spawn_lend_prelude() + `
            function bad_look_capture_once(own f: once () -> void) -> void throws never {
                let g = () -> { f(); };
                g();
            }
        ` },
        "E0209",
    );

    // Escaping once closure capturing |own cb| from non-escaping cb -> MoveOfBorrowedValue (E0209).
    root.compiler.AssertHasCode(
        { "main.baml": once_spawn_lend_prelude() + `
            function bad_escape_non_escaping_once(cb: once () -> void) -> once () -> void throws never {
                return () -> |own cb| { cb(); };
            }
        ` },
        "E0209",
    );

    // mut cb: once () -> void is not non-escaping once -> MoveOfBorrowedValue (E0209).
    root.compiler.AssertHasCode(
        { "main.baml": once_spawn_lend_prelude() + `
            function bad_mut_once_param(mut cb: once () -> void) -> void throws never {
                cb();
            }
        ` },
        "E0209",
    );

    // spawn borrowing re-borrow r while root x is dropped -> DropOfBorrowedValue (E0216).
    root.compiler.AssertHasCode(
        { "main.baml": once_spawn_lend_prelude() + `
            function bad_spawn_reborrow_uaf() -> void throws never {
                own x = Ticket { id: 1 };
                borrow r = x;
                scope {
                    spawn { use_ticket(r); };
                    drop x;
                };
            }
        ` },
        "E0216",
    );

    // defer and scope before lend run before dropping locals -> ACCEPTED.
    root.compiler.AssertCompiles({ "main.baml": once_spawn_lend_prelude() + `
        function good_lend_with_defer_and_scope(arr: Ticket[]) -> Ticket lends { arr } throws never {
            own t = Ticket { id: 1 };
            defer { use_ticket(t); };
            scope {
                spawn { use_ticket(t); };
                lend arr[0];
            };
            lend arr[0]
        }
    ` });

    // Field after Index on frozen field -> MutateFrozenField (E0213).
    root.compiler.AssertHasCode(
        { "main.baml": once_spawn_lend_prelude() + `
            function bad_mut_frozen_after_index(mut arr: FrozenHolder[]) -> void throws never {
                borrow mut r = arr[0].frozen;
                r = 1;
            }
        ` },
        "E0213",
    );

    // Named rest binding in borrowed match -> BorrowNamedArrayRest (E0224).
    root.compiler.AssertHasCode(
        { "main.baml": once_spawn_lend_prelude() + `
            function bad_borrow_named_rest(xs: Ticket[]) -> int throws never {
                match (xs) {
                    [borrow first, ..borrow rest] => first.id + rest.length(),
                    _ => 0,
                }
            }
        ` },
        "E0224",
    );

    // Non-binding rest sub-pattern in borrowed match -> TypeMismatch (E0001).
    root.compiler.AssertHasCode(
        { "main.baml": once_spawn_lend_prelude() + `
            function bad_borrow_rest_subpattern(xs: Ticket[]) -> int throws never {
                match (xs) {
                    [borrow first, ..[borrow x]] => first.id + x.id,
                    _ => 0,
                }
            }
        ` },
        "E0001",
    );

    // Calling AnyFunction directly -> CallAnyFunctionDirectly (E0237).
    root.compiler.AssertHasCode(
        { "main.baml": once_spawn_lend_prelude() + `
            function bad_call_any_function(f: reflect.AnyFunction) -> void throws never {
                f();
            }
        ` },
        "E0237",
    );

    // match (arr[0]) { own y => ... } produces MoveOfBorrowedValue (E0209) with clear scrutinee message.
    own match_diags = compile_errors(once_spawn_lend_prelude() + `
        function bad_match_own_borrowed_scrutinee(arr: Ticket[]) -> int throws never {
            match (arr[0]) {
                own y => y.id,
            }
        }
    `);
    assert.is_true(
        has_code_and_message(match_diags, "E0209", "match scrutinee is borrowed"),
    );
}
