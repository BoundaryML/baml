class Ticket {
    id: int,
    dropped: baml.sync.Mutex<int>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.dropped.with((c) -> {
                c += 1;
            });
        }
    }
}

class Holder {
    ticket: Ticket,
    mut extra: Ticket?,
    dropped: baml.sync.Mutex<int>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            own _ = self.ticket.id;
            self.dropped.with((c) -> {
                c += 1;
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

function get_or_make(existing: Holder, t: Ticket, fresh: bool, hd: baml.sync.Mutex<int>) -> Holder
    lends { existing, t } throws never
{
    if (fresh) {
        borrow h = Holder {
            ticket: t,
            extra: null,
            dropped: hd.clone(),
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
    hd: baml.sync.Mutex<int>,
) -> Holder lends mut { mut existing, t } throws never {
    if (fresh) {
        borrow mut h = Holder {
            ticket: t,
            extra: null,
            dropped: hd.clone(),
        };
        lend h;
    } else {
        lend existing;
    }
}

function inspect_pair(p: Pair2) -> int throws never {
    p.a.id + p.b.id
}

function maybe_boom(flag: bool) -> void throws string {
    if (flag) {
        throw "boom";
    }
}

function run_case() -> string throws never {
    own t_created = 0;
    own h_created = 0;
    own t_dropped = baml.sync.Mutex.new(0);
    own h_dropped = baml.sync.Mutex.new(0);
    own seed = 1337;

    for (own step = 0; step < 64; step += 1) {
        seed = (seed * 1103515245 + 12345) % 2147483647;
        own mode = seed % 6;

        if (mode == 0) {
            // Holder with borrowed ticket and owned extra ticket
            own t1 = Ticket {
                id: step,
                dropped: t_dropped.clone(),
            };
            t_created += 1;
            own t2 = Ticket {
                id: step + 1000,
                dropped: t_dropped.clone(),
            };
            t_created += 1;
            borrow h = Holder {
                ticket: t1,
                extra: own t2,
                dropped: h_dropped.clone(),
            };
            h_created += 1;
            own _ = h.ticket.id;
        } else if (mode == 1) {
            // Pair2 named + inline call arg
            own t1 = Ticket {
                id: step,
                dropped: t_dropped.clone(),
            };
            own t2 = Ticket {
                id: step + 1,
                dropped: t_dropped.clone(),
            };
            own t3 = Ticket {
                id: step + 2,
                dropped: t_dropped.clone(),
            };
            t_created += 3;
            borrow p = Pair2 { a: t1, b: own t2 };
            own _ = p.a.id + p.b.id;
            own _ = inspect_pair(Pair2 { a: t1, b: own t3 });
        } else if (mode == 2) {
            // get_or_make branching fresh vs existing
            own fresh = seed / 7 % 2 == 0;
            own t1 = Ticket {
                id: step,
                dropped: t_dropped.clone(),
            };
            own t2 = Ticket {
                id: step + 1,
                dropped: t_dropped.clone(),
            };
            t_created += 2;
            own ex = Holder {
                ticket: own t2,
                extra: null,
                dropped: h_dropped.clone(),
            };
            h_created += 1;
            if (fresh) {
                h_created += 1;
            }
            borrow h = get_or_make(ex, t1, fresh, h_dropped);
            own _ = reflect.is_owned(h);
        } else if (mode == 3) {
            // lends mut overwrite on SlotRef (fresh vs existing)
            own fresh = seed / 11 % 2 == 0;
            own t1 = Ticket {
                id: step,
                dropped: t_dropped.clone(),
            };
            own t2 = Ticket {
                id: step + 1,
                dropped: t_dropped.clone(),
            };
            own t3 = Ticket {
                id: step + 2,
                dropped: t_dropped.clone(),
            };
            t_created += 3;
            own ex = Holder {
                ticket: own t2,
                extra: null,
                dropped: h_dropped.clone(),
            };
            h_created += 1;
            if (fresh) {
                h_created += 1;
            }
            borrow mut h = get_or_make_mut(mut ex, t1, fresh, h_dropped);
            h = Holder {
                ticket: own t3,
                extra: null,
                dropped: h_dropped.clone(),
            };
            h_created += 1;
        } else if (mode == 4) {
            // Cursor<Ticket> + short-circuit unnamed lends
            own xs = [
                Ticket {
                    id: step,
                    dropped: t_dropped.clone(),
                },
            ];
            own cur = Ticket {
                id: step + 1,
                dropped: t_dropped.clone(),
            };
            t_created += 2;
            borrow mut c = Cursor<Ticket> {
                items: xs,
                current: own cur,
            };
            own _ = c.items.length();
            own take = seed / 13 % 2 == 0;
            if (take) {
                h_created += 1;
            }
            own ex = Holder {
                ticket: own Ticket {
                    id: step + 2,
                    dropped: t_dropped.clone(),
                },
                extra: null,
                dropped: h_dropped.clone(),
            };
            t_created += 1;
            h_created += 1;
            own _ = take && get_or_make(ex, xs[0], true, h_dropped).ticket.id >= 0;
        } else {
            // Unwind before NLL last-use
            own t1 = Ticket {
                id: step,
                dropped: t_dropped.clone(),
            };
            t_created += 1;
            {
                borrow h = Holder {
                    ticket: t1,
                    extra: null,
                    dropped: h_dropped.clone(),
                };
                h_created += 1;
                maybe_boom(seed / 17 % 2 == 0);
                own _ = h.ticket.id;
            } catch (_) {
                _ => {},
            };
        }
    }

    own td = t_dropped.with((c) -> { c });
    own hd = h_dropped.with((c) -> { c });
    `${t_created == td},${h_created == hd},${t_created > 0},${h_created > 0}`
}

test "randomized property drop sanitizer" {
    assert.equal(run_case(), "true,true,true,true")
}
