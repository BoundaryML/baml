// BEP-042 / BEP-093 `baml.Cleanup` finalizer tests.
//
// A class registers a finalizer via an in-body `implements baml.Cleanup { function cleanup(self) -> void throws never { ... } }`.
// Explicit user calls to `cleanup()` are a compile error (E0195); the finalizer
// body runs automatically when the garbage collector reclaims an unreachable
// instance, at most once per instance.

// A class whose `cleanup` appends a marker to its own `log` field, so the
// number of markers observed after GC is exactly the number of times the
// body ran.
class CleanupResource {
    log: string[],

    implements baml.Cleanup {
        function cleanup(self) -> void {
            self.log.push("cleaned");
        }
    }
}

function abandon_cleanup_resource(log: string[]) -> void {
    let _r = CleanupResource { log };
}

// GC runs the finalizer once for an unreachable instance; a second GC does not
// re-run it.
function cleanup_gc_runs_once_main() -> string[] {
    let log: string[] = [];
    abandon_cleanup_resource(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    log
}

test "cleanup_runs_once_on_gc" {
    assert.equal(cleanup_gc_runs_once_main(), ["cleaned"])
}

// Distinct instances each run their finalizer once when reclaimed by GC.
function abandon_two_cleanup_resources(log_a: string[], log_b: string[]) -> void {
    let _a = CleanupResource { log: log_a };
    let _b = CleanupResource { log: log_b };
}

function cleanup_per_instance_main() -> int {
    let log_a: string[] = [];
    let log_b: string[] = [];
    abandon_two_cleanup_resources(log_a, log_b);
    baml.sys.collect_garbage();
    log_a.length() + log_b.length()
}

test "cleanup_runs_once_per_distinct_instance" {
    assert.equal(cleanup_per_instance_main(), 2)
}

// Explicit `throws never` matches `baml.Cleanup.cleanup` directly and runs on GC.
class CleanupThrowsNeverR {
    log: string[],

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push("cleaned");
        }
    }
}

function abandon_throws_never(log: string[]) -> void throws never {
    let _r = CleanupThrowsNeverR { log };
}

function cleanup_throws_never_main() -> string[] {
    let log: string[] = [];
    abandon_throws_never(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    log
}

test "cleanup_with_explicit_throws_never_is_accepted" {
    assert.equal(cleanup_throws_never_main(), ["cleaned"])
}

// The GC path is separately observable through an alias held by the caller.
class Resource {
    log: string[],

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push("cleaned");
        }
    }
}

function abandon(log: string[]) -> void throws never {
    let resource = Resource { log };
    resource.log.push("created");
}

test "collect_garbage runs unreachable cleanup before returning" {
    let log: string[] = [];
    abandon(log);
    baml.sys.collect_garbage();
    assert.equal(log.length(), 2);
    assert.equal(log[0], "created");
    assert.equal(log[1], "cleaned")
}

// A `baml.Cleanup` local must stay rooted until its lexical scope exits, even
// after the last field read (`resource.log`) and even when a callee forces GC.
function push_after_gc(log: string[]) -> void throws never {
    baml.sys.collect_garbage();
    log.push("used");
}

function use_field_across_gc(log: string[]) -> void throws never {
    let resource = Resource { log };
    push_after_gc(resource.log);
    assert.equal(log, ["used"]);
}

test "cleanup local stays alive until lexical scope exit across GC" {
    let log: string[] = [];
    use_field_across_gc(log);
    baml.sys.collect_garbage();
    assert.equal(log, ["used", "cleaned"])
}

function use_param_across_gc(resource: Resource) -> void throws never {
    push_after_gc(resource.log);
    assert.equal(resource.log, ["used"]);
}

test "cleanup parameter stays alive until function exit across GC" {
    let log: string[] = [];
    use_param_across_gc(Resource { log });
    baml.sys.collect_garbage();
    assert.equal(log, ["used", "cleaned"])
}

test "cleanup local in inner block is collected after block exit" {
    let log: string[] = [];
    {
        let resource = Resource { log };
        push_after_gc(resource.log);
        assert.equal(log, ["used"]);
    }
    baml.sys.collect_garbage();
    log.push("after");
    assert.equal(log, ["used", "cleaned", "after"])
}

// Unused named binding (`let _guard = ...`) stays alive until its block exits.
test "unused cleanup binding stays alive until block exit" {
    let log: string[] = [];
    {
        let _guard = Resource { log };
        baml.sys.collect_garbage();
        log.push("work");
        assert.equal(log, ["work"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log, ["work", "cleaned"])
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

function with_generic_cleanup<T>(x: T, log: string[]) -> void throws never {
    let _held = x;
    push_after_gc(log);
    assert.equal(log, ["used"]);
}

test "cleanup inside containers wrappers generics unions any and recursive classes" {
    // 1. Small list
    let list_log: string[] = [];
    {
        let xs: Resource[] = [Resource { log: list_log }];
        push_after_gc(xs[0].log);
        assert.equal(list_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(list_log, ["used", "cleaned"]);

    // 2. Large (> 8 KiB) array exercises escape analysis early-release interaction.
    // Built in a helper so `big` is the SOLE root holding the Resource.
    let big_log: string[] = [];
    {
        let big = make_big_resource_array(big_log);
        push_after_gc(big[0].log);
        assert.equal(big_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(big_log, ["used", "cleaned"]);

    // 3. Map
    let map_log: string[] = [];
    {
        let m: map<string, Resource> = { "k": Resource { log: map_log } };
        push_after_gc(m["k"].log);
        assert.equal(map_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(map_log, ["used", "cleaned"]);

    // 4. Tuple
    let tup_log: string[] = [];
    {
        let t: (Resource, int) = (Resource { log: tup_log }, 42);
        push_after_gc(t.0.log);
        assert.equal(tup_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(tup_log, ["used", "cleaned"]);

    // 5. Optional / union
    let opt_log: string[] = [];
    {
        let maybe: Resource? = Resource { log: opt_log };
        if (maybe != null) {
            push_after_gc(maybe.log);
        }
        assert.equal(opt_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(opt_log, ["used", "cleaned"]);

    // 6. Wrapper class
    let wrap_log: string[] = [];
    {
        let w = ResourceWrapper {
            inner: Resource { log: wrap_log },
        };
        push_after_gc(w.inner.log);
        assert.equal(wrap_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(wrap_log, ["used", "cleaned"]);

    // 7. Generic class instantiation `CleanupBox<Resource>`
    let box_log: string[] = [];
    {
        let b = CleanupBox {
            value: Resource { log: box_log },
        };
        push_after_gc(b.value.log);
        assert.equal(box_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(box_log, ["used", "cleaned"]);

    // 8. Generic function parameter `T`
    let gen_log: string[] = [];
    with_generic_cleanup(Resource { log: gen_log }, gen_log);
    baml.sys.collect_garbage();
    assert.equal(gen_log, ["used", "cleaned"]);

    // 9. `unknown` local
    let any_log: string[] = [];
    {
        let a: unknown = Resource { log: any_log };
        baml.sys.collect_garbage();
        any_log.push("used");
        assert.equal(any_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(any_log, ["used", "cleaned"]);

    // 10. Recursive class (cycle-safe `ty_may_contain_cleanup`)
    let rec_log: string[] = [];
    {
        let node = CleanupNode {
            next: null,
            resource: Resource { log: rec_log },
        };
        push_after_gc(node.resource.log);
        assert.equal(rec_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(rec_log, ["used", "cleaned"])
}

// Loops with `break` and `continue`: local stays alive for its iteration and
// becomes collectible once the iteration ends or breaks out.
test "cleanup local in loop iterations and break continue" {
    let logs: string[][] = [[], [], []];
    let i = 0;
    while (i < 3) {
        let resource = Resource { log: logs[i] };
        push_after_gc(resource.log);
        assert.equal(logs[i], ["used"]);
        i += 1;
        if (i == 1) {
            continue;
        }
        if (i == 2) {
            break;
        }
    }
    baml.sys.collect_garbage();
    assert.equal(logs[0], ["used", "cleaned"]);
    assert.equal(logs[1], ["used", "cleaned"]);
    assert.equal(logs[2], [])
}

// Reassignment keeps the old binding alive while the RHS executes, then allows
// the old binding to be collected while the new binding stays rooted until exit.
function replace_after_gc(old_log: string[], new_log: string[]) -> Resource throws never {
    baml.sys.collect_garbage();
    old_log.push("used");
    assert.equal(old_log, ["used"]);
    Resource { log: new_log }
}

test "reassignment keeps old cleanup alive across RHS evaluation" {
    let old_log: string[] = [];
    let new_log: string[] = [];
    {
        let resource = Resource { log: old_log };
        resource = replace_after_gc(resource.log, new_log);
        baml.sys.collect_garbage();
        assert.equal(old_log, ["used", "cleaned"]);
        push_after_gc(resource.log);
        assert.equal(new_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(new_log, ["used", "cleaned"])
}

// Early exit inside an initializer must not read an uninitialized binding.
function early_exit_in_initializer(cond: bool, log: string[]) -> string throws never {
    let resource: Resource = {
        if (cond) {
            return "early";
        }
        Resource { log }
    };
    push_after_gc(resource.log);
    assert.equal(log, ["used"]);
    "done"
}

test "early return inside cleanup initializer is safe" {
    let log1: string[] = [];
    assert.equal(early_exit_in_initializer(true, log1), "early");
    baml.sys.collect_garbage();
    assert.equal(log1, []);

    let log2: string[] = [];
    assert.equal(early_exit_in_initializer(false, log2), "done");
    baml.sys.collect_garbage();
    assert.equal(log2, ["used", "cleaned"])
}

// Interaction with `defer` (both normal exit and unwind on `throw`) and `catch`.
function cleanup_with_defer_normal(log: string[]) -> void throws never {
    let resource = Resource { log };
    defer {
        push_after_gc(resource.log);
        assert.equal(log, ["body", "used"]);
    }
    log.push("body");
}

function make_err_after_gc(log: string[]) -> string throws never {
    baml.sys.collect_garbage();
    log.push("making_err");
    "boom"
}

function cleanup_with_defer_and_throw(log: string[]) -> void throws string {
    let resource = Resource { log };
    defer {
        push_after_gc(resource.log);
        assert.equal(log, ["making_err", "used"]);
    }
    throw make_err_after_gc(resource.log);
}

test "cleanup stays alive through defer and throw unwind" {
    let normal_log: string[] = [];
    cleanup_with_defer_normal(normal_log);
    baml.sys.collect_garbage();
    assert.equal(normal_log, ["body", "used", "cleaned"]);

    let throw_log: string[] = [];
    let caught = cleanup_with_defer_and_throw(throw_log) catch (e) {
        string => e,
    };
    assert.equal(caught, "boom");
    baml.sys.collect_garbage();
    assert.equal(throw_log, ["making_err", "used", "cleaned"])
}

// Statement-level anonymous temporaries (e.g. `push_after_gc(Resource { log }.log)`):
// kept alive for the enclosing statement / conditional branch, then collectible
// immediately after the statement finishes.
function check_after_gc(log: string[]) -> bool throws never {
    baml.sys.collect_garbage();
    log.push("checked");
    true
}

function read_after_gc(log: string[]) -> string throws never {
    baml.sys.collect_garbage();
    log.push("read");
    "ok"
}

function make_nullable_resource(log: string[]) -> Resource? throws never {
    Resource { log }
}

test "anonymous cleanup temporary stays alive for statement then collects" {
    let log: string[] = [];
    push_after_gc(Resource { log }.log);
    baml.sys.collect_garbage();
    log.push("after");
    assert.equal(log, ["used", "cleaned", "after"]);

    // Optional-chain root receiver stays rooted until the enclosing statement ends.
    let opt_log: string[] = [];
    push_after_gc(make_nullable_resource(opt_log)?.log ?? opt_log);
    baml.sys.collect_garbage();
    opt_log.push("after");
    assert.equal(opt_log, ["used", "cleaned", "after"])
}

function short_circuit_with_temp(cond: bool, log: string[]) -> bool throws never {
    cond && check_after_gc(Resource { log }.log)
}

test "anonymous cleanup temporary in short-circuit branch" {
    let true_log: string[] = [];
    let ok_true = short_circuit_with_temp(true, true_log);
    assert.equal(ok_true, true);
    baml.sys.collect_garbage();
    true_log.push("after");
    assert.equal(true_log, ["checked", "cleaned", "after"]);

    let false_log: string[] = [];
    let ok_false = short_circuit_with_temp(false, false_log);
    assert.equal(ok_false, false);
    baml.sys.collect_garbage();
    assert.equal(false_log, [])
}

test "anonymous cleanup temporary in let initializer collects right after let" {
    let log: string[] = [];
    let s = read_after_gc(Resource { log }.log);
    assert.equal(s, "ok");
    baml.sys.collect_garbage();
    log.push("after");
    assert.equal(log, ["read", "cleaned", "after"])
}

function make_big_resource_array(log: string[]) -> Resource[] throws never {
    let r = Resource { log };
    let big: Resource[] = [];
    let i = 0;
    while (i < 600) {
        big.push(r);
        i += 1;
    }
    big
}

// Scenario 1: Defaulted parameter holding a Cleanup value (explicit & omitted).
function use_default_param(log: string[], r: Resource = Resource { log }) -> void throws never {
    push_after_gc(r.log);
    assert.equal(log, ["used"]);
}

test "scenario 1: defaulted cleanup parameter stays alive until function exit" {
    let explicit_log: string[] = [];
    use_default_param(explicit_log, r = Resource { log: explicit_log });
    baml.sys.collect_garbage();
    assert.equal(explicit_log, ["used", "cleaned"]);

    let default_log: string[] = [];
    use_default_param(default_log);
    baml.sys.collect_garbage();
    assert.equal(default_log, ["used", "cleaned"])
}

// Scenario 2: Defaulted parameter whose default expression creates an anonymous Cleanup temp.
function with_default_temp(log: string[], s: string = read_after_gc(Resource { log }.log)) -> string
    throws never
{
    s
}

test "scenario 2: defaulted param temp does not break explicit or default call" {
    let explicit_log: string[] = [];
    assert.equal(with_default_temp(explicit_log, s = "explicit"), "explicit");
    baml.sys.collect_garbage();
    assert.equal(explicit_log, []);

    let default_log: string[] = [];
    assert.equal(with_default_temp(default_log), "ok");
    baml.sys.collect_garbage();
    assert.equal(default_log, ["read", "cleaned"])
}

// Scenario 3A: Closure capturing a Cleanup local.
function make_closure_holding_resource(log: string[]) -> () -> int throws never {
    let r = Resource { log };
    () -> int throws never { r.log.length() }
}

test "scenario 3a: closure capturing cleanup stays alive until block exit" {
    let log: string[] = [];
    {
        let _f = make_closure_holding_resource(log);
        push_after_gc(log);
        assert.equal(log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log, ["used", "cleaned"])
}

// Scenario 3B: Future<Resource> stays alive until block exit even without awaiting after GC.
function await_and_discard(fut: baml.future.Future<Resource, never>) -> void throws never {
    let _ = await fut;
}

test "scenario 3b: future holding cleanup stays alive until block exit" {
    let log: string[] = [];
    {
        let _fut = spawn { Resource { log } };
        // Join the spawned task and discard the returned reference so `_fut` is
        // the sole root holding the completed `Resource`.
        await_and_discard(_fut);
        push_after_gc(log);
        assert.equal(log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log, ["used", "cleaned"])
}

// Scenario 4: Call to a `-> never` function while Cleanup local is in scope.
function fail_after_gc(log: string[]) -> never throws string {
    baml.sys.collect_garbage();
    log.push("before_throw");
    throw "boom";
}

function call_never_with_cleanup(log: string[]) -> void throws string {
    let r = Resource { log };
    fail_after_gc(r.log);
}

test "scenario 4: cleanup local stays alive during call to never function" {
    let log: string[] = [];
    let caught = call_never_with_cleanup(log) catch (e) {
        string => e,
    };
    assert.equal(caught, "boom");
    baml.sys.collect_garbage();
    assert.equal(log, ["before_throw", "cleaned"])
}

// Scenario 5: Guarded match scrutinee copy.
test "scenario 5: guarded match scrutinee stays alive across reassignment in guard" {
    let log1: string[] = [];
    let log2: string[] = [];
    {
        let r = Resource { log: log1 };
        match (r) {
            Resource { log } if {
                r = Resource { log: log2 };
                check_after_gc(log)
            } => {
                push_after_gc(log);
                assert.equal(log1, ["checked", "used"]);
            },
            _ => {},
        }
        baml.sys.collect_garbage();
        assert.equal(log1, ["checked", "used", "cleaned"]);
        push_after_gc(r.log);
        assert.equal(log2, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log2, ["used", "cleaned"])
}

// Scenario 6: Chained `let a: let b = Resource { log };` binding.
test "scenario 6: chained let alias keeps cleanup alive after primary is reassigned" {
    let log1: string[] = [];
    let log2: string[] = [];
    {
        let a: let b = Resource { log: log1 };
        a = Resource { log: log2 };
        push_after_gc(b.log);
        assert.equal(log1, ["used"]);
        push_after_gc(a.log);
        assert.equal(log2, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log1, ["used", "cleaned"]);
    assert.equal(log2, ["used", "cleaned"])
}

// Scenario 7: Custom Iterator implementing baml.Cleanup in a `for` loop.
class CleanupIter {
    log: string[],
    emitted: bool,

    implements baml.iter.Iterable {
        type Item = string[];
        type Error = never;

        function iter(self) -> baml.iter.Iterator<Item = string[], Error = never> throws never {
            self
        }
    }

    implements baml.iter.Iterator {
        type Item = string[];
        type Error = never;

        function next(self) -> string[] | baml.iter.Done throws never {
            if (self.emitted) {
                return baml.iter.Done {};
            }
            self.emitted = true;
            self.log
        }
    }

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push("cleaned");
        }
    }
}

test "scenario 7: cleanup iterator stays alive during for loop body" {
    let log: string[] = [];
    {
        for (
            let item_log in CleanupIter {
                log,
                emitted: false,
            }
        ) {
            push_after_gc(item_log);
            assert.equal(log, ["used"]);
            break;
        }
        baml.sys.collect_garbage();
        log.push("after_loop");
        assert.equal(log, ["used", "cleaned", "after_loop"]);
    }
}

// Scenario 9: Captured Resource local, match/if-let anonymous scrutinee, for/while-let.
test "scenario 9: captured resource, anonymous match/if-let, for-in, while-let" {
    // 9a: Captured Resource local (Place::Deref(cell)) across GC.
    let cap_log: string[] = [];
    {
        let r = Resource { log: cap_log };
        let _peek = () -> int throws never { r.log.length() };
        push_after_gc(r.log);
        assert.equal(cap_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(cap_log, ["used", "cleaned"]);

    // 9b: Anonymous Resource scrutinee in `match` and `if let`.
    let match_log: string[] = [];
    match (Resource { log: match_log }) {
        Resource { log } => {
            push_after_gc(log);
            assert.equal(match_log, ["used"]);
        },
    }
    baml.sys.collect_garbage();
    assert.equal(match_log, ["used", "cleaned"]);

    let iflet_log: string[] = [];
    let maybe_res = () -> Resource? throws never { Resource { log: iflet_log } };
    if let Resource { log } = maybe_res() {
        push_after_gc(log);
        assert.equal(iflet_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(iflet_log, ["used", "cleaned"]);

    // 9c: `for (let r in [Resource { log }])` and `while let`.
    let for_log: string[] = [];
    for (let r in [Resource { log: for_log }]) {
        push_after_gc(r.log);
        assert.equal(for_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(for_log, ["used", "cleaned"]);

    let wl_log: string[] = [];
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
        assert.equal(wl_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(wl_log, ["used", "cleaned"])
}

// Concurrent-GC multi-run testsets without explicit `collect_garbage()` inside
// `abandon()`, reproducing real-world cross-task GC contention under parallel
// test execution (`max_concurrency > 1`).
testset "concurrent_gc_cleanup_contention" {
    for (let i = 0; i < 4; i += 1) {
        test "abandon stays ordered under concurrent allocation " + i.to_string() with
            testing.Quorum(5, 5),
        {
            let log: string[] = [];
            abandon(log);
            baml.sys.collect_garbage();
            assert.equal(log, ["created", "cleaned"]);

            // Interleave default and explicit defaulted-param calls under contention.
            let dlog: string[] = [];
            assert.equal(with_default_temp(dlog, s = "explicit"), "explicit");
            assert.equal(with_default_temp(dlog), "ok");
            baml.sys.collect_garbage();
            assert.equal(dlog, ["read", "cleaned"])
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
