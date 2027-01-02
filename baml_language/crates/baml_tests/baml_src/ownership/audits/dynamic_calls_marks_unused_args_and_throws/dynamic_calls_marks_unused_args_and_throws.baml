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

class Zip {
    first: int[],
    second: int[],
}

function shorter(a: int[], b: int[]) -> int[] lends { a, b } throws never {
    if (a.length() <= b.length()) {
        lend a;
    } else {
        lend b;
    }
}

function keep_arr(own xs: int[]) -> int throws never {
    xs.length()
}

function keep_zip(own z: Zip) -> int throws never {
    z.first.length()
}

function noop_fn() -> int throws never {
    7
}

function look_ticket(t: Ticket) -> int throws never {
    t.id
}

function needs_two(a: int, b: int) -> int throws never {
    a + b
}

function run_case() -> string throws unknown {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 5a. Passing borrowed `lends` call or borrowing view to dynamic `f` taking `own` MUST throw InvalidArgumentError!
    own prices = [1, 2];
    own f_keep_arr: reflect.SharedFunction = keep_arr;
    own e_lends = {
        f_keep_arr(shorter(prices, prices));
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "err_lends",
        _ => "other",
    };

    own f_keep_zip: reflect.SharedFunction = keep_zip;
    own e_view = {
        f_keep_zip(Zip {
            first: prices,
            second: prices,
        });
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "err_view",
        _ => "other",
    };

    // 5b. `call_dynamic` drops `Ticket` entries BOTH on success (Look param) AND on error (extra/unused key)!
    own f_noop: reflect.SharedFunction = noop_fn;
    own args_extra: map<string, unknown> = {
        "unused": Ticket {
            id: 1,
            events: ev.clone(),
        },
    };
    own e_dyn_extra = {
        f_noop.call_dynamic(own args_extra);
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "err_extra",
        _ => "other",
    };
    ev.with((xs) -> {
        xs.push("after_dyn_extra");
    });

    own f_look: reflect.SharedFunction = look_ticket;
    own args_ok: map<string, unknown> = {
        "t": Ticket {
            id: 10,
            events: ev.clone(),
        },
    };
    own _ = f_look.call_dynamic(own args_ok);
    ev.with((xs) -> {
        xs.push("after_dyn_ok");
    });

    own f_two: reflect.SharedFunction = needs_two;
    own args_err: map<string, unknown> = {
        "a": Ticket {
            id: 11,
            events: ev.clone(),
        },
    };
    own e_dyn_err = {
        f_two.call_dynamic(own args_err);
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "err_dyn",
        _ => "other",
    };
    ev.with((xs) -> {
        xs.push("after_dyn_err");
    });

    // 5c. Direct dynamic call passing `own Ticket` to a `Look` param AND to a failing arity check:
    //     Ticket drops ONCE in both cases!
    own _ = f_look(own Ticket {
        id: 2,
        events: ev.clone(),
    });
    ev.with((xs) -> {
        xs.push("after_look_own");
    });

    own e_arity = {
        f_two(own Ticket {
            id: 3,
            events: ev.clone(),
        });
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "err_arity",
        _ => "other",
    };
    ev.with((xs) -> {
        xs.push("after_arity_err");
    });

    own trace = ev.with((xs) -> { xs.join(",") });
    `${e_lends}|${e_view}|${e_dyn_extra}|${e_dyn_err}|${e_arity}|${trace}`
}

test "dynamic_calls_marks_unused_args_and_throws" {
    assert.equal(
        run_case(),
        "err_lends|err_view|err_extra|err_dyn|err_arity|t:1,after_dyn_extra,t:10,after_dyn_ok,t:11,after_dyn_err,t:2,after_look_own,t:3,after_arity_err",
    )
}
