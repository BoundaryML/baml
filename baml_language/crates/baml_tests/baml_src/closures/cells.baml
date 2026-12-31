// Captured variables are heap cells, written by closures and by other tasks.
// The emitter re-evaluates a single-use local's defining expression at its use
// site ("virtualization") when nothing between definition and use can change
// the result; a cell read used to be treated like any other local read, so a
// value snapshotted BEFORE a write through the cell was re-read AFTER it
// (Linear B-1698). These pin the rule that a cell read never moves across a
// block boundary, in every shape that used to miscompile.

// A read inside a closure, then a write on one branch, then the earlier read.
function cells_read_then_branch_write() -> int {
    let x = 1;
    let f = () -> int {
        let before = x;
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
    let x = 1;
    let g = () -> void { x = 5 }
    let before = x;
    g();
    before
}

test "cells_read_then_call_writes" {
    assert.equal(cells_read_then_call_writes(), 1)
}

// The same with a PARAMETER: a copy of a never-reassigned parameter is
// normally read straight from the parameter at its use sites, which is a
// second way to move the read past the write.
function cells_param_read_then_call_writes(x: int) -> int {
    let g = () -> void { x = 5 }
    let before = x;
    g();
    before
}

test "cells_param_read_then_call_writes" {
    assert.equal(cells_param_read_then_call_writes(1), 1)
}

class CellsRead {
    done: bool
}

function cells_wait_for_read(read: CellsRead) -> void {
    while (!read.done) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1n));
    }
}

// The write comes from a spawned task; the read must not move past the await.
// The task can run at any point after `spawn`, so it waits for the read. The
// parent reports the read with a field store and not a call: a call would
// also keep the read in place, and then the await would not be tested.
function cells_read_then_spawn_writes() -> int {
    let x = 1;
    let read = CellsRead { done: false };
    let f = spawn { cells_wait_for_read(read); x = 5; 0 };
    let before = x;
    read.done = true;
    let _ = await f;
    before
}

test "cells_read_then_spawn_writes" {
    assert.equal(cells_read_then_spawn_writes(), 1)
}

// The read happens before the spawned task even exists.
function cells_read_before_spawn_exists() -> int {
    let x = 1;
    let before = x;
    let f = spawn { x = 5; 0 };
    let _ = await f;
    before
}

test "cells_read_before_spawn_exists" {
    assert.equal(cells_read_before_spawn_exists(), 1)
}

// Wrapping the read in an array literal is not a workaround: the allocation
// is a single-use value too, and it moved with the read.
function cells_read_into_array_then_spawn_writes() -> int {
    let x = 1;
    let before = [x];
    let f = spawn { x = 5; 0 };
    let _ = await f;
    before[0]
}

test "cells_read_into_array_then_spawn_writes" {
    assert.equal(cells_read_into_array_then_spawn_writes(), 1)
}

class CellsSeen {
    v: int
}

// Nor is a field: loading it after the await must give the value stored
// before, not read the cell again.
function cells_read_into_field_then_spawn_writes() -> int {
    let seen = CellsSeen { v: 0 };
    let x = 1;
    let read = CellsRead { done: false };
    let f = spawn { cells_wait_for_read(read); x = 5; 0 };
    seen.v = x;
    read.done = true;
    let _ = await f;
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
    let fs: (() -> int throws never)[] = [];
    let k = 0;
    while (k < 3) {
        let j = k * 10;
        fs.push(() -> int { j });
        k += 1
    }
    let out: int[] = [];
    for (let f in fs) { out.push(f()) }
    out
}

test "cells_let_in_while_body" {
    assert.equal(cells_let_in_while_body(), [0, 10, 20])
}

function cells_let_in_for_in_body() -> int[] {
    let fs: (() -> int throws never)[] = [];
    for (let i in [1, 2, 3]) {
        let j = i * 10;
        fs.push(() -> int { j })
    }
    let out: int[] = [];
    for (let f in fs) { out.push(f()) }
    out
}

test "cells_let_in_for_in_body" {
    assert.equal(cells_let_in_for_in_body(), [10, 20, 30])
}

// Each closure captures its own iteration's loop variable and the one shared
// outer accumulator, which every call mutates.
function cells_for_in_var_and_shared_accumulator(arr: int[]) -> int {
    let sum = 0;
    let fs: (() -> null throws never)[] = [];
    for (let i in arr) {
        fs.push(() -> null { sum += i; null })
    }
    for (let f in fs) { f() }
    sum
}

test "cells_for_in_var_and_shared_accumulator" {
    assert.equal(cells_for_in_var_and_shared_accumulator([1, 2, 3, 4]), 10)
}

// A match-arm binding is created when the arm is entered.
function cells_match_binding_in_loop() -> int[] {
    let fs: (() -> int throws never)[] = [];
    for (let v in [1, 2, 3]) {
        match (v) {
            let n => fs.push(() -> int { n * 100 })
        }
    }
    let out: int[] = [];
    for (let f in fs) { out.push(f()) }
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
    let fs: (() -> int throws never)[] = [];
    for (let i in [1, 2, 3]) {
        let _ = cells_throws_int(i) catch (e) {
            _ => { fs.push(() -> int { e }); 0 }
        };
    }
    let out: int[] = [];
    for (let f in fs) { out.push(f()) }
    out
}

test "cells_catch_clause_binding_in_loop" {
    assert.equal(cells_catch_clause_binding_in_loop(), [1, 2, 3])
}

function cells_catch_arm_binding_in_loop() -> int[] {
    let fs: (() -> int throws never)[] = [];
    for (let i in [1, 2, 3]) {
        let _ = cells_throws_int(i) catch (e) {
            let n: int => { fs.push(() -> int { n * 10 }); 0 }
        };
    }
    let out: int[] = [];
    for (let f in fs) { out.push(f()) }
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
    at: baml.time.Instant?
}

function cells_sysop_into_field() -> bool {
    let clock = CellsClock { at: null };
    clock.at = baml.time.Instant.now();
    clock.at != null
}

test "cells_sysop_into_field" {
    assert.is_true(cells_sysop_into_field())
}

function cells_sysop_into_capture() -> bool {
    let at: baml.time.Instant? = null;
    let read = () -> void { at = baml.time.Instant.now() };
    read();
    at != null
}

test "cells_sysop_into_capture" {
    assert.is_true(cells_sysop_into_capture())
}

function cells_sysop_into_captured_let() -> bool {
    let at = baml.time.Instant.now();
    let f = () -> baml.time.Instant { at };
    f() == at
}

test "cells_sysop_into_captured_let" {
    assert.is_true(cells_sysop_into_captured_let())
}
