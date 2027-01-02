class Ticket {
    mut id: int,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`t:${self.id}`);
            });
        }
    }
}

class Holder {
    mut ticket: Ticket,
}

class Player {
    mut vx: int,
}

class Game {
    mut player: Player,
}

class Pair {
    mut left: int[],
    mut right: int[],
}

function make_key(ev: baml.sync.Mutex<string[]>, k: string) -> string throws never {
    ev.with((xs) -> {
        xs.push(`key:${k}`);
    });
    k
}

function replace_it(mut t: Ticket, ev: baml.sync.Mutex<string[]>) -> void throws never {
    t.id = 40;
    t = Ticket {
        id: 41,
        events: ev.clone(),
    };
}

function step_game(mut g: Game) -> void throws never {
    g.player.vx += (10 - g.player.vx);
}

function touch_disjoint(mut p: Pair) -> int throws never {
    borrow a = p.left;
    p.right.push(1);
    a.length() + p.right.length()
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // Field overwrite drops old Ticket once.
    {
        own h = Holder {
            ticket: Ticket {
                id: 1,
                events: ev.clone(),
            },
        };
        h.ticket = Ticket {
            id: 2,
            events: ev.clone(),
        };
        ev.with((xs) -> {
            xs.push(`field:${h.ticket.id}`);
        });
    }

    // Array index overwrite drops old Ticket once.
    {
        own arr: Ticket[] = [
            Ticket {
                id: 10,
                events: ev.clone(),
            },
        ];
        arr[0] = Ticket {
            id: 11,
            events: ev.clone(),
        };
        ev.with((xs) -> {
            xs.push(`arr:${arr[0].id}`);
        });
    }

    // Map index overwrite with pure and impure key expressions drops old Tickets once.
    {
        own m: map<string, Ticket> = {
            "k": Ticket {
                id: 20,
                events: ev.clone(),
            },
        };
        m["k"] = Ticket {
            id: 21,
            events: ev.clone(),
        };
        m[make_key(ev, "k")] = Ticket {
            id: 22,
            events: ev.clone(),
        };
        ev.with((xs) -> {
            xs.push(`map:${m["k"].id}`);
        });
    }

    // SlotRef `mut` param field mutation + reassignment drops old Ticket(40) once.
    {
        own t = Ticket {
            id: 39,
            events: ev.clone(),
        };
        replace_it(mut t, ev);
        ev.with((xs) -> {
            xs.push(`slot:${t.id}`);
        });
    }

    // Nested compound assign on SlotRef `mut` param + field-disjoint borrow on SlotRef `mut` param.
    own g = Game {
        player: Player { vx: 3 },
    };
    step_game(mut g);
    own pair = Pair {
        left: [1, 2],
        right: [3],
    };
    own total = touch_disjoint(mut pair);

    `${g.player.vx}:${total}|${ev.with((xs) -> { xs.join(",") })}`
}

test "overwrite_drops_fields_arrays_maps_and_slot_refs" {
    assert.equal(
        run_case(),
        "10:4|t:1,field:2,t:2,t:10,arr:11,t:11,t:20,key:k,t:21,map:22,t:22,t:40,slot:41,t:41",
    )
}
