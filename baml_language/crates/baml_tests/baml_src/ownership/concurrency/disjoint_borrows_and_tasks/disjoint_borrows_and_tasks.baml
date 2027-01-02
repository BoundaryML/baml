class Item {
    mut name: string,
}

class Cart {
    mut items: Item[],
}

class Warehouse {
    mut mugs: int[],
    mut lamps: int[],
}

class Job {
    id: int,
    dropped: baml.sync.Mutex<int[]>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.dropped.with((d) -> {
                d.push(self.id);
            });
        }
    }
}

function run_case() -> string throws never {
    // 1. Disjoint slice pattern in `if (borrow [mut first, .., mut last] = cart.items)`
    own cart = Cart {
        items: [
            Item { name: "Pen" },
            Item { name: "Book" },
            Item { name: "Cup" },
        ],
    };
    if (borrow [borrow mut first, .., borrow mut last] = cart.items) {
        first.name = "Lamp";
        last.name = "Mug";
    }
    own s1 = cart.items[0].name + ":" + cart.items[1].name + ":" + cart.items[2].name;

    // 2. Disjoint field mutable borrows across parallel tasks in `scope`
    own warehouse = Warehouse {
        mugs: [10],
        lamps: [20],
    };
    scope {
        spawn |mut warehouse.mugs| {
            warehouse.mugs.push(1);
        };
        spawn |mut warehouse.lamps| {
            warehouse.lamps.push(2);
        };
    }
    own s2 = warehouse.mugs[0].to_string()
        + ","
        + warehouse.mugs[1].to_string()
        + ":"
        + warehouse.lamps[0].to_string()
        + ","
        + warehouse.lamps[1].to_string();

    // 3. `scope { for (own item in new_items) { spawn |own item| { ... }; } }`
    // with `baml.Drop` items — every item's `drop` must run before `scope` ends.
    own dropped = baml.sync.Mutex.new<int[]>([]);
    own processed = baml.sync.Mutex.new(0);
    own new_items = [
        Job {
            id: 1,
            dropped: dropped.clone(),
        },
        Job {
            id: 2,
            dropped: dropped.clone(),
        },
        Job {
            id: 3,
            dropped: dropped.clone(),
        },
    ];
    scope {
        for (own item in new_items) {
            spawn |own item| {
                processed.with((p) -> {
                    p += item.id * 10;
                });
            };
        }
    }
    own drop_sum = dropped.with((d) -> {
        own acc = 0;
        for (borrow x in d) {
            acc += x;
        }
        d.length().to_string() + ":" + acc.to_string()
    });
    own proc_total = processed.with((p) -> { p });

    s1 + "|" + s2 + "|" + drop_sum + "|" + proc_total.to_string()
}

test "disjoint borrows and tasks" {
    assert.equal(run_case(), "Lamp:Book:Mug|10,1:20,2|3:6|60")
}
