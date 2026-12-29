const initial_metadata_len = trace.current_context().metadata.length();

class CountsData {
    hooks: int,
    bodies: int,
    defaults: int,
}

type Counts = baml.sync.Mutex<CountsData>

function new_counts() -> Counts throws never {
    baml.sync.Mutex.new(CountsData { hooks: 0, bodies: 0, defaults: 0 })
}

function inc_hooks(counts: Counts) -> void throws never {
    counts.with((mut c: CountsData) -> void { c.hooks += 1; })
}

function inc_bodies(counts: Counts) -> void throws never {
    counts.with((mut c: CountsData) -> void { c.bodies += 1; })
}

function inc_defaults(counts: Counts) -> void throws never {
    counts.with((mut c: CountsData) -> void { c.defaults += 1; })
}

function read_counts(counts: Counts) -> CountsData throws never {
    counts.with((mut c: CountsData) -> CountsData { c.clone() })
}

function resolved_default(counts: Counts) -> int {
    inc_defaults(counts);
    7
}

function decide(
    counts: Counts,
    value: int,
    settings: trace.Settings,
    unused: int = 9,
) -> trace.Options? throws never {
    inc_hooks(counts);
    assert.equal(value, 7);
    assert.equal(unused, 9);
    assert.equal(settings.mode, trace.Mode.Span);
    assert.equal(settings.capture.inputs, true);
    assert.equal(settings.context.metadata["caller"], "kept");
    let meta = settings.context.metadata.clone();
    meta["snapshot_only"] = "changed";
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
    inc_bodies(counts);
    assert.equal(trace.current_context().metadata["decision"], "hidden");
    assert.equal(trace.current_context().metadata["caller"], "kept");
    assert.equal(trace.current_context().metadata["root"], "inherited");
    assert.equal(trace.current_context().metadata.length(), initial_metadata_len + 3);
    value
}

test "declared hooks bind defaults once and isolate context" {
    let counts = new_counts();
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
    let snapshot = read_counts(counts);
    assert.equal(snapshot.hooks, 2);
    assert.equal(snapshot.bodies, 2);
    assert.equal(snapshot.defaults, 1);
}

function forbidden_hook(
    counts: Counts,
    n: int,
    original: trace.Settings,
    settings: trace.Settings,
) -> trace.Options? throws never {
    inc_defaults(counts);
    null
}

/// baml:$trace=forbidden_hook
function cycle_hook(
    counts: Counts,
    n: int,
    settings: trace.Settings,
) -> trace.Options? throws never {
    inc_hooks(counts);
    cycle_helper(counts);
    null
}

/// baml:$trace=cycle_hook
function recursive(counts: Counts, n: int) -> int {
    inc_bodies(counts);
    if (n > 0) {
        recursive(counts, n - 1);
    }
    n
}

function cycle_helper(counts: Counts) -> void {
    recursive(counts, 0);
}

test "hook suppression is transitive but ordinary target recursion selects again" {
    let counts = new_counts();
    assert.equal(recursive(counts, 3), 3);
    let snapshot = read_counts(counts);
    assert.equal(snapshot.hooks, 4);
    assert.equal(snapshot.bodies, 8);
    assert.equal(snapshot.defaults, 0);
}

function panic_hook(counts: Counts, settings: trace.Settings) -> trace.Options? throws never {
    inc_hooks(counts);
    baml.sys.panic("hook failure")
}

function exit_hook(counts: Counts, settings: trace.Settings) -> trace.Options? throws never {
    inc_hooks(counts);
    baml.sys.exit(7)
}

/// baml:$trace=panic_hook
function after_panic(counts: Counts) -> int {
    inc_bodies(counts);
    11
}

/// baml:$trace=exit_hook
function after_exit(counts: Counts) -> int {
    inc_bodies(counts);
    12
}

test "panic and exit hooks fall back and restore selection" {
    let counts = new_counts();
    assert.equal(after_panic(counts), 11);
    assert.equal(after_exit(counts), 12);
    assert.equal(after_panic(counts), 11);
    let snapshot = read_counts(counts);
    assert.equal(snapshot.hooks, 3);
    assert.equal(snapshot.bodies, 3);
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
    inc_hooks(counts);
    null
}

/// baml:$trace=generic_hook
function generic_target<T>(counts: Counts, value: T) -> T {
    inc_bodies(counts);
    value.clone()
}

test "zero all default generic and indirect hooks execute" {
    assert.equal(zero_target(), 1);
    let indirect = zero_target;
    assert.equal(indirect(), 1);
    assert.equal(all_default_target(), 2);
    assert.equal(optional_target(), 3);
    let counts = new_counts();
    assert.equal(generic_target(counts, "text"), "text");
    assert.equal(generic_target(counts, 42), 42);
    let typed = generic_target<string>;
    assert.equal(typed(counts, "indirect"), "indirect");
    let snapshot = read_counts(counts);
    assert.equal(snapshot.hooks, 3);
    assert.equal(snapshot.bodies, 3);
}

interface Worker {
    function work(self, value: int) -> int throws never;
}

class Desk {
    counts: Counts,

    /// baml:$trace=method_hook
    function direct(self, value: int) -> int {
        inc_bodies(self.counts);
        value
    }

    implements Worker {
        /// baml:$trace=method_hook
        function work(self, value: int) -> int {
            inc_bodies(self.counts);
            value
        }
    }
}

function method_hook(
    desk: Desk,
    value: int,
    settings: trace.Settings,
) -> trace.Options? throws never {
    inc_hooks(desk.counts);
    null
}

function through_interface(worker: Worker) -> int {
    worker.work(3)
}

function through_generic<T extends Worker>(worker: T) -> int {
    worker.work(4)
}

test "receiver interface virtual and native callback calls execute one hook" {
    let counts = new_counts();
    let desk = Desk { counts };
    assert.equal(desk.direct(1), 1);
    let bound = desk.direct;
    assert.equal(bound(2), 2);
    assert.equal(through_interface(desk), 3);
    assert.equal(through_generic(desk), 4);
    assert.equal([5, 6].map(bound), [5, 6]);
    let snapshot = read_counts(counts);
    assert.equal(snapshot.hooks, 6);
    assert.equal(snapshot.bodies, 6);
}

class SpawnState {
    counts: Counts,
    release: baml.sync.Mutex<bool>,
    done: baml.sync.Mutex<bool>,
}

function get_flag(flag: baml.sync.Mutex<bool>) -> bool throws never {
    flag.with((mut v: bool) -> bool { v })
}

function delayed_child(state: SpawnState) -> void {
    while (!get_flag(state.release)) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    }
    recursive(state.counts, 0);
    state.done.set(true);
}

function async_hook(state: SpawnState, settings: trace.Settings) -> trace.Options? throws never {
    inc_hooks(state.counts);
    let awaited = spawn {
        cycle_helper(state.counts);
    };
    await awaited;
    let detached = spawn {
        delayed_child(state);
    };
    null
}

/// baml:$trace=async_hook
function async_target(state: SpawnState) -> int {
    state.release.set(true);
    while (!get_flag(state.done)) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    }
    inc_bodies(state.counts);
    19
}

test "hook suppression survives await and children outliving the hook" {
    let counts = new_counts();
    let state = SpawnState {
        counts,
        release: baml.sync.Mutex.new(false),
        done: baml.sync.Mutex.new(false),
    };
    let unrelated_counts = new_counts();
    let unrelated = spawn { recursive(unrelated_counts, 0) };
    assert.equal(async_target(state), 19);
    assert.equal(await unrelated, 0);
    let snap = read_counts(counts);
    let unrelated_snap = read_counts(unrelated_counts);
    assert.equal(snap.hooks, 1);
    assert.equal(snap.bodies, 3);
    assert.equal(unrelated_snap.hooks, 1);
    assert.equal(unrelated_snap.bodies, 2);
    assert.equal(recursive(counts, 0), 0);
    assert.equal(read_counts(counts).hooks, 2);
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
    let expected: map<string, string | int | float | bool> = {};
    for (let key in initial.keys()) {
        expected[key] = initial[key];
    }
    for (let key in values.keys()) {
        expected[key] = values[key];
    }
    expected
}

test "hook options preserve caller context and reservation context wins" {
    let initial = trace.current_context().metadata;
    (
        () -> {
            let caller = trace.span(inputs = true).context(
                distinct_id = "caller",
                metadata = { "winner": "caller", "caller": true },
            );
            let ordinary = context_target("options", $trace = caller);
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
            let unchanged = context_target("null", $trace = caller);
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
            let reserved = context_target("options", $trace = caller.reserve());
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
    inc_defaults(counts);
    throw "argument preparation";
}

function preparation_hook(
    counts: Counts,
    value: int,
    settings: trace.Settings,
) -> trace.Options? throws never {
    inc_hooks(counts);
    null
}

/// baml:$trace=preparation_hook
function failing_target(counts: Counts, value: int = failing_default(counts)) -> int {
    inc_bodies(counts);
    value
}

test "failed argument defaults do not execute a hook or target body" {
    let counts = new_counts();
    let result = failing_target(counts) catch (error) {
        string => 99
    };
    assert.equal(result, 99);
    let snap = read_counts(counts);
    assert.equal(snap.defaults, 1);
    assert.equal(snap.hooks, 0);
    assert.equal(snap.bodies, 0);
    assert.equal(recursive(counts, 0), 0);
    assert.equal(read_counts(counts).hooks, 1);
}
