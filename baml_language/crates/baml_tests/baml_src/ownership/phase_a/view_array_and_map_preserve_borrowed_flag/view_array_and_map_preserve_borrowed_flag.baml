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

function peek_arr(xs: Ticket[]) -> int throws never {
    xs[0].id
}

function peek_map(m: map<string, Ticket>) -> int throws never {
    m["a"].id
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);
    own r1 = 0;
    own r2 = 0;
    {
        own t = Ticket {
            id: 7,
            events: ev.clone(),
        };
        {
            borrow view_arr: Ticket[] = [t];
            r1 = peek_arr(view_arr);
            borrow view_map: map<string, Ticket> = { "a": t };
            r2 = peek_map(view_map);
        }
        own r3 = peek_arr([t]);
        own r4 = peek_map({ "a": t });
        ev.with((xs) -> {
            xs.push(`alive:${t.id}:${r1}:${r2}:${r3}:${r4}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after");
    });
    ev.with((xs) -> { xs.join(",") })
}

test "view_array_and_map_preserve_borrowed_flag" {
    assert.equal(run_case(), "alive:7:7:7:7:7,t:7,after")
}
