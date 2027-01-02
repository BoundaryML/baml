class Box<T> {
    mut value: T,
}

implement<U extends baml.Clone> baml.Clone for Box<U> {}

class Inner {
    mut n: int,
    implements baml.Clone {}
}

function check_mut_prim(mut n: int) -> string throws never {
    borrow mut m = n;
    m += 1;
    own m_owned = reflect.is_owned(m);
    own n_owned = reflect.is_owned(n);
    `${n_owned},${m_owned},${n}`
}

function run_case() -> string throws never {
    // 11b. Scope `Mutex` AB-BA deadlock detected promptly while an unrelated 60s background timer sleeps!
    own a = baml.sync.Mutex.new(10);
    own b = baml.sync.Mutex.new(20);
    own a_locked = baml.sync.Channel.new<int>();
    own b_locked = baml.sync.Channel.new<int>();
    own tx_a = a_locked.sender();
    own tx_b = b_locked.sender();
    own deadlock = "";
    scope {
        own bg_timer = spawn {
            baml.sys.sleep(baml.time.Duration.from_seconds(60));
        };
        deadlock = {
            scope {
                spawn |own tx_a| {
                    a.with((ga) -> |own tx_a| {
                        tx_a.send(1) catch (_) {
                            _ => {},
                        };
                        own _ = b_locked.recv() catch (_) {
                            _ => 0,
                        };
                        b.with((gb) -> |mut ga| {
                            ga += gb;
                        });
                    });
                };
                spawn |own tx_b| {
                    b.with((gb) -> |own tx_b| {
                        tx_b.send(1) catch (_) {
                            _ => {},
                        };
                        own _ = a_locked.recv() catch (_) {
                            _ => 0,
                        };
                        a.with((ga) -> |mut gb| {
                            gb += ga;
                        });
                    });
                };
            }
            "no-deadlock"
        } catch_all_panics (e) {
            _ => "deadlock-caught",
        };
        bg_timer.cancel();
        (await bg_timer) catch (_) {
            baml.panics.Cancelled => {},
        };
    }

    // 11c. Last-`Sender` drop closes channel and immediately wakes receiver with `ChannelClosed`!
    own ch = baml.sync.Channel.new<int>();
    {
        own tx = ch.sender();
        own _ = tx;
    }
    own closed_res = {
        own _v = await ch.receive();
        "got"
    } catch (e) {
        baml.sync.ChannelClosed => "closed",
    };

    // 11d. Out-of-body generic auto-`Clone`: `implement<U extends baml.Clone> baml.Clone for Box<U> {}`
    own bx = Box<Inner> {
        value: Inner { n: 41 },
    };
    borrow bx_ref = bx;
    own bx_copy = bx_ref.clone();
    bx_copy.value.n = 99;
    own clone_res = `${reflect.is_owned(bx_copy)},${bx.value.n},${bx_copy.value.n}`;

    // 11e. `reflect.is_owned` on `mut` and `borrow mut` primitives -> `true`!
    own num = 41;
    own prim_res = check_mut_prim(mut num);

    `${deadlock}|${closed_res}|${clone_res}|${prim_res}`
}

test "deadlock_bg_timer_sender_drop_generic_clone_and_is_owned" {
    assert.equal(run_case(), "deadlock-caught|closed|true,41,99|true,true,42")
}
