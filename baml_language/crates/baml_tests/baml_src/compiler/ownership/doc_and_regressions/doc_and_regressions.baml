// Ownership compile-check and regression tests migrated from Rust
// (`ownership_doc_snippets.rs`, `pre_mir_and_adversarial.rs`, and
// `binding_lifetime_permissions.rs` cat11a).

// =============================================================================
// From `ownership_doc_snippets.rs`
// =============================================================================

test "borrow_named_array_rest_rejected_unnamed_and_own_allowed" {
    // 1. Named `..rest` under `borrow` MUST be rejected with `BorrowNamedArrayRest` (E0224).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Item { mut name: string }
            class Cart { mut items: Item[] }
            function print(a: unknown) -> void throws never {}
            function test_bad(cart: Cart) -> void {
                if (borrow [first, ..rest] = cart.items) {
                    print(first);
                    print(rest);
                }
            }
        ` },
        "E0224",
    );

    // 2. Unnamed `..` under `borrow` with `borrow mut` elements IS allowed.
    root.compiler.AssertCompiles({ "main.baml": `
        class Item { mut name: string }
        class Cart { mut items: Item[] }
        function test_good(mut cart: Cart) -> void {
            if (borrow [borrow mut first, .., borrow mut last] = cart.items) {
                first.name = "Lamp";
                last.name = "Mug";
            }
        }
    ` });

    // 3. Named `..own rest` under `match (own ...)` IS allowed.
    root.compiler.AssertCompiles({ "main.baml": `
        class Item { mut name: string }
        function print(a: unknown) -> void throws never {}
        function test_own(own new_items: Item[]) -> void {
            match (own new_items) {
                [own first, ..own rest] => {
                    print(first);
                    print(rest);
                },
                _ => {}
            }
        }
    ` })
}

class NllBlItem {
    mut name: string,
}

class NllBlCart {
    mut items: NllBlItem[],
}

test "bep110_nll_last_use_chains_loops_branches_and_binding_lifetime" {
    // 1. Last-use release, unused borrows, transitive chains, branch-entry release,
    //    short-circuit `&&`, match arms, named borrowing closures, and inner/outer loop borrows.
    root.compiler.AssertCompiles({ "main.baml": `
        class Item { mut name: string }
        class Cart {
          mut items: Item[]
          customer: string
          function count(self) -> int { self.items.length() }
        }
        function print(a: unknown) -> void throws never {}
        function mutate_cart(mut c: Cart) -> bool throws never {
          c.items.push(own Item { name: "X" });
          true
        }

        function nll_ok(own cart: Cart, own item: Item, own item2: Item, cond: bool, tag: int) -> void {
          // Unused borrow ends immediately.
          borrow unused = cart.items;
          cart.items.push(own item);

          // Last-use release (no drop required).
          borrow mut first = cart.items[0];
          first.name = "Lamp";
          print(cart.items);

          // Transitive borrow chain: releasing head also releases items!
          borrow items = cart.items;
          borrow head = items[0];
          print(head.name);
          cart.items.push(own item2);

          // Branch-entry release: b used in then, unused in else.
          borrow mut b = cart.items;
          if (cond) {
            print(b.length());
          } else {
            cart.items.push(own Item { name: "Else" });
          }

          // Short-circuit &&: s ends after LHS.
          borrow s = cart.items;
          if (s.length() > 0 && mutate_cart(mut cart)) {
            print(cart.count());
          }

          // Match arms: m used only in arm 1, released on entry to arm 2.
          borrow mut m = cart.items;
          match (tag) {
            1 => { print(m.length()); },
            _ => { cart.items.push(own Item { name: "Arm2" }); }
          }

          // Inner loop borrow ends after last use in same iteration.
          own i = 0;
          while (i < 2) {
            borrow mut elem = cart.items[0];
            elem.name = "Inner";
            print(cart.count());
            i += 1;
          }

          // Outer borrow used inside loop releases right AFTER loop exits.
          borrow mut outer_item = cart.items[0];
          own j = 0;
          while (j < 2) {
            outer_item.name = "Loop";
            j += 1;
          }
          print(cart.count());

          // Named borrowing closure ends after last call.
          own total = 0;
          borrow mut add = (x: int) -> |mut total| { total += x; };
          add(1);
          add(2);
          print(total);
        }
    ` });

    // 2. Loop back-edge keeps pre-loop borrow live inside the loop -> ReadOfMutablyBorrowedValue (E0214).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Item { mut name: string }
            class Cart {
              mut items: Item[]
              function count(self) -> int { self.items.length() }
            }
            function print(a: unknown) -> void throws never {}
            function bad_loop(own cart: Cart, cond: bool) -> void {
              borrow mut item = cart.items[0];
              while (cond) {
                item.name = "Lamp";
                print(cart.count());
              }
            }
        ` },
        "E0214",
    );

    // 3. `scope` task borrows stay lexical until `}` even after `await` -> WriteOfBorrowedValue (E0215).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Item { mut name: string }
            class Cart {
              mut items: Item[]
              function count(self) -> int { self.items.length() }
            }
            function print(a: unknown) -> void throws never {}
            function bad_scope(own cart: Cart) -> void {
              scope {
                own t = spawn { cart.count() };
                own n = await t;
                print(n);
                cart.items.push(own Item { name: "TooEarly" });
              }
            }
        ` },
        "E0215",
    );

    // 4. `binding_lifetime` NEVER extends a borrow's live range under NLL!
    own cart = NllBlCart { items: [] };
    own item = NllBlItem { name: "A" };

    borrow mut unused = cart.items;
    assert.equal((binding_lifetime cart).level, reflect.BindingLevel.Owns);
    assert.equal(
        (binding_lifetime unused).level,
        reflect.BindingLevel.DoesNotExist,
    );

    borrow mut items = cart.items;
    assert.equal((binding_lifetime cart).level, reflect.BindingLevel.Blocked);
    items.push(own item);
    assert.equal((binding_lifetime cart).level, reflect.BindingLevel.Owns)
}

test "bep110_pure_lend_defer_and_unnamed_temps" {
    // 1. Disjoint/read-compatible defers on `lend`, `lends { }` for globals,
    //    and unnamed pure `lends` temp extending via NLL while locking its sources.
    root.compiler.AssertCompiles({ "main.baml": `
        class Item { mut name: string }
        class Cart {
          mut items: Item[]
          mut note: string
        }
        class Zip<T, U> {
          first: T[]
          second: U[]
          mut curr: int
        }
        class Cls {
          fields: string[]
          function list_fields(self) -> string[] lends { self.fields } {
            lend self.fields
          }
        }
        global DEFAULT_PRICES = [1, 2, 3];
        function print(a: unknown) -> void throws never {}

        function default_prices() -> int[] lends { } {
          lend DEFAULT_PRICES
        }

        function item_logged(mut cart: Cart, i: int) -> Item lends { cart.items } {
          defer { print(i); }
          defer { cart.note = "Audited"; }
          defer { print(cart.items.length()); }
          lend cart.items[i]
        }

        function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
          borrow mut z = Zip { first: a, second: b, curr: 0 };
          lend z
        }

        function caller(own prices: int[], own sale: int[], cls: Cls) -> void {
          borrow d = default_prices();
          print(d);

          borrow a = zip(prices, sale).first;
          print(a);
          prices.push(9); // ok: a ended via NLL

          borrow f = cls.list_fields()[0];
          print(f);
        }
    ` });

    // 2. Unnamed pure `lends` temp STILL locks its sources while live -> WriteOfBorrowedValue (E0215).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Zip<T, U> { first: T[] second: U[] mut curr: int }
            function print(a: unknown) -> void throws never {}
            function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
              borrow mut z = Zip { first: a, second: b, curr: 0 };
              lend z
            }
            function bad(own prices: int[], own sale: int[]) -> void {
              borrow a = zip(prices, sale).first;
              prices.push(1);
              print(a);
            }
        ` },
        "E0215",
    );

    // 3a. Conflicting defer reading/mutating lent mut source -> DeferInLendConflict (E0233).
    own bad_edit = { "main.baml": `
        class Settings { mut currency: string }
        class ConfigFile {
          mut settings: Settings
          mut saved: string
          function save(mut self) -> void { self.saved = self.settings.currency; }
        }
        function bad_edit(mut file: ConfigFile) -> Settings lends mut { mut file } {
          defer { file.save(); }
          lend file.settings
        }
    ` };
    root.compiler.AssertHasCode(bad_edit, "E0233");
    root.compiler.AssertHasMessage(bad_edit, "is lent to the `lend` result for change");

    // 3b. Conflicting defer mutating lent read source -> DeferInLendConflict (E0233).
    own bad_read_conflict = { "main.baml": `
        function bad_read_conflict(mut xs: int[]) -> int lends { xs } {
          defer { xs.push(1); }
          lend xs[0]
        }
    ` };
    root.compiler.AssertHasCode(bad_read_conflict, "E0233");
    root.compiler.AssertHasMessage(bad_read_conflict, "`xs` is lent to the `lend` result");

    // 3c. Conflicting defer pinning lent local view -> UseAfterMove (E0206).
    own bad_zip = { "main.baml": `
        class Zip<T, U> { first: T[] second: U[] mut curr: int }
        function print(a: unknown) -> void throws never {}
        function bad_zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
          borrow mut z = Zip { first: a, second: b, curr: 0 };
          defer { print(z.curr); }
          lend z
        }
    ` };
    root.compiler.AssertHasCode(bad_zip, "E0206");
    root.compiler.AssertHasMessage(bad_zip, "`z` was lent via `lend`");

    // 3d. Banned local `own` lend -> BorrowEscapesScope (E0230).
    root.compiler.AssertHasCode(
        { "main.baml": `
            function bad_local_own() -> int[] lends { } {
              own out = [1, 2];
              lend out
            }
        ` },
        "E0230",
    );

    // 3e. Unnamed `type_may_drop` temps -> BorrowOfTemporary (E0231).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Log {
              mut lines: int[]
              implements baml.Drop {
                function drop(last self) -> void throws never {}
              }
            }
            function print(a: unknown) -> void throws never {}
            function open_log() -> Log { Log { lines: [] } }
            function bad_unnamed_drop() -> void {
              borrow lines = open_log().lines;
              print(lines);
            }
        ` },
        "E0231",
    );
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Box<T> { mut field: T }
            function print(a: unknown) -> void throws never {}
            function make_box<T>(own v: T) -> Box<T> { Box { field: v } }
            function bad_unnamed_generic_drop<T>(own v: T) -> void {
              borrow x = make_box(own v).field;
              print(x);
            }
        ` },
        "E0231",
    )
}

test "bep110_exclusive_drop_wrappers_and_no_mut_struct_fields" {
    // 1. Borrowing or owning Drop / generic T / unknown / interface / union inside `borrow`
    //    `exclusive` wrappers and closures succeeds under BEP-110.
    root.compiler.AssertCompiles({ "main.baml": `
        class Log {
          mut lines: int[]
          implements baml.Drop {
            function drop(last self) -> void throws never {}
          }
        }
        interface I {}
        class Page { log: Log prices: int[] }
        class Pair<T> { val: T xs: int[] }
        class AnyBox { val: unknown }
        class IfaceBox { val: I }
        class UnionBox { val: int | Log }
        class Writer { mut list: int[] mut at: int }
        function print(a: unknown) -> void throws never {}

        function ok_borrows<T>(
          v: T,
          u: unknown,
          iface: I,
          union_v: int | Log,
          own v_own: T,
          own u_own: unknown,
          own iface_own: I,
          own union_own: int | Log,
          own log_own: Log,
          own prices: int[]
        ) -> void {
          own log = Log { lines: [1] };
          borrow page = Page { log: log, prices: prices };
          print(page.prices);

          borrow p = Pair { val: v, xs: prices };
          print(p.xs);

          borrow ab = AnyBox { val: u };
          print(ab);

          borrow ib = IfaceBox { val: iface };
          print(ib);

          borrow ub = UnionBox { val: union_v };
          print(ub);

          // Constructing a Drop class or owning type_may_drop values inside borrow wrappers/closures is allowed!
          borrow l1 = Log { lines: [] };
          print(l1);
          borrow p1 = Page { log: Log { lines: [9] }, prices: prices };
          print(p1);
          borrow p2 = Pair { val: own v_own, xs: prices };
          print(p2);
          borrow p3 = AnyBox { val: own u_own };
          print(p3);
          borrow p4 = IfaceBox { val: own iface_own };
          print(p4);
          borrow p5 = UnionBox { val: own union_own };
          print(p5);
          borrow f = () -> |own log_own| { print(log_own); };
          f();

          // Owned mut field inside borrow mut struct is allowed!
          borrow mut w = Writer { list: own prices, at: 0 };
          w.at += 1;
        }
    ` });

    // 2a. Binding an `own` `Drop` return value with `borrow` -> DropClassWithBorrow (E0222).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Log {
              mut lines: int[]
              implements baml.Drop {
                function drop(last self) -> void throws never {}
              }
            }
            function open_log() -> Log { Log { lines: [] } }
            function print(a: unknown) -> void throws never {}
            function bad() -> void {
              borrow l2 = open_log();
              print(l2);
            }
        ` },
        "E0222",
    );

    // 2b. Borrowed and `mut`-passed user struct `mut` fields -> ViewMutFromShared (E0219).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Writer { mut list: int[] mut at: int }
            function print(a: unknown) -> void throws never {}
            function bad(own prices: int[]) -> void {
              borrow w1 = Writer { list: prices, at: 0 };
              print(w1);
            }
        ` },
        "E0219",
    );
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Writer { mut list: int[] mut at: int }
            function print(a: unknown) -> void throws never {}
            function bad(own prices: int[]) -> void {
              borrow mut w2 = Writer { list: mut prices, at: 0 };
              print(w2);
            }
        ` },
        "E0219",
    )
}

test "bep110_non_escaping_once_parameters_and_inferred_mut_lambda_params" {
    // 1. Valid uses: `Shared`/`Mut`/borrowing `Once` closures, inferred `mut` params, and forwarding `once`.
    root.compiler.AssertCompiles({ "main.baml": `
        class Item { mut name: string }
        class Cart { mut items: Item[] }
        class Log {
          mut lines: int[]
          implements baml.Drop {
            function drop(last self) -> void throws never {}
          }
        }
        class Box<T> {
          mut inner: T
          function with<R, E>(mut self, f: once (mut T) -> R throws E) -> R throws E {
            f(mut self.inner)
          }
        }
        function run_once(f: once () -> void throws never) -> void throws never {
          f();
        }
        function forward_once(f: once () -> void throws never) -> void throws never {
          run_once(f);
        }
        function with_cart_items<R, E>(
          mut shared: Box<Cart>,
          f: once (mut Item[]) -> R throws E
        ) -> R throws E {
          shared.with((mut cart) -> {
            f(mut cart.items)
          })
        }

        function caller(
          mut box_cart: Box<Cart>,
          mut box_count: Box<int>,
          own item: Item,
          own log: Log
        ) -> void {
          own moved = 0;
          // Borrowing Once closure with |own item, mut moved| passed to bare once param!
          box_cart.with((mut cart) -> |own item, mut moved| {
            cart.items.push(own item);
            moved += 1;
          });

          // Inline once closure capturing |own log: Log, mut moved|.
          box_count.with((mut c) -> |own log, mut moved| {
            c += log.lines.length();
            moved += 1;
            drop log;
          });

          // Unannotated lambda param infers mut from f: once (mut T) -> R!
          box_count.with((count) -> { count += 1; });

          // Forwarding via with_cart_items
          with_cart_items(mut box_cart, (items) -> { items.push(own Item { name: "Ok" }); });

          // Shared and Mut closures also fit bare once param.
          forward_once(() -> {});
          forward_once(() -> |mut moved| { moved += 1; });
        }
    ` });

    // 2a. Double call -> UseAfterMove (E0206).
    root.compiler.AssertHasCode(
        { "main.baml": `
            function bad_double_call(f: once () -> void throws never) -> void throws never {
              f();
              f();
            }
        ` },
        "E0206",
    );

    // 2b. Double forward -> UseAfterMove (E0206).
    root.compiler.AssertHasCode(
        { "main.baml": `
            function run_once(f: once () -> void throws never) -> void throws never { f(); }
            function bad_double_forward(f: once () -> void throws never) -> void throws never {
              run_once(f);
              run_once(f);
            }
        ` },
        "E0206",
    );

    // 2c. Escape via `own` argument -> MoveOfBorrowedValue (E0209).
    root.compiler.AssertHasCode(
        { "main.baml": `
            function take_own_once(own f: once () -> void throws never) -> void throws never { f(); }
            function bad_escape_own(f: once () -> void throws never) -> void throws never {
              take_own_once(own f);
            }
        ` },
        "E0209",
    );

    // 2d. Escape via `return` -> MoveOfBorrowedValue (E0209).
    root.compiler.AssertHasCode(
        { "main.baml": `
            function bad_escape_return(f: once () -> void throws never) -> once () -> void throws never {
              return f;
            }
        ` },
        "E0209",
    );

    // 2e. Escape via `global_spawn` -> MoveOfBorrowedValue (E0209) + GlobalSpawnBorrows (E0240).
    own bad_gspawn = { "main.baml": `
        function bad_escape_global_spawn(f: once () -> void throws never) -> void throws never {
          global_spawn { f(); };
        }
    ` };
    root.compiler.AssertHasCode(bad_gspawn, "E0209");
    root.compiler.AssertHasCode(bad_gspawn, "E0240")
}

test "bep110_tier1_and_tier2_fixes" {
    // 1. All positive Tier 1/2 cases.
    root.compiler.AssertCompiles({ "main.baml": `
        class Game { mut px: int mut py: int }
        class Boxed { mut value: int[] }
        class Holder {
          eq: (int) -> bool throws never
          mut step: mut (int) -> void throws never
        }
        class Packet { mut kind: int mut payload: string[] }
        class Circle { r: int }
        class Square { s: int }

        function spawn_ring(mut g: Game, x: int, y: int) -> void throws never {
          g.px = x + y;
        }
        function check_and_mutate(mut p: Packet, k: int) -> bool throws never {
          p.payload.push("checked");
          k == 1
        }
        function print(a: unknown) -> void throws never {}

        function tier_fixes_ok(
          own g: Game,
          own shared: int[],
          own b: Boxed,
          own h: Holder,
          own p: Packet,
          own shape: Circle | Square,
          flag: true | false
        ) -> void {
          // Fix 2: Copy-type bare fields alongside mut g in same call.
          spawn_ring(mut g, g.px, g.py);

          // Fix 3: borrow tuple literal view without moving shared.
          borrow pair = (shared, shared);
          print(pair);
          print(shared);

          // Fix 4: Template interpolation borrows rather than moves.
          own s1 = \`\${b}\`;
          own s2 = \`\${b.value}\`;
          print(s1);
          print(s2);
          print(b);

          // Fix 5: Calling function-typed field on own local (h.eq)(7) and (h.step)(1).
          own eq_res = (h.eq)(7);
          print(eq_res);
          (h.step)(1);
          print(h);

          // Fix 6: Narrowed literal true under borrow is Copy.
          match (flag) {
            borrow t: true => {
              own copy1 = t;
              own copy2 = t;
              print(copy1);
              print(copy2);
            },
            _ => {}
          }

          // Fix 7: Copy field in match pattern guard does not hold loan on p.
          match (p) {
            borrow Packet { kind } if check_and_mutate(mut p, kind) => {
              p.kind = 2;
            },
            _ => {}
          }

          // Fix 1 (positive): type narrowing own c: Circle & shared borrow a: borrow b allowed.
          match (own shape) {
            own c: Circle => { print(c.r); },
            _ => {}
          }
          borrow a: borrow a2 = shared;
          print(a);
          print(a2);
        }
    ` });

    // 2. Negative soundness cases for Fix 1 (chained `own` / `mut` subpatterns + recursive `let`).
    own bad_patterns = { "main.baml": `
        class Item { mut name: string }
        function print(a: unknown) -> void throws never {}

        function bad_chained_own(own item: Item, own xs: Item[]) -> void {
          own a: own b = item;
          print(a);
          print(b);

          own [own first, ..let r: own s] = xs;
          print(first);
          print(r);
          print(s);
        }

        function bad_chained_borrow(own item: Item) -> void {
          borrow mut x: borrow y = item;
          print(x);
          print(y);
        }
    ` };
    root.compiler.AssertHasCode(bad_patterns, "E0210");
    root.compiler.AssertHasCode(bad_patterns, "E0244");
    root.compiler.AssertHasCode(bad_patterns, "E0215");

    // 3. `own _: T` wildcard in `match` consumes the scrutinee -> UseAfterMove (E0206).
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Item { mut name: string }
            function print(a: unknown) -> void throws never {}

            function bad_use_after_own_wildcard(own opt: Item?) -> void {
              match (own opt) {
                own _: Item => {}
                null => {}
              }
              print(opt);
            }
        ` },
        "E0206",
    )
}

// =============================================================================
// From `pre_mir_and_adversarial.rs`
// =============================================================================

test "item5_chained_lends_calls_keep_intermediate_temps_alive" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Leaf {
            mut val: int,
        }

        class Data {
            leaf: Leaf,
        }

        class Holder {
            data: Data,
        }

        function make_holder(ev: Leaf) -> Holder lends { ev } throws never {
            borrow h = Holder { data: Data { leaf: ev } };
            lend h
        }

        function get_data(h: Holder) -> Data lends { h } throws never {
            lend h.data
        }

        function get_leaf(d: Data) -> Leaf lends { d } throws never {
            lend d.leaf
        }

        function test_chained_ok(own ev: Leaf) -> int throws never {
            borrow d = get_data(make_holder(ev));
            own r1 = d.leaf.val;

            // 3-level chained lends call
            borrow leaf = get_leaf(get_data(make_holder(ev)));
            own r2 = leaf.val;

            // Mixed call + field projection
            borrow leaf2 = get_data(make_holder(ev)).leaf;
            own r3 = leaf2.val;

            // After NLL releases all bindings above, ev is unlocked for mutation!
            ev.val = r1 + r2 + r3;
            ev.val
        }
    ` })
}

test "item5_chained_lends_locks_source_and_rejects_owned_temp" {
    own files = { "main.baml": `
        class Data {
            mut val: int,
        }

        class Holder {
            data: Data,
        }

        function make_holder(ev: Data) -> Holder lends { ev } throws never {
            borrow h = Holder { data: ev };
            lend h
        }

        function make_owned_holder() -> Holder throws never {
            Holder { data: Data { val: 1 } }
        }

        function get_data(h: Holder) -> Data lends { h } throws never {
            lend h.data
        }

        function bad_mutate_while_chained_live(own ev: Data) -> int throws never {
            borrow d = get_data(make_holder(ev));
            ev.val = 99;
            d.val
        }

        function bad_owned_temp() -> int throws never {
            borrow d = get_data(make_owned_holder());
            d.val
        }
    ` };
    root.compiler.AssertHasCode(files, "E0215");
    root.compiler.AssertHasCode(files, "E0231")
}

test "item13_if_borrow_view_scrutinee_borrows_instead_of_moving" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Ticket {
            mut id: int,
            implements baml.Drop {
                function drop(last self) -> void throws never {}
            }
        }

        function use_ticket(t: Ticket) -> int throws never { t.id }

        function test_if_borrow_view(own t2: Ticket) -> int throws never {
            own sum = 0;
            if (borrow [borrow x, borrow y] = [own Ticket { id: 1 }, t2]) {
                sum += use_ticket(x) + use_ticket(y);
            } else {
                // Synthetic view scrutinee releases on else branch entry so t2 is writable!
                t2.id = 42;
            }
            // t2 was borrowed (not moved!) by the if borrow view scrutinee and is usable & mutable here!
            t2.id += 1;
            sum + t2.id
        }
    ` })
}

test "item13_if_borrow_view_scrutinee_still_locks_inside_then_branch" {
    root.compiler.AssertHasCode(
        { "main.baml": `
            class Ticket {
                mut id: int,
            }

            function use_ticket(t: Ticket) -> int throws never { t.id }

            function bad_mutate_in_then(own t2: Ticket) -> int throws never {
                if (borrow [borrow x, borrow y] = [own Ticket { id: 1 }, t2]) {
                    t2.id = 99;
                    use_ticket(x) + use_ticket(y)
                } else {
                    0
                }
            }
        ` },
        "E0215",
    )
}

test "item14_nll_releases_borrow_on_catch_handler_entry" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Holder {
            data: int[],
        }

        function make_holder(xs: int[]) -> Holder lends { xs } throws never {
            borrow h = Holder { data: xs };
            lend h
        }

        function may_fail_slice(xs: int[]) -> void throws string {
            if (xs.length() == 0) {
                throw "empty";
            }
        }

        function may_fail_holder(h: Holder) -> void throws string {
            if (h.data.length() == 0) {
                throw "empty";
            }
        }

        function test_catch_nll_release(own xs: int[]) -> string throws never {
            borrow b = xs;
            own r1 = {
                may_fail_slice(b);
                "ok"
            } catch (e) {
                _ => {
                    // b is NOT used in catch or after catch -> released on catch entry!
                    xs.push(1);
                    "err"
                },
            };

            // Also test an Exclusive lends binding released on catch entry!
            borrow h = make_holder(xs);
            own r2 = {
                may_fail_holder(h);
                "ok"
            } catch (e) {
                _ => {
                    xs.push(2);
                    "err"
                },
            };

            r1 + r2
        }
    ` })
}

test "item14_borrow_used_inside_catch_stays_live_across_base" {
    root.compiler.AssertHasCode(
        { "main.baml": `
            function may_fail() -> void throws string {
                throw "boom";
            }

            function read_xs(xs: int[]) -> int throws never { xs.length() }

            function bad_mutate_before_catch_using_borrow(own xs: int[]) -> int throws never {
                borrow b = xs;
                {
                    xs.push(1);
                    may_fail();
                    0
                } catch (e) {
                    _ => {
                        read_xs(b)
                    },
                }
            }
        ` },
        "E0215",
    )
}

test "non_strict_trust_me_bro_syntax_rejected_end_to_end" {
    // 1. `copy _1` on a non-Copy param (`arr: int[]`) in `//baml:trust_me_bro` -> MoveOfPartialValue (E0210).
    root.compiler.AssertHasCode(
        { "main.baml": `
            //baml:trust_me_bro
            function bad_copy(arr: int[]) -> int throws never {
                \`
                    bb0: {
                        _0 = heap.array_is_primitive(copy _1);
                        return;
                    }
                \`
            }
        ` },
        "E0210",
    );

    // 2. Legacy `move _2` keyword in `//baml:trust_me_bro` -> rejected at parse time!
    own legacy_diags = root.compiler.CompileDiagnostics({ "main.baml": `
        //baml:trust_me_bro
        function bad_move(mut arr: int[], own item: int) -> int throws never {
            \`
                bb0: {
                    _0 = heap.array_push(borrow mut _1, move _2);
                    return;
                }
            \`
        }
    ` });
    assert.is_true(legacy_diags.length() > 0);

    // 3. `return;` instead of `lend _0;` in a `lends` `//baml:trust_me_bro` body -> ReturnBorrowWithoutLend (E0225).
    root.compiler.AssertHasCode(
        { "main.baml": `
            //baml:trust_me_bro
            function bad_lends_return<T>(arr: T[], idx: int) -> T? lends { arr } throws never {
                \`
                    bb0: {
                        _0 = heap.array_at(borrow _1, copy _2);
                        _0 = heap.mark_borrowed(borrow _0);
                        return;
                    }
                \`
            }
        ` },
        "E0225",
    );

    // 4. Strict `//baml:trust_me_bro` with `borrow`/`own`/`copy` (on int) + `lend _0;` -> accepted!
    root.compiler.AssertCompiles({ "main.baml": `
        //baml:trust_me_bro
        function good_lends_at<T>(arr: T[], idx: int) -> T? lends { arr } throws never {
            \`
                bb0: {
                    _0 = heap.array_at(borrow _1, copy _2);
                    _0 = heap.mark_borrowed(borrow _0);
                    lend _0;
                }
            \`
        }
    ` })
}

// =============================================================================
// From `binding_lifetime_permissions.rs` (cat11a)
// =============================================================================

test "cat11a_loop_move_rejected_with_use_after_move" {
    root.compiler.AssertHasCode(
        { "main.baml": `
            function print(a: unknown) -> void throws never {}
            function test_loop_move(c: bool, own xs: int[]) -> void throws never {
                while (c) {
                    print(binding_lifetime xs);
                    own y = xs;
                    drop y;
                }
            }
        ` },
        "E0206",
    )
}
