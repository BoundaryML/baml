class Item {
    mut name: string,
}

class Cart {
    mut items: Item[],
    customer: string,
}

class Tracked {
    id: int,
    log: baml.sync.Mutex<int[]>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.with((log) -> {
                log.push(self.id);
            });
        }
    }
}

function with_cart_items<R, E>(
    shared: baml.sync.Mutex<Cart>,
    f: once (mut Item[]) -> R throws E,
) -> R throws E {
    shared.with((cart) -> { f(mut cart.items) })
}

function run_case() -> string throws never {
    // 1. Mutex across scope + spawn
    own sold = baml.sync.Mutex.new(0);
    scope {
        spawn {
            sold.with((count) -> {
                count += 1;
            });
        };
        spawn {
            sold.with((count) -> {
                count += 2;
            });
        };
    }
    own total = sold.with((count) -> { count });

    // 2. with_cart_items forwarding a callback across Mutex.with
    own shared = baml.sync.Mutex.new(Cart {
        items: [Item { name: "Pen" }],
        customer: "Ada",
    });
    with_cart_items(shared, (items) -> {
        items[0].name = "Poster";
    });
    own item_name = shared.with((cart) -> { cart.items[0].name });

    // 3. Tracked drop reporting to a cloned Mutex handle
    own log = baml.sync.Mutex.new([0]);
    own tracked = Tracked {
        id: 1,
        log: log.clone(),
    };
    drop tracked;
    own log_str = log.with((xs) -> { xs[0].to_string() + "," + xs[1].to_string() });

    total.to_string() + "|" + item_name + "|" + log_str
}

test "mutex scope spawn open cart and tracked drop" {
    assert.equal(run_case(), "3|Poster|0,1")
}
