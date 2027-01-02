class Ticket {
    id: int,
    tag: string,
    events: baml.sync.Mutex<string[]>,
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state)
        }
    }
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`t:${self.id}:${self.tag}`);
            });
        }
    }
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);
    {
        own m: map<Ticket, int> = {};
        m.set(
            own Ticket {
                id: 1,
                tag: "first",
                events: ev.clone(),
            },
            10,
        );
        ev.with((xs) -> {
            xs.push("after_first_set");
        });
        own prev = m.set(
            own Ticket {
                id: 1,
                tag: "second",
                events: ev.clone(),
            },
            20,
        );
        ev.with((xs) -> {
            xs.push(`after_second_set:${prev ?? -1}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_scope");
    });
    ev.with((xs) -> { xs.join(",") })
}

test "map_set_duplicate_drop_key" {
    assert.equal(
        run_case(),
        "after_first_set,t:1:second,after_second_set:10,t:1:first,after_scope",
    )
}
