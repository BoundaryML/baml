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

    // 2a. Partial consume: `own first = it.next(); drop it;`
    {
        own ts = [
            Ticket {
                id: 1,
                events: ev.clone(),
            },
            Ticket {
                id: 2,
                events: ev.clone(),
            },
            Ticket {
                id: 3,
                events: ev.clone(),
            },
        ];
        own it = ts.iter();
        own first = it.next();
        ev.with((xs) -> {
            xs.push("before_drop_it");
        });
        drop it;
        ev.with((xs) -> {
            xs.push("after_drop_it");
        });
        own first_id = match (own first) {
            own t: Ticket => t.id,
            baml.iter.Done => -1,
        };
        ev.with((xs) -> {
            xs.push(`first_done:${first_id}`);
        });
    }

    // 2b. `ts2.iter().take(1).collect()` + GC pressure
    {
        own ts2 = [
            Ticket {
                id: 10,
                events: ev.clone(),
            },
            Ticket {
                id: 11,
                events: ev.clone(),
            },
            Ticket {
                id: 12,
                events: ev.clone(),
            },
        ];
        own taken = ts2.iter().take(1).collect();
        ev.with((xs) -> {
            xs.push("after_take_collect");
        });

        // Allocate garbage to exercise GC while `taken` is still live.
        own i = 0;
        own acc = 0;
        while (i < 500) {
            own junk = [i, i + 1, i + 2, i + 3, i + 4, i + 5, i + 6, i + 7];
            acc += junk.length();
            i += 1;
        }
        ev.with((xs) -> {
            xs.push(`taken:${taken.length()}:${taken[0].id}:${acc}`);
        });
    }

    ev.with((xs) -> { xs.join(",") })
}

test "array_iterator_partial_consume_take_and_gc" {
    assert.equal(
        run_case(),
        "before_drop_it,t:3,t:2,after_drop_it,t:1,first_done:1,t:12,t:11,after_take_collect,taken:1:10:4000,t:10",
    )
}
