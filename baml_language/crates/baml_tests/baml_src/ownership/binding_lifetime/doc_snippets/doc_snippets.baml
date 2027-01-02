// Ownership documentation snippet: exact `binding_lifetime` levels and `depends_on`.
//
// Migrated from `section_5_binding_lifetime_exact_levels_and_depends_on` in
// `crates/baml_compiler2_borrowck/tests/ownership_doc_snippets.rs`.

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

function check_lifetimes(own cart: Cart, own prices: int[], own sale: int[]) -> void throws never {
    borrow mut items = cart.items;
    assert_bl(
        binding_lifetime cart,
        reflect.BindingLevel.Blocked,
        [],
        "lent to `items`",
    );
    assert_bl(
        binding_lifetime items,
        reflect.BindingLevel.BorrowMut,
        ["cart.items"],
        null,
    );
    drop items;
    assert_bl(binding_lifetime cart, reflect.BindingLevel.Owns, [], null);

    borrow x = shorter(prices, sale);
    assert_bl(
        binding_lifetime x,
        reflect.BindingLevel.Borrows,
        ["prices", "sale"],
        null,
    );
    assert_bl(
        binding_lifetime sale,
        reflect.BindingLevel.Borrows,
        [],
        "lent to `x`",
    );
    drop x;
    assert_bl(binding_lifetime sale, reflect.BindingLevel.Owns, [], null);

    borrow item = cart.item(0);
    assert_bl(
        binding_lifetime item,
        reflect.BindingLevel.Borrows,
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

    own moved = prices;
    assert_bl(
        binding_lifetime prices,
        reflect.BindingLevel.DoesNotExist,
        [],
        "was given to `moved`",
    );
    assert_bl(binding_lifetime moved, reflect.BindingLevel.Owns, [], null);

    defer {
        sink(sale);
    }
    assert_bl(
        binding_lifetime sale,
        reflect.BindingLevel.BorrowMut,
        [],
        null,
    );
}

test "section 5 binding_lifetime exact levels and depends_on" {
    check_lifetimes(
        own Cart {
            items: [Item { name: "Pen" }],
            customer: "Ada",
        },
        own [10, 20],
        own [5],
    );
}
