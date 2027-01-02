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
    {
        own t2 = Ticket {
            id: 2,
            events: ev.clone(),
        };

        // 13a. Matching `if (borrow [borrow x, borrow y] = [own Ticket(1), t2])`:
        //      borrows `t2` (does NOT move `t2`) and drops `Ticket(1)` once on match exit!
        if (borrow [borrow x, borrow y] = [
            own Ticket {
                id: 1,
                events: ev.clone(),
            },
            t2,
        ]) {
            ev.with((xs) -> {
                xs.push(`matched:${x.id},${y.id}`);
            });
        }
        ev.with((xs) -> {
            xs.push(`after_match:t2=${t2.id}`);
        });

        // 13b. Non-matching `if (borrow [borrow x] = [own Ticket(3), t2])` (`else` branch):
        //      drops `Ticket(3)` once and leaves `t2` alive!
        if (borrow [borrow x] = [
            own Ticket {
                id: 3,
                events: ev.clone(),
            },
            t2,
        ]) {
            ev.with((xs) -> {
                xs.push(`bad:${x.id}`);
            });
        } else {
            ev.with((xs) -> {
                xs.push(`in_else:t2=${t2.id}`);
            });
        }
        ev.with((xs) -> {
            xs.push(`after_else:t2=${t2.id}`);
        });
    }
    ev.with((xs) -> { xs.join(",") })
}

test "if_borrow_view_scrutinee_borrows_t2" {
    assert.equal(
        run_case(),
        "matched:1,2,t:1,after_match:t2=2,t:3,in_else:t2=2,after_else:t2=2,t:2",
    )
}
