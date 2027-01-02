class ErrA {
    msg: string,
}

class ErrB {
    code: int,
}

class Item {
    mut name: string,
}

class Cart {
    mut items: Item[],
}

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

function consume_log(own l: Log) -> void throws never {
    l.events.with((ev) -> {
        ev.push("consumed:" + l.tag);
    });
}

function with_box<T, R, E>(m: baml.sync.Mutex<T>, f: once (mut T) -> R throws E) -> R throws E {
    m.with(f)
}

function with_cart_items<R, E>(
    shared: baml.sync.Mutex<Cart>,
    f: once (mut Item[]) -> R throws E,
) -> R throws E {
    shared.with((cart) -> { f(mut cart.items) })
}

function bump(mut n: int) -> int throws never {
    n += 10;
    n
}

function add_item(mut c: Cart) -> void throws never {
    c.items.push(own Item { name: "Named" });
}

function maybe_call<E>(should_throw: bool, own err: E, f: once () -> int throws never) -> int
    throws E
{
    if (should_throw) {
        throw err;
    }
    f()
}

function push_generic_into_mutex<T>(m: baml.sync.Mutex<T[]>, own item: T, mut moved: int) -> void
    throws never
{
    m.with((xs) -> |own item, mut moved| {
        xs.push(own item);
        moved += 1;
    });
}

function run_case() -> string throws baml.errors.InvalidArgument {
    own events = baml.sync.Mutex.new<string[]>([]);

    // 1. Mutex<int>.with: inferred `(count)` AND explicit `(mut count)` + named fn `bump`
    own m_int = baml.sync.Mutex.new(1);
    m_int.with((count) -> {
        count += 2;
    });
    own v_int = m_int.with((mut count) -> {
        count += 3;
        count
    });
    own v_bump = m_int.with(bump);

    // 2. Mutex<Cart>.with + composed `with_cart_items` + named fn `add_item`
    own m_cart = baml.sync.Mutex.new(Cart {
        items: [Item { name: "Init" }],
    });
    own cart_moved = 0;
    own extra = Item { name: "Pushed" };
    with_cart_items(m_cart, (items) -> |own extra, mut cart_moved| {
        items.push(own extra);
        cart_moved += 1;
    });
    m_cart.with(add_item);
    own cart_len = with_box(m_cart, (c) -> { c.items.length() });

    // 3. Mutex<Log>.with: whole-value overwrite drops old Log ONCE; returned Log drops at `}`
    own m_log = baml.sync.Mutex.new(Log {
        tag: "OLD",
        events: events.clone(),
    });
    {
        own ret_log = m_log.with((mut log) -> {
            log = Log {
                tag: "NEW",
                events: events.clone(),
            };
            Log {
                tag: "RET",
                events: events.clone(),
            }
        });
        events.with((ev) -> {
            ev.push("got-ret:" + ret_log.tag);
        });
    }
    // Overwrite "NEW" so its drop is also observed deterministically
    m_log.with((mut log) -> {
        log = Log {
            tag: "FINAL",
            events: events.clone(),
        };
    });

    // 4. Generic `push_generic_into_mutex` moving `|own item: T, mut moved|`
    own m_items = baml.sync.Mutex.new<Item[]>([]);
    own gen_moved = 0;
    push_generic_into_mutex(m_items, own Item { name: "Gen" }, mut gen_moved);
    own gen_len = m_items.with((xs) -> { xs.length() });

    // 5. Mutex<unknown> holding Item then replaced with Log, returning unknown
    own m_unk = baml.sync.Mutex.new<unknown>(Item { name: "UnkItem" });
    own u_moved = 0;
    own u_val: unknown = Item { name: "Unk2" };
    own prev_u: unknown = m_unk.with((mut slot) -> |own u_val, mut u_moved| {
        own prev: unknown = match (slot) {
            borrow it: Item => Item { name: it.name },
            _ => null,
        };
        slot = u_val;
        u_moved += 1;
        prev
    });
    own prev_name = match (prev_u) {
        borrow it: Item => it.name,
        _ => "bad",
    };

    // 6. Throwing concrete, union `ErrA | ErrB`, and generic `E` through `Mutex.with`
    own err_union: string = {
        own flag = true;
        with_box(m_int, (n) -> {
            if (flag) {
                throw ErrA {
                    msg: "a:" + n.to_string(),
                };
            } else {
                throw ErrB { code: n };
            }
        })
    } catch (e) {
        borrow a: ErrA => a.msg,
        borrow b: ErrB => "b:" + b.code.to_string(),
    };

    // 7. Semaphore.with moving `|own log, mut sem_moved|`
    own sem = baml.sync.Semaphore.new(1);
    own sem_moved = 0;
    own sem_log = Log {
        tag: "SEM",
        events: events.clone(),
    };
    own sem_res = sem.with(() -> |own sem_log, mut sem_moved| {
        consume_log(own sem_log);
        sem_moved += 1;
        sem.active_count()
    });

    // 8. Unwind safety: wrapper throws BEFORE calling `f` vs calls `f` normally!
    //    `Log.drop` MUST run EXACTLY ONCE on the throw path AND EXACTLY ONCE on normal path!
    own moved_throw = 0;
    own log_throw = Log {
        tag: "THROWN",
        events: events.clone(),
    };
    own throw_res = {
        maybe_call(
            true,
            ErrA { msg: "early" },
            () -> |own log_throw, mut moved_throw| {
                consume_log(own log_throw);
                moved_throw += 1;
                1
            },
        );
        "no-throw"
    } catch (e) {
        borrow a: ErrA => a.msg,
    };

    own moved_ok = 0;
    own log_ok = Log {
        tag: "CALLED",
        events: events.clone(),
    };
    own ok_res = maybe_call(
        false,
        ErrA { msg: "never" },
        () -> |own log_ok, mut moved_ok| {
            consume_log(own log_ok);
            moved_ok += 1;
            7
        },
    ) catch (e) {
        _ => -1,
    };

    // 9. Unwind safety under task cancellation BEFORE `Semaphore.with` invokes `f`!
    own gate = baml.sync.Semaphore.new(1);
    own permit = gate.acquire();
    own cancel_moved = 0;
    own cancelled_ready = baml.sync.Channel.new<int>();
    own tx_ready = cancelled_ready.sender();
    scope {
        own worker = spawn |own tx_ready, mut cancel_moved| {
            own cancel_log = Log {
                tag: "CANCEL",
                events: events.clone(),
            };
            tx_ready.send(1) catch (_) {
                _ => {},
            };
            gate.with(() -> |own cancel_log, mut cancel_moved| {
                consume_log(own cancel_log);
                cancel_moved += 1;
                1
            })
        };
        own _ = cancelled_ready.recv() catch (_) {
            _ => 0,
        };
        baml.sys.sleep(baml.time.Duration.from_milliseconds(15));
        worker.cancel();
        own _ = (await worker) catch (e) {
            baml.panics.Cancelled => 0,
        };
    }
    permit.release();

    v_int.to_string()
        + ":"
        + v_bump.to_string()
        + "|"
        + cart_len.to_string()
        + ":"
        + cart_moved.to_string()
        + "|"
        + gen_len.to_string()
        + ":"
        + gen_moved.to_string()
        + "|"
        + prev_name
        + ":"
        + u_moved.to_string()
        + "|"
        + err_union
        + "|"
        + sem_res.to_string()
        + ":"
        + sem_moved.to_string()
        + "|"
        + throw_res
        + ":"
        + moved_throw.to_string()
        + "|"
        + ok_res.to_string()
        + ":"
        + moved_ok.to_string()
        + "|"
        + cancel_moved.to_string()
        + "|"
        + events.with((ev) -> { ev.join(",") })
}

test "mutex and semaphore with generics unknown drop and unwind" {
    assert.equal(
        run_case(),
        "6:16|3:1|1:1|UnkItem:1|a:16|1:1|early:0|7:1|0|drop:OLD,got-ret:RET,drop:RET,drop:NEW,consumed:SEM,drop:SEM,drop:THROWN,consumed:CALLED,drop:CALLED,drop:CANCEL",
    )
}
