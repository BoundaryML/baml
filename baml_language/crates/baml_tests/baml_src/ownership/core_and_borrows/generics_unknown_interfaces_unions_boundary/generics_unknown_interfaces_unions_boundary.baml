interface Described {
    function desc(self) -> string throws never;
}

class Item {
    mut name: string,

    implements Described {
        function desc(self) -> string throws never {
            "item:" + self.name
        }
    }
}

class Log {
    tag: string,
    events: baml.sync.Mutex<string[]>,

    implements Described {
        function desc(self) -> string throws never {
            "log:" + self.tag
        }
    }

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push("drop:" + self.tag);
            });
        }
    }
}

class Box<T> {
    val: T,

    function get(self) -> T lends { self.val } throws never {
        lend self.val;
    }
}

class Pair<T> {
    first: int[],
    val: T,
}

function read_box<T>(b: Box<T>) -> T lends { b.val } throws never {
    lend b.get();
}

function pair_summary<T>(
    prices: int[],
    v: T,
    u: unknown,
    d: Described,
    uv: int | Log,
    log: Log,
) -> string throws never {
    borrow p_t = Pair<T> {
        first: prices,
        val: v,
    };
    borrow p_u = Pair<unknown> {
        first: prices,
        val: u,
    };
    borrow p_i = Pair<Described> {
        first: prices,
        val: d,
    };
    borrow p_uv = Pair<int | Log> {
        first: prices,
        val: uv,
    };
    borrow p_l = Pair<Log> {
        first: prices,
        val: log,
    };

    own u_str = match (p_u.val) {
        borrow l: Log => l.tag,
        _ => "other",
    };
    own uv_str = match (p_uv.val) {
        borrow l: Log => l.tag,
        borrow n: int => n.to_string(),
    };

    p_t.first.length().to_string()
        + ":"
        + u_str
        + ":"
        + p_i.val.desc()
        + ":"
        + uv_str
        + ":"
        + p_l.val.tag
}

function run_case() -> string throws never {
    own events = baml.sync.Mutex.new<string[]>([]);

    // 1. Generic Box<T>.get() with T = int, T = Item, T = Log, and T = unknown holding a Log
    own b_int = Box<int> { val: 42 };
    borrow g_int = read_box(b_int);
    own s_int = g_int.to_string();

    own b_item = Box<Item> {
        val: Item { name: "Lamp" },
    };
    borrow g_item = b_item.get();
    own s_item = g_item.name;

    own s_log = "";
    {
        own b_log = Box<Log> {
            val: Log {
                tag: "B",
                events: events.clone(),
            },
        };
        borrow g_log = b_log.get();
        s_log = g_log.tag;
        events.with((ev) -> {
            ev.push("after-box-get:" + s_log);
        });
    }
    events.with((ev) -> {
        ev.push("after-box-scope");
    });

    own s_unk = "";
    {
        own raw_log = Log {
            tag: "U",
            events: events.clone(),
        };
        borrow u_ref: unknown = raw_log;
        borrow b_unk = Box<unknown> { val: u_ref };
        borrow g_unk = b_unk.get();
        s_unk = match (g_unk) {
            borrow l: Log => l.tag,
            _ => "bad",
        };
        events.with((ev) -> {
            ev.push("after-unk-get:" + s_unk);
        });
    }
    events.with((ev) -> {
        ev.push("after-unk-scope");
    });

    // 2. `borrow p = Pair { first: prices, val: ... }` across T, unknown, interface, union, Log
    own s_pair = "";
    {
        own prices = [1, 2, 3];
        own item = Item { name: "Cup" };
        own l1 = Log {
            tag: "P1",
            events: events.clone(),
        };
        own l2: int | Log = Log {
            tag: "P2",
            events: events.clone(),
        };
        s_pair = pair_summary(prices, item, l1, l1, l2, l1);
        prices.push(4); // NLL released all borrows after `pair_summary`
        events.with((ev) -> {
            ev.push("after-pair:" + prices.length().to_string());
        });
    }
    events.with((ev) -> {
        ev.push("after-pair-scope");
    });

    s_int
        + "|"
        + s_item
        + "|"
        + s_log
        + "|"
        + s_unk
        + "|"
        + s_pair
        + "|"
        + events.with((ev) -> { ev.join(",") })
}

test "generics unknown interfaces unions boundary" {
    assert.equal(
        run_case(),
        "42|Lamp|B|U|3:P1:log:P1:P2:P1|after-box-get:B,drop:B,after-box-scope,after-unk-get:U,drop:U,after-unk-scope,after-pair:4,drop:P2,drop:P1,after-pair-scope",
    )
}
