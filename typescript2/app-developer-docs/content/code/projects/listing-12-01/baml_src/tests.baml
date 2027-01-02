test "cancelling a completed success preserves its result" {
    scope {
        let f = spawn { "finished" };
        while (!f.is_settled()) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        }
        assert.equal(f.cancel(), false);
        assert.equal(f.is_result(), true);
        assert.equal(await f, "finished");
    }
}

// A one-slot limit and the task holding that slot: anything else spawned with
// the limit waits until the holder's token is cancelled.
class Gate {
    limit: baml.sync.Semaphore,
    token: baml.spawn.CancelToken,
}

function gate() -> Gate {
    let limit = baml.sync.Semaphore.new(1) catch (e) {
        baml.errors.InvalidArgument => baml.sys.panic("one is positive"),
    };
    let token = baml.spawn.CancelToken.new();
    global_spawn with limit, token {
        baml.sys.sleep(baml.time.Duration.from_seconds(60n));
    };
    while (limit.active_count() == 0) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    }
    Gate { limit: limit, token: token }
}

test "cancelling twice fires the token once" {
    let g = gate();
    defer { g.token.cancel(); }
    scope {
        let f = spawn with g.limit { "not started" };
        assert.equal(f.cancel(), true);
        assert.equal(f.cancel(), false);
        // The task settles its own future, so its state is readable once it has.
        while (!f.is_settled()) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        }
        assert.equal(f.is_cancelled(), true);
        let value = (await f) catch (e) {
            baml.panics.Cancelled => "cancelled",
        };
        assert.equal(value, "cancelled");
    }
}

function completed_or_failed(value: int) -> int throws LookupFailed {
    if (value < 0) { throw LookupFailed { key: value.to_string() }; }
    value
}

test "all_settled preserves failures and waits for later successes" {
    let g = gate();
    defer { g.token.cancel(); }
    scope {
        let failed = spawn { completed_or_failed(-1) };
        let later = spawn with g.limit { completed_or_failed(2) };
        let release = spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(100));
            g.token.cancel()
        };
        let outcomes = await baml.future.all_settled([failed, later]);
        let values = outcomes.map((outcome) -> {
            match (outcome) {
                borrow success: baml.future.Success<int> => success.value.to_string(),
                borrow failure: baml.future.Failure<LookupFailed> => failure.error.key,
                borrow panic: baml.future.Panicked => baml.sys.panic("unexpected panic"),
            }
        });
        assert.equal(values, ["-1", "2"]);
        await release;
    }
}

test "all_settled returns every typed error in input order" {
    scope {
        let failed = spawn { completed_or_failed(-1) };
        let second = spawn { completed_or_failed(-2) };
        let outcomes = await baml.future.all_settled([failed, second]);
        let errors = outcomes.map((outcome) -> {
            match (outcome) {
                borrow failure: baml.future.Failure<LookupFailed> => failure.error.key,
                _ => baml.sys.panic("expected failure"),
            }
        });
        assert.equal(errors, ["-1", "-2"]);
    }
}

test "explicit cancellation cascades to attached children but not detached children" {
    let attached_ch = baml.sync.Channel.unbounded<int>();
    let detached_ch = baml.sync.Channel.unbounded<int>();
    let started_ch = baml.sync.Channel.unbounded<bool>();
    let detached_token = baml.spawn.CancelToken.new();
    let attached_tx = attached_ch.sender();
    let detached_tx = detached_ch.sender();
    let started_tx1 = started_ch.sender();
    let started_tx2 = started_ch.sender();
    let child_detached_token = detached_token.clone();
    scope {
        let parent = spawn |own attached_tx, own detached_tx, own started_tx1, own started_tx2, own child_detached_token| {
            global_spawn |own detached_tx, own started_tx1| with baml.spawn.Root.new(), child_detached_token {
                started_tx1.send(true);
                let outcome = {
                    baml.sys.sleep(baml.time.Duration.from_seconds(60n));
                    2
                } catch (e) {
                    baml.panics.Cancelled => -2,
                };
                detached_tx.send(outcome);
            };
            scope {
                let child = spawn |own attached_tx, own started_tx2| {
                    started_tx2.send(true);
                    let outcome = {
                        baml.sys.sleep(baml.time.Duration.from_seconds(60n));
                        1
                    } catch (e) {
                        baml.panics.Cancelled => -1,
                    };
                    attached_tx.send(outcome);
                };
                await child;
            }
        };
        let _ = started_ch.recv();
        let _ = started_ch.recv();
        parent.cancel();
        let _ = (await parent) catch (e) { baml.panics.Cancelled => null };
        assert.equal(attached_ch.recv(), -1);
        assert.equal(detached_token.is_cancelled(), false);
        assert.equal(detached_token.cancel(), 1);
        assert.equal(detached_ch.recv(), -2);
    }
}

test "successful parent completion leaves its child running" {
    let g = gate();
    defer { g.token.cancel(); }
    let child_ch = baml.sync.Channel.unbounded<int>();
    let child_tx = child_ch.sender();
    let child_limit = g.limit.clone();
    scope {
        let parent = spawn |own child_tx, own child_limit| {
            global_spawn |own child_tx| with child_limit {
                child_tx.send(42);
            };
            "parent done"
        };
        assert.equal(await parent, "parent done");
        assert.equal(g.limit.queued_count(), 1);
        g.token.cancel();
        assert.equal(child_ch.recv(), 42);
    }
}

test "a wrapper runs around the task and passes its value through" {
    let traced = Traced {};
    scope {
        let f = spawn "traced read" with traced { simulate_read("notes.md", 1) };
        assert.equal(await f, "contents of notes.md");
    }
}

test "a fallback replaces an error with its value" {
    assert.equal(read_or_empty("no/such/file.md"), "");
}

test "a fallback does not catch cancellation" {
    let started = baml.sync.Mutex.new(false);
    let empty = Fallback { value: "" };
    scope {
        let f = spawn with empty {
            started.with((flag) -> { flag = true; });
            baml.sys.sleep(baml.time.Duration.from_seconds(60n));
            "finished"
        };
        // Cancel once the body is running inside the fallback's wrapper.
        while (!started.with((flag) -> { flag })) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        }
        f.cancel();
        let value = (await f) catch (e) {
            baml.panics.Cancelled => "cancelled",
        };
        assert.equal(value, "cancelled");
    }
}

test "cancelling a pool's token cancels its running and waiting tasks" {
    let pool = ProviderPool {
        limit: baml.sync.Semaphore.new(1),
        token: baml.spawn.CancelToken.new(),
    };
    scope {
        let running = spawn with pool {
            baml.sys.sleep(baml.time.Duration.from_seconds(60n));
            "finished"
        };
        let waiting = spawn with pool { "not started" };
        assert.equal(pool.limit.queued_count(), 1);
        pool.token.cancel();
        let outcomes: string[] = [];
        for (own f in [running, waiting]) {
            outcomes.push((await f) catch (e) {
                baml.panics.Cancelled => "cancelled",
            });
        }
        assert.equal(outcomes, ["cancelled", "cancelled"]);
    }
}

test "a retry loop that rethrows cancellation stops when cancelled" {
    scope {
        let f = spawn { read_when_available("no/such/file.md") };
        baml.sys.sleep(baml.time.Duration.from_milliseconds(120));
        f.cancel();
        let outcome = (await f) catch (e) {
            baml.panics.Cancelled => "cancelled",
        };
        assert.equal(outcome, "cancelled");
    }
}

test "all cancels remaining inputs before rethrowing" {
    let g = gate();
    defer { g.token.cancel(); }
    let later_started = baml.sync.Mutex.new(false);
    scope {
        let failed = spawn { completed_or_failed(-1) };
        let later = spawn with g.limit {
            later_started.with((flag) -> { flag = true; });
            completed_or_failed(2)
        };
        let message = {
            await baml.future.all([failed, later]);
            "unexpected success"
        } catch (e) { LookupFailed => e.key };
        assert.equal(message, "-1");
        // Release the gate; because `all` cancelled `later`, its body never runs.
        g.token.cancel();
        baml.sys.sleep(baml.time.Duration.from_milliseconds(20));
        assert.equal(later_started.with((flag) -> { flag }), false);
    }
}
