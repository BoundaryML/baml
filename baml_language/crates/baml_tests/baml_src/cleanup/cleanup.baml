// BEP-042 / BEP-093 `baml.Cleanup` finalizer tests.
//
// A class registers a finalizer via an in-body `implements baml.Cleanup { function cleanup(self) -> void throws never { ... } }`.
// Explicit user calls to `cleanup()` are a compile error (E0195); the finalizer
// body runs automatically when the garbage collector reclaims an unreachable
// instance, at most once per instance.

type CleanupLog = baml.sync.Mutex<string[]>;

function new_log() -> CleanupLog throws never {
    baml.sync.Mutex.new<string[]>([])
}

function log_push(log: CleanupLog, entry: string) -> void throws never {
    log.with((mut xs) -> {
        xs.push(entry);
    })
}

function log_read(log: CleanupLog) -> string[] throws never {
    log.with((mut xs) -> {
        xs.clone()
    })
}

function log_len(log: CleanupLog) -> int throws never {
    log.with((mut xs) -> {
        xs.length()
    })
}

// A class whose `cleanup` appends a marker to its own `log` field, so the
// number of markers observed after GC is exactly the number of times the
// body ran.
class CleanupResource {
    log: CleanupLog,

    implements baml.Cleanup {
        function cleanup(self) -> void {
            log_push(self.log, "cleaned");
        }
    }
}

function abandon_cleanup_resource(log: CleanupLog) -> void {
    let _r = CleanupResource { log };
}

// GC runs the finalizer once for an unreachable instance; a second GC does not
// re-run it.
function cleanup_gc_runs_once_main() -> string[] {
    let log = new_log();
    abandon_cleanup_resource(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    log_read(log)
}

test "cleanup_runs_once_on_gc" {
    assert.equal(cleanup_gc_runs_once_main(), ["cleaned"])
}

// Distinct instances each run their finalizer once when reclaimed by GC.
function abandon_two_cleanup_resources(log_a: CleanupLog, log_b: CleanupLog) -> void {
    let _a = CleanupResource { log: log_a };
    let _b = CleanupResource { log: log_b };
}

function cleanup_per_instance_main() -> int {
    let log_a = new_log();
    let log_b = new_log();
    abandon_two_cleanup_resources(log_a, log_b);
    baml.sys.collect_garbage();
    log_len(log_a) + log_len(log_b)
}

test "cleanup_runs_once_per_distinct_instance" {
    assert.equal(cleanup_per_instance_main(), 2)
}

// Explicit `throws never` matches `baml.Cleanup.cleanup` directly and runs on GC.
class CleanupThrowsNeverR {
    log: CleanupLog,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            log_push(self.log, "cleaned");
        }
    }
}

function abandon_throws_never(log: CleanupLog) -> void throws never {
    let _r = CleanupThrowsNeverR { log };
}

function cleanup_throws_never_main() -> string[] {
    let log = new_log();
    abandon_throws_never(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    log_read(log)
}

test "cleanup_with_explicit_throws_never_is_accepted" {
    assert.equal(cleanup_throws_never_main(), ["cleaned"])
}

// The GC path is separately observable through an alias held by the caller.
class Resource {
    log: CleanupLog,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            log_push(self.log, "cleaned");
        }
    }
}

function abandon(log: CleanupLog) -> void throws never {
    let resource = Resource { log };
    log_push(resource.log, "created");
}

test "collect_garbage runs unreachable cleanup before returning" {
    let log = new_log();
    abandon(log);
    baml.sys.collect_garbage();
    let entries = log_read(log);
    assert.equal(entries.length(), 2);
    assert.equal(entries[0], "created");
    assert.equal(entries[1], "cleaned")
}

// A `baml.Cleanup` local must stay rooted until its lexical scope exits, even
// after the last field read (`resource.log`) and even when a callee forces GC.
function push_after_gc(log: CleanupLog) -> void throws never {
    baml.sys.collect_garbage();
    log_push(log, "used");
}

function use_field_across_gc(log: CleanupLog) -> void throws never {
    let resource = Resource { log };
    push_after_gc(resource.log);
    assert.equal(log_read(log), ["used"]);
}

test "cleanup local stays alive until lexical scope exit across GC" {
    let log = new_log();
    use_field_across_gc(log);
    baml.sys.collect_garbage();
    assert.equal(log_read(log), ["used", "cleaned"])
}

function use_param_across_gc(resource: Resource) -> void throws never {
    push_after_gc(resource.log);
    assert.equal(log_read(resource.log), ["used"]);
}

test "cleanup parameter stays alive until function exit across GC" {
    let log = new_log();
    use_param_across_gc(Resource { log });
    baml.sys.collect_garbage();
    assert.equal(log_read(log), ["used", "cleaned"])
}

test "cleanup local in inner block is collected after block exit" {
    let log = new_log();
    {
        let resource = Resource { log };
        push_after_gc(resource.log);
        assert.equal(log_read(log), ["used"]);
    }
    baml.sys.collect_garbage();
    log_push(log, "after");
    assert.equal(log_read(log), ["used", "cleaned", "after"])
}

// Unused named binding (`let _guard = ...`) stays alive until its block exits.
test "unused cleanup binding stays alive until block exit" {
    let log = new_log();
    {
        let _guard = Resource { log };
        baml.sys.collect_garbage();
        log_push(log, "work");
        assert.equal(log_read(log), ["work"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(log), ["work", "cleaned"])
}

// Containers, wrappers, generics, unions, `any`, and recursive classes.
class ResourceWrapper {
    inner: Resource,
}

class CleanupBox<T> {
    value: T,
}

class CleanupNode {
    next: CleanupNode?,
    resource: Resource,
}

function with_generic_cleanup<T>(move x: T, log: CleanupLog) -> void throws never {
    let _held = x;
    push_after_gc(log);
    assert.equal(log_read(log), ["used"]);
}

function push_if_present(r: Resource?) -> void {
    if (r != null) {
        push_after_gc(r.log);
    }
}

test "cleanup inside containers wrappers generics unions any and recursive classes" {
    // 1. Small list
    let list_log = new_log();
    {
        let xs: Resource[] = [Resource { log: list_log }];
        push_after_gc(xs[0].log);
        assert.equal(log_read(list_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(list_log), ["used", "cleaned"]);

    // 2. Large (> 8 KiB) array exercises escape analysis early-release interaction.
    // Built in a helper so `big` is the SOLE root holding the Resource.
    let big_log = new_log();
    {
        let big = make_big_resource_array(big_log);
        push_if_present(big[0]);
        assert.equal(log_read(big_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(big_log), ["used", "cleaned"]);

    // 3. Map
    let map_log = new_log();
    {
        let m: map<string, Resource> = { "k": Resource { log: map_log } };
        push_after_gc(m["k"].log);
        assert.equal(log_read(map_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(map_log), ["used", "cleaned"]);

    // 4. Tuple
    let tup_log = new_log();
    {
        let t: (Resource, int) = (Resource { log: tup_log }, 42);
        push_after_gc(t.0.log);
        assert.equal(log_read(tup_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(tup_log), ["used", "cleaned"]);

    // 5. Optional / union
    let opt_log = new_log();
    {
        let maybe: Resource? = Resource { log: opt_log };
        if (maybe != null) {
            push_after_gc(maybe.log);
        }
        assert.equal(log_read(opt_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(opt_log), ["used", "cleaned"]);

    // 6. Wrapper class
    let wrap_log = new_log();
    {
        let w = ResourceWrapper {
            inner: Resource { log: wrap_log },
        };
        push_after_gc(w.inner.log);
        assert.equal(log_read(wrap_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(wrap_log), ["used", "cleaned"]);

    // 7. Generic class instantiation `CleanupBox<Resource>`
    let box_log = new_log();
    {
        let b = CleanupBox {
            value: Resource { log: box_log },
        };
        push_after_gc(b.value.log);
        assert.equal(log_read(box_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(box_log), ["used", "cleaned"]);

    // 8. Generic function parameter `T`
    let gen_log = new_log();
    with_generic_cleanup(Resource { log: gen_log }, gen_log);
    baml.sys.collect_garbage();
    assert.equal(log_read(gen_log), ["used", "cleaned"]);

    // 9. `unknown` local
    let any_log = new_log();
    {
        let a: unknown = Resource { log: any_log };
        baml.sys.collect_garbage();
        log_push(any_log, "used");
        assert.equal(log_read(any_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(any_log), ["used", "cleaned"]);

    // 10. Recursive class (cycle-safe `ty_may_contain_cleanup`)
    let rec_log = new_log();
    {
        let node = CleanupNode {
            next: null,
            resource: Resource { log: rec_log },
        };
        push_after_gc(node.resource.log);
        assert.equal(log_read(rec_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(rec_log), ["used", "cleaned"])
}

// Loops with `break` and `continue`: local stays alive for its iteration and
// becomes collectible once the iteration ends or breaks out.
test "cleanup local in loop iterations and break continue" {
    let logs: CleanupLog[] = [new_log(), new_log(), new_log()];
    let i = 0;
    while (i < 3) {
        let resource = Resource { log: logs[i] };
        push_after_gc(resource.log);
        assert.equal(log_read(logs[i]), ["used"]);
        i += 1;
        if (i == 1) {
            continue;
        }
        if (i == 2) {
            break;
        }
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(logs[0]), ["used", "cleaned"]);
    assert.equal(log_read(logs[1]), ["used", "cleaned"]);
    assert.equal(log_read(logs[2]), [])
}

// Reassignment keeps the old binding alive while the RHS executes, then allows
// the old binding to be collected while the new binding stays rooted until exit.
function replace_after_gc(old_log: CleanupLog, new_log_arg: CleanupLog) -> Resource throws never {
    baml.sys.collect_garbage();
    log_push(old_log, "used");
    assert.equal(log_read(old_log), ["used"]);
    Resource { log: new_log_arg }
}

test "reassignment keeps old cleanup alive across RHS evaluation" {
    let old_log = new_log();
    let new_log_v = new_log();
    {
        let resource = Resource { log: old_log };
        resource = replace_after_gc(resource.log, new_log_v);
        baml.sys.collect_garbage();
        assert.equal(log_read(old_log), ["used", "cleaned"]);
        push_after_gc(resource.log);
        assert.equal(log_read(new_log_v), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(new_log_v), ["used", "cleaned"])
}

// Early exit inside an initializer must not read an uninitialized binding.
function early_exit_in_initializer(cond: bool, log: CleanupLog) -> string throws never {
    let resource: Resource = {
        if (cond) {
            return "early";
        }
        Resource { log }
    };
    push_after_gc(resource.log);
    assert.equal(log_read(log), ["used"]);
    "done"
}

test "early return inside cleanup initializer is safe" {
    let log1 = new_log();
    assert.equal(early_exit_in_initializer(true, log1), "early");
    baml.sys.collect_garbage();
    assert.equal(log_read(log1), []);

    let log2 = new_log();
    assert.equal(early_exit_in_initializer(false, log2), "done");
    baml.sys.collect_garbage();
    assert.equal(log_read(log2), ["used", "cleaned"])
}

// Interaction with `defer` (both normal exit and unwind on `throw`) and `catch`.
function cleanup_with_defer_normal(log: CleanupLog) -> void throws never {
    let resource = Resource { log };
    defer {
        push_after_gc(resource.log);
        assert.equal(log_read(log), ["body", "used"]);
    }
    log_push(log, "body");
}

function make_err_after_gc(log: CleanupLog) -> string throws never {
    baml.sys.collect_garbage();
    log_push(log, "making_err");
    "boom"
}

function cleanup_with_defer_and_throw(log: CleanupLog) -> void throws string {
    let resource = Resource { log };
    defer {
        push_after_gc(resource.log);
        assert.equal(log_read(log), ["making_err", "used"]);
    }
    throw make_err_after_gc(resource.log);
}

test "cleanup stays alive through defer and throw unwind" {
    let normal_log = new_log();
    cleanup_with_defer_normal(normal_log);
    baml.sys.collect_garbage();
    assert.equal(log_read(normal_log), ["body", "used", "cleaned"]);

    let throw_log = new_log();
    let caught = cleanup_with_defer_and_throw(throw_log) catch (e) {
        string => e,
    };
    assert.equal(caught, "boom");
    baml.sys.collect_garbage();
    assert.equal(log_read(throw_log), ["making_err", "used", "cleaned"])
}

// Statement-level anonymous temporaries (e.g. `push_after_gc(Resource { log }.log)`):
// kept alive for the enclosing statement / conditional branch, then collectible
// immediately after the statement finishes.
function check_after_gc(log: CleanupLog) -> bool throws never {
    baml.sys.collect_garbage();
    log_push(log, "checked");
    true
}

function read_after_gc(log: CleanupLog) -> string throws never {
    baml.sys.collect_garbage();
    log_push(log, "read");
    "ok"
}

function make_nullable_resource(log: CleanupLog) -> Resource? throws never {
    Resource { log }
}

test "anonymous cleanup temporary stays alive for statement then collects" {
    let log = new_log();
    push_after_gc(Resource { log }.log);
    baml.sys.collect_garbage();
    log_push(log, "after");
    assert.equal(log_read(log), ["used", "cleaned", "after"]);

    // Optional-chain root receiver stays rooted until the enclosing statement ends.
    let opt_log = new_log();
    push_after_gc(make_nullable_resource(opt_log)?.log ?? opt_log);
    baml.sys.collect_garbage();
    log_push(opt_log, "after");
    assert.equal(log_read(opt_log), ["used", "cleaned", "after"])
}

function short_circuit_with_temp(cond: bool, log: CleanupLog) -> bool throws never {
    cond && check_after_gc(Resource { log }.log)
}

test "anonymous cleanup temporary in short-circuit branch" {
    let true_log = new_log();
    let ok_true = short_circuit_with_temp(true, true_log);
    assert.equal(ok_true, true);
    baml.sys.collect_garbage();
    log_push(true_log, "after");
    assert.equal(log_read(true_log), ["checked", "cleaned", "after"]);

    let false_log = new_log();
    let ok_false = short_circuit_with_temp(false, false_log);
    assert.equal(ok_false, false);
    baml.sys.collect_garbage();
    assert.equal(log_read(false_log), [])
}

test "anonymous cleanup temporary in let initializer collects right after let" {
    let log = new_log();
    let s = read_after_gc(Resource { log }.log);
    assert.equal(s, "ok");
    baml.sys.collect_garbage();
    log_push(log, "after");
    assert.equal(log_read(log), ["read", "cleaned", "after"])
}

function make_big_resource_array(log: CleanupLog) -> Resource?[] throws never {
    let big: Resource?[] = [Resource { log }];
    let i = 1;
    while (i < 600) {
        big.push(null);
        i += 1;
    }
    big
}

// Scenario 1: Defaulted parameter holding a Cleanup value (explicit & omitted).
function use_default_param(log: CleanupLog, r: Resource = Resource { log }) -> void throws never {
    push_after_gc(r.log);
    assert.equal(log_read(log), ["used"]);
}

test "scenario 1: defaulted cleanup parameter stays alive until function exit" {
    let explicit_log = new_log();
    use_default_param(explicit_log, r = Resource { log: explicit_log });
    baml.sys.collect_garbage();
    assert.equal(log_read(explicit_log), ["used", "cleaned"]);

    let default_log = new_log();
    use_default_param(default_log);
    baml.sys.collect_garbage();
    assert.equal(log_read(default_log), ["used", "cleaned"])
}

// Scenario 2: Defaulted parameter whose default expression creates an anonymous Cleanup temp.
function with_default_temp(log: CleanupLog, s: string = read_after_gc(Resource { log }.log)) -> string
    throws never
{
    s
}

test "scenario 2: defaulted param temp does not break explicit or default call" {
    let explicit_log = new_log();
    assert.equal(with_default_temp(explicit_log, s = "explicit"), "explicit");
    baml.sys.collect_garbage();
    assert.equal(log_read(explicit_log), []);

    let default_log = new_log();
    assert.equal(with_default_temp(default_log), "ok");
    baml.sys.collect_garbage();
    assert.equal(log_read(default_log), ["read", "cleaned"])
}

// Scenario 3A: Closure capturing a Cleanup local.
function make_closure_holding_resource(log: CleanupLog) -> () -> int throws never {
    let r = Resource { log };
    () -> int throws never { log_len(r.log) }
}

test "scenario 3a: closure capturing cleanup stays alive until block exit" {
    let log = new_log();
    {
        let _f = make_closure_holding_resource(log);
        push_after_gc(log);
        assert.equal(log_read(log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(log), ["used", "cleaned"])
}

// Scenario 3B: Future<Resource> stays alive until block exit even without awaiting after GC.
function await_and_discard(fut: baml.future.Future<Resource, never>) -> void throws never {
    let _ = await fut;
}

test "scenario 3b: future holding cleanup stays alive until block exit" {
    let log = new_log();
    {
        let _fut = spawn { Resource { log } };
        // Join the spawned task and discard the returned reference so `_fut` is
        // the sole root holding the completed `Resource`.
        await_and_discard(_fut);
        push_after_gc(log);
        assert.equal(log_read(log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(log), ["used", "cleaned"])
}

// Scenario 4: Call to a `-> never` function while Cleanup local is in scope.
function fail_after_gc(log: CleanupLog) -> never throws string {
    baml.sys.collect_garbage();
    log_push(log, "before_throw");
    throw "boom";
}

function call_never_with_cleanup(log: CleanupLog) -> void throws string {
    let r = Resource { log };
    fail_after_gc(r.log);
}

test "scenario 4: cleanup local stays alive during call to never function" {
    let log = new_log();
    let caught = call_never_with_cleanup(log) catch (e) {
        string => e,
    };
    assert.equal(caught, "boom");
    baml.sys.collect_garbage();
    assert.equal(log_read(log), ["before_throw", "cleaned"])
}

// Scenario 5: Guarded match scrutinee copy.
test "scenario 5: guarded match scrutinee stays alive across reassignment in guard" {
    let log1 = new_log();
    let log2 = new_log();
    {
        let r = Resource { log: log1 };
        match (r) {
            Resource { log } if {
                r = Resource { log: log2 };
                check_after_gc(log)
            } => {
                push_after_gc(log);
                assert.equal(log_read(log1), ["checked", "used"]);
            },
            _ => {},
        }
        baml.sys.collect_garbage();
        assert.equal(log_read(log1), ["checked", "used", "cleaned"]);
        push_after_gc(r.log);
        assert.equal(log_read(log2), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(log2), ["used", "cleaned"])
}

// Scenario 6: Chained `let a: let b = Resource { log };` binding.
test "scenario 6: chained let alias keeps cleanup alive after primary is reassigned" {
    let log1 = new_log();
    let log2 = new_log();
    {
        let a: let b = Resource { log: log1 };
        a = Resource { log: log2 };
        push_after_gc(b.log);
        assert.equal(log_read(log1), ["used"]);
        push_after_gc(a.log);
        assert.equal(log_read(log2), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(log1), ["used", "cleaned"]);
    assert.equal(log_read(log2), ["used", "cleaned"])
}

// Scenario 7: Custom Iterator implementing baml.Cleanup in a `for` loop.
class CleanupIter {
    log: CleanupLog,
    emitted: bool,

    implements baml.iter.Iterable {
        type Item = CleanupLog;
        type Error = never;

        function iter(self) -> baml.iter.Iterator<Item = CleanupLog, Error = never> throws never {
            CleanupIter {
                log: self.log,
                emitted: self.emitted,
            }
        }
    }

    implements baml.iter.Iterator {
        type Item = CleanupLog;
        type Error = never;

        function next(mut self) -> CleanupLog | baml.iter.Done throws never {
            if (self.emitted) {
                return baml.iter.Done {};
            }
            self.emitted = true;
            self.log
        }
    }

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            log_push(self.log, "cleaned");
        }
    }
}

class CleanupIterable {
    log: CleanupLog,

    implements baml.iter.Iterable {
        type Item = CleanupLog;
        type Error = never;

        function iter(self) -> baml.iter.Iterator<Item = CleanupLog, Error = never> throws never {
            CleanupIter {
                log: self.log,
                emitted: false,
            }
        }
    }
}

test "scenario 7: cleanup iterator stays alive during for loop body" {
    let log = new_log();
    {
        for (let item_log in CleanupIterable { log }) {
            push_after_gc(item_log);
            assert.equal(log_read(log), ["used"]);
            break;
        }
        baml.sys.collect_garbage();
        log_push(log, "after_loop");
        assert.equal(log_read(log), ["used", "cleaned", "after_loop"]);
    }
}

// Scenario 9: Captured Resource local, match/if-let anonymous scrutinee, for/while-let.
test "scenario 9: captured resource, anonymous match/if-let, for-in, while-let" {
    // 9a: Captured Resource local (Place::Deref(cell)) across GC.
    let cap_log = new_log();
    {
        let r = Resource { log: cap_log };
        let _peek = () -> int throws never { log_len(r.log) };
        push_after_gc(r.log);
        assert.equal(log_read(cap_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(cap_log), ["used", "cleaned"]);

    // 9b: Anonymous Resource scrutinee in `match` and `if let`.
    let match_log = new_log();
    match (Resource { log: match_log }) {
        Resource { log } => {
            push_after_gc(log);
            assert.equal(log_read(match_log), ["used"]);
        },
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(match_log), ["used", "cleaned"]);

    let iflet_log = new_log();
    let maybe_res = () -> Resource? throws never { Resource { log: iflet_log } };
    if let Resource { log } = maybe_res() {
        push_after_gc(log);
        assert.equal(log_read(iflet_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(iflet_log), ["used", "cleaned"]);

    // 9c: `for (let r in [Resource { log }])` and `while let`.
    // Under value semantics, `ArrayIterator.next` yields a cloned element, so
    // both the element inside the array and the yielded `r` stay alive during
    // the loop body (`["used"]`) and finalize once each after the loop exits.
    let for_log = new_log();
    for (let r in [Resource { log: for_log }]) {
        push_after_gc(r.log);
        assert.equal(log_read(for_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(for_log), ["used", "cleaned", "cleaned"]);

    let wl_log = new_log();
    let count = 0;
    let next_res = () -> Resource? throws never {
        if (count == 0) {
            count += 1;
            return Resource { log: wl_log };
        }
        null
    };
    while let Resource { log } = next_res() {
        push_after_gc(log);
        assert.equal(log_read(wl_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log_read(wl_log), ["used", "cleaned"])
}

// Concurrent-GC multi-run testsets without explicit `collect_garbage()` inside
// `abandon()`, reproducing real-world cross-task GC contention under parallel
// test execution (`max_concurrency > 1`).
testset "concurrent_gc_cleanup_contention" {
    for (let i = 0; i < 4; i += 1) {
        test "abandon stays ordered under concurrent allocation " + i.to_string() with
            testing.Quorum(5, 5),
        {
            let log = new_log();
            abandon(log);
            baml.sys.collect_garbage();
            assert.equal(log_read(log), ["created", "cleaned"]);

            // Interleave default and explicit defaulted-param calls under contention.
            let dlog = new_log();
            assert.equal(with_default_temp(dlog, s = "explicit"), "explicit");
            assert.equal(with_default_temp(dlog), "ok");
            baml.sys.collect_garbage();
            assert.equal(log_read(dlog), ["read", "cleaned"])
        }
    }
}

testset "concurrent_gc_allocator_noise" {
    for (let i = 0; i < 4; i += 1) {
        test "alloc pressure " + i.to_string() with testing.Quorum(3, 3) {
            let j = 0;
            let acc: string[] = [];
            while (j < 200) {
                acc.push("noise_" + j.to_string());
                j += 1;
            }
            baml.sys.collect_garbage();
            assert.equal(acc.length(), 200)
        }
    }
}
