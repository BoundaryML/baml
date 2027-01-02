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

    // 8a. `m.delete(probe)` on `map<Ticket, int>` drops removed key immediately!
    {
        own m: map<Ticket, int> = {};
        m.set(
            own Ticket {
                id: 1,
                tag: "m1",
                events: ev.clone(),
            },
            10,
        );
        m.set(
            own Ticket {
                id: 2,
                tag: "m2",
                events: ev.clone(),
            },
            20,
        );
        own probe = Ticket {
            id: 1,
            tag: "probe",
            events: ev.clone(),
        };
        own deleted = m.delete(probe);
        ev.with((xs) -> {
            xs.push(`after_delete:${deleted ?? -1}:probe=${probe.id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_map_scope");
    });

    // 8b. `s.remove(probe)` on `baml.Set<Ticket>` drops removed key immediately!
    {
        own s = baml.Set.new<Ticket>();
        s.add(own Ticket {
            id: 10,
            tag: "s1",
            events: ev.clone(),
        });
        s.add(own Ticket {
            id: 20,
            tag: "s2",
            events: ev.clone(),
        });
        own probe = Ticket {
            id: 10,
            tag: "probe",
            events: ev.clone(),
        };
        own removed = s.remove(probe);
        ev.with((xs) -> {
            xs.push(`after_remove:${removed}:probe=${probe.id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_set_scope");
    });

    ev.with((xs) -> { xs.join(",") })
}

test "map_delete_and_set_remove_drop_keys" {
    assert.equal(
        run_case(),
        "t:1:m1,after_delete:10:probe=1,t:1:probe,t:2:m2,after_map_scope,t:10:s1,after_remove:true:probe=10,t:10:probe,t:20:s2,after_set_scope",
    )
}
