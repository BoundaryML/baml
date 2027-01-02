class Log {
    tag: string,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push("drop:" + self.tag);
            });
        }
    }
}

class Pair {
    mut a: int[],
    b: string[],
}

class TextBlock {
    text: string,
    implements baml.Clone {}
}

class NumBlock {
    mut n: int,
    implements baml.Clone {}
}

type Block = TextBlock | NumBlock;

global INIT_EVENTS: baml.sync.Mutex<string[]> = baml.sync.Mutex.new<string[]>([]);
global BG_DONE: baml.sync.Channel<string> = baml.sync.Channel.new<string>();

global FIRST_GLOBAL: string = {
    INIT_EVENTS.with((ev) -> {
        ev.push("init_1");
    });
    // `global_spawn` during `$init` returns `void` (`null`) and MUST queue until `$init` finishes.
    own _v: null = global_spawn {
        INIT_EVENTS.with((ev) -> {
            ev.push("bg_saw:" + SECOND_GLOBAL);
        });
        BG_DONE.send(own "done:" + SECOND_GLOBAL);
    };
    baml.sys.sleep(baml.time.Duration.from_milliseconds(15));
    INIT_EVENTS.with((ev) -> {
        ev.push("init_1_end");
    });
    "first"
};

global SECOND_GLOBAL: string = {
    INIT_EVENTS.with((ev) -> {
        ev.push("init_2");
    });
    "second"
};

function run_case() -> string throws never {
    own _f = FIRST_GLOBAL;
    own bg_msg = BG_DONE.recv() catch (_) {
        _ => "closed",
    };
    own init_trace = INIT_EVENTS.with((ev) -> { ev.join(",") });

    // 1. `match (own x)` drops upfront-consumed `Log` at end of match even when a `borrow` or `_` arm runs
    own ev = baml.sync.Mutex.new<string[]>([]);
    {
        own l1 = Log {
            tag: "own_borrow_arm",
            events: ev.clone(),
        };
        match (own l1) {
            borrow b: Log => {
                ev.with((xs) -> {
                    xs.push("saw:" + b.tag);
                });
            },
        }
        ev.with((xs) -> {
            xs.push("after_1");
        });

        own l2 = Log {
            tag: "own_wild_arm",
            events: ev.clone(),
        };
        match (own l2) {
            _ => {
                ev.with((xs) -> {
                    xs.push("wild");
                });
            },
        }
        ev.with((xs) -> {
            xs.push("after_2");
        });
    }
    own drop_trace = ev.with((xs) -> { xs.join(",") });

    // 2. `match (own p)` struct shorthand owns fields; `match (borrow mut p)` mutates in place;
    //    `match (own xs)` `[own first, ..own rest]` moves elements
    own p = Pair {
        a: [1, 2],
        b: ["x"],
    };
    match (borrow mut p) {
        Pair {
            a: borrow mut a_ref,
            b,
        } => {
            a_ref.push(3);
            own _ = b.length();
        },
    }
    own moved_sum = match (own p) {
        Pair { a, b } => a.length() + b.length(),
    };
    own xs = [[10], [20], [30]];
    own list_res = match (own xs) {
        [own first, ..own rest] => first[0] + rest.length(),
        own empty => empty.length(),
    };

    // 3. Coinductive union `Clone`: `baml.json.json` and `Block[]`
    own j: baml.json.json = { "nums": [1, 2], "nested": { "ok": true, "nil": null } };
    own j_copy = j.clone();
    match (borrow mut j) {
        borrow mut m: map<string, baml.json.json> => {
            m.set("extra", 99);
        },
        _ => {},
    }
    own j_copy_has_extra = match (j_copy) {
        borrow m: map<string, baml.json.json> => m.has("extra"),
        _ => true,
    };

    own blocks: Block[] = [TextBlock { text: "hi" }, NumBlock { n: 5 }];
    own blocks_copy = blocks.clone();
    match (borrow mut blocks[1]) {
        borrow mut nb: NumBlock => {
            nb.n = 99;
        },
        _ => {},
    }
    own copy_n = match (blocks_copy[1]) {
        borrow nb: NumBlock => nb.n,
        _ => -1,
    };

    `${init_trace}|${bg_msg}|${drop_trace}|${moved_sum}|${list_res}|${j_copy_has_extra}|${copy_n}`
}

test "bep110 alignment gaps" {
    assert.equal(
        run_case(),
        "init_2,init_1,init_1_end,bg_saw:second|done:second|saw:own_borrow_arm,drop:own_borrow_arm,after_1,wild,drop:own_wild_arm,after_2|4|12|false|5",
    )
}
