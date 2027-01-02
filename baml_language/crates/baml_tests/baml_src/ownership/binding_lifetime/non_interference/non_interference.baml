// Runtime verification of `binding_lifetime` permission levels, `depends_on`,
// `reason`, and non-interference with NLL, `defer`, and uncaptured closures.
//
// Migrated from `e2e_binding_lifetime_permission_levels_and_non_interference`
// in `crates/baml_tests/tests/ownership_e2e.rs`.

global G: string[] = ["alpha", "beta"];

class Cart {
    mut items: string[],
    customer: string,
}

function fmt_bl(info: reflect.BindingLifetime) -> string throws never {
    own lv = match (info.level) {
        reflect.BindingLevel.Owns => "Owns",
        reflect.BindingLevel.BorrowMut => "BorrowMut",
        reflect.BindingLevel.Borrows => "Borrows",
        reflect.BindingLevel.Blocked => "Blocked",
        reflect.BindingLevel.DoesNotExist => "DoesNotExist",
    };
    own reason = match (info.reason) {
        borrow s: string => s,
        null => "null",
    };
    lv + "[" + info.depends_on.join(",") + "](" + reason + ")"
}

function run_permission_levels_and_non_interference() -> string throws never {
    // 1. Global before first read and after read
    own g_before = fmt_bl(binding_lifetime G);
    own _g0 = G[0];
    own g_after = fmt_bl(binding_lifetime G);

    // 2. Owned binding and frozen field
    own cart = Cart {
        items: ["pen"],
        customer: "Ada",
    };
    own c_owns = fmt_bl(binding_lifetime cart);
    own c_frozen = fmt_bl(binding_lifetime cart.customer);

    // 3. NLL non-interference: unused borrow ends immediately, mutation succeeds
    borrow mut unused = cart.items;
    own u_ended = fmt_bl(binding_lifetime unused);
    own c_still_owns = fmt_bl(binding_lifetime cart);
    cart.items.push("lamp");

    // 4. Explicit `drop m;` keeps borrow live at observation point, then reports `was dropped`
    borrow mut m = cart.items;
    own m_live = fmt_bl(binding_lifetime m);
    own c_blocked = fmt_bl(binding_lifetime cart);
    drop m;
    own m_dropped = fmt_bl(binding_lifetime m);
    own c_restored = fmt_bl(binding_lifetime cart);

    // 5. Shared borrow kept live by explicit `drop b;`
    borrow b = cart.items;
    own b_live = fmt_bl(binding_lifetime b);
    own c_shared = fmt_bl(binding_lifetime cart);
    drop b;

    // 6. Move and explicit drop of owned value
    own moved = cart;
    own c_moved = fmt_bl(binding_lifetime cart);
    drop moved;
    own moved_dropped = fmt_bl(binding_lifetime moved);

    // 7. `defer` non-pinning: `binding_lifetime xs` inside `defer` does not prevent moving `xs`
    own defer_log = baml.sync.Mutex.new<string[]>([]);
    {
        own xs = [1, 2];
        defer {
            own d_res = fmt_bl(binding_lifetime xs);
            defer_log.with((ev) -> {
                ev.push(d_res);
            });
        }
        own outer_res = fmt_bl(binding_lifetime xs);
        defer_log.with((ev) -> {
            ev.push(outer_res);
        });
        own ys = xs;
        own _ = ys.length();
    }
    own defer_out = defer_log.with((ev) -> { ev.join("|") });

    // 8. Closure uncaptured non-extension: `binding_lifetime b2` does not capture or extend `b2`
    own c2 = Cart {
        items: ["pen"],
        customer: "Lin",
    };
    borrow b2 = c2.items;
    own fn_uncap = () -> string throws never { fmt_bl(binding_lifetime b2) };
    own c2_free = fmt_bl(binding_lifetime c2);
    c2.items.push("cup");
    own uncap_res = fn_uncap();

    g_before
        + "|"
        + g_after
        + "|"
        + c_owns
        + "|"
        + c_frozen
        + "|"
        + u_ended
        + "|"
        + c_still_owns
        + "|"
        + m_live
        + "|"
        + c_blocked
        + "|"
        + m_dropped
        + "|"
        + c_restored
        + "|"
        + b_live
        + "|"
        + c_shared
        + "|"
        + c_moved
        + "|"
        + moved_dropped
        + "|"
        + defer_out
        + "|"
        + c2_free
        + "|"
        + uncap_res
        + "|"
        + c2.items.length().to_string()
}

test "binding_lifetime permission levels and non-interference" {
    assert.equal(
        run_permission_levels_and_non_interference(),
        "Borrows[](null)|Borrows[](null)|Owns[](null)|Borrows[](frozen field)|DoesNotExist[](ended)|Owns[](null)|BorrowMut[cart.items](null)|Blocked[](lent to `m`)|DoesNotExist[](was dropped)|Owns[](null)|Borrows[cart.items](null)|Borrows[](lent to `b`)|DoesNotExist[](was given to `moved`)|DoesNotExist[](was dropped)|Owns[](null)|DoesNotExist[](was given to `ys`)|Owns[](null)|DoesNotExist[](null)|2",
    );
}
