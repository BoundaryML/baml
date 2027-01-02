// Runtime NLL borrows, transitive chains, loop back-edges, short-circuit and
// optional-chain `lends`, unnamed projections, `scope`, and `binding_lifetime`.
//
// Migrated from `e2e_nll_borrows_chains_loops_and_binding_lifetime` in
// `crates/baml_tests/tests/ownership_e2e.rs`.

class Item {
    mut name: string,
    mut price: int,
}

class Cart {
    mut items: Item[],
    customer: string,
}

class Zip<T, U> {
    first: T[],
    second: U[],
    mut curr: int,
}

class Cls {
    fields: string[],

    function list_fields(self) -> string[] lends { self.fields } throws never {
        lend self.fields;
    }
}

function first_item(cart: Cart) -> Item lends { cart.items } throws never {
    lend cart.items[0];
}

function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } throws never {
    borrow mut z = Zip {
        first: a,
        second: b,
        curr: 0,
    };
    lend z;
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

function run_nll_borrows_chains_loops_and_binding_lifetime(yes: bool, no: bool) -> string
    throws never
{
    own cart = Cart {
        items: [
            Item {
                name: "Pen",
                price: 3,
            },
            Item {
                name: "Book",
                price: 7,
            },
        ],
        customer: "Ada",
    };

    // 1. Last-use release without `drop`
    borrow mut item = cart.items[0];
    item.name = "Lamp";
    own s1 = cart.items[0].name + ":" + cart.items.length().to_string();

    // 2. Unused borrow ends immediately without blocking subsequent mutation
    borrow mut unused = cart.items;
    cart.items.push(own Item {
        name: "Cup",
        price: 4,
    });
    own s2 = cart.items.length().to_string() + ":" + level_name((binding_lifetime unused).level);

    // 3. Transitive chain (`items` -> `first`), both released after last use
    borrow mut items = cart.items;
    borrow mut first = items[0];
    first.price = 12;
    own s3 = cart.items[0].price.to_string() + ":" + level_name((binding_lifetime cart).level);

    // 4. Loop back-edge stays locked across iterations and releases after loop
    own xs = [10, 20];
    borrow mut target = xs[0];
    for (own i = 0; i < 3; i += 1) {
        target += 5;
    }
    xs.push(99);
    own s4 = xs[0].to_string() + "," + xs[2].to_string();

    // 5. Short-circuit `&&` / `||` with `lends` calls (no MIR ICE)
    own cond_and = yes && first_item(cart).name == "Lamp";
    own cond_or = no || first_item(cart).price == 12;
    own cond_short = no && first_item(cart).name == "Never";
    own s5 = cond_and.to_string() + ":" + cond_or.to_string() + ":" + cond_short.to_string();

    // 6. Optional-chain `?.[]` and `?.` with `lends` projection (no MIR ICE)
    own maybe_xs: int[]? = [100, 200];
    own none_xs: int[]? = null;
    own opt_hit = maybe_xs?.[1] ?? -1;
    own opt_miss = none_xs?.[0] ?? -1;
    own maybe_cart: Cart? = Cart {
        items: [
            Item {
                name: "Hat",
                price: 9,
            },
        ],
        customer: "Bo",
    };
    own opt_name = maybe_cart?.items[0].name ?? "none";
    own s6 = opt_hit.to_string() + ":" + opt_miss.to_string() + ":" + opt_name;

    // 7. Unnamed pure `lends` projections (`zip(p, s).first`, `cls.list_fields()[0]`)
    own p = [1, 2];
    own s = [3, 4];
    borrow a = zip(p, s).first;
    own a_len = a.length();
    p.push(5); // NLL released `a` and the unnamed `Zip` temp
    own cls = Cls {
        fields: ["alpha", "beta"],
    };
    borrow f0 = cls.list_fields()[0];
    own s7 = a_len.to_string() + ":" + p.length().to_string() + ":" + f0;

    // 8. `scope` task borrow stays lexical until `}`, then owner is free again
    own seen = 0;
    scope {
        own t = spawn { cart.items.length() };
        seen = await t;
    }
    cart.items.push(own Item {
        name: "AfterScope",
        price: 1,
    });
    own s8 = seen.to_string() + ":" + cart.items.length().to_string();

    s1 + "|" + s2 + "|" + s3 + "|" + s4 + "|" + s5 + "|" + s6 + "|" + s7 + "|" + s8
}

test "NLL borrows chains loops and binding_lifetime" {
    assert.equal(
        run_nll_borrows_chains_loops_and_binding_lifetime(true, false),
        "Lamp:2|3:DoesNotExist|12:Owns|25,99|true:true:false|200:-1:Hat|2:3:alpha|3:4",
    );
}
