// Captured variables are heap cells, written by closures and by other tasks.
// The emitter re-evaluates a single-use local's defining expression at its use
// site ("virtualization") when nothing between definition and use can change
// the result; a cell read used to be treated like any other local read, so a
// value snapshotted BEFORE a write through the cell was re-read AFTER it
// (Linear B-1698). These pin the rule that a cell read never moves across a
// block boundary, in every shape that used to miscompile.

// A read inside a closure, then a write on one branch, then the earlier read.
function cells_read_then_branch_write() -> int {
    own x = 1;
    borrow mut f = () -> int |mut x| {
        own before = x;
        if (x == 1) { x = 5 }
        before
    }
    f()
}

test "cells_read_then_branch_write" {
    assert.equal(cells_read_then_branch_write(), 1)
}

// A read in the outer frame, then a call to a closure that writes the cell.
function cells_read_then_call_writes() -> int {
    own x = 1;
    own before = x;
    borrow mut g = () -> void |mut x| { x = 5 }
    g();
    before
}

test "cells_read_then_call_writes" {
    assert.equal(cells_read_then_call_writes(), 1)
}

// The same with a PARAMETER: a copy of a never-reassigned parameter is
// normally read straight from the parameter at its use sites, which is a
// second way to move the read past the write.
function cells_param_read_then_call_writes(own x: int) -> int {
    own before = x;
    borrow mut g = () -> void |mut x| { x = 5 }
    g();
    before
}

test "cells_param_read_then_call_writes" {
    assert.equal(cells_param_read_then_call_writes(1), 1)
}

class CellsRead {
    mut done: bool
}

function cells_wait_for_read(read: baml.sync.Mutex<CellsRead>) -> void {
    while (true) {
        if (read.with((g) -> { g.done })) {
            return;
        }
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1n));
    }
}

// The write comes from a spawned task; the read must not move past the await.
// The task can run at any point after `spawn`, so it waits for the read. The
// parent reports the read with a field store and not a call: a call would
// also keep the read in place, and then the await would not be tested.
function cells_read_then_spawn_writes() -> int {
    own x = baml.sync.Mutex.new(CellsSeen { v: 1 });
    own read = baml.sync.Mutex.new(CellsRead { done: false });
    scope {
        own f = spawn {
            cells_wait_for_read(read);
            x.with((gx) -> {
                gx.v = 5;
            });
            0
        };
        own before = x.with((gx) -> {
            gx.v
        });
        read.with((gr) -> {
            gr.done = true;
        });
        own _ = await f;
        before
    }
}

test "cells_read_then_spawn_writes" {
    assert.equal(cells_read_then_spawn_writes(), 1)
}

// The read happens before the spawned task even exists.
function cells_read_before_spawn_exists() -> int {
    own x = 1;
    own before = x;
    scope {
        own f = spawn |mut x| { x = 5; 0 };
        own _ = await f;
    }
    before
}

test "cells_read_before_spawn_exists" {
    assert.equal(cells_read_before_spawn_exists(), 1)
}

// Wrapping the read in an array literal is not a workaround: the allocation
// is a single-use value too, and it moved with the read.
function cells_read_into_array_then_spawn_writes() -> int {
    own x = 1;
    own before = [x];
    scope {
        own f = spawn |mut x| { x = 5; 0 };
        own _ = await f;
    }
    before[0]
}

test "cells_read_into_array_then_spawn_writes" {
    assert.equal(cells_read_into_array_then_spawn_writes(), 1)
}

class CellsSeen {
    mut v: int
}

// Nor is a field: loading it after the await must give the value stored
// before, not read the cell again.
function cells_read_into_field_then_spawn_writes() -> int {
    own seen = CellsSeen { v: 0 };
    own x = baml.sync.Mutex.new(CellsSeen { v: 1 });
    own read = baml.sync.Mutex.new(CellsRead { done: false });
    scope {
        own f = spawn {
            cells_wait_for_read(read);
            x.with((gx) -> {
                gx.v = 5;
            });
            0
        };
        x.with((gx) -> |mut seen.v| {
            seen.v = gx.v;
        });
        read.with((gr) -> {
            gr.done = true;
        });
        own _ = await f;
    }
    seen.v
}

test "cells_read_into_field_then_spawn_writes" {
    assert.equal(cells_read_into_field_then_spawn_writes(), 1)
}

// ─────────────────────────────────────────────────────────────────────────────
// A captured binding's cell is created where the binding is created. A
// declaration that runs once per loop iteration therefore hands each
// iteration's closures their own cell. Before, every captured local was celled
// once at frame entry, so every iteration's closures shared one cell and all
// reported the last iteration's value.

function cells_let_in_while_body() -> int[] {
    own fs: (() -> int throws never)[] = [];
    own k = 0;
    while (k < 3) {
        own j = k * 10;
        fs.push(() -> int { j });
        k += 1
    }
    own out: int[] = [];
    for (borrow f in fs) { out.push(f()) }
    out
}

test "cells_let_in_while_body" {
    assert.equal(cells_let_in_while_body(), [0, 10, 20])
}

function cells_let_in_for_in_body() -> int[] {
    own fs: (() -> int throws never)[] = [];
    for (borrow i in [1, 2, 3]) {
        own j = i * 10;
        fs.push(() -> int { j })
    }
    own out: int[] = [];
    for (borrow f in fs) { out.push(f()) }
    out
}

test "cells_let_in_for_in_body" {
    assert.equal(cells_let_in_for_in_body(), [10, 20, 30])
}

// Each closure captures its own iteration's loop variable and the one shared
// outer accumulator, which every call mutates.
function cells_for_in_var_and_shared_accumulator(arr: int[]) -> int {
    own sum = baml.sync.Mutex.new(CellsSeen { v: 0 });
    own fs: (() -> null throws never)[] = [];
    for (borrow i in arr) {
        own s = sum.clone();
        fs.push(() -> null |own s| {
            s.with((g) -> {
            g.v += i;
            null
            })
        })
    }
    for (borrow f in fs) { f() }
    sum.with((g) -> {
    g.v
    })
}

test "cells_for_in_var_and_shared_accumulator" {
    assert.equal(cells_for_in_var_and_shared_accumulator([1, 2, 3, 4]), 10)
}

// A match-arm binding is created when the arm is entered.
function cells_match_binding_in_loop() -> int[] {
    own fs: (() -> int throws never)[] = [];
    for (borrow v in [1, 2, 3]) {
        match (v) {
            borrow n => fs.push(() -> int { n * 100 })
        }
    }
    own out: int[] = [];
    for (borrow f in fs) { out.push(f()) }
    out
}

test "cells_match_binding_in_loop" {
    assert.equal(cells_match_binding_in_loop(), [100, 200, 300])
}

function cells_throws_int(x: int) -> int throws int {
    throw x
}

// A catch clause's binding is created when the handler is entered, and a
// catch arm's binding when the arm is.
function cells_catch_clause_binding_in_loop() -> int[] {
    own fs: (() -> int throws never)[] = [];
    for (borrow i in [1, 2, 3]) {
        own _ = cells_throws_int(i) catch (e) {
            _ => { fs.push(() -> int { e }); 0 }
        };
    }
    own out: int[] = [];
    for (borrow f in fs) { out.push(f()) }
    out
}

test "cells_catch_clause_binding_in_loop" {
    assert.equal(cells_catch_clause_binding_in_loop(), [1, 2, 3])
}

function cells_catch_arm_binding_in_loop() -> int[] {
    own fs: (() -> int throws never)[] = [];
    for (borrow i in [1, 2, 3]) {
        own _ = cells_throws_int(i) catch (e) {
            own n: int => { fs.push(() -> int { n * 10 }); 0 }
        };
    }
    own out: int[] = [];
    for (borrow f in fs) { out.push(f()) }
    out
}

test "cells_catch_arm_binding_in_loop" {
    assert.equal(cells_catch_arm_binding_in_loop(), [10, 20, 30])
}

// ─────────────────────────────────────────────────────────────────────────────
// A sys-op binds its result to a local; any other destination — a field, a
// capture, or the cell behind a captured binding — is written from that local
// once the op returns. The write-back used to be skipped for every non-local
// destination, so the result was silently dropped.

class CellsClock {
    mut at: baml.time.Instant?
}

function cells_sysop_into_field() -> bool {
    own clock = CellsClock { at: null };
    clock.at = baml.time.Instant.now();
    clock.at != null
}

test "cells_sysop_into_field" {
    assert.is_true(cells_sysop_into_field())
}

function cells_sysop_into_capture() -> bool {
    own at: baml.time.Instant? = null;
    borrow mut read = () -> void |mut at| { at = baml.time.Instant.now() };
    read();
    drop read;
    at != null
}

test "cells_sysop_into_capture" {
    assert.is_true(cells_sysop_into_capture())
}

function cells_sysop_into_captured_let() -> bool {
    own at = baml.time.Instant.now();
    borrow f = () -> baml.time.Instant { at.clone() };
    f() == at
}

test "cells_sysop_into_captured_let" {
    assert.is_true(cells_sysop_into_captured_let())
}
