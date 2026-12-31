// BEP-042 / BEP-093 `baml.Drop` finalizer tests.
//
// A class registers a finalizer via an in-body `implements baml.Drop { function drop(last self) -> void throws never { ... } }`.
// Explicit user calls to `drop()` are a compile error (E0195); the finalizer
// body runs automatically when the garbage collector reclaims an unreachable
// instance, at most once per instance.

// A class whose `drop` appends a marker to its own `log` field, so the
// number of markers observed after GC is exactly the number of times the
// body ran.
class DropResource {
    log: string[],

    implements baml.Drop {
        function drop(last self) -> void {
            self.log.push("cleaned");
        }
    }
}

function abandon_drop_resource(log: string[]) -> void {
    own _r = DropResource { log };
}

// GC runs the finalizer once for an unreachable instance; a second GC does not
// re-run it.
function drop_gc_runs_once_main() -> string[] {
    own log: string[] = [];
    abandon_drop_resource(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    log
}

test "drop_runs_once_on_gc" {
    assert.equal(drop_gc_runs_once_main(), ["cleaned"])
}

// Distinct instances each run their finalizer once when reclaimed by GC.
function abandon_two_drop_resources(log_a: string[], log_b: string[]) -> void {
    own _a = DropResource { log: log_a };
    own _b = DropResource { log: log_b };
}

function drop_per_instance_main() -> int {
    own log_a: string[] = [];
    own log_b: string[] = [];
    abandon_two_drop_resources(log_a, log_b);
    baml.sys.collect_garbage();
    log_a.length() + log_b.length()
}

test "drop_runs_once_per_distinct_instance" {
    assert.equal(drop_per_instance_main(), 2)
}

// Explicit `throws never` matches `baml.Drop.drop` directly and runs on GC.
class DropThrowsNeverR {
    log: string[],

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.push("cleaned");
        }
    }
}

function abandon_throws_never(log: string[]) -> void throws never {
    own _r = DropThrowsNeverR { log };
}

function drop_throws_never_main() -> string[] {
    own log: string[] = [];
    abandon_throws_never(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    log
}

test "drop_with_explicit_throws_never_is_accepted" {
    assert.equal(drop_throws_never_main(), ["cleaned"])
}

// The GC path is separately observable through an alias held by the caller.
class Resource {
    log: string[],

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.push("cleaned");
        }
    }
}

function abandon(log: string[]) -> void throws never {
    own resource = Resource { log };
    resource.log.push("created");
}

test "collect_garbage runs unreachable drop before returning" {
    own log: string[] = [];
    abandon(log);
    baml.sys.collect_garbage();
    assert.equal(log.length(), 2);
    assert.equal(log[0], "created");
    assert.equal(log[1], "cleaned")
}

// A `baml.Drop` local must stay rooted until its lexical scope exits, even
// after the last field read (`resource.log`) and even when a callee forces GC.
function push_after_gc(log: string[]) -> void throws never {
    baml.sys.collect_garbage();
    log.push("used");
}

function use_field_across_gc(log: string[]) -> void throws never {
    own resource = Resource { log };
    push_after_gc(resource.log);
    assert.equal(log, ["used"]);
}

test "drop local stays alive until lexical scope exit across GC" {
    own log: string[] = [];
    use_field_across_gc(log);
    baml.sys.collect_garbage();
    assert.equal(log, ["used", "cleaned"])
}

function use_param_across_gc(resource: Resource) -> void throws never {
    push_after_gc(resource.log);
    assert.equal(resource.log, ["used"]);
}

test "drop parameter stays alive until function exit across GC" {
    own log: string[] = [];
    use_param_across_gc(Resource { log });
    baml.sys.collect_garbage();
    assert.equal(log, ["used", "cleaned"])
}

test "drop local in inner block is collected after block exit" {
    own log: string[] = [];
    {
        own resource = Resource { log };
        push_after_gc(resource.log);
        assert.equal(log, ["used"]);
    }
    baml.sys.collect_garbage();
    log.push("after");
    assert.equal(log, ["used", "cleaned", "after"])
}

// Unused named binding (`own _guard = ...`) stays alive until its block exits.
test "unused drop binding stays alive until block exit" {
    own log: string[] = [];
    {
        own _guard = Resource { log };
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

class DropBox<T> {
    value: T,
}

class DropNode {
    next: DropNode?,
    resource: Resource,
}

function with_generic_drop<T>(x: T, log: string[]) -> void throws never {
    own _held = x;
    push_after_gc(log);
    assert.equal(log, ["used"]);
}

test "drop inside containers wrappers generics unions any and recursive classes" {
    // 1. Small list
    own list_log: string[] = [];
    {
        own xs: Resource[] = [Resource { log: list_log }];
        push_after_gc(xs[0].log);
        assert.equal(list_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(list_log, ["used", "cleaned"]);

    // 2. Large (> 8 KiB) array exercises escape analysis early-release interaction.
    // Built in a helper so `big` is the SOLE root holding the Resource.
    own big_log: string[] = [];
    {
        own big = make_big_resource_array(big_log);
        push_after_gc(big[0].log);
        assert.equal(big_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(big_log, ["used", "cleaned"]);

    // 3. Map
    own map_log: string[] = [];
    {
        own m: map<string, Resource> = { "k": Resource { log: map_log } };
        push_after_gc(m["k"].log);
        assert.equal(map_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(map_log, ["used", "cleaned"]);

    // 4. Tuple
    own tup_log: string[] = [];
    {
        own t: (Resource, int) = (Resource { log: tup_log }, 42);
        push_after_gc(t.0.log);
        assert.equal(tup_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(tup_log, ["used", "cleaned"]);

    // 5. Optional / union
    own opt_log: string[] = [];
    {
        own maybe: Resource? = Resource { log: opt_log };
        if (maybe != null) {
            push_after_gc(maybe.log);
        }
        assert.equal(opt_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(opt_log, ["used", "cleaned"]);

    // 6. Wrapper class
    own wrap_log: string[] = [];
    {
        own w = ResourceWrapper {
            inner: Resource { log: wrap_log },
        };
        push_after_gc(w.inner.log);
        assert.equal(wrap_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(wrap_log, ["used", "cleaned"]);

    // 7. Generic class instantiation `DropBox<Resource>`
    own box_log: string[] = [];
    {
        own b = DropBox {
            value: Resource { log: box_log },
        };
        push_after_gc(b.value.log);
        assert.equal(box_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(box_log, ["used", "cleaned"]);

    // 8. Generic function parameter `T`
    own gen_log: string[] = [];
    with_generic_drop(Resource { log: gen_log }, gen_log);
    baml.sys.collect_garbage();
    assert.equal(gen_log, ["used", "cleaned"]);

    // 9. `unknown` local
    own any_log: string[] = [];
    {
        own a: unknown = Resource { log: any_log };
        baml.sys.collect_garbage();
        any_log.push("used");
        assert.equal(any_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(any_log, ["used", "cleaned"]);

    // 10. Recursive class (cycle-safe `ty_may_contain_drop_hook`)
    own rec_log: string[] = [];
    {
        own node = DropNode {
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
test "drop local in loop iterations and break continue" {
    own logs: string[][] = [[], [], []];
    own i = 0;
    while (i < 3) {
        own resource = Resource { log: logs[i] };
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

test "reassignment keeps old drop alive across RHS evaluation" {
    own old_log: string[] = [];
    own new_log: string[] = [];
    {
        own resource = Resource { log: old_log };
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
    own resource: Resource = {
        if (cond) {
            return "early";
        }
        Resource { log }
    };
    push_after_gc(resource.log);
    assert.equal(log, ["used"]);
    "done"
}

test "early return inside drop initializer is safe" {
    own log1: string[] = [];
    assert.equal(early_exit_in_initializer(true, log1), "early");
    baml.sys.collect_garbage();
    assert.equal(log1, []);

    own log2: string[] = [];
    assert.equal(early_exit_in_initializer(false, log2), "done");
    baml.sys.collect_garbage();
    assert.equal(log2, ["used", "cleaned"])
}

// Interaction with `defer` (both normal exit and unwind on `throw`) and `catch`.
function drop_with_defer_normal(log: string[]) -> void throws never {
    own resource = Resource { log };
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

function drop_with_defer_and_throw(log: string[]) -> void throws string {
    own resource = Resource { log };
    defer {
        push_after_gc(resource.log);
        assert.equal(log, ["making_err", "used"]);
    }
    throw make_err_after_gc(resource.log);
}

test "drop stays alive through defer and throw unwind" {
    own normal_log: string[] = [];
    drop_with_defer_normal(normal_log);
    baml.sys.collect_garbage();
    assert.equal(normal_log, ["body", "used", "cleaned"]);

    own throw_log: string[] = [];
    own caught = drop_with_defer_and_throw(throw_log) catch (e) {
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

test "anonymous drop temporary stays alive for statement then collects" {
    own log: string[] = [];
    push_after_gc(Resource { log }.log);
    baml.sys.collect_garbage();
    log.push("after");
    assert.equal(log, ["used", "cleaned", "after"]);

    // Optional-chain root receiver stays rooted until the enclosing statement ends.
    own opt_log: string[] = [];
    push_after_gc(make_nullable_resource(opt_log)?.log ?? opt_log);
    baml.sys.collect_garbage();
    opt_log.push("after");
    assert.equal(opt_log, ["used", "cleaned", "after"])
}

function short_circuit_with_temp(cond: bool, log: string[]) -> bool throws never {
    cond && check_after_gc(Resource { log }.log)
}

test "anonymous drop temporary in short-circuit branch" {
    own true_log: string[] = [];
    own ok_true = short_circuit_with_temp(true, true_log);
    assert.equal(ok_true, true);
    baml.sys.collect_garbage();
    true_log.push("after");
    assert.equal(true_log, ["checked", "cleaned", "after"]);

    own false_log: string[] = [];
    own ok_false = short_circuit_with_temp(false, false_log);
    assert.equal(ok_false, false);
    baml.sys.collect_garbage();
    assert.equal(false_log, [])
}

test "anonymous drop temporary in own initializer collects right after the binding" {
    own log: string[] = [];
    own s = read_after_gc(Resource { log }.log);
    assert.equal(s, "ok");
    baml.sys.collect_garbage();
    log.push("after");
    assert.equal(log, ["read", "cleaned", "after"])
}

function make_big_resource_array(log: string[]) -> Resource[] throws never {
    own r = Resource { log };
    own big: Resource[] = [];
    own i = 0;
    while (i < 600) {
        big.push(r);
        i += 1;
    }
    big
}

// Scenario 1: Defaulted parameter holding a Drop value (explicit & omitted).
function use_default_param(log: string[], r: Resource = Resource { log }) -> void throws never {
    push_after_gc(r.log);
    assert.equal(log, ["used"]);
}

test "scenario 1: defaulted drop parameter stays alive until function exit" {
    own explicit_log: string[] = [];
    use_default_param(explicit_log, r = Resource { log: explicit_log });
    baml.sys.collect_garbage();
    assert.equal(explicit_log, ["used", "cleaned"]);

    own default_log: string[] = [];
    use_default_param(default_log);
    baml.sys.collect_garbage();
    assert.equal(default_log, ["used", "cleaned"])
}

// Scenario 2: Defaulted parameter whose default expression creates an anonymous Drop temp.
function with_default_temp(log: string[], s: string = read_after_gc(Resource { log }.log)) -> string
    throws never
{
    s
}

test "scenario 2: defaulted param temp does not break explicit or default call" {
    own explicit_log: string[] = [];
    assert.equal(with_default_temp(explicit_log, s = "explicit"), "explicit");
    baml.sys.collect_garbage();
    assert.equal(explicit_log, []);

    own default_log: string[] = [];
    assert.equal(with_default_temp(default_log), "ok");
    baml.sys.collect_garbage();
    assert.equal(default_log, ["read", "cleaned"])
}

// Scenario 3A: Closure capturing a Drop local.
function make_closure_holding_resource(log: string[]) -> () -> int throws never {
    own r = Resource { log };
    () -> int throws never { r.log.length() }
}

test "scenario 3a: closure capturing drop stays alive until block exit" {
    own log: string[] = [];
    {
        own _f = make_closure_holding_resource(log);
        push_after_gc(log);
        assert.equal(log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log, ["used", "cleaned"])
}

// Scenario 3B: Future<Resource> stays alive until block exit even without awaiting after GC.
function await_and_discard(fut: baml.future.Future<Resource, never>) -> void throws never {
    own _ = await fut;
}

test "scenario 3b: future holding drop stays alive until block exit" {
    own log: string[] = [];
    {
        own _fut = spawn { Resource { log } };
        // Join the spawned task and discard the returned reference so `_fut` is
        // the sole root holding the completed `Resource`.
        await_and_discard(_fut);
        push_after_gc(log);
        assert.equal(log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(log, ["used", "cleaned"])
}

// Scenario 4: Call to a `-> never` function while Drop local is in scope.
function fail_after_gc(log: string[]) -> never throws string {
    baml.sys.collect_garbage();
    log.push("before_throw");
    throw "boom";
}

function call_never_with_drop(log: string[]) -> void throws string {
    own r = Resource { log };
    fail_after_gc(r.log);
}

test "scenario 4: drop local stays alive during call to never function" {
    own log: string[] = [];
    own caught = call_never_with_drop(log) catch (e) {
        string => e,
    };
    assert.equal(caught, "boom");
    baml.sys.collect_garbage();
    assert.equal(log, ["before_throw", "cleaned"])
}

// Scenario 5: Guarded match scrutinee copy.
test "scenario 5: guarded match scrutinee stays alive across reassignment in guard" {
    own log1: string[] = [];
    own log2: string[] = [];
    {
        own r = Resource { log: log1 };
        match (r) {
            own Resource { log } if {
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

// Scenario 6: Chained `own a: own b = Resource { log };` binding.
test "scenario 6: chained own alias keeps drop alive after primary is reassigned" {
    own log1: string[] = [];
    own log2: string[] = [];
    {
        own a: own b = Resource { log: log1 };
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

// Scenario 7: Custom Iterator implementing baml.Drop in a `for` loop.
class DropIter {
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

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.push("cleaned");
        }
    }
}

test "scenario 7: drop iterator stays alive during for loop body" {
    own log: string[] = [];
    {
        for (
            own item_log in DropIter {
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

// Scenario 9: Captured Resource local, match/if own anonymous scrutinee, for/while own.
test "scenario 9: captured resource, anonymous match/if-own, for-in, while-own" {
    // 9a: Captured Resource local (Place::Deref(cell)) across GC.
    own cap_log: string[] = [];
    {
        own r = Resource { log: cap_log };
        own _peek = () -> int throws never { r.log.length() };
        push_after_gc(r.log);
        assert.equal(cap_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(cap_log, ["used", "cleaned"]);

    // 9b: Anonymous Resource scrutinee in `match` and `if own`.
    own match_log: string[] = [];
    match (Resource { log: match_log }) {
        own Resource { log } => {
            push_after_gc(log);
            assert.equal(match_log, ["used"]);
        },
    }
    baml.sys.collect_garbage();
    assert.equal(match_log, ["used", "cleaned"]);

    own if_own_log: string[] = [];
    own maybe_res = () -> Resource? throws never { Resource { log: if_own_log } };
    if own Resource { log } = maybe_res() {
        push_after_gc(log);
        assert.equal(if_own_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(if_own_log, ["used", "cleaned"]);

    // 9c: `for (own r in [Resource { log }])` and `while own`.
    own for_log: string[] = [];
    for (own r in [Resource { log: for_log }]) {
        push_after_gc(r.log);
        assert.equal(for_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(for_log, ["used", "cleaned"]);

    own wl_log: string[] = [];
    own count = 0;
    own next_res = () -> Resource? throws never {
        if (count == 0) {
            count += 1;
            return Resource { log: wl_log };
        }
        null
    };
    while own Resource { log } = next_res() {
        push_after_gc(log);
        assert.equal(wl_log, ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(wl_log, ["used", "cleaned"])
}

// Concurrent-GC multi-run testsets without explicit `collect_garbage()` inside
// `abandon()`, reproducing real-world cross-task GC contention under parallel
// test execution (`max_concurrency > 1`).
testset "concurrent_gc_drop_contention" {
    for (own i = 0; i < 4; i += 1) {
        test "abandon stays ordered under concurrent allocation " + i.to_string() with
            testing.Quorum(5, 5),
        {
            own log: string[] = [];
            abandon(log);
            baml.sys.collect_garbage();
            assert.equal(log, ["created", "cleaned"]);

            // Interleave default and explicit defaulted-param calls under contention.
            own dlog: string[] = [];
            assert.equal(with_default_temp(dlog, s = "explicit"), "explicit");
            assert.equal(with_default_temp(dlog), "ok");
            baml.sys.collect_garbage();
            assert.equal(dlog, ["read", "cleaned"])
        }
    }
}

testset "concurrent_gc_allocator_noise" {
    for (own i = 0; i < 4; i += 1) {
        test "alloc pressure " + i.to_string() with testing.Quorum(3, 3) {
            own j = 0;
            own acc: string[] = [];
            while (j < 200) {
                acc.push("noise_" + j.to_string());
                j += 1;
            }
            baml.sys.collect_garbage();
            assert.equal(acc.length(), 200)
        }
    }
}
