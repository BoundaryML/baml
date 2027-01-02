class Box {
    label: string,
}

class Wrapper {
    item: Box?,

    function get_opt(self) -> Box? lends { self } throws never {
        lend self.item;
    }

    function label_if(self) -> string? lends { self } throws never {
        if (borrow x: Box = self.get_opt()) {
            lend x.label;
        }
        lend null;
    }

    function label_match(self) -> string? lends { self } throws never {
        match (self.get_opt()) {
            borrow x: Box => {
                lend x.label;
            },
            null => {
                lend null;
            },
        }
    }
}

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

function boom(msg: string) -> int throws string {
    throw msg;
}

function scope_nested_try_catch(ev: baml.sync.Mutex<string[]>, rethrow: bool) -> string
    throws string
{
    scope {
        own t1 = Ticket {
            id: 1,
            events: ev.clone(),
        };
        defer {
            ev.with((xs) -> {
                xs.push("d1");
            });
        }
        own t2 = Ticket {
            id: 2,
            events: ev.clone(),
        };
        own _ = {
            own t3 = Ticket {
                id: 3,
                events: ev.clone(),
            };
            own _ = boom("inner");
            `${t1.id}:${t2.id}:${t3.id}`
        } catch (e) {
            borrow s: string => {
                if (rethrow) {
                    throw `re:${s}`;
                }
                `handled:${s}:${t1.id}:${t2.id}`
            },
        };
    }
    "done"
}

function defer_overwrite_drop(ev: baml.sync.Mutex<string[]>) -> void throws never {
    own t = Ticket {
        id: 10,
        events: ev.clone(),
    };
    defer {
        t = Ticket {
            id: 11,
            events: ev.clone(),
        };
    }
    ev.with((xs) -> {
        xs.push(`body:${t.id}`);
    });
}

function defer_throws_unwinds_earlier(ev: baml.sync.Mutex<string[]>) -> void throws string {
    own t1 = Ticket {
        id: 20,
        events: ev.clone(),
    };
    defer {
        ev.with((xs) -> {
            xs.push("d20");
        });
    }
    own t2 = Ticket {
        id: 21,
        events: ev.clone(),
    };
    defer {
        ev.with((xs) -> {
            xs.push("d21_throw");
        });
        throw "defer-boom";
    }
    ev.with((xs) -> {
        xs.push(`ok:${t1.id}:${t2.id}`);
    });
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 1. `lends { self }` via `if (borrow ...)` and `match (...)`.
    own w_some = Wrapper {
        item: Box { label: "hi" },
    };
    own w_none = Wrapper { item: null };
    own l1 = w_some.label_if() ?? "none";
    own l2 = w_none.label_if() ?? "none";
    own l3 = w_some.label_match() ?? "none";
    own l4 = w_none.label_match() ?? "none";

    // 2. Nested try/catch inside scope/defer (handled + rethrown).
    own r_handled = scope_nested_try_catch(ev, false) catch (e) {
        borrow s: string => s,
    };
    ev.with((xs) -> {
        xs.push(`after_h:${r_handled}`);
    });
    own r_rethrow = scope_nested_try_catch(ev, true) catch (e) {
        borrow s: string => s,
    };
    ev.with((xs) -> {
        xs.push(`after_r:${r_rethrow}`);
    });

    // 3. `defer` overwriting a `Drop` local.
    defer_overwrite_drop(ev);
    ev.with((xs) -> {
        xs.push("after_ov");
    });

    // 4. Normal-path `defer` that throws still unwinds earlier `Drop` locals + earlier defers.
    own r_dt = {
        defer_throws_unwinds_earlier(ev);
        "unexpected"
    } catch (e) {
        borrow s: string => s,
    };
    ev.with((xs) -> {
        xs.push(`after_dt:${r_dt}`);
    });

    `${l1},${l2},${l3},${l4}|${ev.with((xs) -> { xs.join(",") })}`
}

test "lends_if_let_match_and_defer_try_catch" {
    assert.equal(
        run_case(),
        "hi,none,hi,none|t:3,d1,t:2,t:1,after_h:done,t:3,d1,t:2,t:1,after_r:re:inner,body:10,t:10,t:11,after_ov,ok:20:21,d21_throw,d20,t:21,t:20,after_dt:defer-boom",
    )
}
