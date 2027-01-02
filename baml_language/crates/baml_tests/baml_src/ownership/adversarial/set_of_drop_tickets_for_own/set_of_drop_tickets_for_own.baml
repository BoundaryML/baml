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
    own s = baml.Set.new<Ticket>();
    own a1 = s.add(own Ticket {
        id: 1,
        tag: "a",
        events: ev.clone(),
    });
    own a2 = s.add(own Ticket {
        id: 2,
        tag: "b",
        events: ev.clone(),
    });
    own a3 = s.add(own Ticket {
        id: 3,
        tag: "c",
        events: ev.clone(),
    });
    // Duplicate add returns false and drops the duplicate Ticket immediately.
    own dup = s.add(own Ticket {
        id: 2,
        tag: "dup",
        events: ev.clone(),
    });
    ev.with((xs) -> {
        xs.push(`adds:${a1},${a2},${a3},${dup}`);
    });

    own seen: string[] = [];
    for (own t in s) {
        seen.push(`${t.id}:${t.tag}`);
    }
    ev.with((xs) -> {
        xs.push("after_for");
    });

    `${seen.join(",")}|${ev.with((xs) -> { xs.join(",") })}`
}

test "set_of_drop_tickets_for_own" {
    assert.equal(
        run_case(),
        "1:a,2:b,3:c|t:2:dup,adds:true,true,true,false,t:1:a,t:2:b,t:3:c,after_for",
    )
}
