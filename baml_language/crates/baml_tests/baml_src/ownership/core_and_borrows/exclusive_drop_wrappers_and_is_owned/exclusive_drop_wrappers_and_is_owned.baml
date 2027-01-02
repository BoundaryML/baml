class Ticket {
    id: int,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`ticket:${self.id}`);
            });
        }
    }
}

class Holder {
    ticket: Ticket,
    mut count: int,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`holder:${self.ticket.id}:${self.count}`);
            });
        }
    }
}

class Pair2 {
    a: Ticket,
    b: Ticket,
}

class Cursor<T> {
    items: T[],
    mut current: T?,
}

class UnkWrap {
    kept: unknown,
    seen: unknown,
}

class EqBox {
    x: int,
}

function f_owned(v: reflect.AnyClass, name: string) -> bool throws never {
    v.field_is_owned(name) catch (_) {
        _ => false,
    }
}

function inspect_pair(p: Pair2) -> string throws never {
    `${p.a.id},${p.b.id},${f_owned(p, "a")},${f_owned(p, "b")}`
}

function walk_generic<T>(mut xs: T[], own init: T?, own extra: T) -> int throws never {
    borrow mut c = Cursor<T> {
        items: xs,
        current: own init,
    };
    own len = c.items.length();
    // last use of `c` -> drops `c.current` (BORROWED=0), skips `c.items` (BORROWED=1), unlocks `xs`
    xs.push(own extra);
    len + xs.length()
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 1. `Holder { ticket: t, count: 0 }`: reads `t` in `Holder.drop`, skips `Ticket.drop`, `t` drops at `}`
    own h_flags = "";
    {
        own t = Ticket {
            id: 1,
            events: ev.clone(),
        };
        borrow h = Holder {
            ticket: t,
            count: 7,
            events: ev.clone(),
        };
        h_flags = `${reflect.is_owned(t)},${reflect.is_owned(h)},${f_owned(h, "ticket")},${f_owned(h, "count")}`;
        ev.with((xs) -> {
            xs.push(`read_h:${h.count}`);
        });
        // last use of `h` above -> `holder:1:7` runs BEFORE `after_h`!
        ev.with((xs) -> {
            xs.push(`after_h:${t.id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_s1");
    });

    // 2. `Pair2 { a: t1, b: own t2 }` (named `borrow` AND inline call arg)
    own p_named = "";
    own p_inline = "";
    {
        own t1 = Ticket {
            id: 10,
            events: ev.clone(),
        };
        own t2 = Ticket {
            id: 20,
            events: ev.clone(),
        };
        borrow p = Pair2 { a: t1, b: own t2 };
        p_named = `${reflect.is_owned(p)},${f_owned(p, "a")},${f_owned(p, "b")}`;
        // last use of `p` above -> `ticket:20` drops BEFORE `after_p_named`; `t1` stays alive!
        ev.with((xs) -> {
            xs.push(`after_p_named:${t1.id}`);
        });

        own t3 = Ticket {
            id: 30,
            events: ev.clone(),
        };
        own t4 = Ticket {
            id: 40,
            events: ev.clone(),
        };
        p_inline = inspect_pair(Pair2 { a: t3, b: own t4 });
        // inline view drops `t4` immediately after call; `t3` stays alive!
        ev.with((xs) -> {
            xs.push(`after_p_inline:${t3.id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_s2");
    });

    // 3. Generic `Cursor<T>` + `unknown` wrapper
    own g_res = 0;
    {
        own xs = [
            Ticket {
                id: 50,
                events: ev.clone(),
            },
        ];
        g_res = walk_generic(
            mut xs,
            own Ticket {
                id: 51,
                events: ev.clone(),
            },
            own Ticket {
                id: 52,
                events: ev.clone(),
            },
        );
        ev.with((es) -> {
            es.push(`after_walk:${xs.length()}`);
        });
    }
    ev.with((es) -> {
        es.push("after_s3");
    });

    {
        own t_seen = Ticket {
            id: 60,
            events: ev.clone(),
        };
        borrow u = UnkWrap {
            kept: own Ticket {
                id: 61,
                events: ev.clone(),
            },
            seen: t_seen,
        };
        ev.with((es) -> {
            es.push(`u:${f_owned(u, "kept")},${f_owned(u, "seen")}`);
        });
        // last use of `u` above -> `ticket:61` drops BEFORE `after_u`; `t_seen` drops at `}`!
        ev.with((es) -> {
            es.push(`after_u:${t_seen.id}`);
        });
    }
    ev.with((es) -> {
        es.push("after_s4");
    });

    // 4. `Value` equality & hashing ignore `BORROWED`
    own eb = EqBox { x: 9 };
    borrow eb_ref = eb;
    own eq_ok =
        (eb == eb_ref) && (eb_ref == eb) && !reflect.is_owned(eb_ref) && reflect.is_owned(eb);
    own m: map<EqBox, int> = {};
    m.set(own EqBox { x: 9 }, 42);
    own map_hit = match (m.get(eb_ref)) {
        borrow n: int => n,
        null => -1,
    };

    own trace = ev.with((es) -> { es.join(",") });
    `${h_flags}|${p_named}|${p_inline}|${g_res}|${eq_ok}|${map_hit}|${trace}`
}

test "exclusive drop wrappers and is_owned" {
    assert.equal(
        run_case(),
        "true,true,false,true|true,false,true|30,40,false,true|3|true|42|read_h:7,holder:1:7,after_h:1,ticket:1,after_s1,ticket:20,after_p_named:10,ticket:40,after_p_inline:30,ticket:30,ticket:10,after_s2,ticket:51,after_walk:2,ticket:50,ticket:52,after_s3,u:true,false,ticket:61,after_u:60,ticket:60,after_s4",
    )
}
