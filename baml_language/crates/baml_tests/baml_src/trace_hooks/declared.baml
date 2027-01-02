global initial_metadata_len = trace.current_context().metadata.length();

class _CountsInner {
    mut hooks: int,
    mut bodies: int,
    mut defaults: int,
}

class Counts {
    inner: baml.sync.Mutex<_CountsInner>,

    function new() -> Counts throws never {
        Counts { inner: baml.sync.Mutex.new(_CountsInner { hooks: 0, bodies: 0, defaults: 0 }) }
    }

    function clone(self) -> Counts throws never {
        Counts { inner: self.inner.clone() }
    }

    function inc_hooks(self) -> void throws never {
        self.inner.with((d) -> {
        d.hooks += 1;
        })
    }

    function inc_bodies(self) -> void throws never {
        self.inner.with((d) -> {
        d.bodies += 1;
        })
    }

    function inc_defaults(self) -> void throws never {
        self.inner.with((d) -> {
        d.defaults += 1;
        })
    }

    function hooks(self) -> int throws never {
        self.inner.with((d) -> {
        d.hooks
        })
    }

    function bodies(self) -> int throws never {
        self.inner.with((d) -> {
        d.bodies
        })
    }

    function defaults(self) -> int throws never {
        self.inner.with((d) -> {
        d.defaults
        })
    }
}

function resolved_default(counts: Counts) -> int {
    counts.inc_defaults();
    7
}

function decide(
    counts: Counts,
    value: int,
    settings: trace.Settings,
    unused: int = 9,
) -> trace.Options? throws never {
    counts.inc_hooks();
    assert.equal(value, 7);
    assert.equal(unused, 9);
    assert.equal(settings.mode, trace.Mode.Span);
    assert.equal(settings.capture.inputs, true);
    assert.equal(settings.context.metadata["caller"], "kept");
    own snapshot_copy = { ...settings.context.metadata };
    snapshot_copy["snapshot_only"] = "changed";
    assert.equal(trace.current_context().metadata["root"], "inherited");
    assert.equal(trace.current_context().metadata.length(), initial_metadata_len + 1);
    (
        () -> {
            assert.equal(trace.current_context().metadata["hook_local"], "isolated");
        }
    )($trace = trace.context(metadata = { "hook_local": "isolated" }));
    trace.hidden().context(metadata = { "decision": "hidden" })
}

/// baml:$trace=decide
function defaulted(counts: Counts, value: int = resolved_default(counts)) -> int {
    counts.inc_bodies();
    assert.equal(trace.current_context().metadata["decision"], "hidden");
    assert.equal(trace.current_context().metadata["caller"], "kept");
    assert.equal(trace.current_context().metadata["root"], "inherited");
    assert.equal(trace.current_context().metadata.length(), initial_metadata_len + 3);
    value
}

test "declared hooks bind defaults once and isolate context" {
    own counts = Counts.new();
    (
        () -> {
            assert.equal(
                defaulted(
                    counts,
                    $trace = trace.span(inputs = true).context(metadata = { "caller": "kept" }),
                ),
                7,
            );
            assert.equal(
                defaulted(
                    value = 7,
                    counts = counts,
                    $trace = trace.span(inputs = true).context(metadata = { "caller": "kept" }),
                ),
                7,
            );
            assert.equal(trace.current_context().metadata.length(), initial_metadata_len + 1);
        }
    )($trace = trace.context(metadata = { "root": "inherited" }));
    assert.equal(counts.hooks(), 2);
    assert.equal(counts.bodies(), 2);
    assert.equal(counts.defaults(), 1);
}

function forbidden_hook(
    counts: Counts,
    n: int,
    original: trace.Settings,
    settings: trace.Settings,
) -> trace.Options? throws never {
    counts.inc_defaults();
    null
}

/// baml:$trace=forbidden_hook
function cycle_hook(
    counts: Counts,
    n: int,
    settings: trace.Settings,
) -> trace.Options? throws never {
    counts.inc_hooks();
    cycle_helper(counts);
    null
}

/// baml:$trace=cycle_hook
function recursive(counts: Counts, n: int) -> int {
    counts.inc_bodies();
    if (n > 0) {
        recursive(counts, n - 1);
    }
    n
}

function cycle_helper(counts: Counts) -> void {
    recursive(counts, 0);
}

test "hook suppression is transitive but ordinary target recursion selects again" {
    own counts = Counts.new();
    assert.equal(recursive(counts, 3), 3);
    assert.equal(counts.hooks(), 4);
    assert.equal(counts.bodies(), 8);
    assert.equal(counts.defaults(), 0);
}

function panic_hook(counts: Counts, settings: trace.Settings) -> trace.Options? throws never {
    counts.inc_hooks();
    baml.sys.panic("hook failure")
}

function exit_hook(counts: Counts, settings: trace.Settings) -> trace.Options? throws never {
    counts.inc_hooks();
    baml.sys.exit(7)
}

/// baml:$trace=panic_hook
function after_panic(counts: Counts) -> int {
    counts.inc_bodies();
    11
}

/// baml:$trace=exit_hook
function after_exit(counts: Counts) -> int {
    counts.inc_bodies();
    12
}

test "panic and exit hooks fall back and restore selection" {
    own counts = Counts.new();
    assert.equal(after_panic(counts), 11);
    assert.equal(after_exit(counts), 12);
    assert.equal(after_panic(counts), 11);
    assert.equal(counts.hooks(), 3);
    assert.equal(counts.bodies(), 3);
}

function zero_hook() -> trace.Options throws never {
    trace.hidden().context(metadata = { "zero": true })
}

/// baml:$trace=zero_hook
function zero_target() -> int {
    assert.equal(trace.current_context().metadata["zero"], true);
    1
}

/// baml:$trace=trace.span
function all_default_target() -> int {
    2
}

function optional_hook(marker: string = "default") -> trace.Options throws never {
    trace.context(metadata = { "optional_hook": marker })
}

/// baml:$trace=optional_hook
function optional_target() -> int {
    assert.equal(trace.current_context().metadata["optional_hook"], "default");
    3
}

function generic_hook<T>(
    counts: Counts,
    value: T,
    settings: trace.Settings,
) -> trace.Options? throws never {
    counts.inc_hooks();
    null
}

/// baml:$trace=generic_hook
function generic_target<T>(counts: Counts, own value: T) -> T {
    counts.inc_bodies();
    value
}

test "zero all default generic and indirect hooks execute" {
    assert.equal(zero_target(), 1);
    own indirect = zero_target;
    assert.equal(indirect(), 1);
    assert.equal(all_default_target(), 2);
    assert.equal(optional_target(), 3);
    own counts = Counts.new();
    assert.equal(generic_target(counts, "text"), "text");
    assert.equal(generic_target(counts, 42), 42);
    own typed = generic_target<string>;
    assert.equal(typed(counts, "indirect"), "indirect");
    assert.equal(counts.hooks(), 3);
    assert.equal(counts.bodies(), 3);
}

interface Worker {
    function work(self, value: int) -> int throws never;
}

class Desk {
    counts: Counts,

    /// baml:$trace=method_hook
    function direct(self, value: int) -> int {
        self.counts.inc_bodies();
        value
    }

    implements Worker {
        /// baml:$trace=method_hook
        function work(self, value: int) -> int {
            self.counts.inc_bodies();
            value
        }
    }
}

function method_hook(
    desk: Desk,
    value: int,
    settings: trace.Settings,
) -> trace.Options? throws never {
    desk.counts.inc_hooks();
    null
}

function through_interface(worker: Worker) -> int {
    worker.work(3)
}

function through_generic<T extends Worker>(worker: T) -> int {
    worker.work(4)
}

test "receiver interface virtual and native callback calls execute one hook" {
    own counts = Counts.new();
    own desk = Desk { counts: counts.clone() };
    assert.equal(desk.direct(1), 1);
    borrow bound = desk.direct;
    assert.equal(bound(2), 2);
    assert.equal(through_interface(desk), 3);
    assert.equal(through_generic(desk), 4);
    assert.equal([5, 6].map((v: int) -> int { bound(v) }), [5, 6]);
    assert.equal(counts.hooks(), 6);
    assert.equal(counts.bodies(), 6);
}

class SpawnState {
    counts: Counts,
    release: baml.sync.Mutex<bool>,
    done: baml.sync.Mutex<bool>,

    function clone(self) -> SpawnState throws never {
        SpawnState {
            counts: self.counts.clone(),
            release: self.release.clone(),
            done: self.done.clone(),
        }
    }
}

function delayed_child(state: SpawnState) -> void {
    while (true) {
        if (state.release.with((rel) -> { rel })) {
            break;
        }
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    }
    recursive(state.counts, 0);
    state.done.with((d) -> {
        d = true;
    });
}

function async_hook(state: SpawnState, settings: trace.Settings) -> trace.Options? throws never {
    state.counts.inc_hooks();
    scope {
        own awaited = spawn {
            cycle_helper(state.counts);
        };
        await awaited;
    }
    own detached_state = state.clone();
    global_spawn |own detached_state| {
        delayed_child(detached_state);
    };
    null
}

/// baml:$trace=async_hook
function async_target(state: SpawnState) -> int {
    state.release.with((rel) -> {
        rel = true;
    });
    while (true) {
        if (state.done.with((d) -> { d })) {
            break;
        }
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    }
    state.counts.inc_bodies();
    19
}

test "hook suppression survives await and children outliving the hook" {
    own counts = Counts.new();
    own state = SpawnState {
        counts: counts.clone(),
        release: baml.sync.Mutex.new(false),
        done: baml.sync.Mutex.new(false),
    };
    own unrelated_counts = Counts.new();
    scope {
        own unrelated = spawn { recursive(unrelated_counts, 0) };
        assert.equal(async_target(state), 19);
        assert.equal(await unrelated, 0);
    }
    assert.equal(counts.hooks(), 1);
    assert.equal(counts.bodies(), 3);
    assert.equal(unrelated_counts.hooks(), 1);
    assert.equal(unrelated_counts.bodies(), 2);
    assert.equal(recursive(counts, 0), 0);
    assert.equal(counts.hooks(), 2);
}

function context_hook(value: string, settings: trace.Settings) -> trace.Options? throws never {
    if (value == "null") {
        return null;
    }
    trace.hidden().context(
        distinct_id = "hook",
        metadata = { "winner": "hook", "removed": null, "added": true },
    )
}

/// baml:$trace=context_hook
function context_target(value: string) -> trace.Context {
    trace.current_context()
}

function with_initial_metadata(
    initial: map<string, string | int | float | bool>,
    values: map<string, string | int | float | bool>,
) -> map<string, string | int | float | bool> {
    own expected: map<string, string | int | float | bool> = {};
    for (borrow key in initial.keys()) {
        expected[key] = initial[key];
    }
    for (borrow key in values.keys()) {
        expected[key] = values[key];
    }
    expected
}

test "hook options preserve caller context and reservation context wins" {
    own initial = trace.current_context().metadata;
    (
        () -> {
            own caller = trace.span(inputs = true).context(
                distinct_id = "caller",
                metadata = { "winner": "caller", "caller": true },
            );
            own ordinary = context_target("options", $trace = caller);
            assert.equal(ordinary.distinct_id, "hook");
            assert.equal(
                ordinary.metadata,
                with_initial_metadata(
                    initial,
                    {
                        "winner": "hook",
                        "caller": true,
                        "added": true,
                        "root": true,
                    },
                ),
            );
            own unchanged = context_target("null", $trace = caller);
            assert.equal(unchanged.distinct_id, "caller");
            assert.equal(
                unchanged.metadata,
                with_initial_metadata(
                    initial,
                    {
                        "winner": "caller",
                        "caller": true,
                        "root": true,
                        "removed": true,
                    },
                ),
            );
            own reserved = context_target("options", $trace = caller.reserve());
            assert.equal(reserved.distinct_id, "caller");
            assert.equal(
                reserved.metadata,
                with_initial_metadata(
                    initial,
                    {
                        "winner": "caller",
                        "caller": true,
                        "added": true,
                        "root": true,
                    },
                ),
            );
        }
    )($trace = trace.context(metadata = { "root": true, "removed": true }));
}

function failing_default(counts: Counts) -> int throws string {
    counts.inc_defaults();
    throw "argument preparation";
}

function preparation_hook(
    counts: Counts,
    value: int,
    settings: trace.Settings,
) -> trace.Options? throws never {
    counts.inc_hooks();
    null
}

/// baml:$trace=preparation_hook
function failing_target(counts: Counts, value: int = failing_default(counts)) -> int {
    counts.inc_bodies();
    value
}

test "failed argument defaults do not execute a hook or target body" {
    own counts = Counts.new();
    own result = failing_target(counts) catch (error) {
        string => 99
    };
    assert.equal(result, 99);
    assert.equal(counts.defaults(), 1);
    assert.equal(counts.hooks(), 0);
    assert.equal(counts.bodies(), 0);
    assert.equal(recursive(counts, 0), 0);
    assert.equal(counts.hooks(), 1);
}
