// Tests for `baml.sys.OsThread` and `spawn with thread { ... }`.

test "spawn with OsThread preserves thread affinity across sleep and does not inherit into child spawn" {
    own t = baml.sys.OsThread.new(name = "baml-e2e-affinity");
    assert.equal(t.is_current(), false);

    own res = scope {
        await (spawn with t {
            own before = t.is_current();
            baml.sys.sleep(baml.time.Duration.from_milliseconds(15));
            own after = t.is_current();
            own child_on_t = scope {
                await spawn {
                    t.is_current()
                }
            };
            own resumed = t.is_current();
            `${before}/${after}/${child_on_t}/${resumed}`
        })
    };
    assert.equal(res, "true/true/false/true");
}

test "OsThread.run executes on target thread and supports inline re-entrant call" {
    own t = baml.sys.OsThread.new(name = "baml-e2e-run");
    own out = t.run(() -> string {
        own outer = t.is_current();
        own inner = t.run(() -> bool {
            t.is_current()
        });
        `${outer}/${inner}`
    });
    assert.equal(out, "true/true");
}

test "two spawn with OsThread tasks interleave cooperatively across channel await" {
    own t = baml.sys.OsThread.new(name = "baml-e2e-coop");
    own gate = baml.sync.Channel<string>.unbounded();
    own log = baml.sync.Mutex.new<string[]>([]);

    scope {
        own f1 = spawn with t {
            log.with((l) -> {
                l.push("t1:start");
            });
            own msg = gate.recv();
            log.with((l) -> {
                l.push(`t1:end:${msg}:${t.is_current()}`);
            });
            "done1"
        };

        own f2 = spawn with t {
            log.with((l) -> {
                l.push(`t2:ran:${t.is_current()}`);
            });
            gate.send("go");
            "done2"
        };

        own r1 = await f1;
        own r2 = await f2;
        assert.equal(r1, "done1");
        assert.equal(r2, "done2");
    }
    log.with((l) -> {
        assert.equal(l.length(), 3);
        assert.equal(l[0], "t1:start");
        assert.equal(l[1], "t2:ran:true");
        assert.equal(l[2], "t1:end:go:true");
    });
}

test "spawn with two OsThreads overrides to the last OsThread" {
    own t1 = baml.sys.OsThread.new(name = "baml-e2e-override-1");
    own t2 = baml.sys.OsThread.new(name = "baml-e2e-override-2");

    own res = scope {
        await (spawn with t1, t2 {
            `${t1.is_current()}/${t2.is_current()}`
        })
    };

    assert.equal(res, "false/true");
}

test "spawn with OsThread and CancelToken cancels cleanly at sleep" {
    own t = baml.sys.OsThread.new(name = "baml-e2e-cancel");
    own tok = baml.spawn.CancelToken.new();

    own outcome = scope {
        own fut = spawn with t, tok {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(500));
            "completed"
        };

        baml.sys.sleep(baml.time.Duration.from_milliseconds(15));
        tok.cancel();

        (await fut) catch (e) {
            baml.panics.Cancelled => "cancelled",
        }
    };
    assert.equal(outcome, "cancelled");

    // Thread remains completely healthy after cancellation.
    assert.equal(t.run(() -> bool { t.is_current() }), true);
}

test "collect_garbage does not stall while OsThread is idle or suspended at sleep" {
    own t = baml.sys.OsThread.new(name = "baml-e2e-gc");

    scope {
        own sleeper = spawn with t {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(60));
            t.is_current()
        };

        own i = 0;
        while (i < 5) {
            baml.sys.collect_garbage();
            baml.sys.sleep(baml.time.Duration.from_milliseconds(8));
            i += 1;
        }

        assert.equal(await sleeper, true);
    }
    baml.sys.collect_garbage();
}

test "OsThread equality and map keys reflect underlying thread identity" {
    own t1 = baml.sys.OsThread.new(name = "baml-e2e-eq-1");
    own t2 = baml.sys.OsThread.new(name = "baml-e2e-eq-2");
    borrow t1_alias = t1;

    assert.equal(t1 == t1_alias, true);
    assert.equal(t1 == t2, false);
    assert.equal(t1 != t2, true);

    own scores: map<baml.sys.OsThread, int> = {};
    scores[t1] = 10;
    scores[t2] = 20;
    own keys = scores.keys().collect();
    assert.equal(keys.length(), 2);
    assert.equal(scores[keys[0]], 10);
    assert.equal(scores[keys[1]], 20);
}

test "OsThread.new rejects interior NUL byte in name with InvalidArgument" {
    own err_kind = (baml.sys.OsThread.new(name = "bad\0name") catch (e) {
        baml.errors.InvalidArgument => "invalid_argument",
    });
    assert.equal(err_kind, "invalid_argument");
}
