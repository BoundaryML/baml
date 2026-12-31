// `baml.sync.Semaphore`: at most `capacity` holders at once, however a slot is
// taken, and every exit gives it back.

class SyncCounter {
    n: int,
}

class SyncLog {
    entries: string[],
}

class SyncFailed {
    reason: string,
}

function sync_sleep(ms: int) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms))
}

function sync_push(log: SyncLog, entry: string) -> void {
    log.entries.push(entry);
}

function sync_semaphore(capacity: int) -> baml.sync.Semaphore {
    baml.sync.Semaphore.new(capacity) catch (e) {
        baml.errors.InvalidArgument => baml.sys.panic("the capacity is positive"),
    }
}

// Every holder counts itself in while it runs (under `guard`), and the most
// seen running at once is kept.
function sync_semaphore_caps(tasks: int) -> int {
    own sem = sync_semaphore(2);
    own guard = sync_semaphore(1);
    own running = SyncCounter { n: 0 };
    own most = SyncCounter { n: 0 };
    own futures = [];
    own i = 0;
    while (i < tasks) {
        futures.push(spawn {
            sem.with(() -> void {
                guard.with(() -> void {
                    running.n += 1;
                    if (running.n > most.n) {
                        most.n = running.n;
                    }
                });
                sync_sleep(10);
                guard.with(() -> void {
                    running.n -= 1;
                });
            })
        });
        i += 1;
    }
    await baml.future.all(futures);
    most.n
}

test "with lets at most capacity holders run at once" {
    assert.equal(sync_semaphore_caps(8), 2)
}

function sync_permit_release_once() -> int[] {
    own sem = sync_semaphore(2);
    own permit = sem.acquire();
    own held = sem.active_count();
    permit.release();
    permit.release();
    own after = sem.active_count();
    own again = sem.acquire();
    own reacquired = sem.active_count();
    again.release();
    [held, after, reacquired, sem.active_count()]
}

test "a permit releases its slot once" {
    assert.equal(sync_permit_release_once(), [1, 0, 1, 0])
}

function sync_permit_other_task() -> int {
    own sem = sync_semaphore(1);
    own permit = sem.acquire();
    await spawn { permit.release() };
    sem.active_count()
}

test "any task can release a permit" {
    assert.equal(sync_permit_other_task(), 0)
}

// Slots taken by `spawn with` and by `acquire` come from one pool.
function sync_spawn_and_acquire_share() -> string {
    own sem = sync_semaphore(1);
    own log = SyncLog { entries: [] };
    own permit = sem.acquire();
    own queued = spawn with sem { sync_push(log, "spawned") };
    own while_held = `${sem.active_count()}/${sem.queued_count()}`;
    sync_push(log, "held");
    permit.release();
    await queued;
    `${while_held}|${log.entries.join(",")}`
}

test "spawn with and acquire take slots from one pool" {
    assert.equal(sync_spawn_and_acquire_share(), "1/1|held,spawned")
}

function sync_semaphore_cancelled_wait() -> string {
    own sem = sync_semaphore(1);
    own log = SyncLog { entries: [] };
    own permit = sem.acquire();
    own waiter = spawn {
        sem.with(() -> void {
            sync_push(log, "waiter");
        })
    };
    sync_sleep(20);
    own _ = waiter.cancel();
    own _ = (await waiter) catch (e) {
        baml.panics.Cancelled => null,
    };
    permit.release();
    `${sem.active_count()}/${sem.queued_count()}:${log.entries.length()}`
}

test "a semaphore wait cancelled holds nothing and leaves the queue" {
    assert.equal(sync_semaphore_cancelled_wait(), "0/0:0")
}

function sync_semaphore_throw() -> int {
    own sem = sync_semaphore(1);
    sem.with(() -> void throws SyncFailed {
        throw SyncFailed { reason: "boom" }
    }) catch (e) {
        SyncFailed => null
    };
    sem.active_count()
}

test "a throw inside with releases the slot" {
    assert.equal(sync_semaphore_throw(), 0)
}

class SyncPermitHolder {
    permit: baml.sync.Permit?,
}

// A permit nobody releases keeps its slot past its task (any task could still
// release it), until the garbage collector finds nobody can. The task leaves
// the permit in `holder`, so a collection run by another test before the first
// count cannot take it; dropping it from `holder` leaves nobody who can.
function sync_forgotten_permit() -> int[] {
    own sem = sync_semaphore(1);
    own holder = SyncPermitHolder { permit: null };
    own _ = await spawn {
        holder.permit = sem.acquire();
        1
    };
    own before = sem.active_count();
    holder.permit = null;
    baml.sys.collect_garbage();
    [before, sem.active_count()]
}

test "a forgotten permit gives its slot back when collected" {
    assert.equal(sync_forgotten_permit(), [1, 0])
}
