// Comprehensive test suite verifying `binding_lifetime` permission levels
// (`Owns`, `BorrowMut`, `Borrows`, `Blocked`, `DoesNotExist`), `depends_on`,
// and `reason` across all ownership constructs, proving both:
//
// 1. Active permission levels (kept live by explicit `drop` or a later real use), and
// 2. Non-interference with NLL, drops, `defer` pinning, and closure captures.
//
// Migrated from `crates/baml_compiler2_borrowck/tests/binding_lifetime_permissions.rs`
// (categories 01-15, excluding `cat11a` compile-error case).

function sink(_a: unknown) -> void throws never {}

function assert_bl(
    info: reflect.BindingLifetime,
    level: reflect.BindingLevel,
    depends_on: string[],
    reason: string?,
) -> void throws never {
    assert.equal(info.level, level);
    assert.equal(info.depends_on, depends_on);
    assert.equal(info.reason, reason);
}

class Item {
    mut name: string,
}

class Cart {
    mut items: Item[],
    customer: string,

    function item(mut self, index: int) -> Item lends mut { mut self.items } throws never {
        lend self.items[index];
    }
}

function shorter<T>(a: T[], b: T[]) -> T[] lends { a, b } throws never {
    if (a.length() < b.length()) {
        lend a;
    } else {
        lend b;
    }
}

function consume<T>(own value: T) -> void throws never {
    drop value;
}

// =============================================================================
// 1. All 5 levels + function parameters
// =============================================================================

function test_params_and_levels(own p_own: int[], mut p_mut: int[], p_look: int[]) -> void
    throws never
{
    assert_bl(binding_lifetime p_own, reflect.BindingLevel.Owns, [], null);
    assert_bl(
        binding_lifetime p_mut,
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );
    assert_bl(
        binding_lifetime p_look,
        reflect.BindingLevel.Borrows,
        [],
        null,
    );

    own local = [1, 2, 3];
    assert_bl(binding_lifetime local, reflect.BindingLevel.Owns, [], null);

    borrow look = local;
    assert_bl(
        binding_lifetime look,
        reflect.BindingLevel.Borrows,
        ["local"],
        null,
    );
    assert_bl(
        binding_lifetime local,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `look`",
    );
    drop look;

    borrow mut m = local;
    assert_bl(
        binding_lifetime m,
        reflect.BindingLevel.BorrowMut,
        ["local"],
        null,
    );
    assert_bl(
        binding_lifetime local,
        reflect.BindingLevel.Blocked,
        [],
        "lent to `m`",
    );
    drop m;

    own moved = local;
    assert_bl(
        binding_lifetime local,
        reflect.BindingLevel.DoesNotExist,
        [],
        "was given to `moved`",
    );
    assert_bl(binding_lifetime moved, reflect.BindingLevel.Owns, [], null);

    drop moved;
    assert_bl(
        binding_lifetime moved,
        reflect.BindingLevel.DoesNotExist,
        [],
        "was dropped",
    );
}

test "cat01 all five levels and parameters" {
    own mut_arg = [2];
    own look_arg = [3];
    test_params_and_levels(own [1], mut mut_arg, look_arg);
}

// =============================================================================
// 2. NLL non-interference (does NOT constrain drops or extend unused borrows)
// =============================================================================

function test_unused_borrows(own cart: Cart) -> void throws never {
    borrow b = cart.items;
    borrow mut m = cart.items;
    assert_bl(
        binding_lifetime b,
        reflect.BindingLevel.DoesNotExist,
        [],
        "ended",
    );
    assert_bl(
        binding_lifetime m,
        reflect.BindingLevel.DoesNotExist,
        [],
        "ended",
    );
    assert_bl(binding_lifetime cart, reflect.BindingLevel.Owns, [], null);
    cart.items.push(Item { name: "Lamp" });
    assert.equal(cart.items.length(), 1);
}

test "cat02 nll non-interference unused borrows" {
    test_unused_borrows(own Cart {
        items: [],
        customer: "Ada",
    });
}

// =============================================================================
// 3. NLL last-use boundary
// =============================================================================

function test_last_use(own cart: Cart) -> void throws never {
    borrow mut m = cart.items;
    assert_bl(
        binding_lifetime cart,
        reflect.BindingLevel.Blocked,
        [],
        "lent to `m`",
    );
    assert_bl(
        binding_lifetime m,
        reflect.BindingLevel.BorrowMut,
        ["cart.items"],
        null,
    );
    m.push(Item { name: "Book" });
    assert_bl(binding_lifetime cart, reflect.BindingLevel.Owns, [], null);
    assert_bl(
        binding_lifetime m,
        reflect.BindingLevel.DoesNotExist,
        [],
        "ended",
    );
}

test "cat03 nll last-use boundary" {
    test_last_use(own Cart {
        items: [],
        customer: "Ada",
    });
}

// =============================================================================
// 4. Explicit `drop` of borrow vs owned
// =============================================================================

function test_explicit_drop(own cart: Cart) -> void throws never {
    borrow mut m = cart.items;
    assert_bl(
        binding_lifetime cart,
        reflect.BindingLevel.Blocked,
        [],
        "lent to `m`",
    );
    assert_bl(
        binding_lifetime m,
        reflect.BindingLevel.BorrowMut,
        ["cart.items"],
        null,
    );
    drop m;
    assert_bl(
        binding_lifetime m,
        reflect.BindingLevel.DoesNotExist,
        [],
        "was dropped",
    );
    assert_bl(binding_lifetime cart, reflect.BindingLevel.Owns, [], null);
    drop cart;
    assert_bl(
        binding_lifetime cart,
        reflect.BindingLevel.DoesNotExist,
        [],
        "was dropped",
    );
}

test "cat04 explicit drop borrow vs owned" {
    test_explicit_drop(own Cart {
        items: [],
        customer: "Ada",
    });
}

// =============================================================================
// 5. Disjoint class fields & frozen fields
// =============================================================================

class Pair {
    mut a: int[],
    mut b: int[],
    c: int[],
}

function test_fields() -> void throws never {
    own p = Pair {
        a: [1],
        b: [2],
        c: [3],
    };
    assert_bl(
        binding_lifetime p.a,
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );
    assert_bl(
        binding_lifetime p.b,
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );
    assert_bl(
        binding_lifetime p.c,
        reflect.BindingLevel.Borrows,
        [],
        "frozen field",
    );
    assert_bl(binding_lifetime p, reflect.BindingLevel.Owns, [], null);

    borrow mut ra = p.a;
    assert_bl(
        binding_lifetime ra,
        reflect.BindingLevel.BorrowMut,
        ["p.a"],
        null,
    );
    assert_bl(
        binding_lifetime p.a,
        reflect.BindingLevel.Blocked,
        [],
        "lent to `ra`",
    );
    assert_bl(
        binding_lifetime p.b,
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );
    assert_bl(
        binding_lifetime p,
        reflect.BindingLevel.Blocked,
        [],
        "lent to `ra`",
    );
    assert_bl(
        binding_lifetime p.c,
        reflect.BindingLevel.Borrows,
        [],
        "frozen field",
    );
    drop ra;

    assert_bl(
        binding_lifetime p.a,
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );
    assert_bl(binding_lifetime p, reflect.BindingLevel.Owns, [], null);
}

test "cat05 disjoint and frozen fields" {
    test_fields();
}

// =============================================================================
// 6. Indexed places, `[..]` formatting, and index expression non-use
// =============================================================================

class IndexedCart {
    mut items: int[],
    frozen_list: int[],
}

class IndexHolder {
    mut idx: int,
}

function test_indexing() -> void throws never {
    own cart = IndexedCart {
        items: [10, 20],
        frozen_list: [30, 40],
    };
    borrow mut first = cart.items[0];
    assert_bl(
        binding_lifetime first,
        reflect.BindingLevel.BorrowMut,
        ["cart.items[..]"],
        null,
    );
    assert_bl(
        binding_lifetime cart.items[0],
        reflect.BindingLevel.Blocked,
        [],
        "lent to `first`",
    );
    assert_bl(
        binding_lifetime cart.items[1],
        reflect.BindingLevel.Blocked,
        [],
        "lent to `first`",
    );
    assert_bl(
        binding_lifetime cart.frozen_list[0],
        reflect.BindingLevel.Borrows,
        [],
        "frozen field",
    );
    drop first;
    assert_bl(
        binding_lifetime cart.items[0],
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );

    // Using a borrowed index holder ONLY inside `binding_lifetime cart.items[idx_ref.idx]`
    // must NOT count as a real use of `idx_ref`.
    own holder = IndexHolder { idx: 0 };
    borrow idx_ref = holder;
    assert_bl(
        binding_lifetime cart.items[idx_ref.idx],
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );
    assert_bl(
        binding_lifetime idx_ref,
        reflect.BindingLevel.DoesNotExist,
        [],
        "ended",
    );
    assert_bl(binding_lifetime holder, reflect.BindingLevel.Owns, [], null);
    holder.idx = 1;
    assert.equal(holder.idx, 1);
}

test "cat06 indexed places and index non-use" {
    test_indexing();
}

// =============================================================================
// 7. Multiple overlapping shared loans (`reason` join)
// =============================================================================

function test_shared_join(own xs: int[]) -> void throws never {
    borrow a = xs;
    borrow b = xs;
    assert_bl(
        binding_lifetime xs,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `a`; lent to `b`",
    );
    assert_bl(
        binding_lifetime a,
        reflect.BindingLevel.Borrows,
        ["xs"],
        null,
    );
    assert_bl(
        binding_lifetime b,
        reflect.BindingLevel.Borrows,
        ["xs"],
        null,
    );
    drop a;
    assert_bl(
        binding_lifetime xs,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `b`",
    );
    drop b;
    assert_bl(binding_lifetime xs, reflect.BindingLevel.Owns, [], null);
}

test "cat07 multiple overlapping shared loans" {
    test_shared_join(own [1, 2, 3]);
}

// =============================================================================
// 8. Transitive borrow chains
// =============================================================================

function test_transitive_chain(own cart: Cart) -> void throws never {
    borrow items = cart.items;
    borrow first = items[0];
    assert_bl(
        binding_lifetime first,
        reflect.BindingLevel.Borrows,
        ["items[..]"],
        null,
    );
    assert_bl(
        binding_lifetime items,
        reflect.BindingLevel.Borrows,
        ["cart.items"],
        "lent to `first`",
    );
    assert_bl(
        binding_lifetime cart,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `items`",
    );
    sink(first);
    assert_bl(
        binding_lifetime first,
        reflect.BindingLevel.DoesNotExist,
        [],
        "ended",
    );
    assert_bl(
        binding_lifetime items,
        reflect.BindingLevel.DoesNotExist,
        [],
        "ended",
    );
    assert_bl(binding_lifetime cart, reflect.BindingLevel.Owns, [], null);
}

test "cat08 transitive borrow chains" {
    test_transitive_chain(own Cart {
        items: [Item { name: "Pen" }],
        customer: "Ada",
    });
}

// =============================================================================
// 9. Views & `lends` / `lends mut` clauses
// =============================================================================

function test_views_and_lends(own cart: Cart, own prices: int[], own sale: int[]) -> void
    throws never
{
    borrow v = [prices, sale];
    assert_bl(
        binding_lifetime v,
        reflect.BindingLevel.Borrows,
        ["prices", "sale"],
        null,
    );
    assert_bl(
        binding_lifetime prices,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `v`",
    );
    assert_bl(
        binding_lifetime sale,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `v`",
    );
    drop v;

    borrow s = shorter(prices, sale);
    assert_bl(
        binding_lifetime s,
        reflect.BindingLevel.Borrows,
        ["prices", "sale"],
        null,
    );
    assert_bl(
        binding_lifetime prices,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `s`",
    );
    assert_bl(
        binding_lifetime sale,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `s`",
    );
    drop s;
    assert_bl(binding_lifetime prices, reflect.BindingLevel.Owns, [], null);

    borrow mut item = cart.item(0);
    assert_bl(
        binding_lifetime item,
        reflect.BindingLevel.BorrowMut,
        ["cart.items"],
        null,
    );
    assert_bl(
        binding_lifetime cart.items,
        reflect.BindingLevel.Blocked,
        [],
        "lent to `item`",
    );
    assert_bl(
        binding_lifetime cart.customer,
        reflect.BindingLevel.Borrows,
        [],
        "frozen field",
    );
    drop item;
    assert_bl(
        binding_lifetime cart.items,
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );
}

test "cat09 views and lends clauses" {
    test_views_and_lends(
        own Cart {
            items: [Item { name: "Pen" }],
            customer: "Ada",
        },
        own [10, 20],
        own [5],
    );
}

// =============================================================================
// 10. Control-flow joins, branch-entry NLL, short-circuit `&&`, and `catch`
// =============================================================================

function may_fail() -> void throws string {
    throw "boom";
}

function test_control_flow(c: bool, own xs: int[], own cart: Cart, own zs: int[]) -> void
    throws never
{
    // 1. Conditional move join
    if (c) {
        own y = xs;
        drop y;
    }
    assert_bl(
        binding_lifetime xs,
        reflect.BindingLevel.DoesNotExist,
        [],
        "was given to `y`",
    );

    // 2. Branch-entry NLL: `b` only used in `then`, so `else` immediately sees `Owns` / `ended`
    borrow mut b = cart.items;
    if (c) {
        sink(b);
    } else {
        assert_bl(binding_lifetime cart, reflect.BindingLevel.Owns, [], null);
        assert_bl(
            binding_lifetime b,
            reflect.BindingLevel.DoesNotExist,
            [],
            "ended",
        );
    }

    // 3. Short-circuit `&&`: `s` last used on LHS, so RHS sees `cart` as `Owns`
    borrow s = cart.items;
    own short_ok = s.length() > 0 && {
        assert_bl(binding_lifetime cart, reflect.BindingLevel.Owns, [], null);
        true
    };
    assert.is_true(short_ok);

    // 4. `catch` arm after possible move before throwing call
    {
        if (c) {
            own gone = zs;
            drop gone;
        }
        may_fail();
    } catch (_e) {
        _ => {
            assert_bl(
                binding_lifetime zs,
                reflect.BindingLevel.DoesNotExist,
                [],
                "may have been given away before the error",
            );
        },
    };
}

test "cat10 control-flow joins branch nll short-circuit and catch" {
    test_control_flow(
        false,
        own [1, 2],
        own Cart {
            items: [Item { name: "Pen" }],
            customer: "Ada",
        },
        own [3, 4],
    );
    test_control_flow(
        true,
        own [1, 2],
        own Cart {
            items: [Item { name: "Pen" }],
            customer: "Ada",
        },
        own [3, 4],
    );
}

// =============================================================================
// 11. Loops (`for`, and pre-loop borrow kept live by back-edge)
// =============================================================================

function test_loop_borrows(own xs: int[]) -> void throws never {
    for (borrow e in xs) {
        assert_bl(
            binding_lifetime xs,
            reflect.BindingLevel.Borrows,
            [],
            "lent to the loop",
        );
        sink(e);
    }
    assert_bl(binding_lifetime xs, reflect.BindingLevel.Owns, [], null);

    for (borrow mut e in xs) {
        assert_bl(
            binding_lifetime xs,
            reflect.BindingLevel.Blocked,
            [],
            "lent to the loop",
        );
        e += 1;
    }
    assert_bl(binding_lifetime xs, reflect.BindingLevel.Owns, [], null);

    borrow mut b = xs[0];
    own iter = 0;
    while (iter < 2) {
        sink(b);
        assert_bl(
            binding_lifetime xs,
            reflect.BindingLevel.Blocked,
            [],
            "lent to `b`",
        );
        iter += 1;
    }
    assert_bl(binding_lifetime xs, reflect.BindingLevel.Owns, [], null);
}

test "cat11 loop borrows and pre-loop back-edge" {
    test_loop_borrows(own [10, 20]);
}

// =============================================================================
// 12. `defer` & `last self` (including non-interference and no dry-run pollution)
// =============================================================================

class Guard {
    mut count: int,
    log: baml.sync.Mutex<string[]>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            assert_bl(
                binding_lifetime self,
                reflect.BindingLevel.BorrowMut,
                [],
                null,
            );
            self.count += 1;
            self.log.with((g) -> {
                g.push("dropped");
            });
        }
    }
}

function test_defer_pinning(own xs: int[]) -> void throws never {
    defer {
        sink(xs);
    }
    assert_bl(
        binding_lifetime xs,
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );
}

function test_defer_non_pinning(own xs: int[]) -> void throws never {
    defer {
        assert_bl(
            binding_lifetime xs,
            reflect.BindingLevel.DoesNotExist,
            [],
            "was given to `y`",
        );
    }
    assert_bl(binding_lifetime xs, reflect.BindingLevel.Owns, [], null);
    own y = xs;
    assert_bl(binding_lifetime y, reflect.BindingLevel.Owns, [], null);
}

function test_defer_does_not_extend_borrow(own cart: Cart) -> void throws never {
    borrow b = cart.items;
    defer {
        assert_bl(
            binding_lifetime b,
            reflect.BindingLevel.DoesNotExist,
            [],
            "ended",
        );
    }
    assert_bl(binding_lifetime cart, reflect.BindingLevel.Owns, [], null);
    cart.items.push(Item { name: "Cup" });
    assert.equal(cart.items.length(), 1);
}

function test_defer_no_dry_run_pollution(own owner: int[]) -> void throws never {
    borrow r = owner;
    defer {
        assert_bl(binding_lifetime owner, reflect.BindingLevel.Owns, [], null);
    }
    sink(r);
}

test "cat12 defer and last self" {
    test_defer_pinning(own [1, 2]);
    test_defer_non_pinning(own [1, 2]);
    test_defer_does_not_extend_borrow(own Cart {
        items: [],
        customer: "Ada",
    });
    test_defer_no_dry_run_pollution(own [1, 2]);

    // 12e: `last self` inside `baml.Drop::drop` -> `BorrowMut` with `reason: null`
    own drop_log = baml.sync.Mutex.new<string[]>([]);
    {
        own _g = Guard {
            count: 0,
            log: drop_log.clone(),
        };
    }
    baml.sys.collect_garbage();
    own entries = drop_log.with((g) -> { g.clone() });
    assert.equal(entries, ["dropped"]);
}

// =============================================================================
// 13. Closures & `once` callables
// =============================================================================

function test_closure_permissions(
    own xs: int[],
    own cart: Cart,
    own ys: int[],
    own zs: int[],
) -> void throws never {
    // 13a: Implicit look capture
    borrow f = () -> void throws never {
        sink(xs);
        assert_bl(binding_lifetime xs, reflect.BindingLevel.Borrows, [], null);
    };
    assert_bl(
        binding_lifetime xs,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `f`",
    );
    f();
    assert_bl(binding_lifetime xs, reflect.BindingLevel.Owns, [], null);

    // 13b: Partial field mut capture `|mut cart.items|`
    borrow mut g = () -> void throws never |mut cart.items| {
        assert_bl(
            binding_lifetime cart.items,
            reflect.BindingLevel.BorrowMut,
            [],
            null,
        );
        assert_bl(
            binding_lifetime cart.customer,
            reflect.BindingLevel.Borrows,
            [],
            "frozen field",
        );
        assert_bl(
            binding_lifetime cart,
            reflect.BindingLevel.Borrows,
            [],
            null,
        );
    };
    assert_bl(
        binding_lifetime cart.items,
        reflect.BindingLevel.Blocked,
        [],
        "lent to `g`",
    );
    assert_bl(
        binding_lifetime cart.customer,
        reflect.BindingLevel.Borrows,
        [],
        "frozen field",
    );
    g();
    assert_bl(
        binding_lifetime cart.items,
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );

    // 13c: Non-spawn `|own ys|` (frozen_own inside closure)
    own h = () -> void throws never |own ys| {
        assert_bl(binding_lifetime ys, reflect.BindingLevel.Borrows, [], null);
    };
    assert_bl(
        binding_lifetime ys,
        reflect.BindingLevel.DoesNotExist,
        [],
        "was given to the closure",
    );
    h();

    // 13d: `once` closure before and after invocation
    own once_fn = () -> void throws never |own zs| {
        consume(own zs);
    };
    assert_bl(
        binding_lifetime once_fn,
        reflect.BindingLevel.Owns,
        [],
        null,
    );
    once_fn();
    assert_bl(
        binding_lifetime once_fn,
        reflect.BindingLevel.DoesNotExist,
        [],
        "was used up by its first call",
    );
}

// 13e: Uncaptured outer borrow referenced ONLY via `binding_lifetime b` inside closure
// must NOT capture or extend `b`; outer owner is `Owns` with 0 errors.
function test_closure_uncaptured(own cart: Cart) -> void throws never {
    borrow b = cart.items;
    own k = () -> void throws never {
        assert_bl(
            binding_lifetime b,
            reflect.BindingLevel.DoesNotExist,
            [],
            null,
        );
    };
    assert_bl(binding_lifetime cart, reflect.BindingLevel.Owns, [], null);
    cart.items.push(Item { name: "Pen" });
    k();
    assert.equal(cart.items.length(), 1);
}

// 13f: Closure inside a loop — min-level merge across passes without duplicate reasons/deps
function test_closure_in_loop(own xs: int[]) -> void throws never {
    scope {
        own iter = 0;
        while (iter < 2) {
            // Pass 1 sees `Owns`, pass 2 sees `Borrows` (scope task loan) -> min-level merge keeps `Borrows`
            assert_bl(
                binding_lifetime xs,
                reflect.BindingLevel.Borrows,
                [],
                "lent to a task until the `scope` ends",
            );
            borrow f = () -> void throws never {
                own local = [1];
                borrow a = local;
                // Inside closure in loop: merged across passes with no duplicate reason or depends_on
                assert_bl(
                    binding_lifetime local,
                    reflect.BindingLevel.Borrows,
                    [],
                    "lent to `a`",
                );
                assert_bl(
                    binding_lifetime a,
                    reflect.BindingLevel.Borrows,
                    ["local"],
                    null,
                );
                drop a;
            };
            f();
            own _ = spawn {
                sink(xs);
            };
            iter += 1;
        }
    }
}

test "cat13 closures and once callables" {
    test_closure_permissions(
        own [1, 2],
        own Cart {
            items: [Item { name: "Pen" }],
            customer: "Ada",
        },
        own [3, 4],
        own [5, 6],
    );
    test_closure_uncaptured(own Cart {
        items: [],
        customer: "Ada",
    });
    test_closure_in_loop(own [1, 2]);
}

// =============================================================================
// 14. `scope`/`spawn` & `global_spawn`
// =============================================================================

function test_scope_spawn(own xs: int[], own ys: int[], own zs: int[], own bg: int[]) -> void
    throws baml.sync.ChannelClosed
{
    // 14a: Shared spawn inside `scope` holds borrow even after `await t`, until `scope` ends
    scope {
        own t = spawn {
            sink(xs);
        };
        assert_bl(
            binding_lifetime xs,
            reflect.BindingLevel.Borrows,
            [],
            "lent to a task until the `scope` ends",
        );
        await t;
        assert_bl(
            binding_lifetime xs,
            reflect.BindingLevel.Borrows,
            [],
            "lent to a task until the `scope` ends",
        );
    }
    assert_bl(binding_lifetime xs, reflect.BindingLevel.Owns, [], null);

    // 14b: `spawn |mut ys|` blocks `ys` until `scope` ends
    scope {
        own t = spawn |mut ys| {
            ys.push(1);
        };
        assert_bl(
            binding_lifetime ys,
            reflect.BindingLevel.Blocked,
            [],
            "lent to a task until the `scope` ends",
        );
        await t;
    }
    assert_bl(binding_lifetime ys, reflect.BindingLevel.Owns, [], null);

    // 14c: `spawn |own zs|` gives `Owns` inside spawn (`frozen_own == false`)
    scope {
        own t = spawn |own zs| {
            assert_bl(binding_lifetime zs, reflect.BindingLevel.Owns, [], null);
        };
        assert_bl(
            binding_lifetime zs,
            reflect.BindingLevel.DoesNotExist,
            [],
            "was given to the task",
        );
        await t;
    }

    // 14d: `global_spawn |own bg|` gives `Owns` inside task and moves outer `bg`
    own bg_ch = baml.sync.Channel.new<reflect.BindingLifetime>();
    own bg_tx = bg_ch.sender();
    global_spawn |own bg, own bg_tx| {
        own bg_info = binding_lifetime bg;
        bg_tx.send(own bg_info);
    };
    assert_bl(
        binding_lifetime bg,
        reflect.BindingLevel.DoesNotExist,
        [],
        "was given to the task",
    );
    own bg_info = bg_ch.recv();
    assert_bl(bg_info, reflect.BindingLevel.Owns, [], null);
}

test "cat14 scope spawn and global_spawn" {
    test_scope_spawn(own [1], own [2], own [3], own [4]);
}

// =============================================================================
// 15. `global` variable (before and after first normal read)
// =============================================================================

global G: int[] = [1, 2];

function test_global() -> void throws never {
    assert_bl(binding_lifetime G, reflect.BindingLevel.Borrows, [], null);
    assert_bl(
        binding_lifetime G[0],
        reflect.BindingLevel.Borrows,
        [],
        null,
    );
    sink(G);
    assert_bl(binding_lifetime G, reflect.BindingLevel.Borrows, [], null);
}

test "cat15 global variable before and after read" {
    test_global();
}
