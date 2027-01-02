// `scope { ... }`: a block that ends only when every task spawned in it has.
//
// Every test records the order of events in a list. A `Flag` orders what two
// tasks do, so no test depends on how fast a task runs; a task that has to be
// cancelled parks on a long sleep that the test never waits out.
//
// An error that nobody observes is reported by the host and fails the run, so
// a test that leaves a second failed task behind awaits it afterwards.

class ScopeLog { entries: string[] }

class ScopeFlag { set: bool }

function scope_sleep(ms: bigint) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms))
}

function scope_wait_for(flag: ScopeFlag) -> void {
    while (!flag.set) {
        scope_sleep(1n)
    }
}

function scope_fail(message: string) -> int throws string {
    throw message
}

function scope_observe(task: baml.future.Future<int, string>) -> string {
    own value = (await task) catch (e) { string => return e }
    `value:${value}`
}

// ─── The normal end ──────────────────────────────────────────────────────────

function scope_value() -> int {
    own total = scope {
        own a = spawn { 1 }
        own b = spawn { 2 };
        (await a) + (await b)
    }
    total
}
test "a scope is an expression with the value of its block" {
    assert.equal(scope_value(), 3)
}

function scope_waits_for_unawaited_task() -> string[] {
    own log = ScopeLog { entries: [] }
    own gate = ScopeFlag { set: false }
    scope {
        spawn {
            scope_wait_for(gate)
            scope_sleep(10n)
            log.entries.push("task")
        };
        log.entries.push("body")
        gate.set = true
    }
    log.entries.push("after")
    log.entries
}
test "the end of a scope waits for a task nobody awaited" {
    assert.equal(scope_waits_for_unawaited_task(), ["body", "task", "after"])
}

function scope_defers_run_before_the_wait() -> string[] {
    own log = ScopeLog { entries: [] }
    own gate = ScopeFlag { set: false }
    scope {
        defer {
            log.entries.push("defer")
            gate.set = true
        }
        spawn {
            scope_wait_for(gate)
            log.entries.push("task")
        };
        log.entries.push("body")
    }
    log.entries.push("after")
    log.entries
}
test "the defers of a scope run before it waits" {
    assert.equal(scope_defers_run_before_the_wait(), ["body", "defer", "task", "after"])
}

function scope_nested() -> string[] {
    own log = ScopeLog { entries: [] }
    own gate = ScopeFlag { set: false }
    scope {
        spawn {
            scope_wait_for(gate)
            log.entries.push("outer task")
        };
        scope {
            spawn {
                scope_sleep(10n)
                log.entries.push("inner task")
            };
        }
        log.entries.push("inner scope ended")
        gate.set = true
    }
    log.entries.push("outer scope ended")
    log.entries
}
test "a spawn belongs to the innermost scope" {
    assert.equal(
        scope_nested(),
        ["inner task", "inner scope ended", "outer task", "outer scope ended"],
    )
}

function scope_finish(flag: ScopeFlag) -> void {
    scope_sleep(10n)
    flag.set = true
}

function scope_loop() -> bool[] {
    own flags = [1, 2, 3].map((n) -> ScopeFlag { ScopeFlag { set: false } })
    scope {
        for (own flag in flags) {
            spawn { scope_finish(flag) };
        }
    }
    flags.map((flag) -> bool { flag.set })
}
test "a scope waits for every task a loop spawned" {
    assert.equal(scope_loop(), [true, true, true])
}

function scope_nested_code() -> bool[] {
    own flags = [1, 2, 3, 4].map((n) -> ScopeFlag { ScopeFlag { set: false } })
    scope {
        if (flags.length() == 4) {
            spawn { scope_finish(flags[0]) };
        }
        match (flags.length()) {
            4 => {
                spawn { scope_finish(flags[1]) };
            },
            _ => {},
        };
        {
            spawn { scope_finish(flags[2]) };
        }
        own _ = scope_fail("caught") catch (e) {
            string => {
                spawn { scope_finish(flags[3]) };
                0
            }
        }
    }
    flags.map((flag) -> bool { flag.set })
}
test "a spawn in an if, a match, a block or a catch arm belongs to the scope" {
    assert.equal(scope_nested_code(), [true, true, true, true])
}

function scope_closure_task_is_not_waited_for() -> string[] {
    own log = ScopeLog { entries: [] }
    own gate = ScopeFlag { set: false }
    own start = () -> baml.future.Future<int, never> {
        spawn {
            scope_wait_for(gate)
            log.entries.push("task")
            0
        }
    }
    own free = scope {
        own own = spawn { 1 }
        own _ = await own
        start()
    }
    log.entries.push("scope ended")
    gate.set = true
    own _ = await free
    log.entries
}
test "a spawn in a closure does not belong to the scope that calls it" {
    assert.equal(scope_closure_task_is_not_waited_for(), ["scope ended", "task"])
}

// ─── Jumps out of a scope ────────────────────────────────────────────────────

function scope_return_early(log: ScopeLog, gate: ScopeFlag) -> string {
    scope {
        defer {
            log.entries.push("defer")
            gate.set = true
        }
        spawn {
            scope_wait_for(gate)
            log.entries.push("task")
        };
        if (log.entries.length() == 0) {
            return "returned"
        }
    }
    "not returned"
}

function scope_return() -> string[] {
    own log = ScopeLog { entries: [] }
    own outcome = scope_return_early(log, ScopeFlag { set: false })
    log.entries.push(outcome)
    log.entries
}
test "a return out of a scope runs its defers and waits for its tasks" {
    assert.equal(scope_return(), ["defer", "task", "returned"])
}

function scope_break_and_continue() -> string[] {
    own log = ScopeLog { entries: [] }
    for (own i in [1, 2, 3]) {
        scope {
            spawn {
                scope_sleep(10n)
                log.entries.push(`task ${i}`)
            };
            if (i == 1) {
                continue
            }
            if (i == 2) {
                break
            }
            log.entries.push("unreachable")
        }
        log.entries.push("unreachable")
    }
    log.entries.push("after")
    log.entries
}
test "break and continue out of a scope wait for its tasks" {
    assert.equal(scope_break_and_continue(), ["task 1", "task 2", "after"])
}

// ─── A task that fails ───────────────────────────────────────────────────────

function scope_unawaited_failure() -> string[] {
    own log = ScopeLog { entries: [] }
    own started = ScopeFlag { set: false };
    {
        scope {
            spawn { scope_fail("boom") };
            spawn {
                started.set = true
                defer {
                    scope_sleep(20n)
                    log.entries.push("sibling cleanup")
                }
                scope_sleep(60000n)
                log.entries.push("unreachable")
            };
            scope_wait_for(started)
            log.entries.push("body")
        }
        log.entries.push("unreachable")
    } catch (e) {
        string => { log.entries.push(e) }
    }
    log.entries
}
test "the error of an unawaited task comes out at the end, after its siblings were cancelled" {
    assert.equal(scope_unawaited_failure(), ["body", "sibling cleanup", "boom"])
}

function scope_first_failure_in_spawn_order() -> string[] {
    own tasks: baml.future.Future<int, string>[] = []
    own gate = ScopeFlag { set: false }
    own thrown = scope {
        own late = spawn {
            scope_wait_for(gate)
            scope_fail("spawned first")
        }
        own early = spawn {
            defer { gate.set = true }
            scope_fail("failed first")
        }
        tasks.push(late)
        tasks.push(early)
        "nothing"
    } catch (e) { string => e };
    [thrown, scope_observe(tasks[1])]
}
test "of several failed tasks the one spawned first throws" {
    assert.equal(scope_first_failure_in_spawn_order(), ["spawned first", "failed first"])
}

function scope_awaited_failure() -> string {
    own seen = scope {
        own task = spawn { scope_fail("boom") }
        scope_observe(task)
    } catch (e) { string => `thrown again: ${e}` }
    seen
}
test "an error that an await already threw does not come out again" {
    assert.equal(scope_awaited_failure(), "boom")
}

function scope_failure_keeps_the_assigned_variable() -> int {
    own x = 1
    {
        x = scope {
            spawn { scope_fail("boom") };
            2
        }
    } catch (e) { string => {} }
    x
}
test "a scope that throws at its end has no value" {
    assert.equal(scope_failure_keeps_the_assigned_variable(), 1)
}

function scope_panicked_task() -> string {
    scope {
        spawn { baml.sys.panic("boom") };
        "no panic"
    } catch (e) {
        own panic: baml.panics.UserPanic => `panic: ${panic.message}`,
    }
}
test "the panic of an unawaited task comes out at the end" {
    assert.equal(scope_panicked_task(), "panic: boom")
}

// ─── Leaving by an error, a panic or a cancellation ──────────────────────────

function scope_error_with_running_task() -> string[] {
    own log = ScopeLog { entries: [] }
    own started = ScopeFlag { set: false };
    {
        scope {
            defer { log.entries.push("defer") }
            spawn {
                started.set = true
                defer {
                    scope_sleep(20n)
                    log.entries.push("task cleanup")
                }
                scope_sleep(60000n)
                log.entries.push("unreachable")
            };
            scope_wait_for(started)
            own _ = scope_fail("body")
        }
    } catch (e) {
        string => { log.entries.push(e) }
    }
    log.entries
}
test "an error out of a scope cancels its tasks and waits for them" {
    // The task is cancelled after the defers ran.
    assert.equal(scope_error_with_running_task(), ["defer", "task cleanup", "body"])
}

function scope_original_error_wins() -> string[] {
    own started = ScopeFlag { set: false }
    own tasks: baml.future.Future<int, string>[] = []
    own thrown = scope {
        tasks.push(spawn {
            started.set = true;
            { scope_sleep(60000n); 0 } catch (e) {
                baml.panics.Cancelled => scope_fail("task")
            }
        })
        scope_wait_for(started)
        own _ = scope_fail("body")
        "nothing"
    } catch (e) { string => e };
    [thrown, scope_observe(tasks[0])]
}
test "the error that left the scope wins over the errors of the tasks it cancelled" {
    assert.equal(scope_original_error_wins(), ["body", "task"])
}

function scope_panic_with_running_task() -> string[] {
    own log = ScopeLog { entries: [] }
    own started = ScopeFlag { set: false };
    {
        scope {
            spawn {
                started.set = true
                defer { log.entries.push("task cleanup") }
                scope_sleep(60000n)
            };
            scope_wait_for(started)
            baml.sys.panic("boom")
        }
    } catch (e) {
        own panic: baml.panics.UserPanic => { log.entries.push(panic.message) }
    }
    log.entries
}
test "a panic out of a scope cancels its tasks and waits for them" {
    assert.equal(scope_panic_with_running_task(), ["task cleanup", "boom"])
}

function scope_cancelled_while_waiting() -> string[] {
    own log = ScopeLog { entries: [] }
    own started = ScopeFlag { set: false }
    own parent = spawn {
        defer { log.entries.push("parent cleanup") }
        scope {
            spawn {
                started.set = true
                defer {
                    scope_sleep(30n)
                    log.entries.push("child cleanup")
                }
                scope_sleep(60000n)
                log.entries.push("unreachable")
            };
        }
        log.entries.push("unreachable")
        0
    }
    scope_wait_for(started)
    // Long enough for the parent to be waiting at the end of its scope.
    scope_sleep(10n)
    own _ = parent.cancel()
    own outcome = (await parent) catch (e) { baml.panics.Cancelled => -1 }
    log.entries.push(`outcome:${outcome}`)
    log.entries
}
test "a cancelled task still waits for the children of its scope" {
    assert.equal(scope_cancelled_while_waiting(), ["child cleanup", "parent cleanup", "outcome:-1"])
}

function scope_cancelled_with_a_root_child() -> string[] {
    own log = ScopeLog { entries: [] }
    own started = ScopeFlag { set: false }
    own parent = spawn {
        scope {
            spawn with baml.spawn.Root.new() {
                started.set = true
                defer { log.entries.push("child cleanup") }
                scope_sleep(60000n)
            };
        }
        0
    }
    scope_wait_for(started)
    own _ = parent.cancel()
    own outcome = (await parent) catch (e) { baml.panics.Cancelled => -1 }
    log.entries.push(`outcome:${outcome}`)
    log.entries
}
test "a Root task does not outlive its scope either" {
    assert.equal(scope_cancelled_with_a_root_child(), ["child cleanup", "outcome:-1"])
}

function scope_in_a_defer() -> string[] {
    own log = ScopeLog { entries: [] }
    own started = ScopeFlag { set: false }
    own parent = spawn {
        started.set = true
        defer {
            scope {
                spawn {
                    scope_sleep(20n)
                    log.entries.push("cleanup task")
                };
            }
            log.entries.push("defer")
        }
        scope_sleep(60000n)
        0
    }
    scope_wait_for(started)
    own _ = parent.cancel()
    own outcome = (await parent) catch (e) { baml.panics.Cancelled => -1 }
    log.entries.push(`outcome:${outcome}`)
    log.entries
}
test "a scope in a defer of a cancelled task runs to its end" {
    assert.equal(scope_in_a_defer(), ["cleanup task", "defer", "outcome:-1"])
}

function scope_with_modifiers() -> int[] {
    own token = baml.spawn.CancelToken.new()
    own started = ScopeFlag { set: false }
    scope {
        own slow = spawn "slow" with token {
            started.set = true
            scope_sleep(60000n)
            1
        }
        scope_wait_for(started)
        own _ = token.cancel()
        // Awaited or not, a cancelled task is no failure at the end.
        spawn with token { 2 };
        own seen = (await slow) catch (e) { baml.panics.Cancelled => -1 };
        [seen]
    }
}
test "with modifiers work inside a scope, and a cancelled task does not fail it" {
    assert.equal(scope_with_modifiers(), [-1])
}

class ScopeRes {
    log: string[],

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.push("drop");
        }
    }
}

function scope_failure_beside_a_res(log: string[]) -> void {
    own _res = ScopeRes { log: log };
    own started = ScopeFlag { set: false };
    scope {
        spawn {
            defer {
                baml.sys.collect_garbage();
                baml.sys.collect_garbage();
                scope_sleep(50n);
                log.push("task cleaned up");
            }
            started.set = true;
            scope_sleep(60000n);
        };
        scope_wait_for(started);
        throw "failed";
    }
}
test "an object around a failing scope lives until the scope's tasks are over" {
    own log: string[] = [];
    scope_failure_beside_a_res(log) catch (_) { _ => null };
    assert.equal(log[0], "task cleaned up")
}

test "a scope without a value renders nothing in a template string" {
    assert.equal(`a${scope { own _x = 1; }}b`, "ab");
    assert.equal(`a${scope { 1 }}b`, "a1b")
}

// ─── `scope` as a name ───────────────────────────────────────────────────────

class ScopeNamed { scope: int }

function scope_as_a_name(scope: int) -> int {
    own named = ScopeNamed { scope: scope }
    own twice = (scope: int) -> int { scope * 2 }
    if (scope == named.scope) {
        twice(scope) + named.scope
    } else {
        0
    }
}
test "scope is still an ordinary name" {
    assert.equal(scope_as_a_name(2), 6)
}
