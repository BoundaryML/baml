class Log {
    tag: string,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push("drop:" + self.tag);
            });
        }
    }
}

function make_opt_log(tag: string, ev: baml.sync.Mutex<string[]>) -> Log? throws never {
    Log {
        tag: tag,
        events: ev.clone(),
    }
}

function maybe_throw_in_match(ev: baml.sync.Mutex<string[]>) -> void throws string {
    own opt: Log? = Log {
        tag: "m_throw",
        events: ev.clone(),
    };
    match (own opt) {
        own x: Log => {
            ev.with((xs) -> {
                xs.push("in:" + x.tag);
            });
            throw "err";
        },
        null => {},
    }
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 1. `match` taking `own x` drops at arm exit (before "after:m1"), NOT outer scope exit, no double-drop
    {
        own opt: Log? = Log {
            tag: "m1",
            events: ev.clone(),
        };
        match (own opt) {
            own x: Log => {
                ev.with((xs) -> {
                    xs.push("arm:" + x.tag);
                });
            },
            null => {},
        }
        ev.with((xs) -> {
            xs.push("after:m1");
        });
    }

    // 2. `match` moving `own x` OUT as result does NOT drop at arm exit
    {
        own opt: Log? = Log {
            tag: "m2",
            events: ev.clone(),
        };
        own moved = match (own opt) {
            own x: Log => x,
            null => Log {
                tag: "fallback",
                events: ev.clone(),
            },
        };
        ev.with((xs) -> {
            xs.push("alive:" + moved.tag);
        });
    }
    ev.with((xs) -> {
        xs.push("after:m2");
    });

    // 3. `match` with failing guard does NOT clear scrutinee drop flag; next arm receives & drops it
    {
        own opt: Log? = Log {
            tag: "m3",
            events: ev.clone(),
        };
        match (own opt) {
            own x: Log if x.tag == "nope" => {
                ev.with((xs) -> {
                    xs.push("bad");
                });
            },
            own y: Log => {
                ev.with((xs) -> {
                    xs.push("guard_fallthrough:" + y.tag);
                });
            },
            null => {},
        }
        ev.with((xs) -> {
            xs.push("after:m3");
        });
    }

    // 4. `match` wildcard `own _: Log` drops at arm exit
    {
        own opt: Log? = Log {
            tag: "m4",
            events: ev.clone(),
        };
        match (own opt) {
            own _: Log => {
                ev.with((xs) -> {
                    xs.push("wild");
                });
            },
            null => {},
        }
        ev.with((xs) -> {
            xs.push("after:m4");
        });
    }

    // 5. `if (own x: Log = opt)` drops at `then` exit, and moving out works cleanly
    {
        own opt: Log? = Log {
            tag: "if1",
            events: ev.clone(),
        };
        if own x: Log = opt {
            ev.with((xs) -> {
                xs.push("if_in:" + x.tag);
            });
        }
        ev.with((xs) -> {
            xs.push("after:if1");
        });
    }

    // 6. `while (own x: Log = queue.pop())` drops each iteration at iteration end AND on `break`
    {
        own q: Log[] = [
            Log {
                tag: "w2",
                events: ev.clone(),
            },
            Log {
                tag: "w1",
                events: ev.clone(),
            },
        ];
        while own x: Log = q.pop() {
            ev.with((xs) -> {
                xs.push("iter:" + x.tag);
            });
            if (x.tag == "w2") {
                break;
            }
        }
        ev.with((xs) -> {
            xs.push("after:wl");
        });
    }

    // 7. Unwind inside `match` arm drops `x` once (no double drop of `opt`)
    maybe_throw_in_match(ev) catch (e) {
        string => {
            ev.with((xs) -> {
                xs.push("caught_m");
            });
        },
    };

    // 8. Temporary owned scrutinee in `match` with `borrow` arm drops right after match
    match (
        Log {
            tag: "tmp_m",
            events: ev.clone(),
        }
    ) {
        borrow x: Log => {
            ev.with((xs) -> {
                xs.push("tmp_borrow:" + x.tag);
            });
        },
    }
    ev.with((xs) -> {
        xs.push("after:tmp_m");
    });

    // 9. Temporary owned scrutinee in `if borrow` drops right after `if`
    if borrow x: Log = make_opt_log("tmp_if", ev) {
        ev.with((xs) -> {
            xs.push("tmp_if:" + x.tag);
        });
    }
    ev.with((xs) -> {
        xs.push("after:tmp_if");
    });

    // 10. Temporary owned scrutinee in `while borrow` drops per iteration
    {
        own q2: Log[] = [
            Log {
                tag: "wb2",
                events: ev.clone(),
            },
            Log {
                tag: "wb1",
                events: ev.clone(),
            },
        ];
        while borrow x: Log = q2.pop() {
            ev.with((xs) -> {
                xs.push("wb:" + x.tag);
            });
        }
        ev.with((xs) -> {
            xs.push("after:wb");
        });
    }

    ev.with((xs) -> { xs.join(",") })
}

test "match if-let and while-let arm drop flags" {
    assert.equal(
        run_case(),
        "arm:m1,drop:m1,after:m1,alive:m2,drop:m2,after:m2,guard_fallthrough:m3,drop:m3,after:m3,wild,drop:m4,after:m4,if_in:if1,drop:if1,after:if1,iter:w1,drop:w1,iter:w2,drop:w2,after:wl,in:m_throw,drop:m_throw,caught_m,tmp_borrow:tmp_m,drop:tmp_m,after:tmp_m,tmp_if:tmp_if,drop:tmp_if,after:tmp_if,wb:wb1,drop:wb1,wb:wb2,drop:wb2,after:wb",
    )
}
