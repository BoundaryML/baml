// BEP-042 / BEP-093 `baml.Drop` finalizer tests.
//
// A class registers a finalizer via an in-body `implements baml.Drop { function drop(self) -> void throws never { ... } }`.
// Explicit user calls to `drop()` are a compile error (E0195); the finalizer
// body runs automatically when the garbage collector reclaims an unreachable
// instance, at most once per instance.

type DropLog = baml.sync.Mutex<string[]>;

function drop_log_new() -> DropLog throws never {
    baml.sync.Mutex.new([])
}

function drop_log_push(log: DropLog, entry: string) -> void throws never {
    log.with((g) -> {
    g.push(entry);
    })
}

function drop_log_snapshot(log: DropLog) -> string[] throws never {
    log.with((g) -> {
    g.clone()
    })
}

function drop_log_len(log: DropLog) -> int throws never {
    log.with((g) -> {
    g.length()
    })
}

// A class whose `drop` appends a marker to its own `log` field, so the
// number of markers observed after GC is exactly the number of times the
// body ran.
class DropResource {
    log: DropLog,

    implements baml.Drop {
        function drop(last self) -> void {
            drop_log_push(self.log, "cleaned");
        }
    }
}

function abandon_drop_resource(log: DropLog) -> void {
    own _r = DropResource { log: log.clone() };
}

// GC runs the finalizer once for an unreachable instance; a second GC does not
// re-run it.
function drop_gc_runs_once_main() -> string[] {
    own log = drop_log_new();
    abandon_drop_resource(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    drop_log_snapshot(log)
}

test "drop_runs_once_on_gc" {
    assert.equal(drop_gc_runs_once_main(), ["cleaned"])
}

// Distinct instances each run their finalizer once when reclaimed by GC.
function abandon_two_drop_resources(log_a: DropLog, log_b: DropLog) -> void {
    own _a = DropResource { log: log_a.clone() };
    own _b = DropResource { log: log_b.clone() };
}

function drop_per_instance_main() -> int {
    own log_a = drop_log_new();
    own log_b = drop_log_new();
    abandon_two_drop_resources(log_a, log_b);
    baml.sys.collect_garbage();
    drop_log_len(log_a) + drop_log_len(log_b)
}

test "drop_runs_once_per_distinct_instance" {
    assert.equal(drop_per_instance_main(), 2)
}

// Explicit `throws never` matches `baml.Drop.drop` directly and runs on GC.
class DropThrowsNeverR {
    log: DropLog,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            drop_log_push(self.log, "cleaned");
        }
    }
}

function abandon_throws_never(log: DropLog) -> void throws never {
    own _r = DropThrowsNeverR { log: log.clone() };
}

function drop_throws_never_main() -> string[] {
    own log = drop_log_new();
    abandon_throws_never(log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    drop_log_snapshot(log)
}

test "drop_with_explicit_throws_never_is_accepted" {
    assert.equal(drop_throws_never_main(), ["cleaned"])
}

// The GC path is separately observable through an alias held by the caller.
class Resource {
    log: DropLog,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            drop_log_push(self.log, "cleaned");
        }
    }
}

function abandon(log: DropLog) -> void throws never {
    own resource = Resource { log: log.clone() };
    drop_log_push(resource.log, "created");
}

test "collect_garbage runs unreachable drop before returning" {
    own log = drop_log_new();
    abandon(log);
    baml.sys.collect_garbage();
    own snap = drop_log_snapshot(log);
    assert.equal(snap.length(), 2);
    assert.equal(snap[0], "created");
    assert.equal(snap[1], "cleaned")
}

// A `baml.Drop` local must stay rooted until its lexical scope exits, even
// after the last field read (`resource.log`) and even when a callee forces GC.
function push_after_gc(log: DropLog) -> void throws never {
    baml.sys.collect_garbage();
    drop_log_push(log, "used");
}

function use_field_across_gc(log: DropLog) -> void throws never {
    own resource = Resource { log: log.clone() };
    push_after_gc(resource.log);
    assert.equal(drop_log_snapshot(log), ["used"]);
}

test "drop local stays alive until lexical scope exit across GC" {
    own log = drop_log_new();
    use_field_across_gc(log);
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(log), ["used", "cleaned"])
}

function use_param_across_gc(resource: Resource) -> void throws never {
    push_after_gc(resource.log);
    assert.equal(drop_log_snapshot(resource.log), ["used"]);
}

test "drop parameter stays alive until function exit across GC" {
    own log = drop_log_new();
    use_param_across_gc(Resource { log: log.clone() });
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(log), ["used", "cleaned"])
}

test "drop local in inner block is collected after block exit" {
    own log = drop_log_new();
    {
        own resource = Resource { log: log.clone() };
        push_after_gc(resource.log);
        assert.equal(drop_log_snapshot(log), ["used"]);
    }
    baml.sys.collect_garbage();
    drop_log_push(log, "after");
    assert.equal(drop_log_snapshot(log), ["used", "cleaned", "after"])
}

// Unused named binding (`let _guard = ...`) stays alive until its block exits.
test "unused drop binding stays alive until block exit" {
    own log = drop_log_new();
    {
        own _guard = Resource { log: log.clone() };
        baml.sys.collect_garbage();
        drop_log_push(log, "work");
        assert.equal(drop_log_snapshot(log), ["work"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(log), ["work", "cleaned"])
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

function with_generic_drop<T>(own x: T, log: DropLog) -> void throws never {
    own _held = x;
    push_after_gc(log);
    assert.equal(drop_log_snapshot(log), ["used"]);
}

test "drop inside containers wrappers generics unions any and recursive classes" {
    // 1. Small list
    own list_log = drop_log_new();
    {
        own xs: Resource[] = [Resource { log: list_log.clone() }];
        push_after_gc(xs[0].log);
        assert.equal(drop_log_snapshot(list_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(list_log), ["used", "cleaned"]);

    // 2. Large (> 8 KiB) array exercises escape analysis early-release interaction.
    // Built in a helper so `big` is the SOLE root holding the Resource.
    own big_log = drop_log_new();
    {
        own big = make_big_resource_array(big_log);
        push_after_gc(big[0].log);
        assert.equal(drop_log_snapshot(big_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(big_log), ["used", "cleaned"]);

    // 3. Map
    own map_log = drop_log_new();
    {
        own m: map<string, Resource> = { "k": Resource { log: map_log.clone() } };
        push_after_gc(m["k"].log);
        assert.equal(drop_log_snapshot(map_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(map_log), ["used", "cleaned"]);

    // 4. Tuple
    own tup_log = drop_log_new();
    {
        own t: (Resource, int) = (Resource { log: tup_log.clone() }, 42);
        push_after_gc(t.0.log);
        assert.equal(drop_log_snapshot(tup_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(tup_log), ["used", "cleaned"]);

    // 5. Optional / union
    own opt_log = drop_log_new();
    {
        own maybe: Resource? = Resource { log: opt_log.clone() };
        if (maybe != null) {
            push_after_gc(maybe.log);
        }
        assert.equal(drop_log_snapshot(opt_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(opt_log), ["used", "cleaned"]);

    // 6. Wrapper class
    own wrap_log = drop_log_new();
    {
        own w = ResourceWrapper {
            inner: Resource { log: wrap_log.clone() },
        };
        push_after_gc(w.inner.log);
        assert.equal(drop_log_snapshot(wrap_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(wrap_log), ["used", "cleaned"]);

    // 7. Generic class instantiation `DropBox<Resource>`
    own box_log = drop_log_new();
    {
        own b = DropBox {
            value: Resource { log: box_log.clone() },
        };
        push_after_gc(b.value.log);
        assert.equal(drop_log_snapshot(box_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(box_log), ["used", "cleaned"]);

    // 8. Generic function parameter `T`
    own gen_log = drop_log_new();
    with_generic_drop(Resource { log: gen_log.clone() }, gen_log);
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(gen_log), ["used", "cleaned"]);

    // 9. `unknown` local
    own any_log = drop_log_new();
    {
        own a: unknown = Resource { log: any_log.clone() };
        baml.sys.collect_garbage();
        drop_log_push(any_log, "used");
        assert.equal(drop_log_snapshot(any_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(any_log), ["used", "cleaned"]);

    // 10. Recursive class (cycle-safe `ty_may_contain_drop_hook`)
    own rec_log = drop_log_new();
    {
        own node = DropNode {
            next: null,
            resource: Resource { log: rec_log.clone() },
        };
        push_after_gc(node.resource.log);
        assert.equal(drop_log_snapshot(rec_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(rec_log), ["used", "cleaned"])
}

// Loops with `break` and `continue`: local stays alive for its iteration and
// becomes collectible once the iteration ends or breaks out.
test "drop local in loop iterations and break continue" {
    own logs: DropLog[] = [drop_log_new(), drop_log_new(), drop_log_new()];
    own i = 0;
    while (i < 3) {
        own resource = Resource { log: logs[i].clone() };
        push_after_gc(resource.log);
        assert.equal(drop_log_snapshot(logs[i]), ["used"]);
        i += 1;
        if (i == 1) {
            continue;
        }
        if (i == 2) {
            break;
        }
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(logs[0]), ["used", "cleaned"]);
    assert.equal(drop_log_snapshot(logs[1]), ["used", "cleaned"]);
    assert.equal(drop_log_snapshot(logs[2]), [])
}

// Reassignment keeps the old binding alive while the RHS executes, then allows
// the old binding to be collected while the new binding stays rooted until exit.
function replace_after_gc(old_log: DropLog, new_log: DropLog) -> Resource throws never {
    baml.sys.collect_garbage();
    drop_log_push(old_log, "used");
    assert.equal(drop_log_snapshot(old_log), ["used"]);
    Resource { log: new_log.clone() }
}

test "reassignment keeps old drop alive across RHS evaluation" {
    own old_log = drop_log_new();
    own new_log = drop_log_new();
    {
        own resource = Resource { log: old_log.clone() };
        resource = replace_after_gc(resource.log, new_log);
        baml.sys.collect_garbage();
        assert.equal(drop_log_snapshot(old_log), ["used", "cleaned"]);
        push_after_gc(resource.log);
        assert.equal(drop_log_snapshot(new_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(new_log), ["used", "cleaned"])
}

// Early exit inside an initializer must not read an uninitialized binding.
function early_exit_in_initializer(cond: bool, log: DropLog) -> string throws never {
    own resource: Resource = {
        if (cond) {
            return "early";
        }
        Resource { log: log.clone() }
    };
    push_after_gc(resource.log);
    assert.equal(drop_log_snapshot(log), ["used"]);
    "done"
}

test "early return inside drop initializer is safe" {
    own log1 = drop_log_new();
    assert.equal(early_exit_in_initializer(true, log1), "early");
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(log1), []);

    own log2 = drop_log_new();
    assert.equal(early_exit_in_initializer(false, log2), "done");
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(log2), ["used", "cleaned"])
}

// Interaction with `defer` (both normal exit and unwind on `throw`) and `catch`.
function drop_with_defer_normal(log: DropLog) -> void throws never {
    own resource = Resource { log: log.clone() };
    defer {
        push_after_gc(resource.log);
        assert.equal(drop_log_snapshot(log), ["body", "used"]);
    }
    drop_log_push(log, "body");
}

function make_err_after_gc(log: DropLog) -> string throws never {
    baml.sys.collect_garbage();
    drop_log_push(log, "making_err");
    "boom"
}

function drop_with_defer_and_throw(log: DropLog) -> void throws string {
    own resource = Resource { log: log.clone() };
    defer {
        push_after_gc(resource.log);
        assert.equal(drop_log_snapshot(log), ["making_err", "used"]);
    }
    throw make_err_after_gc(resource.log);
}

test "drop stays alive through defer and throw unwind" {
    own normal_log = drop_log_new();
    drop_with_defer_normal(normal_log);
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(normal_log), ["body", "used", "cleaned"]);

    own throw_log = drop_log_new();
    own caught = drop_with_defer_and_throw(throw_log) catch (e) {
        string => e,
    };
    assert.equal(caught, "boom");
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(throw_log), ["making_err", "used", "cleaned"])
}

// Statement-level anonymous temporaries (e.g. `push_after_gc(Resource { log }.log)`):
// kept alive for the enclosing statement / conditional branch, then collectible
// immediately after the statement finishes.
function check_after_gc(log: DropLog) -> bool throws never {
    baml.sys.collect_garbage();
    drop_log_push(log, "checked");
    true
}

function read_after_gc(log: DropLog) -> string throws never {
    baml.sys.collect_garbage();
    drop_log_push(log, "read");
    "ok"
}

function make_nullable_resource(log: DropLog) -> Resource? throws never {
    Resource { log: log.clone() }
}

test "anonymous drop temporary stays alive for statement then collects" {
    own log = drop_log_new();
    push_after_gc(Resource { log: log.clone() }.log);
    baml.sys.collect_garbage();
    drop_log_push(log, "after");
    assert.equal(drop_log_snapshot(log), ["used", "cleaned", "after"]);

    // Optional-chain root receiver stays rooted until the enclosing statement ends.
    own opt_log = drop_log_new();
    push_after_gc(make_nullable_resource(opt_log)?.log ?? opt_log);
    baml.sys.collect_garbage();
    drop_log_push(opt_log, "after");
    assert.equal(drop_log_snapshot(opt_log), ["used", "cleaned", "after"])
}

function short_circuit_with_temp(cond: bool, log: DropLog) -> bool throws never {
    cond && check_after_gc(Resource { log: log.clone() }.log)
}

test "anonymous drop temporary in short-circuit branch" {
    own true_log = drop_log_new();
    own ok_true = short_circuit_with_temp(true, true_log);
    assert.equal(ok_true, true);
    baml.sys.collect_garbage();
    drop_log_push(true_log, "after");
    assert.equal(drop_log_snapshot(true_log), ["checked", "cleaned", "after"]);

    own false_log = drop_log_new();
    own ok_false = short_circuit_with_temp(false, false_log);
    assert.equal(ok_false, false);
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(false_log), [])
}

test "anonymous drop temporary in let initializer collects right after let" {
    own log = drop_log_new();
    own s = read_after_gc(Resource { log: log.clone() }.log);
    assert.equal(s, "ok");
    baml.sys.collect_garbage();
    drop_log_push(log, "after");
    assert.equal(drop_log_snapshot(log), ["read", "cleaned", "after"])
}

function make_big_resource_array(log: DropLog) -> Resource[] throws never {
    own big: Resource[] = [];
    own i = 0;
    while (i < 600) {
        big.push(Resource { log: if (i == 0) { log.clone() } else { drop_log_new() } });
        i += 1;
    }
    big
}

// Scenario 1: Defaulted parameter holding a Drop value (explicit & omitted).
function use_default_param(log: DropLog, r: Resource = Resource { log: log.clone() }) -> void throws never {
    push_after_gc(r.log);
    assert.equal(drop_log_snapshot(log), ["used"]);
}

test "scenario 1: defaulted drop parameter stays alive until function exit" {
    own explicit_log = drop_log_new();
    use_default_param(explicit_log, r = Resource { log: explicit_log.clone() });
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(explicit_log), ["used", "cleaned"]);

    own default_log = drop_log_new();
    use_default_param(default_log);
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(default_log), ["used", "cleaned"])
}

// Scenario 2: Defaulted parameter whose default expression creates an anonymous Drop temp.
function with_default_temp(log: DropLog, s: string = read_after_gc(Resource { log: log.clone() }.log)) -> string
    throws never
{
    s
}

test "scenario 2: defaulted param temp does not break explicit or default call" {
    own explicit_log = drop_log_new();
    assert.equal(with_default_temp(explicit_log, s = "explicit"), "explicit");
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(explicit_log), []);

    own default_log = drop_log_new();
    assert.equal(with_default_temp(default_log), "ok");
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(default_log), ["read", "cleaned"])
}

// Scenario 3A: Closure capturing a Drop local.
function make_closure_holding_resource(log: DropLog) -> () -> int throws never {
    own r = Resource { log: log.clone() };
    () -> int throws never |own r| { drop_log_len(r.log) }
}

test "scenario 3a: closure capturing drop stays alive until block exit" {
    own log = drop_log_new();
    {
        own _f = make_closure_holding_resource(log);
        push_after_gc(log);
        assert.equal(drop_log_snapshot(log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(log), ["used", "cleaned"])
}

// Scenario 3B: Future<Resource> stays alive until block exit even without awaiting after GC.
test "scenario 3b: future holding drop stays alive until block exit" {
    own log = drop_log_new();
    own ch = baml.sync.Channel.new<bool>();
    scope {
        own _fut = spawn {
            own r = Resource { log: log.clone() };
            ch.send(true);
            r
        };
        // Wait for the spawned task to construct `Resource` without awaiting
        // `_fut`, so `_fut` is the sole root holding the completed `Resource`.
        own _ = ch.recv();
        push_after_gc(log);
        assert.equal(drop_log_snapshot(log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(log), ["used", "cleaned"])
}

// Scenario 4: Call to a `-> never` function while Drop local is in scope.
function fail_after_gc(log: DropLog) -> never throws string {
    baml.sys.collect_garbage();
    drop_log_push(log, "before_throw");
    throw "boom";
}

function call_never_with_drop(log: DropLog) -> void throws string {
    own r = Resource { log: log.clone() };
    fail_after_gc(r.log);
}

test "scenario 4: drop local stays alive during call to never function" {
    own log = drop_log_new();
    own caught = call_never_with_drop(log) catch (e) {
        string => e,
    };
    assert.equal(caught, "boom");
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(log), ["before_throw", "cleaned"])
}

// Scenario 5: Guarded match scrutinee keep-alive + compile-time rejection of
// mutating a borrowed scrutinee inside a match guard.
test "scenario 5: guarded match scrutinee stays alive across reassignment in guard" {
    // Reassigning `r` inside a guard while `r` is borrowed by `borrow Resource { log }`
    // is rejected at compile time under ownership.
    own rejected = {
        own _ = reflect.Package.compile({ "main.baml": `
            class Res {
                log: int[],
                implements baml.Drop {
                    function drop(last self) -> void throws never {}
                }
            }
            function f() -> void throws never {
                own r = Res { log: [1] };
                match (r) {
                    borrow Res { log } if {
                        r = Res { log: [2] };
                        log.length() > 0
                    } => {},
                    _ => {},
                }
            }
        ` });
        false
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics.some((d) -> bool {
            d.message.includes("is lent to")
        }),
        _ => false,
    };
    assert.is_true(rejected);

    // An owned anonymous scrutinee stays alive through both guard and arm across GC.
    own log1 = drop_log_new();
    match (Resource { log: log1.clone() }) {
        borrow Resource { log } if check_after_gc(log) => {
            push_after_gc(log);
            assert.equal(drop_log_snapshot(log1), ["checked", "used"]);
        },
        _ => {},
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(log1), ["checked", "used", "cleaned"])
}

// Scenario 6: Chained `own a: own b = Resource { log };` binding is rejected
// under ownership because a non-copy value cannot have two `own` bindings.
test "scenario 6: chained let alias keeps drop alive after primary is reassigned" {
    own rejected = {
        own _ = reflect.Package.compile({ "main.baml": `
            class Res {
                log: int[],
                implements baml.Drop {
                    function drop(last self) -> void throws never {}
                }
            }
            function f() -> void throws never {
                own a: own b = Res { log: [1] };
                a = Res { log: [2] };
            }
        ` });
        false
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics.some((d) -> bool {
            d.message.includes("cannot create a nested binding inside an `own` binding")
        }),
        _ => false,
    };
    assert.is_true(rejected)
}

// Scenario 7: Custom Iterator implementing baml.Drop in a `for` loop.
class DropIter {
    log: DropLog,
    mut emitted: bool,

    implements baml.iter.Iterable {
        type Item = DropLog;
        type Error = never;

        function iter(own self) -> baml.iter.Iterator<Item = DropLog, Error = never> throws never {
            self
        }
    }

    implements baml.iter.Iterator {
        type Item = DropLog;
        type Error = never;

        function next(mut self) -> DropLog | baml.iter.Done throws never {
            if (self.emitted) {
                return baml.iter.Done {};
            }
            self.emitted = true;
            self.log.clone()
        }
    }

    implements baml.Drop {
        function drop(last self) -> void throws never {
            drop_log_push(self.log, "cleaned");
        }
    }
}

test "scenario 7: drop iterator stays alive during for loop body" {
    own log = drop_log_new();
    {
        for (
            own item_log in DropIter {
                log: log.clone(),
                emitted: false,
            }
        ) {
            push_after_gc(item_log);
            assert.equal(drop_log_snapshot(log), ["used"]);
            break;
        }
        baml.sys.collect_garbage();
        drop_log_push(log, "after_loop");
        assert.equal(drop_log_snapshot(log), ["used", "cleaned", "after_loop"]);
    }
}

// Scenario 9: Captured Resource local, match/if-let anonymous scrutinee, for/while-let.
test "scenario 9: captured resource, anonymous match/if-let, for-in, while-let" {
    // 9a: Captured Resource local (Place::Deref(cell)) across GC.
    own cap_log = drop_log_new();
    {
        own r = Resource { log: cap_log.clone() };
        borrow _peek = () -> int throws never { drop_log_len(r.log) };
        push_after_gc(r.log);
        assert.equal(drop_log_snapshot(cap_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(cap_log), ["used", "cleaned"]);

    // 9b: Anonymous Resource scrutinee in `match` and `if let`.
    own match_log = drop_log_new();
    match (Resource { log: match_log.clone() }) {
        borrow Resource { log } => {
            push_after_gc(log);
            assert.equal(drop_log_snapshot(match_log), ["used"]);
        },
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(match_log), ["used", "cleaned"]);

    own iflet_log = drop_log_new();
    borrow maybe_res = () -> Resource? throws never { Resource { log: iflet_log.clone() } };
    if borrow Resource { log } = maybe_res() {
        push_after_gc(log);
        assert.equal(drop_log_snapshot(iflet_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(iflet_log), ["used", "cleaned"]);

    // 9c: `for (let r in [Resource { log }])` and `while let`.
    own for_log = drop_log_new();
    for (own r in [Resource { log: for_log.clone() }]) {
        push_after_gc(r.log);
        assert.equal(drop_log_snapshot(for_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(for_log), ["used", "cleaned"]);

    own wl_log = drop_log_new();
    own count = 0;
    borrow mut next_res = () -> Resource? throws never |mut count| {
        if (count == 0) {
            count += 1;
            return Resource { log: wl_log.clone() };
        }
        null
    };
    while borrow Resource { log } = next_res() {
        push_after_gc(log);
        assert.equal(drop_log_snapshot(wl_log), ["used"]);
    }
    baml.sys.collect_garbage();
    assert.equal(drop_log_snapshot(wl_log), ["used", "cleaned"])
}

// Concurrent-GC multi-run testsets without explicit `collect_garbage()` inside
// `abandon()`, reproducing real-world cross-task GC contention under parallel
// test execution (`max_concurrency > 1`).
testset "concurrent_gc_drop_contention" {
    for (own i = 0; i < 4; i += 1) {
        test "abandon stays ordered under concurrent allocation " + i.to_string() with
            testing.Quorum(5, 5),
        {
            own log = drop_log_new();
            abandon(log);
            baml.sys.collect_garbage();
            assert.equal(drop_log_snapshot(log), ["created", "cleaned"]);

            // Interleave default and explicit defaulted-param calls under contention.
            own dlog = drop_log_new();
            assert.equal(with_default_temp(dlog, s = "explicit"), "explicit");
            assert.equal(with_default_temp(dlog), "ok");
            baml.sys.collect_garbage();
            assert.equal(drop_log_snapshot(dlog), ["read", "cleaned"])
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
