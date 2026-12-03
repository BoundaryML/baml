// BEP-042 / BEP-093 `baml.Cleanup` finalizer tests.
//
// A class registers a finalizer via an in-body `implements baml.Cleanup { function cleanup(self) -> void throws never { ... } }`.
// The finalizer body runs at most once per instance, whether invoked explicitly,
// via `defer`, generically via `T extends baml.Cleanup`, or by the garbage collector.
// The run-once guarantee is the per-instance latch flipped by `baml._cleanup_begin`.

// A class whose `cleanup` appends a marker to its own `log` field, so the
// number of markers observed after the fact is exactly the number of times the
// body ran.
class CleanupResource {
    log: string[],

    implements baml.Cleanup {
        function cleanup(self) -> void {
            self.log.push("cleaned");
        }
    }
}

// Two explicit `cleanup()` calls run the body exactly once: the latch is set
// on the first call, so the second is a no-op.
function cleanup_explicit_double_call_main() -> string[] {
    let r = CleanupResource { log: [] };
    r.cleanup();
    r.cleanup();
    r.log
}

test "cleanup_runs_once_on_explicit_double_call" {
    assert.equal(cleanup_explicit_double_call_main(), ["cleaned"])
}

// `defer { r.cleanup() }` invokes the finalizer at scope exit — after the
// block body — so the markers are ["body", "cleaned"].
function cleanup_via_defer_main() -> string[] {
    let r = CleanupResource { log: [] };
    {
        defer { r.cleanup() }
        r.log.push("body")
    };
    r.log
}

test "cleanup_runs_via_defer" {
    assert.equal(cleanup_via_defer_main(), ["body", "cleaned"])
}

// An explicit `cleanup()` runs the body and sets the latch; a later
// `defer { r.cleanup() }` sees the latch set and is a no-op. The body runs
// exactly once across both paths.
function cleanup_explicit_then_defer_main() -> string[] {
    let r = CleanupResource { log: [] };
    r.cleanup();
    {
        defer { r.cleanup() }
    };
    r.log
}

test "cleanup_explicit_then_defer_shares_one_latch" {
    assert.equal(cleanup_explicit_then_defer_main(), ["cleaned"])
}

// The latch is per-instance: cleaning `a` (twice) does not flip `b`'s latch,
// so each instance still runs its body exactly once → 1 + 1 markers total.
function cleanup_per_instance_main() -> int {
    let a = CleanupResource { log: [] };
    let b = CleanupResource { log: [] };
    a.cleanup();
    a.cleanup();
    b.cleanup();
    a.log.length() + b.log.length()
}

test "cleanup_runs_once_per_distinct_instance" {
    assert.equal(cleanup_per_instance_main(), 2)
}

// Explicit `throws never` matches `baml.Cleanup.cleanup` directly and gets the
// run-once latch.
class CleanupThrowsNeverR {
    log: string[],

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push("cleaned");
        }
    }
}

function cleanup_throws_never_main() -> string[] {
    let r = CleanupThrowsNeverR { log: [] };
    r.cleanup();
    r.cleanup();
    r.log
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
