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

function f_owned(v: reflect.AnyClass, name: string) -> bool throws never {
    v.field_is_owned(name) catch (_) {
        _ => false,
    }
}

function check_short_circuit(cond: bool, ev: baml.sync.Mutex<string[]>) -> string throws never {
    own t = Ticket {
        id: 50,
        events: ev.clone(),
    };
    borrow h = Holder {
        ticket: t,
        count: 5,
        events: ev.clone(),
    };
    own ok = cond && {
        ev.with((xs) -> {
            xs.push(`in_rhs:${h.count}`);
        });
        true
    };
    // On BOTH `cond == true` AND `cond == false`: `Holder.drop` ran ONCE before this line, AND `t` is unlocked!
    ev.with((xs) -> {
        xs.push(`after_sc:${cond}:${t.id}`);
    });
    `${ok}`
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 8a. Structural `borrow` destructuring: `Ticket(1)` drops ONCE after last use of `a`, `x` untouched!
    own r8a = "";
    {
        own x = [1, 2];
        borrow (borrow a, borrow b) = (
            Ticket {
                id: 1,
                events: ev.clone(),
            },
            x,
        );
        r8a = `${a.id}:${b.length()}`;
        ev.with((xs) -> {
            xs.push("after_8a");
        });
        x.push(3);
    }

    // 8b. Non-place view elems: `(t1)` and `opt ?? t1` MUST have `BORROWED = 1`!
    own r8b = "";
    {
        own t1 = Ticket {
            id: 10,
            events: ev.clone(),
        };
        own opt: Ticket? = null;
        borrow h1 = Holder {
            ticket: (t1),
            count: 1,
            events: ev.clone(),
        };
        own f1 = `${reflect.is_owned(h1)},${f_owned(h1, "ticket")}`;
        borrow h2 = Holder {
            ticket: opt ?? t1,
            count: 2,
            events: ev.clone(),
        };
        own f2 = `${reflect.is_owned(h2)},${f_owned(h2, "ticket")}`;
        // `t1` still alive after both `h1` and `h2` drop!
        r8b = `${f1};${f2};${t1.id}`;
        ev.with((xs) -> {
            xs.push("after_8b");
        });
    }

    // 8c. Short-circuit `&&` NLL drop on BOTH `cond == true` and `cond == false`!
    own sc_t = check_short_circuit(true, ev);
    own sc_f = check_short_circuit(false, ev);

    own trace = ev.with((xs) -> { xs.join(",") });
    `${r8a}|${r8b}|${sc_t},${sc_f}|${trace}`
}

test "structural_borrow_view_elems_and_short_circuit_nll" {
    assert.equal(
        run_case(),
        "1:2|true,false;true,false;10|true,false|t:1,after_8a,h:1:10,h:2:10,after_8b,t:10,in_rhs:5,h:5:50,after_sc:true:50,t:50,h:5:50,after_sc:false:50,t:50",
    )
}
