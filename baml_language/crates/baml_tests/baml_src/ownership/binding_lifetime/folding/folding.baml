// Runtime folding of `binding_lifetime` expressions across NLL boundaries,
// active borrows, moves, and shared looks.
//
// Migrated from `e2e_binding_lifetime_folding` in
// `crates/baml_tests/tests/ownership_e2e.rs`.

class Cart {
    mut items: string[],
    customer: string,
}

function level_name(lv: reflect.BindingLevel) -> string throws never {
    match (lv) {
        reflect.BindingLevel.Owns => "Owns",
        reflect.BindingLevel.BorrowMut => "BorrowMut",
        reflect.BindingLevel.Borrows => "Borrows",
        reflect.BindingLevel.Blocked => "Blocked",
        reflect.BindingLevel.DoesNotExist => "DoesNotExist",
    }
}

function run_folding() -> string throws never {
    own cart = Cart {
        items: ["pen"],
        customer: "Ada",
    };
    own l1 = binding_lifetime cart;

    // Unused borrow ends immediately under NLL; `binding_lifetime` does not extend it.
    borrow mut unused = cart.items;
    own l_unused_cart = binding_lifetime cart;
    own l_unused = binding_lifetime unused;

    // Active borrow locks `cart` until its last real use, then releases without `drop`.
    borrow mut items = cart.items;
    own l2 = binding_lifetime cart;
    own l3 = binding_lifetime items;
    items.push("lamp");
    own l4 = binding_lifetime cart;
    own l4_items = binding_lifetime items;

    own sale = cart;
    own l5 = binding_lifetime cart;

    borrow look = sale;
    own l6 = binding_lifetime look;
    own l7 = binding_lifetime sale;
    own _ = look.customer;
    own l8 = binding_lifetime sale;

    level_name(l1.level)
        + "|"
        + level_name(l_unused_cart.level)
        + "|"
        + level_name(l_unused.level)
        + "|"
        + level_name(l2.level)
        + "|"
        + level_name(l3.level)
        + ":"
        + l3.depends_on.join(",")
        + "|"
        + level_name(l4.level)
        + "|"
        + level_name(l4_items.level)
        + "|"
        + level_name(l5.level)
        + "|"
        + level_name(l6.level)
        + ":"
        + l6.depends_on.join(",")
        + "|"
        + level_name(l7.level)
        + "|"
        + level_name(l8.level)
}

test "binding_lifetime folding" {
    assert.equal(
        run_folding(),
        "Owns|Owns|DoesNotExist|Blocked|BorrowMut:cart.items|Owns|DoesNotExist|DoesNotExist|Borrows:sale|Borrows|Owns",
    );
}
