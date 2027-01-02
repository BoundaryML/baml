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
    for (
        own t in [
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
        ]
    ) {
        ev.with((xs) -> {
            xs.push(`visit:${t.id}`);
        });
        if (t.id == 1) {
            break;
        }
    }
    ev.with((xs) -> {
        xs.push("after_loop");
    });
    ev.with((xs) -> { xs.join(",") })
}

test "for_own_array_early_break" {
    assert.equal(run_case(), "visit:1,t:1,t:3,t:2,after_loop")
}
