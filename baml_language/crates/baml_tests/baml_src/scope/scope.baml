// `scope { ... }`: a block that ends only when every task spawned in it has.
//
// Every test records the order of events in a list. A `Flag` orders what two
// tasks do, so no test depends on how fast a task runs; a task that has to be
// cancelled parks on a long sleep that the test never waits out.
//
// An error that nobody observes is reported by the host and fails the run, so
// a test that leaves a second failed task behind awaits it afterwards.

class ScopeLog {
    entries: baml.sync.Mutex<string[]>

    implements baml.Clone {}

    function new() -> ScopeLog {
        ScopeLog { entries: baml.sync.Mutex.new<string[]>([]) }
    }

    function push(self, entry: string) -> void {
        self.entries.with((es) -> {
        es.push(entry);
        })
    }

    function len(self) -> int {
        self.entries.with((es) -> {
        es.length()
        })
    }

    function take(self) -> string[] {
        self.entries.with((es) -> {
        es.take_all()
        })
    }
}

class ScopeFlag {
    set: baml.sync.Mutex<bool>

    implements baml.Clone {}

    function new() -> ScopeFlag {
        ScopeFlag { set: baml.sync.Mutex.new(false) }
    }

    function is_set(self) -> bool {
        self.set.with((s) -> {
        s
        })
    }

    function mark(self) -> void {
        self.set.with((s) -> {
        s = true
        })
    }
}

function scope_sleep(ms: bigint) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms))
}

function scope_wait_for(flag: ScopeFlag) -> void {
    while (!flag.is_set()) {
        scope_sleep(1n)
    }
}

function scope_fail(message: string) -> int throws string {
    throw message
}

function scope_observe(own task: baml.future.Future<int, string>) -> string {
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
    own log = ScopeLog.new()
    own gate = ScopeFlag.new()
    scope {
        spawn {
            scope_wait_for(gate)
            scope_sleep(10n)
            log.push("task")
        };
        log.push("body")
        gate.mark()
    }
    log.push("after")
    log.take()
}
test "the end of a scope waits for a task nobody awaited" {
    assert.equal(scope_waits_for_unawaited_task(), ["body", "task", "after"])
}

function scope_defers_run_before_the_wait() -> string[] {
    own log = ScopeLog.new()
    own gate = ScopeFlag.new()
    scope {
        defer {
            log.push("defer")
            gate.mark()
        }
        spawn {
            scope_wait_for(gate)
            log.push("task")
        };
        log.push("body")
    }
    log.push("after")
    log.take()
}
test "the defers of a scope run before it waits" {
    assert.equal(scope_defers_run_before_the_wait(), ["body", "defer", "task", "after"])
}

function scope_nested() -> string[] {
    own log = ScopeLog.new()
    own gate = ScopeFlag.new()
    scope {
        spawn {
            scope_wait_for(gate)
            log.push("outer task")
        };
        scope {
            spawn {
                scope_sleep(10n)
                log.push("inner task")
            };
        }
        log.push("inner scope ended")
        gate.mark()
    }
    log.push("outer scope ended")
    log.take()
}
test "a spawn belongs to the innermost scope" {
    assert.equal(
        scope_nested(),
        ["inner task", "inner scope ended", "outer task", "outer scope ended"],
    )
}

function scope_finish(flag: ScopeFlag) -> void {
    scope_sleep(10n)
    flag.mark()
}

function scope_loop() -> bool[] {
    own flags = [1, 2, 3].map((n) -> ScopeFlag { ScopeFlag.new() })
    scope {
        for (own i = 0; i < flags.length(); i += 1) {
            own idx = i;
            spawn { scope_finish(flags[idx]) };
        }
    }
    flags.map((flag) -> bool { flag.is_set() })
}
test "a scope waits for every task a loop spawned" {
    assert.equal(scope_loop(), [true, true, true])
}

function scope_nested_code() -> bool[] {
    own flags = [1, 2, 3, 4].map((n) -> ScopeFlag { ScopeFlag.new() })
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
    flags.map((flag) -> bool { flag.is_set() })
}
test "a spawn in an if, a match, a block or a catch arm belongs to the scope" {
    assert.equal(scope_nested_code(), [true, true, true, true])
}

function scope_closure_task_is_not_waited_for() -> string[] {
    own log = ScopeLog.new()
    own gate = ScopeFlag.new()
    own done = ScopeFlag.new()
    borrow start = () -> void {
        own task_log = log.clone();
        own task_gate = gate.clone();
        own task_done = done.clone();
        global_spawn |own task_log, own task_gate, own task_done| {
            scope_wait_for(task_gate)
            task_log.push("task")
            task_done.mark()
        }
    }
    scope {
        own own = spawn { 1 }
        own _ = await own
        start()
    }
    log.push("scope ended")
    gate.mark()
    scope_wait_for(done)
    log.take()
}
test "a spawn in a closure does not belong to the scope that calls it" {
    assert.equal(scope_closure_task_is_not_waited_for(), ["scope ended", "task"])
}

// ─── Jumps out of a scope ────────────────────────────────────────────────────

function scope_return_early(log: ScopeLog, gate: ScopeFlag) -> string {
    scope {
        defer {
            log.push("defer")
            gate.mark()
        }
        spawn {
            scope_wait_for(gate)
            log.push("task")
        };
        if (log.len() == 0) {
            return "returned"
        }
    }
    "not returned"
}

function scope_return() -> string[] {
    own log = ScopeLog.new()
    own outcome = scope_return_early(log, ScopeFlag.new())
    log.push(outcome)
    log.take()
}
test "a return out of a scope runs its defers and waits for its tasks" {
    assert.equal(scope_return(), ["defer", "task", "returned"])
}

function scope_break_and_continue() -> string[] {
    own log = ScopeLog.new()
    for (borrow i in [1, 2, 3]) {
        scope {
            spawn {
                scope_sleep(10n)
                log.push(`task ${i}`)
            };
            if (i == 1) {
                continue
            }
            if (i == 2) {
                break
            }
            log.push("unreachable")
        }
        log.push("unreachable")
    }
    log.push("after")
    log.take()
}
test "break and continue out of a scope wait for its tasks" {
    assert.equal(scope_break_and_continue(), ["task 1", "task 2", "after"])
}

// ─── A task that fails ───────────────────────────────────────────────────────

function scope_unawaited_failure() -> string[] {
    own log = ScopeLog.new()
    own started = ScopeFlag.new();
    {
        scope {
            spawn { scope_fail("boom") };
            spawn {
                started.mark()
                defer {
                    scope_sleep(20n)
                    log.push("sibling cleanup")
                }
                scope_sleep(60000n)
                log.push("unreachable")
            };
            scope_wait_for(started)
            log.push("body")
        }
        log.push("unreachable")
    } catch (e) {
        string => { log.push(e) }
    }
    log.take()
}
test "the error of an unawaited task comes out at the end, after its siblings were cancelled" {
    assert.equal(scope_unawaited_failure(), ["body", "sibling cleanup", "boom"])
}

function scope_first_failure_in_spawn_order() -> string[] {
    own tasks: baml.future.Future<int, string>[] = []
    own gate = ScopeFlag.new()
    own thrown = scope {
        own late = spawn {
            scope_wait_for(gate)
            scope_fail("spawned first")
        }
        own early = spawn {
            defer { gate.mark() }
            scope_fail("failed first")
        }
        tasks.push(own late)
        tasks.push(own early)
        "nothing"
    } catch (e) { string => e };
    [thrown, scope_observe(tasks.remove_at(1) ?? baml.sys.panic("missing task"))]
}
test "of several failed tasks the one spawned first throws" {
    assert.equal(scope_first_failure_in_spawn_order(), ["spawned first", "failed first"])
}

function scope_awaited_failure() -> string {
    own seen = scope {
        own task = spawn { scope_fail("boom") }
        scope_observe(own task)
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
        borrow panic: baml.panics.UserPanic => `panic: ${panic.message}`,
    }
}
test "the panic of an unawaited task comes out at the end" {
    assert.equal(scope_panicked_task(), "panic: boom")
}

// ─── Leaving by an error, a panic or a cancellation ──────────────────────────

function scope_error_with_running_task() -> string[] {
    own log = ScopeLog.new()
    own started = ScopeFlag.new();
    {
        scope {
            defer { log.push("defer") }
            spawn {
                started.mark()
                defer {
                    scope_sleep(20n)
                    log.push("task cleanup")
                }
                scope_sleep(60000n)
                log.push("unreachable")
            };
            scope_wait_for(started)
            own _ = scope_fail("body")
        }
    } catch (e) {
        string => { log.push(e) }
    }
    log.take()
}
test "an error out of a scope cancels its tasks and waits for them" {
    // The task is cancelled after the defers ran.
    assert.equal(scope_error_with_running_task(), ["defer", "task cleanup", "body"])
}

function scope_original_error_wins() -> string[] {
    own started = ScopeFlag.new()
    own tasks: baml.future.Future<int, string>[] = []
    own thrown = scope {
        tasks.push(spawn {
            started.mark();
            { scope_sleep(60000n); 0 } catch (e) {
                baml.panics.Cancelled => scope_fail("task")
            }
        })
        scope_wait_for(started)
        own _ = scope_fail("body")
        "nothing"
    } catch (e) { string => e };
    [thrown, scope_observe(tasks.remove_at(0) ?? baml.sys.panic("missing task"))]
}
test "the error that left the scope wins over the errors of the tasks it cancelled" {
    assert.equal(scope_original_error_wins(), ["body", "task"])
}

function scope_panic_with_running_task() -> string[] {
    own log = ScopeLog.new()
    own started = ScopeFlag.new();
    {
        scope {
            spawn {
                started.mark()
                defer { log.push("task cleanup") }
                scope_sleep(60000n)
            };
            scope_wait_for(started)
            baml.sys.panic("boom")
        }
    } catch (e) {
        borrow panic: baml.panics.UserPanic => { log.push(panic.message) }
    }
    log.take()
}
test "a panic out of a scope cancels its tasks and waits for them" {
    assert.equal(scope_panic_with_running_task(), ["task cleanup", "boom"])
}

function scope_cancelled_while_waiting() -> string[] {
    own log = ScopeLog.new()
    own started = ScopeFlag.new()
    scope {
        own parent = spawn {
            defer { log.push("parent cleanup") }
            scope {
                spawn {
                    started.mark()
                    defer {
                        scope_sleep(30n)
                        log.push("child cleanup")
                    }
                    scope_sleep(60000n)
                    log.push("unreachable")
                };
            }
            log.push("unreachable")
            0
        }
        scope_wait_for(started)
        // Long enough for the parent to be waiting at the end of its scope.
        scope_sleep(10n)
        own _ = parent.cancel()
        own outcome = (await parent) catch (e) { baml.panics.Cancelled => -1 }
        log.push(`outcome:${outcome}`)
    }
    log.take()
}
test "a cancelled task still waits for the children of its scope" {
    assert.equal(scope_cancelled_while_waiting(), ["child cleanup", "parent cleanup", "outcome:-1"])
}

function scope_cancelled_with_a_root_child() -> string[] {
    own log = ScopeLog.new()
    own started = ScopeFlag.new()
    scope {
        own parent = spawn {
            scope {
                spawn with baml.spawn.Root.new() {
                    started.mark()
                    defer { log.push("child cleanup") }
                    scope_sleep(60000n)
                };
            }
            0
        }
        scope_wait_for(started)
        own _ = parent.cancel()
        own outcome = (await parent) catch (e) { baml.panics.Cancelled => -1 }
        log.push(`outcome:${outcome}`)
    }
    log.take()
}
test "a Root task does not outlive its scope either" {
    assert.equal(scope_cancelled_with_a_root_child(), ["child cleanup", "outcome:-1"])
}

function scope_in_a_defer() -> string[] {
    own log = ScopeLog.new()
    own started = ScopeFlag.new()
    scope {
        own parent = spawn {
            started.mark()
            defer {
                scope {
                    spawn {
                        scope_sleep(20n)
                        log.push("cleanup task")
                    };
                }
                log.push("defer")
            }
            scope_sleep(60000n)
            0
        }
        scope_wait_for(started)
        own _ = parent.cancel()
        own outcome = (await parent) catch (e) { baml.panics.Cancelled => -1 }
        log.push(`outcome:${outcome}`)
    }
    log.take()
}
test "a scope in a defer of a cancelled task runs to its end" {
    assert.equal(scope_in_a_defer(), ["cleanup task", "defer", "outcome:-1"])
}

function scope_with_modifiers() -> int[] {
    own token = baml.spawn.CancelToken.new()
    own started = ScopeFlag.new()
    scope {
        own slow = spawn "slow" with token {
            started.mark()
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
