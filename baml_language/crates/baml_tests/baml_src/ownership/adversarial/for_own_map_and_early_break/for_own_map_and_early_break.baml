class Ticket {
    id: int,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`t:${self.id}`);
            });
        }
    }
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 7a. Full iteration over map<string, Ticket>
    own m1: map<string, Ticket> = {
        "a": Ticket {
            id: 1,
            events: ev.clone(),
        },
        "b": Ticket {
            id: 2,
            events: ev.clone(),
        },
    };
    for (own pair in m1) {
        ev.with((xs) -> {
            xs.push(`full:${pair.0}:${pair.1.id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_full");
    });

    // 7b. Early break over map<string, Ticket>
    own m2: map<string, Ticket> = {
        "x": Ticket {
            id: 10,
            events: ev.clone(),
        },
        "y": Ticket {
            id: 11,
            events: ev.clone(),
        },
        "z": Ticket {
            id: 12,
            events: ev.clone(),
        },
    };
    for (own pair in m2) {
        ev.with((xs) -> {
            xs.push(`brk:${pair.0}:${pair.1.id}`);
        });
        if (pair.0 == "x") {
            break;
        }
    }
    ev.with((xs) -> {
        xs.push("after_brk");
    });

    ev.with((xs) -> { xs.join(",") })
}

test "for_own_map_and_early_break" {
    assert.equal(
        run_case(),
        "full:a:1,t:1,full:b:2,t:2,after_full,brk:x:10,t:10,t:12,t:11,after_brk",
    )
}
