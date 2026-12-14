// `baml.sync.atomic(key, fn)`: runs `fn` holding `key`, an object or a list of
// them taken together. Blocks on the same key exclude each other, blocks on
// different keys don't, the holding task re-enters freely, and every exit
// releases the key without undoing writes.
//
// A spawned holder is waited for (`sync_wait_for`) before anything depends on
// it holding the key, since under load a task can start late.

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
    baml.sync.atomic(log, () -> void {
        log.entries.push(entry);
    })
}

/// Waits until `log` has `count` entries.
function sync_wait_for(log: SyncLog, count: int) -> void {
    while (log.entries.length() < count) {
        sync_sleep(5);
    }
}

/// Holds `log` for `ms`, logging when it got it.
function sync_hold(log: SyncLog, name: string, ms: int) -> void {
    baml.sync.atomic(log, () -> void {
        log.entries.push(name);
        sync_sleep(ms)
    })
}

// ─── exclusion ───────────────────────────────────────────────────────────────

// Each task reads, yields, then writes. Without exclusion every task reads the
// same value and all but one update is lost.
function sync_count(tasks: int) -> int {
    let c = SyncCounter { n: 0 };
    let futures = [];
    let i = 0;
    while (i < tasks) {
        futures.push(spawn {
            baml.sync.atomic(c, () -> void {
                let read = c.n;
                sync_sleep(1);
                c.n = read + 1;
            })
        });
        i += 1;
    }
    await baml.future.all(futures);
    c.n
}

test "blocks on the same key exclude each other" {
    assert.equal(sync_count(100), 100)
}

function sync_different_keys() -> string[] {
    let a = SyncLog { entries: [] };
    let b = SyncLog { entries: [] };
    let holder = spawn { sync_hold(a, "holder", 10000) };
    sync_wait_for(a, 1);
    // `b` is a different key: free while `a` is held.
    sync_push(b, "b");
    let _ = holder.cancel();
    b.entries
}

test "blocks on different keys don't wait for each other" {
    assert.equal(sync_different_keys(), ["b"])
}

// ─── re-entry ────────────────────────────────────────────────────────────────

class SyncLimiter {
    next: int,
    interval: int,

    function reserve(self, now: int) -> int {
        baml.sync.atomic(self, () -> int {
            if (self.next > now) {
                return self.next - now;
            }
            self.advance(now);
            0
        })
    }

    function advance(self, now: int) -> void {
        baml.sync.atomic(self, () -> void {
            self.next = now + self.interval;
        })
    }
}

function sync_reentry() -> int[] {
    let limiter = SyncLimiter {
        next: 0,
        interval: 10,
    };
    [limiter.reserve(5), limiter.reserve(7), limiter.reserve(15)]
}

test "a task inside atomic on a key enters it again without waiting" {
    assert.equal(sync_reentry(), [0, 8, 0])
}

// ─── several keys ────────────────────────────────────────────────────────────

class SyncAccount {
    balance: int,

    function deposit(self, amount: int) -> void {
        baml.sync.atomic(self, () -> void {
            let read = self.balance;
            sync_sleep(1);
            self.balance = read + amount;
        })
    }
}

function sync_transfer(from: SyncAccount, to: SyncAccount, amount: int) -> void {
    baml.sync.atomic([from, to], () -> void {
        from.deposit(-amount);
        to.deposit(amount);
    })
}

// Transfers both ways at once. Nesting `atomic(from, ...)` around
// `atomic(to, ...)` would deadlock here; a list takes both or neither.
function sync_opposite_transfers(tasks: int) -> int[] {
    let a = SyncAccount { balance: 1000 };
    let b = SyncAccount { balance: 1000 };
    let futures = [];
    let i = 0;
    while (i < tasks) {
        futures.push(spawn { sync_transfer(a, b, 1) });
        futures.push(spawn { sync_transfer(b, a, 2) });
        i += 1;
    }
    await baml.future.all(futures);
    [a.balance, b.balance]
}

test "a list key takes its objects together, in any order" {
    assert.equal(sync_opposite_transfers(50), [1050, 950])
}

function sync_list_holds_each() -> string[][] {
    let a = SyncLog { entries: [] };
    let b = SyncLog { entries: [] };
    let started = SyncLog { entries: [] };
    let holder = spawn {
        baml.sync.atomic([a, b], () -> void {
            started.entries.push("holder");
            sync_sleep(100);
            a.entries.push("list");
            b.entries.push("list");
        })
    };
    sync_wait_for(started, 1);
    // Each object is held by the list block until it exits.
    let on_a = spawn { sync_push(a, "single") };
    let on_b = spawn { sync_push(b, "single") };
    await on_a;
    await on_b;
    await holder;
    [a.entries, b.entries]
}

test "a block on one object waits for a list block holding it" {
    assert.equal(sync_list_holds_each(), [
        ["list", "single"],
        ["list", "single"],
    ])
}

// ─── waiting ─────────────────────────────────────────────────────────────────

/// Takes `key`, then logs `name`.
function sync_take(key: SyncLog, log: SyncLog, name: string) -> void {
    baml.sync.atomic(key, () -> void {
        log.entries.push(name);
    })
}

/// Holds `key` until `release` has an entry.
function sync_hold_until(key: SyncLog, release: SyncLog) -> void {
    baml.sync.atomic(key, () -> void {
        key.entries.push("held");
        sync_wait_for(release, 1);
    })
}

// A waiter cancelled while it waits never runs; the key goes to the next one.
function sync_cancelled_waiter() -> string[] {
    let key = SyncLog { entries: [] };
    let release = SyncLog { entries: [] };
    let log = SyncLog { entries: [] };
    let holder = spawn { sync_hold_until(key, release) };
    sync_wait_for(key, 1);
    let cancelled = spawn { sync_take(key, log, "cancelled") };
    let next = spawn { sync_take(key, log, "next") };
    sync_sleep(30);
    let _ = cancelled.cancel();
    let _ = await baml.future.all_settled([cancelled]);
    release.entries.push("go");
    await holder;
    await next;
    log.entries
}

test "a waiter cancelled while it waits never runs" {
    assert.equal(sync_cancelled_waiter(), ["next"])
}

// A list block waiting for a key that stays held does not hold up a block on
// one of its other keys once that key comes free.
function sync_passed_over() -> string[] {
    let a = SyncLog { entries: [] };
    let b = SyncLog { entries: [] };
    let release_a = SyncLog { entries: [] };
    let release_b = SyncLog { entries: [] };
    let log = SyncLog { entries: [] };
    let hold_a = spawn { sync_hold_until(a, release_a) };
    let hold_b = spawn { sync_hold_until(b, release_b) };
    sync_wait_for(a, 1);
    sync_wait_for(b, 1);
    let both = spawn { sync_take_both(a, b, log) };
    sync_sleep(30);
    let one = spawn { sync_take(b, log, "b alone") };
    sync_sleep(30);
    release_b.entries.push("go");
    // `a` is still held: the block on `b` alone must get it anyway.
    sync_wait_for(log, 1);
    release_a.entries.push("go");
    await hold_a;
    await hold_b;
    await both;
    await one;
    log.entries
}

/// Takes `a` and `b` together, then logs it.
function sync_take_both(a: SyncLog, b: SyncLog, log: SyncLog) -> void {
    baml.sync.atomic([a, b], () -> void {
        log.entries.push("both");
    })
}

test "a list block waiting for one key does not hold up its other keys" {
    assert.equal(sync_passed_over(), ["b alone", "both"])
}

// A task already holding `a` that asks for `[a, b]` keeps `a` while it waits
// for `b`.
function sync_list_keeps_held() -> string[] {
    let a = SyncLog { entries: [] };
    let b = SyncLog { entries: [] };
    let log = SyncLog { entries: [] };
    let hold_b = spawn {
        baml.sync.atomic(b, () -> void {
            b.entries.push("held");
            sync_sleep(100);
            log.entries.push("b released");
        })
    };
    sync_wait_for(b, 1);
    let both = spawn {
        baml.sync.atomic(a, () -> void {
            a.entries.push("held");
            sync_take_both(a, b, log);
        })
    };
    sync_wait_for(a, 1);
    let a_alone = spawn { sync_take(a, log, "a alone") };
    await hold_b;
    await both;
    await a_alone;
    log.entries
}

test "a list block keeps the keys it already holds while it waits" {
    assert.equal(sync_list_keeps_held(), ["b released", "both", "a alone"])
}

// A collection moves the objects a list block is waiting for; it still gets
// them once they come free.
function sync_list_wait_across_gc() -> string[] {
    let a = SyncLog { entries: [] };
    let b = SyncLog { entries: [] };
    let log = SyncLog { entries: [] };
    let holder = spawn { sync_hold(a, "held", 100) };
    sync_wait_for(a, 1);
    let both = spawn { sync_take_both(a, b, log) };
    sync_sleep(30);
    baml.sys.collect_garbage();
    await holder;
    await both;
    log.entries
}

test "a list block waiting across a collection gets its keys" {
    assert.equal(sync_list_wait_across_gc(), ["both"])
}

// ─── exits ───────────────────────────────────────────────────────────────────

function sync_throwing(log: SyncLog) -> void throws SyncFailed {
    baml.sync.atomic(log, () -> void throws SyncFailed {
        log.entries.push("written");
        throw SyncFailed { reason: "boom" };
    })
}

function sync_released_after_throw() -> string[] {
    let log = SyncLog { entries: [] };
    sync_throwing(log) catch (e) {
        SyncFailed => null,
    };
    let other = spawn { sync_push(log, "after") };
    await other;
    log.entries
}

test "a throw releases the key and keeps earlier writes" {
    assert.equal(sync_released_after_throw(), ["written", "after"])
}

function sync_cancelled_holder() -> string[] {
    let log = SyncLog { entries: [] };
    let holder = spawn { sync_hold(log, "holder", 10000) };
    sync_wait_for(log, 1);
    let _ = holder.cancel();
    let after = spawn { sync_push(log, "after") };
    await after;
    log.entries
}

test "cancelling the holder releases the key" {
    assert.equal(sync_cancelled_holder(), ["holder", "after"])
}

// ─── garbage collection ──────────────────────────────────────────────────────

function sync_held_across_gc() -> string[] {
    let log = SyncLog { entries: [] };
    let waiter = baml.sync.atomic(log, () -> baml.future.Future<null, never> {
        // A full collection moves every survivor, `log` included.
        baml.sys.collect_garbage();
        // This task still holds `log` at its new address...
        baml.sync.atomic(log, () -> void {
            log.entries.push("reentered");
        });
        // ...and another task, which only knows the new address, still waits.
        let waiter = spawn { sync_push(log, "waiter") };
        sync_sleep(50);
        log.entries.push("holder");
        waiter
    });
    await waiter;
    log.entries
}

test "a key stays held when a collection moves its object" {
    assert.equal(sync_held_across_gc(), ["reentered", "holder", "waiter"])
}

// ─── Semaphore ───────────────────────────────────────────────────────────────

function sync_semaphore(capacity: int) -> baml.sync.Semaphore {
    baml.sync.Semaphore.new(capacity) catch (e) {
        baml.errors.InvalidArgument => baml.sys.panic("the capacity is positive"),
    }
}

// Every holder counts itself in while it runs (under `atomic`), and the most
// seen running at once is kept.
function sync_semaphore_caps(tasks: int) -> int {
    let sem = sync_semaphore(2);
    let running = SyncCounter { n: 0 };
    let most = SyncCounter { n: 0 };
    let futures = [];
    let i = 0;
    while (i < tasks) {
        futures.push(spawn {
            sem.with(() -> void {
                baml.sync.atomic(running, () -> void {
                    running.n += 1;
                    if (running.n > most.n) {
                        most.n = running.n;
                    }
                });
                sync_sleep(10);
                baml.sync.atomic(running, () -> void {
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
    let sem = sync_semaphore(2);
    let permit = sem.acquire();
    let held = sem.active_count();
    permit.release();
    permit.release();
    let after = sem.active_count();
    let again = sem.acquire();
    let reacquired = sem.active_count();
    again.release();
    [held, after, reacquired, sem.active_count()]
}

test "a permit releases its slot once" {
    assert.equal(sync_permit_release_once(), [1, 0, 1, 0])
}

function sync_permit_other_task() -> int {
    let sem = sync_semaphore(1);
    let permit = sem.acquire();
    await spawn { permit.release() };
    sem.active_count()
}

test "any task can release a permit" {
    assert.equal(sync_permit_other_task(), 0)
}

// Slots taken by `spawn with` and by `acquire` come from one pool.
function sync_spawn_and_acquire_share() -> string {
    let sem = sync_semaphore(1);
    let log = SyncLog { entries: [] };
    let permit = sem.acquire();
    let queued = spawn with sem { sync_push(log, "spawned") };
    let while_held = `${sem.active_count()}/${sem.queued_count()}`;
    sync_push(log, "held");
    permit.release();
    await queued;
    `${while_held}|${log.entries.join(",")}`
}

test "spawn with and acquire take slots from one pool" {
    assert.equal(sync_spawn_and_acquire_share(), "1/1|held,spawned")
}

function sync_semaphore_cancelled_wait() -> string {
    let sem = sync_semaphore(1);
    let log = SyncLog { entries: [] };
    let permit = sem.acquire();
    let waiter = spawn {
        sem.with(() -> void {
            sync_push(log, "waiter");
        })
    };
    sync_sleep(20);
    let _ = waiter.cancel();
    let _ = (await waiter) catch (e) {
        baml.panics.Cancelled => null,
    };
    permit.release();
    `${sem.active_count()}/${sem.queued_count()}:${log.entries.length()}`
}

test "a semaphore wait cancelled holds nothing and leaves the queue" {
    assert.equal(sync_semaphore_cancelled_wait(), "0/0:0")
}

function sync_semaphore_throw() -> int {
    let sem = sync_semaphore(1);
    sem.with(() -> void throws SyncFailed {
        throw SyncFailed { reason: "boom" };
    }) catch (e) {
        SyncFailed => null,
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
    let sem = sync_semaphore(1);
    let holder = SyncPermitHolder { permit: null };
    let _ = await spawn {
        holder.permit = sem.acquire();
        1
    };
    let before = sem.active_count();
    holder.permit = null;
    baml.sys.collect_garbage();
    [before, sem.active_count()]
}

test "a forgotten permit gives its slot back when collected" {
    assert.equal(sync_forgotten_permit(), [1, 0])
}

// ─── Channel<T> ──────────────────────────────────────────────────────────────

class ChannelBox {
    label: string,
    seq: int,
}

function channel_negative_capacity() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(-1) catch (e) {
        baml.errors.InvalidArgument => return "invalid_arg",
    };
    let _ = ch;
    "ok"
}

test "Channel.bounded rejects negative capacity" {
    assert.equal(channel_negative_capacity(), "invalid_arg")
}

function channel_bounded_basic_and_fifo() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(2);
    let init_empty = ch.is_empty();
    let init_full = ch.is_full();
    let cap = ch.capacity();

    ch.try_send(10);
    ch.try_send(20);
    let mid_len = ch.len();
    let mid_full = ch.is_full();

    let full_err = (ch.try_send(30) catch (e) {
        baml.sync.ChannelFull => "full",
        baml.sync.ChannelClosed => "closed",
    });
    let full_hit = match (full_err) {
        let s: string => s,
        _ => "sent",
    };

    let a = ch.try_recv();
    let b = ch.try_recv();
    let empty_err = (ch.try_recv() catch (e) {
        baml.sync.ChannelEmpty => -1,
        baml.sync.ChannelClosed => -2,
    });

    `${init_empty}/${init_full}/${cap ?? -1}/${mid_len}/${mid_full}/${full_hit}/${a},${b}/${empty_err}/${ch.is_empty()}`
}

test "bounded channel FIFO, len, capacity, is_empty, is_full, try_send/try_recv" {
    assert.equal(
        channel_bounded_basic_and_fifo(),
        "true/false/2/2/true/full/10,20/-1/true",
    )
}

function channel_unbounded_basic() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.unbounded();
    let cap = ch.capacity();
    let i = 0;
    while (i < 50) {
        ch.send(i);
        i += 1;
    }
    let len_before = ch.len();
    let full_while_loaded = ch.is_full();
    let sum = 0;
    while (!ch.is_empty()) {
        sum += ch.recv();
    }
    let cap_s = match (cap) {
        null => "null",
        let n: int => `${n}`,
    };
    `${cap_s}/${len_before}/${full_while_loaded}/${sum}/${ch.len()}`
}

test "unbounded channel grows dynamically and never reports full" {
    assert.equal(channel_unbounded_basic(), "null/50/false/1225/0")
}

function channel_backpressure_ordering() -> int[] {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(2);
    let prod = spawn {
        let i = 1;
        while (i <= 12) {
            ch.send(i);
            i += 1;
        }
        ch.close();
    };
    let out: int[] = [];
    for (let x in ch) {
        out.push(x);
    }
    await prod;
    out
}

test "bounded channel backpressure preserves strict FIFO ordering" {
    assert.equal(channel_backpressure_ordering(), [
        1,
        2,
        3,
        4,
        5,
        6,
        7,
        8,
        9,
        10,
        11,
        12,
    ])
}

function channel_rendezvous_semantics() -> string {
    let ch: baml.sync.Channel<string> = baml.sync.Channel.bounded(0);
    let cap = ch.capacity();
    let empty0 = ch.is_empty();
    let full0 = ch.is_full();

    let no_recv = (ch.try_send("nope") catch (_) {
        baml.sync.ChannelFull => "full",
        baml.sync.ChannelClosed => "closed",
    });
    let no_recv_s = match (no_recv) {
        let s: string => s,
        _ => "sent",
    };

    let no_send = ch.try_recv() catch (_) {
        baml.sync.ChannelEmpty => "empty",
        baml.sync.ChannelClosed => "closed",
    };

    // Spawn a sender that parks on rendezvous offer; try_recv succeeds once sender is parked.
    let s1 = spawn { ch.send("offer-1") };
    let got1 = "";
    let done1 = false;
    while (!done1) {
        let attempt = ch.try_recv() catch (_) {
            baml.sync.ChannelEmpty => null,
            baml.sync.ChannelClosed => "closed",
        };
        if let v: string = attempt {
            got1 = v;
            done1 = true;
        } else {
            sync_sleep(2);
        }
    }
    await s1;

    // Spawn a receiver that parks on rendezvous; try_send succeeds once receiver is parked.
    let r2 = spawn { ch.recv() };
    let sent2 = false;
    while (!sent2) {
        let ok = true;
        let _ = (ch.try_send("offer-2") catch (_) {
            baml.sync.ChannelFull => {
                ok = false;
            },
            baml.sync.ChannelClosed => {
                ok = false;
            },
        });
        if (ok) {
            sent2 = true;
        } else {
            sync_sleep(2);
        }
    }
    let got2 = await r2;

    `${cap ?? -1}/${empty0}/${full0}/${no_recv_s}/${no_send}/${got1}/${got2}`
}

test "rendezvous channel (capacity 0) try_send/try_recv and handoff" {
    assert.equal(
        channel_rendezvous_semantics(),
        "0/true/true/full/empty/offer-1/offer-2",
    )
}

function channel_close_idempotent_wakes_and_drains() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(2);
    ch.send(100);
    ch.send(200);

    // Parked sender on full bounded channel must wake with ChannelClosed when closed.
    let parked_sender = spawn {
        let res = "sent";
        let _ = (ch.send(300) catch (_) {
            baml.sync.ChannelClosed => {
                res = "closed";
            },
        });
        res
    };

    // Rendezvous channel with parked offer must also wake with ChannelClosed when closed.
    let rch: baml.sync.Channel<int> = baml.sync.Channel.bounded(0);
    let parked_offer = spawn {
        let res = "sent";
        let _ = (rch.send(400) catch (_) {
            baml.sync.ChannelClosed => {
                res = "closed";
            },
        });
        res
    };

    sync_sleep(15);
    ch.close();
    ch.close(); // idempotent
    rch.close();
    rch.close();

    let s_res = await parked_sender;
    let r_res = await parked_offer;

    // Subsequent send throws ChannelClosed.
    let after_send = "sent";
    let _ = (ch.send(500) catch (_) {
        baml.sync.ChannelClosed => {
            after_send = "closed";
        },
    });

    // Buffered items [100, 200] remain drainable, then Closed.
    let drained: int[] = [];
    for (let v in ch) {
        drained.push(v);
    }
    let after_recv = ch.recv() catch (_) {
        baml.sync.ChannelClosed => -99,
    };

    `${ch.is_closed()}/${s_res}/${r_res}/${after_send}/${drained.length()}:${drained[0]},${drained[1]}/${after_recv}`
}

test "close is idempotent, wakes parked senders, and drains buffered items" {
    assert.equal(
        channel_close_idempotent_wakes_and_drains(),
        "true/closed/closed/closed/2:100,200/-99",
    )
}

function channel_nullable_iteration_and_adapters() -> string {
    let ch: baml.sync.Channel<int?> = baml.sync.Channel.unbounded();
    ch.send(1);
    ch.send(null);
    ch.send(2);
    ch.send(null);
    ch.send(3);
    ch.close();

    let seen: string[] = [];
    for (let x in ch) {
        match (x) {
            null => seen.push("null"),
            let n: int => seen.push(`${n}`),
        }
    }

    // Iterator adapters (`take` and `filter`) on Channel<int>.
    let ch2: baml.sync.Channel<int> = baml.sync.Channel.unbounded();
    let i = 1;
    while (i <= 10) {
        ch2.send(i);
        i += 1;
    }
    ch2.close();
    let evens = ch2
        .filter((x: int) -> bool { x % 2 == 0 })
        .take(3)
        .collect();

    `${seen.join(",")}|${evens.length()}:${evens[0]},${evens[1]},${evens[2]}`
}

test "nullable Channel<int?> iteration and iterator adapters" {
    assert.equal(
        channel_nullable_iteration_and_adapters(),
        "1,null,2,null,3|3:2,4,6",
    )
}

function channel_timeouts_all_cases() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(1);

    // 1. recv_timeout hits Timeout with timeout_type == "channel_recv"
    let r_to_type = "";
    let _ = (ch.recv_timeout(baml.time.Duration.from_milliseconds(15)) catch (e) {
        baml.errors.Timeout => {
            r_to_type = e.timeout_type;
            0
        },
        baml.sync.ChannelClosed => {
            r_to_type = "closed";
            0
        },
    });

    // 2. Non-positive recv_timeout checks non-blocking path first: succeeds if buffered, else Timeout.
    ch.send(77);
    let nonpos_ok = ch.recv_timeout(baml.time.Duration.from_milliseconds(0)) catch (_) {
        baml.errors.Timeout => -1,
        baml.sync.ChannelClosed => -2,
    };
    let nonpos_to = "";
    let _ = (ch.recv_timeout(baml.time.Duration.from_milliseconds(-5)) catch (e) {
        baml.errors.Timeout => {
            nonpos_to = e.timeout_type;
            0
        },
        baml.sync.ChannelClosed => {
            nonpos_to = "closed";
            0
        },
    });

    // 3. recv_timeout wakes early when item arrives.
    let delayed = spawn {
        sync_sleep(10);
        ch.send(88);
    };
    let early_val = ch.recv_timeout(baml.time.Duration.from_seconds(2)) catch (_) {
        baml.errors.Timeout => -1,
        baml.sync.ChannelClosed => -2,
    };
    await delayed;

    // 4. send_timeout hits Timeout with timeout_type == "channel_send" when full.
    ch.send(1);
    let s_to_type = "";
    let _ = (ch.send_timeout(2, baml.time.Duration.from_milliseconds(15)) catch (e) {
        baml.errors.Timeout => {
            s_to_type = e.timeout_type;
        },
        baml.sync.ChannelClosed => {
            s_to_type = "closed";
        },
    });

    // 5. Non-positive send_timeout on full channel throws Timeout without suspending.
    let s_nonpos = "";
    let _ = (ch.send_timeout(2, baml.time.Duration.from_milliseconds(0)) catch (e) {
        baml.errors.Timeout => {
            s_nonpos = e.timeout_type;
        },
        baml.sync.ChannelClosed => {
            s_nonpos = "closed";
        },
    });

    // 6. ChannelClosed wins over Timeout on closed channel (both send_timeout and recv_timeout).
    let _ = ch.recv();
    ch.close();
    let closed_send = "";
    let _ = (ch.send_timeout(3, baml.time.Duration.from_milliseconds(0)) catch (_) {
        baml.errors.Timeout => {
            closed_send = "timeout";
        },
        baml.sync.ChannelClosed => {
            closed_send = "closed";
        },
    });
    let closed_recv = "";
    let _ = (ch.recv_timeout(baml.time.Duration.from_milliseconds(0)) catch (_) {
        baml.errors.Timeout => {
            closed_recv = "timeout";
            0
        },
        baml.sync.ChannelClosed => {
            closed_recv = "closed";
            0
        },
    });

    `${r_to_type}/${nonpos_ok}/${nonpos_to}/${early_val}/${s_to_type}/${s_nonpos}/${closed_send}/${closed_recv}`
}

test "channel send_timeout and recv_timeout semantics" {
    assert.equal(
        channel_timeouts_all_cases(),
        "channel_recv/77/channel_recv/88/channel_send/channel_send/closed/closed",
    )
}

function channel_cancel_and_conservation_stress() -> int {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(3);
    let total = 80;
    let producer = spawn {
        let i = 1;
        while (i <= total) {
            ch.send(i);
            i += 1;
        }
        ch.close();
    };

    let sum = SyncCounter { n: 0 };
    let w = 0;
    while (w < 20) {
        let f = spawn {
            let v = ch.recv() catch (_) {
                baml.sync.ChannelClosed => 0,
            };
            baml.sync.atomic(sum, () -> void {
                sum.n += v;
            });
        };
        if (w % 2 == 0) {
            let _ = f.cancel();
        }
        let _ = (await f) catch (_) {
            baml.panics.Cancelled => null,
        };
        w += 1;
    }

    for (let x in ch) {
        baml.sync.atomic(sum, () -> void {
            sum.n += x;
        });
    }
    await producer;
    sum.n
}

test "cancelling channel receivers never drops in-flight items" {
    assert.equal(channel_cancel_and_conservation_stress(), 3240)
}

function channel_cancel_parked_senders_and_rendezvous() -> string {
    // 1. Parked sender on full bounded channel cancelled without blocking subsequent senders.
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(1);
    ch.send(10);
    let parked_s = spawn {
        ch.send(20);
        "sent"
    };
    sync_sleep(10);
    let _ = parked_s.cancel();
    let s_outcome = (await parked_s) catch (_) {
        baml.panics.Cancelled => "cancelled",
    };
    let a = ch.recv();
    ch.send(30);
    let b = ch.recv();

    // 2. Parked rendezvous offer cancelled cleanly; subsequent offer still pairs.
    let rch: baml.sync.Channel<int> = baml.sync.Channel.bounded(0);
    let parked_r_send = spawn {
        rch.send(999);
        "sent"
    };
    sync_sleep(10);
    let _ = parked_r_send.cancel();
    let r_outcome = (await parked_r_send) catch (_) {
        baml.panics.Cancelled => "cancelled",
    };
    let next_sender = spawn { rch.send(42) };
    let r_val = rch.recv();
    await next_sender;

    `${s_outcome}/${a},${b}/${r_outcome}/${r_val}`
}

test "cancelling parked senders and rendezvous offers leaves channel healthy" {
    assert.equal(
        channel_cancel_parked_senders_and_rendezvous(),
        "cancelled/10,30/cancelled/42",
    )
}

function channel_gc_and_deep_copy_and_reflection() -> string {
    let ch: baml.sync.Channel<ChannelBox> = baml.sync.Channel.bounded(4);
    let alias = baml.deep_copy(ch);

    // Push freshly allocated objects into buf via `ch`, trigger GC, read via `alias`!
    ch.send(ChannelBox {
        label: "heap-box-alpha-long-payload",
        seq: 1,
    });
    ch.send(ChannelBox {
        label: "heap-box-beta-long-payload",
        seq: 2,
    });
    baml.sys.collect_garbage();
    let b1 = alias.recv();
    let b2 = alias.recv();

    // Parked rendezvous sender holding a freshly allocated object across GC.
    let rch: baml.sync.Channel<ChannelBox> = baml.sync.Channel.bounded(0);
    let r_sender = spawn {
        rch.send(ChannelBox {
            label: "rendezvous-heap-box-gamma-payload",
            seq: 3,
        });
    };
    sync_sleep(10);
    baml.sys.collect_garbage();
    let b3 = rch.recv();
    await r_sender;

    // Reified generic type reflection: `is Channel<int>` vs `is Channel<string>`.
    let ich_typed: baml.sync.Channel<int> = baml.sync.Channel.bounded(1);
    let ich: unknown = ich_typed;
    let is_int_ch = ich is baml.sync.Channel<int>;
    let is_str_ch = ich is baml.sync.Channel<string>;
    let ty_eq = reflect.Type.of_value(ich) == reflect.Type.of<baml.sync.Channel<int>>();

    `${b1.label}:${b1.seq}|${b2.label}:${b2.seq}|${b3.label}:${b3.seq}|${is_int_ch}/${is_str_ch}/${ty_eq}`
}

test "channel survives GC, shares handle on deep_copy, and preserves reified T" {
    assert.equal(
        channel_gc_and_deep_copy_and_reflection(),
        "heap-box-alpha-long-payload:1|heap-box-beta-long-payload:2|rendezvous-heap-box-gamma-payload:3|true/false/true",
    )
}
