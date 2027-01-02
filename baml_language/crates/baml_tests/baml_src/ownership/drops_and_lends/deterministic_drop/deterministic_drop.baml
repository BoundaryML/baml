class Ticket {
    id: int,
    log: baml.sync.Mutex<string[]>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.with((events) -> {
                events.push("closed " + self.id.to_string());
            });
        }
    }
}

class Trip {
    there: Ticket,
    back: Ticket,
    log: baml.sync.Mutex<string[]>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.with((events) -> {
                events.push("trip over " + self.there.id.to_string());
            });
        }
    }
}

class Log {
    tag: string,
    events: baml.sync.Mutex<string[]>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push("log " + self.tag);
            });
        }
    }
}

class Page {
    log: Log,
    prices: int[],
}

function run_case() -> string throws never {
    own events = baml.sync.Mutex.new<string[]>([]);

    // 1. LIFO order + overwrite drop (`second = Ticket { id: 3 }` drops 2 first)
    {
        own first = Ticket {
            id: 1,
            log: events.clone(),
        };
        own second = Ticket {
            id: 2,
            log: events.clone(),
        };
        second = Ticket {
            id: 3,
            log: events.clone(),
        };
        events.with((ev) -> {
            ev.push("after-overwrite");
        });
    }

    // 2. Trip drop runs Trip.drop FIRST, then fields in declaration order (there=1, back=2)
    {
        own trip = Trip {
            back: Ticket {
                id: 2,
                log: events.clone(),
            },
            there: Ticket {
                id: 1,
                log: events.clone(),
            },
            log: events.clone(),
        };
    }

    // 3. Explicit `drop a` and `b.drop()` — each drops once, no double-drop at `}`
    {
        own a = Log {
            tag: "A",
            events: events.clone(),
        };
        own b = Log {
            tag: "B",
            events: events.clone(),
        };
        drop a;
        b.drop();
        events.with((ev) -> {
            ev.push("after-explicit");
        });
    }

    // 4. Borrowing an existing `Log` in a `borrow` struct vs owning a `Log` in an `own` struct
    {
        own outer_log = Log {
            tag: "OUTER",
            events: events.clone(),
        };
        own prices = [1, 2];
        {
            borrow page = Page {
                log: outer_log,
                prices: prices,
            };
            own other = Page {
                log: Log {
                    tag: "OWNED",
                    events: events.clone(),
                },
                prices: [1, 2],
            };
            own _ = page.prices.length() + other.prices.length();
        }
        events.with((ev) -> {
            ev.push("after-views");
        });
    }

    events.with((ev) -> { ev.join(",") })
}

test "deterministic drop order overwrite explicit and borrow views" {
    assert.equal(
        run_case(),
        "closed 2,after-overwrite,closed 3,closed 1,trip over 1,closed 1,closed 2,log A,log B,after-explicit,log OWNED,after-views,log OUTER",
    )
}
