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

    // 10a. Post-spread overwrite: `{ ...m, "a": Ticket(3) }` drops `Ticket(1)` immediately!
    {
        own m: map<string, Ticket> = {
            "a": Ticket {
                id: 1,
                events: ev.clone(),
            },
            "b": Ticket {
                id: 2,
                events: ev.clone(),
            },
        };
        own m2: map<string, Ticket> = {
            ...m,
            "a": Ticket {
                id: 3,
                events: ev.clone(),
            },
        };
        ev.with((xs) -> {
            xs.push(`s1:${m2["a"].id},${m2["b"].id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_10a");
    });

    // 10b. Pre-spread overwrite: `{ "a": Ticket(4), ...m3 }` drops `Ticket(4)` immediately!
    {
        own m3: map<string, Ticket> = {
            "a": Ticket {
                id: 5,
                events: ev.clone(),
            },
            "b": Ticket {
                id: 6,
                events: ev.clone(),
            },
        };
        own m3_out: map<string, Ticket> = {
            "a": Ticket {
                id: 4,
                events: ev.clone(),
            },
            ...m3,
        };
        ev.with((xs) -> {
            xs.push(`s2:${m3_out["a"].id},${m3_out["b"].id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_10b");
    });

    // 10c. Index overwrite: `m4["a"] = Ticket(8)` drops `Ticket(7)` immediately!
    {
        own m4: map<string, Ticket> = {
            "a": Ticket {
                id: 7,
                events: ev.clone(),
            },
        };
        m4["a"] = Ticket {
            id: 8,
            events: ev.clone(),
        };
        ev.with((xs) -> {
            xs.push(`s3:${m4["a"].id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_10c");
    });

    ev.with((xs) -> { xs.join(",") })
}

test "map_spread_and_index_overwrite_drops" {
    assert.equal(
        run_case(),
        "t:1,s1:3,2,t:3,t:2,after_10a,t:4,s2:5,6,t:5,t:6,after_10b,t:7,s3:8,t:8,after_10c",
    )
}
