// Runtime regressions for exact-class spread lowering.
//
// Converted from crates/bex_vm/tests/class_spread_runtime.rs, where each case
// compiled a source string and ran a no-arg `bool` function through the real VM.
// Those entry points survive as top-level helpers, so each assertion is
// `assert.is_true(<helper>())`: a test-block local is boxed (VM quirk), so
// nothing is bound in a test block here.
//
// The corpus is one project, so every class and function carries a `Csr` /
// `csr_` prefix to stay clear of the other namespaces.

// ─── Spread of a generic factory result ─────────────────────────────────────
// The spread must preserve the callable field and the last field of the
// spread-from instance while the explicit `value:` entry overrides it.

class CsrTask<T> {
    value: T,
    transform: (T) -> T throws never,
    events: string[],
}

function csr_defaults<T>(own value: T, own transform: (T) -> T throws never) -> CsrTask<T> {
    CsrTask<T> { value: value, transform: transform, events: ["created"] }
}

function csr_generic_spread() -> bool {
    own task = CsrTask {
        ...csr_defaults<int>(1, (value: int) -> int { value + 1 }),
        value: 41,
    };
    borrow f = task.transform;
    f(task.value) == 42 && task.events == ["created"]
}

test "generic_spread_preserves_callable_and_last_field" {
    assert.is_true(csr_generic_spread())
}

// ─── Spread of a factory call with omitted defaulted parameters ─────────────
// The factory is called with only its required arguments, so the defaulted
// parameters are filled by the callee; the caller's frame must survive that
// fill and the spread that consumes the result.

class CsrTool {
    name: string,
}

class CsrOptions {
    budget: int,
    tools: CsrTool[],
    registry: CsrTool?,
    hook: CsrTool?,
    observers: CsrTool[],
    dispatch: (int[]) -> int[] throws never,
}

function csr_tool() -> CsrTool {
    CsrTool { name: "knowledge" }
}

function csr_dispatch(values: int[]) -> int[] throws never {
    values.clone()
}

function csr_option_defaults(
    own tools: CsrTool[],
    own callback: (int[]) -> int[] throws never,
    own registry: CsrTool? = null,
    own hook: CsrTool? = null,
    own observers: CsrTool[] = [],
) -> CsrOptions {
    CsrOptions {
        budget: 5,
        tools: tools,
        registry: registry,
        hook: hook,
        observers: observers,
        dispatch: callback,
    }
}

function csr_spread_with_omitted_defaults() -> bool {
    own options = CsrOptions {
        ...csr_option_defaults([csr_tool()], csr_dispatch),
        budget: 1,
    };
    borrow dispatch = options.dispatch;
    options.budget == 1 &&
        dispatch([1]).length() == 1 &&
        options.registry == null &&
        options.hook == null
}

test "spread_factory_call_with_omitted_defaults_preserves_caller_frame" {
    assert.is_true(csr_spread_with_omitted_defaults())
}

// ─── Members run in source order ────────────────────────────────────────────

class CsrPoint {
    x: int,
    mut y: int,
    z: int,
}

function csr_logged(mut log: string[], name: string, value: int) -> int {
    log.push(name);
    value
}

function csr_logged_point(mut log: string[], name: string) -> CsrPoint {
    log.push(name);
    CsrPoint { x: 7, y: 8, z: 9 }
}

function csr_spread_between_fields() -> string {
    own log: string[] = [];
    own p = CsrPoint {
        x: csr_logged(mut log, "x", 1),
        ...csr_logged_point(mut log, "first"),
        y: csr_logged(mut log, "y", 2),
        ...csr_logged_point(mut log, "second"),
        z: csr_logged(mut log, "z", 3),
    };
    `${log.join(",")} ${p.x} ${p.y} ${p.z}`
}

test "spread_and_fields_run_in_source_order_and_later_ones_win" {
    assert.equal(csr_spread_between_fields(), "x,first,y,second,z 7 8 3")
}

function csr_move(mut p: CsrPoint) -> int {
    p.y = 100;
    5
}

function csr_field_changes_spread_source() -> string {
    own p = CsrPoint { x: 1, y: 2, z: 3 };
    own q = CsrPoint { ...p, x: csr_move(mut p) };
    `${q.x} ${q.y} ${q.z} ${p.y}`
}

test "a_field_after_a_spread_cannot_change_what_was_copied" {
    assert.equal(csr_field_changes_spread_source(), "5 2 3 100")
}

function csr_point_at(y: int) -> CsrPoint {
    CsrPoint { x: 0, y: y, z: 0 }
}

// The checker reads members in the order they run, so the spread sees the
// `5` that the field before it wrote.
function csr_field_narrows_for_spread() -> int {
    own at: int? = null;
    own p = CsrPoint {
        x: {
            at = 5;
            1
        },
        ...csr_point_at(at),
    };
    p.y
}

test "a_spread_sees_what_an_earlier_field_assigned" {
    assert.equal(csr_field_narrows_for_spread(), 5)
}
