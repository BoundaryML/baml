// Tests for `baml.sys.OsThread` and `spawn with thread { ... }`.

test "spawn with OsThread preserves thread affinity across sleep and does not inherit into child spawn" {
    let t = baml.sys.OsThread.new(name = "baml-e2e-affinity");
    assert.equal(t.is_current(), false);

    let res = await (spawn with t {
        let before = t.is_current();
        baml.sys.sleep(baml.time.Duration.from_milliseconds(15));
        let after = t.is_current();
        let child_on_t = await spawn {
            t.is_current()
        };
        let resumed = t.is_current();
        `${before}/${after}/${child_on_t}/${resumed}`
    });
    assert.equal(res, "true/true/false/true");
}

test "OsThread.run executes on target thread and supports inline re-entrant call" {
    let t = baml.sys.OsThread.new(name = "baml-e2e-run");
    let out = t.run(() -> string {
        let outer = t.is_current();
        let inner = t.run(() -> bool {
            t.is_current()
        });
        `${outer}/${inner}`
    });
    assert.equal(out, "true/true");
}

test "two spawn with OsThread tasks interleave cooperatively across sleep" {
    let t = baml.sys.OsThread.new(name = "baml-e2e-coop");
    let log: string[] = [];

    let f1 = spawn with t {
        log.push("t1:start");
        baml.sys.sleep(baml.time.Duration.from_milliseconds(40));
        log.push(`t1:end:${t.is_current()}`);
        "done1"
    };

    let f2 = spawn with t {
        log.push(`t2:ran:${t.is_current()}`);
        "done2"
    };

    let r2 = await f2;
    let r1 = await f1;
    assert.equal(r1, "done1");
    assert.equal(r2, "done2");
    assert.equal(log.length(), 3);
    assert.equal(log[0], "t1:start");
    assert.equal(log[1], "t2:ran:true");
    assert.equal(log[2], "t1:end:true");
}

test "spawn with two OsThreads throws InvalidArgument before running body" {
    let t1 = baml.sys.OsThread.new(name = "baml-e2e-dup-1");
    let t2 = baml.sys.OsThread.new(name = "baml-e2e-dup-2");
    let ran = false;

    let err_kind = (spawn with t1, t2 {
        ran = true;
        "never"
    } catch (e) {
        baml.errors.InvalidArgument => "invalid_argument",
    });

    assert.equal(ran, false);
    assert.equal(err_kind, "invalid_argument");
}

test "spawn with OsThread and CancelToken cancels cleanly at sleep" {
    let t = baml.sys.OsThread.new(name = "baml-e2e-cancel");
    let tok = baml.spawn.CancelToken.new();

    let fut = spawn with t, tok {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(500));
        "completed"
    };

    baml.sys.sleep(baml.time.Duration.from_milliseconds(15));
    tok.cancel();

    let outcome = (await fut) catch (e) {
        baml.panics.Cancelled => "cancelled",
    };
    assert.equal(outcome, "cancelled");

    // Thread remains completely healthy after cancellation.
    assert.equal(t.run(() -> bool { t.is_current() }), true);
}

test "collect_garbage does not stall while OsThread is idle or suspended at sleep" {
    let t = baml.sys.OsThread.new(name = "baml-e2e-gc");

    let sleeper = spawn with t {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(60));
        t.is_current()
    };

    let i = 0;
    while (i < 5) {
        baml.sys.collect_garbage();
        baml.sys.sleep(baml.time.Duration.from_milliseconds(8));
        i += 1;
    }

    assert.equal(await sleeper, true);
    baml.sys.collect_garbage();
}
