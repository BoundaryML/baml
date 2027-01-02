class Item {
    mut name: string,
}

class Cart {
    mut items: Item[],
    mut customer: string,
    events: baml.sync.Mutex<string[]>,
}

function item_logged(mut cart: Cart, i: int) -> Item lends { cart.items } throws never {
    defer {
        cart.customer = "Audited";
        cart.events.with((ev) -> {
            ev.push("defer-cust:" + cart.customer);
        });
    }
    defer {
        cart.events.with((ev) -> {
            ev.push("defer-len:" + cart.items.length().to_string());
        });
    }
    lend cart.items[i];
}

function run_case() -> string throws never {
    own events = baml.sync.Mutex.new<string[]>([]);
    own cart = Cart {
        items: [Item { name: "Pen" }, Item { name: "Lamp" }],
        customer: "Ada",
        events: events.clone(),
    };

    borrow lent = item_logged(mut cart, 1);
    events.with((ev) -> {
        ev.push("caller-saw:" + lent.name);
    });
    // After last use of `lent`, NLL releases `cart` so we can read `cart.customer` & mutate!
    cart.items.push(own Item { name: "Cup" });

    cart.customer
        + "|"
        + cart.items.length().to_string()
        + "|"
        + events.with((ev) -> { ev.join(",") })
}

test "pure lend disjoint defer" {
    assert.equal(
        run_case(),
        "Audited|3|defer-len:2,defer-cust:Audited,caller-saw:Lamp",
    )
}
