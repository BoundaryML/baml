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
    tag: string,
    count: int,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`h:${self.tag}`);
            });
        }
    }
}

class Factory {
    events: baml.sync.Mutex<string[]>,
    function make(self, t: Ticket, tag: string) -> Holder lends { t } throws never {
        lend Holder {
            ticket: t,
            tag: tag,
            count: 1,
            events: self.events.clone(),
        };
    }
}

function make_h(t: Ticket, tag: string, count: int, ev: baml.sync.Mutex<string[]>) -> Holder
    lends { t } throws never
{
    lend Holder {
        ticket: t,
        tag: tag,
        count: count,
        events: ev.clone(),
    };
}

function maybe_throw(should_throw: bool) -> void throws string {
    if (should_throw) {
        throw "boom";
    }
}

function run_case(t_val: bool, f_val: bool) -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);
    own t = Ticket {
        id: 1,
        events: ev.clone(),
    };

    // 1. Short-circuit `&&`, `||`, `?.` with unnamed `lends` `Holder`
    own b1 = f_val && make_h(t, "skip_and", 1, ev).count > 0;
    own b2 = t_val && make_h(t, "run_and", 1, ev).count > 0;
    own b3 = t_val || make_h(t, "skip_or", 1, ev).count > 0;
    own b4 = f_val || make_h(t, "run_or", 1, ev).count > 0;
    own f_none: Factory? = null;
    own f_some: Factory? = Factory { events: ev.clone() };
    own opt1 = f_none?.make(t, "skip_opt").count;
    own opt2 = f_some?.make(t, "run_opt").count;
    ev.with((xs) -> {
        xs.push(`sc:${b1},${b2},${b3},${b4},${opt1 == null},${opt2 == 1}`);
    });

    // 2. Dead `if` branch drops `h` at branch entry
    {
        borrow h = Holder {
            ticket: t,
            tag: "dead_if",
            count: 2,
            events: ev.clone(),
        };
        if (t_val) {
            // `h` unused in this branch -> drops BEFORE `in_dead_if`!
            ev.with((xs) -> {
                xs.push("in_dead_if");
            });
        } else {
            ev.with((xs) -> {
                xs.push(`used:${h.count}`);
            });
        }
    }

    // 3. Loop back-edge:
    //    (a) normal-exit loop keeps `h_norm` alive across all iterations, drops after loop
    //    (b) `continue` keeps `h_outer` alive across back-edge; `break` branch drops `h_outer` at branch entry
    {
        borrow h_norm = Holder {
            ticket: t,
            tag: "loop_norm",
            count: 2,
            events: ev.clone(),
        };
        own k = 0;
        while (k < 2) {
            ev.with((xs) -> {
                xs.push(`n:${k}:${h_norm.count}`);
            });
            k += 1;
        }
        ev.with((xs) -> {
            xs.push("after_norm");
        });

        borrow h_outer = Holder {
            ticket: t,
            tag: "loop_outer",
            count: 3,
            events: ev.clone(),
        };
        own i = 0;
        while (i < 3) {
            borrow h_inner = Holder {
                ticket: t,
                tag: `in_${i}`,
                count: h_outer.count,
                events: ev.clone(),
            };
            i += 1;
            if (i == 1) {
                ev.with((xs) -> {
                    xs.push(`c:${h_inner.tag}`);
                });
                continue;
            }
            if (i == 2) {
                ev.with((xs) -> {
                    xs.push(`b:${h_inner.tag}`);
                });
                break;
            }
        }
        ev.with((xs) -> {
            xs.push("after_loop");
        });
    }

    // 4. Exception unwind before NLL last-use drops `h` cleanly (skipping `t`)
    {
        borrow h_unw = Holder {
            ticket: t,
            tag: "unwind_h",
            count: 4,
            events: ev.clone(),
        };
        maybe_throw(true);
        ev.with((xs) -> {
            xs.push(`never:${h_unw.count}`);
        });
    } catch (_) {
        _ => {
            ev.with((xs) -> {
                xs.push("caught");
            });
        },
    };

    ev.with((xs) -> { xs.join(",") })
}

test "nll control flow short circuit loops and unwind" {
    assert.equal(
        run_case(true, false),
        "h:run_and,h:run_or,h:run_opt,sc:false,true,true,true,true,true,h:dead_if,in_dead_if,n:0:2,n:1:2,h:loop_norm,after_norm,c:in_0,h:in_0,h:loop_outer,b:in_1,h:in_1,after_loop,h:unwind_h,caught",
    )
}
