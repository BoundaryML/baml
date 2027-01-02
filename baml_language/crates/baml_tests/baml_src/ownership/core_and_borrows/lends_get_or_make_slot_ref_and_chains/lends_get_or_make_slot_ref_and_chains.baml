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
    mut tag: string,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`h:${self.tag}:${self.ticket.id}`);
            });
        }
    }
}

function get_or_make(
    existing: Holder,
    t: Ticket,
    fresh: bool,
    ev: baml.sync.Mutex<string[]>,
) -> Holder lends { existing, t } throws never {
    if (fresh) {
        borrow h = Holder {
            ticket: t,
            tag: "fresh",
            events: ev.clone(),
        };
        lend h;
    } else {
        lend existing;
    }
}

function get_or_make_mut(
    mut existing: Holder,
    t: Ticket,
    fresh: bool,
    ev: baml.sync.Mutex<string[]>,
) -> Holder lends mut { mut existing, t } throws never {
    if (fresh) {
        borrow mut h = Holder {
            ticket: t,
            tag: "mfresh",
            events: ev.clone(),
        };
        lend h;
    } else {
        lend existing;
    }
}

function f_owned(v: reflect.AnyClass, name: string) -> bool throws never {
    v.field_is_owned(name) catch (_) {
        _ => false,
    }
}

function make_holder(t: Ticket, tag: string, ev: baml.sync.Mutex<string[]>) -> Holder lends { t }
    throws never
{
    lend Holder {
        ticket: t,
        tag: tag,
        events: ev.clone(),
    };
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 1. `get_or_make` with fresh=true (BORROWED=0 -> drops at NLL) vs fresh=false (BORROWED=1 -> skips)
    own gom_flags = "";
    {
        own t_ex = Ticket {
            id: 1,
            events: ev.clone(),
        };
        own t_new = Ticket {
            id: 2,
            events: ev.clone(),
        };
        own existing = Holder {
            ticket: own Ticket {
                id: 9,
                events: ev.clone(),
            },
            tag: "ex",
            events: ev.clone(),
        };

        borrow h_fresh = get_or_make(existing, t_new, true, ev);
        own f1 = reflect.is_owned(h_fresh);
        own f1_t = f_owned(h_fresh, "ticket");
        // last use of h_fresh above -> h:fresh:2 runs BEFORE after_fresh!
        ev.with((xs) -> {
            xs.push("after_fresh");
        });

        borrow h_ex = get_or_make(existing, t_new, false, ev);
        own f2 = reflect.is_owned(h_ex);
        // last use of h_ex above -> skips drop!
        ev.with((xs) -> {
            xs.push("after_ex");
        });

        gom_flags = `${f1},${f1_t},${f2}`;
        own _keep = t_ex.id;
    }
    ev.with((xs) -> {
        xs.push("after_gom");
    });

    // 2. `lends mut` overwrite on `SlotRef` (fresh=true vs fresh=false)
    own mut_flags = "";
    {
        own t_m = Ticket {
            id: 3,
            events: ev.clone(),
        };
        own existing = Holder {
            ticket: own Ticket {
                id: 30,
                events: ev.clone(),
            },
            tag: "mex1",
            events: ev.clone(),
        };

        borrow mut m_fresh = get_or_make_mut(mut existing, t_m, true, ev);
        own mf1 = reflect.is_owned(m_fresh);
        m_fresh = Holder {
            ticket: own Ticket {
                id: 31,
                events: ev.clone(),
            },
            tag: "mrepl_f",
            events: ev.clone(),
        };
        // old `mfresh` dropped on overwrite; `mrepl_f` (and ticket 31) drops at NLL last use!
        ev.with((xs) -> {
            xs.push("after_mfresh");
        });

        borrow mut m_ex = get_or_make_mut(mut existing, t_m, false, ev);
        own mf2 = reflect.is_owned(m_ex);
        m_ex = Holder {
            ticket: own Ticket {
                id: 32,
                events: ev.clone(),
            },
            tag: "mrepl_e",
            events: ev.clone(),
        };
        // old `mex1` (and ticket 30) dropped on overwrite; `existing` now owns `mrepl_e` (skips NLL drop!)
        ev.with((xs) -> {
            xs.push(`after_mex:${existing.tag}`);
        });

        mut_flags = `${mf1},${mf2}`;
    }
    ev.with((xs) -> {
        xs.push("after_mut");
    });

    // 3. Chained borrows (`borrow r = h.ticket` ends BEFORE `h.drop()`) + unnamed `lends` projection
    {
        own t_c = Ticket {
            id: 4,
            events: ev.clone(),
        };
        borrow h = Holder {
            ticket: t_c,
            tag: "chain",
            events: ev.clone(),
        };
        borrow r = h.ticket;
        ev.with((xs) -> {
            xs.push(`r:${r.id}`);
        });
        // last use of `r` -> `r` ends, then `h` drops (`h:chain:4`) BEFORE `after_chain`!
        ev.with((xs) -> {
            xs.push("after_chain");
        });

        // Non-Copy projection (`ticket`) keeps unnamed `Holder` alive until `t_proj`'s last use!
        borrow t_proj = make_holder(t_c, "proj", ev).ticket;
        ev.with((xs) -> {
            xs.push(`proj:${t_proj.id}`);
        });
        ev.with((xs) -> {
            xs.push("after_proj");
        });
    }
    ev.with((xs) -> {
        xs.push("after_c3");
    });

    // 4. `Mutex.clone()`, `Channel.clone()`, `Sender.clone()` clear `BORROWED`
    own m = baml.sync.Mutex.new(1);
    borrow m_b = m;
    own m_c = m_b.clone();
    own ch = baml.sync.Channel.new<int>();
    borrow ch_b = ch;
    own ch_c = ch_b.clone();
    own tx = ch_b.sender();
    borrow tx_b = tx;
    own tx_c = tx_b.clone();
    own clone_flags = `${!reflect.is_owned(m_b)},${reflect.is_owned(m_c)},${!reflect.is_owned(ch_b)},${reflect.is_owned(ch_c)},${!reflect.is_owned(tx_b)},${reflect.is_owned(tx_c)}`;

    own trace = ev.with((xs) -> { xs.join(",") });
    `${gom_flags}|${mut_flags}|${clone_flags}|${trace}`
}

test "lends get_or_make slot ref and chains" {
    assert.equal(
        run_case(),
        "true,false,false|true,false|true,true,true,true,true,true|h:fresh:2,after_fresh,after_ex,h:ex:9,t:9,t:2,t:1,after_gom,h:mfresh:3,h:mrepl_f:31,t:31,after_mfresh,h:mex1:30,t:30,after_mex:mrepl_e,h:mrepl_e:32,t:32,t:3,after_mut,r:4,h:chain:4,after_chain,proj:4,h:proj:4,after_proj,t:4,after_c3",
    )
}
