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

class Holder {
    ticket: Ticket,
    count: int,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`h:${self.count}:${self.ticket.id}`);
            });
        }
    }
}

function run_if(cond: bool, ev: baml.sync.Mutex<string[]>) -> string throws never {
    own t = Ticket {
        id: 10,
        events: ev.clone(),
    };
    own existing = Holder {
        ticket: own Ticket {
            id: 11,
            events: ev.clone(),
        },
        count: 99,
        events: ev.clone(),
    };
    borrow h = if (cond) {
        Holder {
            ticket: t,
            count: 1,
            events: ev.clone(),
        }
    } else {
        existing
    };
    own res = `${reflect.is_owned(h)}:${h.count}:${h.ticket.id}`;
    ev.with((xs) -> {
        xs.push(`after_if_${cond}`);
    });
    res
}

function run_match(k: int, ev: baml.sync.Mutex<string[]>) -> string throws never {
    own t = Ticket {
        id: 20,
        events: ev.clone(),
    };
    own existing = Holder {
        ticket: own Ticket {
            id: 21,
            events: ev.clone(),
        },
        count: 88,
        events: ev.clone(),
    };
    borrow h = match (k) {
        0 => Holder {
            ticket: t,
            count: 2,
            events: ev.clone(),
        },
        _ => existing,
    };
    own res = `${reflect.is_owned(h)}:${h.count}:${h.ticket.id}`;
    ev.with((xs) -> {
        xs.push(`after_match_${k}`);
    });
    res
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 7a. `??` RHS taken (`opt == null`): `is_owned(h) == true`, drops at NLL, skips `t`!
    own r7a = "";
    {
        own t = Ticket {
            id: 1,
            events: ev.clone(),
        };
        own opt: Holder? = null;
        borrow h = opt
            ?? Holder {
                ticket: t,
                count: 7,
                events: ev.clone(),
            };
        r7a = `${reflect.is_owned(h)}:${h.count}:${h.ticket.id}`;
        ev.with((xs) -> {
            xs.push("after_7a");
        });
    }

    // 7b. `??` LHS taken (`opt != null`): `is_owned(h) == false`, skips NLL drop, `opt` drops at `}`!
    own r7b = "";
    {
        own t = Ticket {
            id: 2,
            events: ev.clone(),
        };
        own opt: Holder? = Holder {
            ticket: own Ticket {
                id: 3,
                events: ev.clone(),
            },
            count: 8,
            events: ev.clone(),
        };
        borrow h = opt
            ?? Holder {
                ticket: t,
                count: 9,
                events: ev.clone(),
            };
        r7b = `${reflect.is_owned(h)}:${h.count}:${h.ticket.id}`;
        ev.with((xs) -> {
            xs.push("after_7b");
        });
    }

    // 7c. `if` fresh vs existing
    own r7c_t = run_if(true, ev);
    own r7c_f = run_if(false, ev);

    // 7d. `match` fresh vs existing
    own r7d_0 = run_match(0, ev);
    own r7d_1 = run_match(1, ev);

    own trace = ev.with((xs) -> { xs.join(",") });
    `${r7a}|${r7b}|${r7c_t}|${r7c_f}|${r7d_0}|${r7d_1}|${trace}`
}

test "branching_views_coalesce_if_match" {
    assert.equal(
        run_case(),
        "true:7:1|false:8:3|true:1:10|false:99:11|true:2:20|false:88:21|h:7:1,after_7a,t:1,after_7b,h:8:3,t:3,t:2,h:1:10,after_if_true,h:99:11,t:11,t:10,after_if_false,h:99:11,t:11,t:10,h:2:20,after_match_0,h:88:21,t:21,t:20,after_match_1,h:88:21,t:21,t:20",
    )
}
