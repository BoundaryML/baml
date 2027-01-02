// Cancellation unwinds (BEP-034 cancellation; BEP-040 prerequisite). A
// cancelled task receives `baml.panics.Cancelled` as a throw at its next
// checkpoint — an IO call such as `sleep`, or an `await` — so its body
// unwinds: `defer` bodies run, innermost first, and a `catch` may handle it.
// Catching does not un-cancel the task: every later checkpoint throws again,
// except inside a `defer` body, which runs shielded so cleanup may itself
// sleep, spawn, and await; a task spawned from a shield gets a fresh token.
// The task settles its future: Cancelled once it unwinds, Ready with its value
// if it handled the panic and completed or had no checkpoint left.
//
// Each body marks itself started, then parks on a long sleep the test never
// waits out; the spawner cancels once the body has started, since a task
// cancelled before it starts never runs at all.

class Log { mut entries: string[] }

class Flag { mut set: bool }

function sleep_ms(ms: bigint) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms))
}

function log_push(log: baml.sync.Mutex<Log>, entry: string) -> void {
    log.with((g) -> {g.entries.push(entry);
    })
}

function log_take(log: baml.sync.Mutex<Log>) -> string[] {
    log.with((g) -> {g.entries.take_all()
    })
}

function flag_set(flag: baml.sync.Mutex<Flag>) -> void {
    flag.with((g) -> {g.set = true
    })
}

// Wait until a task sets `flag`. A task that set it is running, so a
// cancellation from here on reaches it at its next checkpoint.
function wait_until_set(flag: baml.sync.Mutex<Flag>) -> void {
    while (true) {
        if (flag.with((g) -> { g.set })) {
            return
        }
        sleep_ms(1n)
    }
}

function cancelled_body_runs_defer() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            defer { log_push(log, "cleanup") }
            log_push(log, "start")
            sleep_ms(5000n)
            log_push(log, "end")
            0
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "a cancelled body runs its defer and the future settles cancelled" {
    assert.equal(cancelled_body_runs_defer(), ["start", "cleanup", "outcome:-1"])
}

function nested_defers_unwind_innermost_first() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    scope {
        own f = spawn with tok {
            flag_set(started)
            defer { log_push(log, "outer") }
            {
                defer { log_push(log, "inner") }
                sleep_ms(5000n)
            }
            0
        }
        wait_until_set(started)
        own _ = tok.cancel()
        own _ = (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_take(log)
}
test "nested defers unwind innermost first on cancellation" {
    assert.equal(nested_defers_unwind_innermost_first(), ["inner", "outer"])
}

function defer_that_suspends_completes() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            defer {
                sleep_ms(30n)
                own v = scope {
                    own inner = spawn { 7 }
                    await inner
                }
                log_push(log, `cleanup:${v}`)
            }
            sleep_ms(5000n)
            0
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "a defer body may suspend during cancellation and completes" {
    assert.equal(defer_that_suspends_completes(), ["cleanup:7", "outcome:-1"])
}

function body_catching_cancelled_settles_ready() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            own v = { sleep_ms(5000n); 1 } catch (e) { baml.panics.Cancelled => 42 }
            log_push(log, "after catch")
            v
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "a body that catches Cancelled settles ready with its value" {
    assert.equal(body_catching_cancelled_settles_ready(), ["after catch", "outcome:42"])
}

function cancelled_at_an_await_runs_defer() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            defer { log_push(log, "cleanup") }
            scope {
                own never = spawn { sleep_ms(5000n); 1 }
                await never
            }
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "a body cancelled while awaiting runs its defer" {
    assert.equal(cancelled_at_an_await_runs_defer(), ["cleanup", "outcome:-1"])
}

function future_state_after_cancel_unwind() -> baml.future.State {
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    scope {
        own f = spawn with tok {
            flag_set(started)
            defer { own _ = 1 }
            sleep_ms(5000n)
            0
        }
        wait_until_set(started)
        own _ = tok.cancel()
        while (!f.is_settled()) {
            sleep_ms(1n)
        }
        own st = f.state()
        own _ = (await f) catch (e) { baml.panics.Cancelled => -1 }
        st
    }
}
test "an uncaught cancellation still settles the future cancelled" {
    assert.equal(future_state_after_cancel_unwind(), baml.future.State.Cancelled)
}

function cancelled_in_race_runs_defer() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            defer { log_push(log, "cleanup") }
            scope {
                own a = spawn { sleep_ms(5000n); 1 }
                own b = spawn { sleep_ms(5000n); 2 }
                await baml.future.race([a, b])
            }
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "a body cancelled while racing futures runs its defer" {
    assert.equal(cancelled_in_race_runs_defer(), ["cleanup", "outcome:-1"])
}

// ─── Repeated delivery, scoped shields ───────────────────────────────────────

// Catching `Cancelled` does not un-cancel the task: the next checkpoint
// outside a shield throws again.
function catch_then_next_checkpoint_throws_again() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            { sleep_ms(5000n) } catch (e) { baml.panics.Cancelled => { log_push(log, "caught") } }
            log_push(log, "between")
            sleep_ms(5000n)
            log_push(log, "unreachable")
            0
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "catching Cancelled does not un-cancel: the next checkpoint throws again" {
    assert.equal(catch_then_next_checkpoint_throws_again(), ["caught", "between", "outcome:-1"])
}

// A `catch` arm is not shielded (a checkpoint inside it throws), a `defer`
// body is.
function catch_arm_unshielded_defer_shielded() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            defer {
                sleep_ms(20n)
                log_push(log, "defer slept")
            }
            { sleep_ms(5000n) } catch (e) {
                baml.panics.Cancelled => {
                    { sleep_ms(20n); log_push(log, "arm slept") } catch (e2) {
                        baml.panics.Cancelled => { log_push(log, "arm re-cancelled") }
                    }
                }
            }
            0
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "a catch arm is not shielded, a defer body is" {
    assert.equal(catch_arm_unshielded_defer_shielded(), ["arm re-cancelled", "defer slept", "outcome:0"])
}

// Cleanup may delegate: a task spawned from a shield gets a fresh token, so
// it is not born cancelled, and its future is awaited to completion.
function shielded_cleanup_delegates() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            defer {
                own v = scope {
                    own child = spawn { sleep_ms(30n); 7 }
                    (await child) catch (e) { baml.panics.Cancelled => -7 }
                }
                log_push(log, `cleanup:${v}`)
            }
            sleep_ms(5000n)
            0
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "a task spawned from a shielded defer is not born cancelled" {
    assert.equal(shielded_cleanup_delegates(), ["cleanup:7", "outcome:-1"])
}

// The shield reaches a callee through the call itself: as the last statement
// of the defer body, the call continues to a block outside the body, and the
// callee's checkpoint must still be shielded.
function push_after_sleep(log: baml.sync.Mutex<Log>, entry: string) -> void {
    sleep_ms(20n)
    log_push(log, entry);
}

function callee_is_shielded_through_its_caller() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            defer { push_after_sleep(log, "cleanup") }
            sleep_ms(5000n)
            0
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "a callee is shielded through the defer body that calls it, even as its last statement" {
    assert.equal(callee_is_shielded_through_its_caller(), ["cleanup", "outcome:-1"])
}

// Nested defers nest their shields; a throw out of a defer body leaves its
// shield, so the enclosing defer is still shielded and the code after it is
// not.
function nested_shields_and_a_throwing_defer() -> string[] {
    own log = baml.sync.Mutex.new(Log { entries: [] })
    own tok = baml.spawn.CancelToken.new()
    own started = baml.sync.Mutex.new(Flag { set: false })
    own outcome = scope {
        own f = spawn with tok {
            flag_set(started)
            defer {
                sleep_ms(10n)
                log_push(log, "outer")
            }
            {
                defer {
                    { sleep_ms(10n); throw "from inner" } catch (e) { string => { log_push(log, `inner:${e}`) } }
                    sleep_ms(10n)
                    log_push(log, "inner done")
                }
                sleep_ms(5000n)
            }
            0
        }
        wait_until_set(started)
        own _ = tok.cancel()
        (await f) catch (e) { baml.panics.Cancelled => -1 }
    }
    log_push(log, `outcome:${outcome}`)
    log_take(log)
}
test "nested defers nest their shields and a throw leaves only its own" {
    assert.equal(nested_shields_and_a_throwing_defer(), ["inner:from inner", "inner done", "outer", "outcome:-1"])
}

// ─── The task settles its future ─────────────────────────────────────────────

// `f.cancel()` fires the token; the state stays Pending until the task
// observes it, then reflects how the task ended.
function cancel_then_state_is_pending_until_observed() -> baml.future.State[] {
    own started = baml.sync.Mutex.new(Flag { set: false })
    scope {
        own f = spawn { flag_set(started); sleep_ms(5000n); 0 }
        wait_until_set(started)
        own _ = f.cancel()
        own before = f.state()
        while (!f.is_settled()) {
            sleep_ms(1n)
        }
        own after = f.state()
        own _ = (await f) catch (e) { baml.panics.Cancelled => -1 }
        own states = [before, after]
        states
    }
}
test "cancel fires the token and the task settles the future" {
    assert.equal(
        cancel_then_state_is_pending_until_observed(),
        [baml.future.State.Pending, baml.future.State.Cancelled],
    )
}

// A task with no checkpoint left when the token fires runs to completion,
// and its value stands. Whether `cancel()` still finds the future pending
// depends on scheduling; the value does not.
function cancel_after_last_checkpoint_completes() -> string {
    own past_last_checkpoint = baml.sync.Mutex.new(Flag { set: false })
    scope {
        own f = spawn { sleep_ms(20n); flag_set(past_last_checkpoint); 42 }
        wait_until_set(past_last_checkpoint)
        own _ = f.cancel()
        while (!f.is_settled()) {
            sleep_ms(1n)
        }
        own is_ready = f.state() == baml.future.State.Ready
        own v = (await f) catch (e) { baml.panics.Cancelled => -1 }
        `${v}:${is_ready}`
    }
}
test "a task cancelled after its last checkpoint completes with its value" {
    assert.equal(cancel_after_last_checkpoint_completes(), "42:true")
}
