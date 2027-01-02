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

class Cell {
    mut n: int,
    implements baml.Clone {}
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 2a. `for_each`, `map`, `find`, `some`, `every`, `reduce` on `Ticket[]`
    //     MUST NOT drop elements during iteration; each drops ONCE at `}`!
    own iter_res = "";
    {
        own tickets = [
            Ticket {
                id: 1,
                events: ev.clone(),
            },
            Ticket {
                id: 2,
                events: ev.clone(),
            },
        ];
        own ids: int[] = [];
        tickets.for_each((t) -> |mut ids| {
            ids.push(t.id);
        });
        own mapped = tickets.map((t) -> { t.id * 10 });
        borrow found = tickets.find((t) -> { t.id == 2 });
        own found_id = match (found) {
            borrow f: Ticket => f.id,
            null => -1,
        };
        own sum = tickets.reduce((acc, t) -> { acc + t.id }, 0);
        iter_res =
            `${tickets[0].id}:${ids[0]},${ids[1]}:${mapped[0]},${mapped[1]}:${found_id}:${sum}`;
        ev.with((xs) -> {
            xs.push("before_iter_end");
        });
    }
    ev.with((xs) -> {
        xs.push("after_iter_end");
    });

    // 2b (positive): `Array.filled` with `Clone` class creates 3 independent clones.
    own proto = Cell { n: 5 };
    own cells: Cell[] = baml.Array.filled(3, proto);
    cells[0].n = 99;
    own filled_res = `${cells[0].n},${cells[1].n},${cells[2].n},${proto.n}`;

    // 2c. `clear()` on `Ticket[]` and `map<string, Ticket>` drops every removed element BEFORE `}`!
    {
        own ts = [
            Ticket {
                id: 10,
                events: ev.clone(),
            },
            Ticket {
                id: 11,
                events: ev.clone(),
            },
        ];
        ts.clear();
        ev.with((xs) -> {
            xs.push(`after_arr_clear:${ts.length()}`);
        });

        own tm: map<string, Ticket> = {
            "a": Ticket {
                id: 20,
                events: ev.clone(),
            },
            "b": Ticket {
                id: 21,
                events: ev.clone(),
            },
        };
        tm.clear();
        ev.with((xs) -> {
            xs.push(`after_map_clear:${tm.length()}`);
        });
    }

    own trace = ev.with((xs) -> { xs.join(",") });
    `${iter_res}|${filled_res}|${trace}`
}

test "containers_iteration_filled_clear" {
    assert.equal(
        run_case(),
        "1:1,2:10,20:2:3|99,5,5,5|before_iter_end,t:1,t:2,after_iter_end,t:10,t:11,after_arr_clear:0,t:20,t:21,after_map_clear:0",
    )
}
