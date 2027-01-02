class MyFile {
    mut lines: string[],
    events: baml.sync.Mutex<string[]>,
}

class Log {
    mut lines: int[],
    events: baml.sync.Mutex<string[]>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push("log-drop:" + self.lines.length().to_string());
            });
        }
    }
}

class Order {
    mut lines: int[],
}

// BEP-110 callback pattern: `edit` flushes via `defer` right after `f` returns.
function edit<R, E>(mut file: MyFile, f: once (mut string[]) -> R throws E) -> R throws E {
    defer {
        file.events.with((ev) -> {
            ev.push("flush:" + file.lines.length().to_string());
        });
    }
    f(mut file.lines)
}

function with_log<R, E>(events: baml.sync.Mutex<string[]>, f: once (mut Log) -> R throws E) -> R
    throws E
{
    own log = Log {
        lines: [10],
        events: events.clone(),
    };
    f(mut log)
}

function with_order_lines<R, E>(
    events: baml.sync.Mutex<string[]>,
    f: once (mut int[]) -> R throws E,
) -> R throws E {
    own order = Order { lines: [1, 2] };
    defer {
        events.with((ev) -> {
            ev.push("order-done:" + order.lines.length().to_string());
        });
    }
    f(mut order.lines)
}

function risky_with(
    events: baml.sync.Mutex<string[]>,
    f: once (mut int[]) -> void throws never,
) -> void throws string {
    own data = [5];
    defer {
        events.with((ev) -> {
            ev.push("risky-defer");
        });
        throw "flush-failed";
    }
    f(mut data);
}

// Pure `lend` with disjoint & read-compatible `defer` runs before returning the lent ref.
function peek_first(file: MyFile) -> string lends { file.lines } throws never {
    defer {
        file.events.with((ev) -> {
            ev.push("peek:" + file.lines.length().to_string());
        });
    }
    lend file.lines[0];
}

function run_case() -> string throws never {
    own events = baml.sync.Mutex.new<string[]>([]);

    // 1. edit(mut file, f) runs flush defer immediately when callback finishes
    own file = MyFile {
        lines: ["a"],
        events: events.clone(),
    };
    edit(mut file, (lines) -> {
        lines.push("b");
        events.with((ev) -> {
            ev.push("in-edit");
        });
    });
    events.with((ev) -> {
        ev.push("after-edit");
    });

    // 2. Pure `lend` with read-compatible `defer`
    borrow first = peek_first(file);
    events.with((ev) -> {
        ev.push("got:" + first);
    });

    // 3. with_log() owns local Log with baml.Drop, drops right after callback
    with_log(events, (log) -> {
        log.lines.push(20);
    });

    // 4. with_order_lines() runs defer after callback
    with_order_lines(events, (xs) -> {
        xs.push(3);
    });

    // 5. Catching a defer throw from callback helper
    own caught = {
        risky_with(events, (ys) -> {
            ys.push(6);
        });
        "no-throw"
    } catch (e) {
        borrow s: string => "caught:" + s,
    };
    events.with((ev) -> {
        ev.push(caught);
    });

    events.with((ev) -> { ev.join(",") })
}

test "lend and cleanup after loan" {
    assert.equal(
        run_case(),
        "in-edit,flush:2,after-edit,peek:2,got:a,log-drop:2,order-done:3,risky-defer,caught:flush-failed",
    )
}
