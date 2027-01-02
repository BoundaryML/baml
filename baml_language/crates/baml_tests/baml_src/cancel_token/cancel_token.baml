// A `CancelToken` as a spawn modifier — `spawn ... with tok` (BEP-040).
//
// Helpers are top-level functions (test-block locals hit the known
// local-boxing VM bug; see cancel_cascade/cancel_cascade.baml).
//
// Only deterministic, `await`-based assertions live here: a cancelled task
// settles its own future once it unwinds, so reading `f.state()` right after
// `tok.cancel()` would race it. `await` blocks until the future settles, so
// its outcome is deterministic.

// Awaiting a token-cancelled spawn re-throws `Cancelled`, which is catchable.
function await_token_cancelled_catches() -> int {
    own tok = baml.spawn.CancelToken.new();
    scope {
        own f = spawn with tok {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n));
            42
        };
        own _ = tok.cancel();
        (await f) catch (e) { baml.panics.Cancelled => 0 }
    }
}

test "await_token_cancelled_catches" {
    assert.equal(await_token_cancelled_catches(), 0)
}

// An un-fired token leaves the spawn to complete normally — the option must
// not perturb the happy path.
function uncancelled_token_completes() -> int {
    own tok = baml.spawn.CancelToken.new();
    scope {
        own f = spawn with tok { 42 };
        await f
    }
}

test "uncancelled_token_completes" {
    assert.equal(uncancelled_token_completes(), 42)
}

// `CancelToken.cancel()` is synchronous on the token, so `is_cancelled()`
// observes the transition immediately (no future / watcher involved).
function token_is_cancelled_reflects_cancel() -> bool[] {
    own tok = baml.spawn.CancelToken.new();
    own before = tok.is_cancelled();
    own _ = tok.cancel();
    own after = tok.is_cancelled();
    [before, after]
}

test "token_is_cancelled_reflects_cancel" {
    assert.equal(token_is_cancelled_reflects_cancel(), [false, true])
}

// `Root` takes the task out of the parent's cancellation cascade but must not
// break normal completion (that it outlives a cancelled spawner is pinned in
// `spawn_plan`).
function rooted_spawn_completes() -> int {
    scope {
        own f = spawn with baml.spawn.Root.new() { 42 };
        await f
    }
}

test "rooted_spawn_completes" {
    assert.equal(rooted_spawn_completes(), 42)
}

// `CancelToken.any` holds its inputs rather than forwarding them through a
// task, so a composite reports an input's cancellation at once — no watcher
// has to be scheduled first.
function any_reports_an_input_at_once() -> bool[] {
    own a = baml.spawn.CancelToken.new();
    own b = baml.spawn.CancelToken.new();
    own either = baml.spawn.CancelToken.any([a, b]);
    own before = either.is_cancelled();
    own _ = b.cancel();
    [before, either.is_cancelled(), either.cancel() == 0]
}

test "any_reports_an_input_at_once" {
    assert.equal(any_reports_an_input_at_once(), [false, true, true])
}

// Cancelling a composite never reaches its inputs.
function any_cancel_is_one_way() -> bool[] {
    own a = baml.spawn.CancelToken.new();
    own either = baml.spawn.CancelToken.any([a]);
    own _ = either.cancel();
    [either.is_cancelled(), a.is_cancelled()]
}

test "any_cancel_is_one_way" {
    assert.equal(any_cancel_is_one_way(), [true, false])
}

// A composite of a composite fires on the innermost input.
function nested_any_fires_on_an_inner_input() -> bool {
    own inner = baml.spawn.CancelToken.new();
    own outer = baml.spawn.CancelToken.any([
        baml.spawn.CancelToken.any([inner]),
        baml.spawn.CancelToken.new(),
    ]);
    own _ = inner.cancel();
    outer.is_cancelled()
}

test "nested_any_fires_on_an_inner_input" {
    assert.is_true(nested_any_fires_on_an_inner_input())
}

// A spawn linked to a composite is cancelled by any input...
function spawn_with_any_cancelled_by_an_input() -> int {
    own a = baml.spawn.CancelToken.new();
    scope {
        own f = spawn with baml.spawn.CancelToken.any([baml.spawn.CancelToken.new(), a]) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n));
            42
        };
        own _ = a.cancel();
        (await f) catch (e) { baml.panics.Cancelled => 0 }
    }
}

test "spawn_with_any_cancelled_by_an_input" {
    assert.equal(spawn_with_any_cancelled_by_an_input(), 0)
}

// ...and by the composite itself.
function spawn_with_any_cancelled_by_the_composite() -> int {
    own either = baml.spawn.CancelToken.any([baml.spawn.CancelToken.new()]);
    scope {
        own f = spawn with either {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n));
            42
        };
        own _ = either.cancel();
        (await f) catch (e) { baml.panics.Cancelled => 0 }
    }
}

test "spawn_with_any_cancelled_by_the_composite" {
    assert.equal(spawn_with_any_cancelled_by_the_composite(), 0)
}

// A token linked into a task cancels the tasks it spawned too.
function linked_token_reaches_a_descendant() -> int {
    own token = baml.spawn.CancelToken.new();
    own started = baml.sync.Channel.unbounded<int>();
    own child_result = baml.sync.Mutex.new(0);
    scope {
        own res_parent = child_result.clone();
        own parent = spawn |own res_parent| with token {
            scope {
                own child = spawn |own res_parent| {
                    own completed = false;
                    defer {
                        if (!completed) {
                            res_parent.with((v) -> {
                                v = -1;
                            });
                        }
                    }
                    started.send(1);
                    baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n));
                    completed = true;
                    res_parent.with((v) -> {
                        v = 7;
                    });
                    7
                };
                own _ = await child;
            }
            0
        };
        own _ = started.recv();
        own _ = token.cancel();
        own _ = (await parent) catch (e) { baml.panics.Cancelled => -2 };
    }
    child_result.with((v) -> { v })
}

test "linked_token_reaches_a_descendant" {
    assert.equal(linked_token_reaches_a_descendant(), -1)
}

// ...but not a `Root` one, which has no cancellation parent.
function linked_token_skips_a_rooted_descendant() -> int {
    own token = baml.spawn.CancelToken.new();
    own ch = baml.sync.Channel.unbounded<int>();
    own tx = ch.sender();
    scope {
        own parent = spawn |own tx| with token {
            global_spawn |own tx| with baml.spawn.Root.new() {
                own outcome = {
                    baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
                    7
                } catch (e) {
                    baml.panics.Cancelled => -1,
                };
                tx.send(outcome);
            };
            0
        };
        await parent;
    }
    own _ = token.cancel();
    ch.recv()
}

test "linked_token_skips_a_rooted_descendant" {
    assert.equal(linked_token_skips_a_rooted_descendant(), 7)
}

// A task whose token has already fired never starts, whatever gates it: its
// body never runs, not even up to a first checkpoint, so a body with none
// cannot complete, and its `defer` never runs either. Its future settles
// `Cancelled`.
class StartLog {
    mut steps: string[]
}

function never_starts_open() -> string {
    own log = StartLog { steps: [] };
    own token = baml.spawn.CancelToken.new();
    own _ = token.cancel();
    own outcome = scope {
        own f = spawn |mut log.steps| with token {
            defer {
                log.steps.push("defer");
            }
            log.steps.push("body");
            1
        };
        (await f) catch (e) { baml.panics.Cancelled => 0 }
    };
    `${outcome}:${log.steps.join(",")}`
}

test "an_already_cancelled_task_never_starts" {
    assert.equal(never_starts_open(), "0:")
}

// A free slot admits the task at once, and it still never starts; the slot
// goes to the next task.
function never_starts_admitted() -> string {
    own log = StartLog { steps: [] };
    own semaphore = baml.sync.Semaphore.new(1) catch (e) {
        baml.errors.InvalidArgument => baml.sys.panic("positive")
    };
    own token = baml.spawn.CancelToken.new();
    own _ = token.cancel();
    own outcome = scope {
        own f = spawn |mut log.steps| with semaphore, token {
            log.steps.push("body");
            1
        };
        (await f) catch (e) { baml.panics.Cancelled => 0 }
    };
    own next_val = scope {
        own next = spawn with semaphore { 2 };
        await next
    };
    `${outcome}:${log.steps.join(",")}:${next_val}`
}

test "an_already_cancelled_task_never_starts_through_a_free_slot" {
    assert.equal(never_starts_admitted(), "0::2")
}

// A `Root` task drops its spawner's cancellation, not the tokens it is given.
function never_starts_rooted() -> string {
    own log = StartLog { steps: [] };
    own token = baml.spawn.CancelToken.new();
    own _ = token.cancel();
    own outcome = scope {
        own f = spawn |mut log.steps| with baml.spawn.Root.new(), token {
            log.steps.push("body");
            1
        };
        (await f) catch (e) { baml.panics.Cancelled => 0 }
    };
    `${outcome}:${log.steps.join(",")}`
}

test "an_already_cancelled_rooted_task_never_starts" {
    assert.equal(never_starts_rooted(), "0:")
}

// `Root` drops only the spawner's cancellation: a token given beside it still
// cancels the running task.
function rooted_spawn_honors_its_token() -> int {
    own tok = baml.spawn.CancelToken.new();
    scope {
        own f = spawn with tok, baml.spawn.Root.new() {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n));
            42
        };
        own _ = tok.cancel();
        (await f) catch (e) { baml.panics.Cancelled => 0 }
    }
}

test "rooted_spawn_still_honors_its_cancel_token" {
    assert.equal(rooted_spawn_honors_its_token(), 0)
}
