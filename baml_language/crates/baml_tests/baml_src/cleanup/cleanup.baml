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
