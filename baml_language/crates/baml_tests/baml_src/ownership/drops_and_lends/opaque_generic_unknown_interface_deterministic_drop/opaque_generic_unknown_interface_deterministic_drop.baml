interface Described {
    function desc(self) -> string throws never;
}

class Log {
    tag: string,
    events: baml.sync.Mutex<string[]>,
    implements Described {
        function desc(self) -> string throws never {
            self.tag
        }
    }
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push("drop:" + self.tag);
            });
        }
    }
}

class Box<T> {
    val: T,
}

function consume_generic<T>(own x: T, ev: baml.sync.Mutex<string[]>, mark: string) -> void
    throws never
{
    own _ = x;
    ev.with((xs) -> {
        xs.push("after:" + mark);
    });
}

function consume_opt<T>(own x: T?, ev: baml.sync.Mutex<string[]>, mark: string) -> void
    throws never
{
    own _ = x;
    ev.with((xs) -> {
        xs.push("after:" + mark);
    });
}

function throw_with_generic<T>(own x: T) -> void throws string {
    borrow _ = x;
    throw "boom";
}

function run_case() -> string throws unknown {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 1. Generic `T` directly, `Box<T>`, `T[]`, `T?`, and primitive `int`
    consume_generic(
        own Log {
            tag: "t1",
            events: ev.clone(),
        },
        ev,
        "t1",
    );
    consume_generic(
        own Box {
            val: Log {
                tag: "box",
                events: ev.clone(),
            },
        },
        ev,
        "box",
    );
    consume_generic(
        own [
            Log {
                tag: "a1",
                events: ev.clone(),
            },
            Log {
                tag: "a2",
                events: ev.clone(),
            },
        ],
        ev,
        "arr",
    );
    consume_opt(
        own Log {
            tag: "opt",
            events: ev.clone(),
        },
        ev,
        "opt",
    );
    consume_generic(42, ev, "int");

    // 2. `unknown` + `unknown[]` + `map<string, unknown>` + `Mutex<Log>` inside `unknown`
    own keep_mutex = baml.sync.Mutex.new(Log {
        tag: "shared_in_mutex",
        events: ev.clone(),
    });
    {
        own u: unknown = Log {
            tag: "u1",
            events: ev.clone(),
        };
        own u_arr: unknown[] = [
            Log {
                tag: "ua",
                events: ev.clone(),
            },
            keep_mutex.clone(),
        ];
        own u_map: map<string, unknown> = {
            "k": Log {
                tag: "um",
                events: ev.clone(),
            },
        };
        own _ = (u, u_arr, u_map);
    }
    ev.with((xs) -> {
        xs.push("after:unk");
    });

    // 3. Static interface (`Described`) + dynamic `reflect.Package.compile` class implementing `Described` + `baml.Drop`
    {
        own d: Described = Log {
            tag: "iface",
            events: ev.clone(),
        };
        ev.with((xs) -> {
            xs.push("see:" + d.desc());
        });
    }
    ev.with((xs) -> {
        xs.push("after:iface");
    });

    own dyn_code = `
        class DynLog {
            tag: string,
            events: baml.sync.Mutex<string[]>,
            implements host.ownership.drops_and_lends.opaque_generic_unknown_interface_deterministic_drop.Described {
                function desc(self) -> string throws never { "dyn:" + self.tag }
            }
            implements baml.Drop {
                function drop(last self) -> void throws never {
                    self.events.with((ev) -> { ev.push("drop:dyn:" + self.tag); });
                }
            }
        }
        function make(ev: baml.sync.Mutex<string[]>) -> host.ownership.drops_and_lends.opaque_generic_unknown_interface_deterministic_drop.Described throws never {
            DynLog { tag: "r1", events: ev.clone() }
        }
    `;
    own pkg = reflect.Package.compile({ "dyn.baml": dyn_code }, packages = {
        "host": reflect.Package.root(),
    });
    own make_fn = pkg.get_function<(baml.sync.Mutex<string[]>) -> Described throws never>("make");
    {
        own dd = make_fn(ev);
        ev.with((xs) -> {
            xs.push("see:" + dd.desc());
        });
    }
    ev.with((xs) -> {
        xs.push("after:dyn");
    });

    // 4. Unwind drop of generic `T` on throw
    throw_with_generic(own Log {
        tag: "unwind",
        events: ev.clone(),
    }) catch (e) {
        string => {
            ev.with((xs) -> {
                xs.push("caught");
            });
        },
    };

    // `keep_mutex` is still alive — `shared_in_mutex` must NOT have been dropped!
    own still_tag = keep_mutex.with((mut l) -> { l.tag });
    still_tag + "|" + ev.with((xs) -> { xs.join(",") })
}

test "opaque generic unknown and interface deterministic drop" {
    assert.equal(
        run_case(),
        "shared_in_mutex|drop:t1,after:t1,drop:box,after:box,drop:a1,drop:a2,after:arr,drop:opt,after:opt,after:int,drop:u1,drop:ua,drop:um,after:unk,see:iface,drop:iface,after:iface,see:dyn:r1,drop:dyn:r1,after:dyn,drop:unwind,caught",
    )
}
