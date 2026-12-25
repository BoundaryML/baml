// Function values and futures inside other values (tests/library_e2e.rs,
// "Function values and futures inside values"): issued with the declared
// type of their position, callable, and passed back with the value.

class Scaler {
    factor: int,
    scale: (x: int) -> int throws never,
}

function make_scaler(f: int) -> Scaler throws never {
    Scaler { factor: f, scale: (x: int) -> int { x * f } }
}

function apply_scaler(s: Scaler, x: int) -> int {
    let g = s.scale;
    g(x)
}

function make_fns(n: int) -> ((int) -> int throws never)[] throws never {
    [(x: int) -> int { x + n }, (x: int) -> int { x * n }]
}

// The sum of every function applied to `x`.
function apply_all(fs: ((int) -> int throws never)[], x: int) -> int {
    let total = 0;
    let i = 0;
    while (i < fs.length()) {
        let f = fs[i];
        total += f(x);
        i += 1;
    }
    total
}

class MaybeFn {
    name: string,
    f: ((int) -> int throws never)?,
}

function make_maybe(with_fn: bool) -> MaybeFn throws never {
    if (with_fn) {
        MaybeFn { name: "with", f: (x: int) -> int { x + 1 } }
    } else {
        MaybeFn { name: "without", f: null }
    }
}

function run_maybe(m: MaybeFn, x: int) -> int {
    match (m.f) {
        null => -1,
        let g: (int) -> int throws never => g(x),
    }
}

// The same closure under `unknown` (first) and under its function type
// (second): one handle, which gains the signature at the second crossing.
function same_fn_twice(n: int) -> (unknown, (int) -> int throws never) throws never {
    let f = (x: int) -> int { x + n };
    (f, f)
}

function echo_any(x: unknown) -> unknown throws never { x }

// A function value that crosses only under `unknown`: no signature.
function fn_as_unknown(n: int) -> unknown throws never {
    (x: int) -> int { x + n }
}

// A future inside a class.
class Job {
    id: int,
    result: baml.future.Future<int, never>,
}

function start_job(id: int, ms: int) -> Job {
    Job {
        id: id,
        result: spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
            id * 10
        },
    }
}

function await_job(j: Job) -> int { await j.result }

function await_future(f: baml.future.Future<int, never>) -> int { await f }

// A CSV reader with an `on_skip` callback (kept in its `_on_skip` field).
function make_reader_with(src: string, on_skip: (baml.csv.Error) -> null throws never) -> baml.csv.Reader {
    baml.csv.reader(src, options = baml.csv.ReaderOptions { has_header: true, on_error: "skip", on_skip: on_skip })
}

function make_reader(src: string) -> baml.csv.Reader {
    baml.csv.reader(src, options = baml.csv.ReaderOptions { has_header: true, on_error: "skip" })
}

// The records left in `r` (a skipped one calls `on_skip`).
function count_records(r: baml.csv.Reader) -> int {
    let n = 0;
    while (true) {
        match (r.next()) {
            let _rec: baml.csv.Record => { n += 1; },
            _ => { break; },
        }
    }
    n
}

// Function types with function types in their own signature (as in the
// shared fixture `function_calls`, `ns_host_callable_tests`).

/// A host callback handed a BAML closure, which it may call.
function hof(cb: (f: (x: int) -> int throws never) -> int) -> int {
    cb((x: int) -> int { x + 1 })
}

/// A host factory returns a host function that BAML then calls.
function call_returned_callback(factory: () -> ((int) -> string throws never) throws never, x: int) -> string {
    let callback = factory();
    callback(x)
}

function call_returned_callback_in_list(
    factory: () -> (((int) -> string throws never)[]) throws never,
    x: int,
) -> string {
    let callbacks = factory();
    let first = callbacks[0];
    first(x)
}

/// Two levels: the host callback gets a BAML function that takes a function.
function hof2(cb: (g: (f: (x: int) -> int throws never) -> int throws never) -> int throws never) -> int {
    cb((f: (x: int) -> int throws never) -> int { f(10) + 1 })
}

/// One closure passed twice in one host call: one handle.
function hof_twice(cb: (f: (x: int) -> int throws never, g: (x: int) -> int throws never) -> int throws never) -> int {
    let h = (x: int) -> int { x + 1 };
    cb(h, h)
}

/// A function value whose parameter is a function, returned to the host.
function make_applier() -> (f: (x: int) -> int throws never, x: int) -> int throws never {
    (f: (x: int) -> int throws never, x: int) -> int { f(x) * 2 }
}

// `type` values (reflect.Type), as in the shared fixture `function_calls`
// (`ns_go_type_tests`): they cross by description.

class TypeBox {
    direct: reflect.Type,
    optional: reflect.Type?,
    list: reflect.Type[],
    mapping: map<string, reflect.Type>,
}

class ReflectedClass {
    value: string,
}

enum ReflectedEnum {
    FIRST
    SECOND
}

class GenericBox<T> {
    value: T,
}

type ReflectedAlias = string[]

type RecTree = string | RecTree[]

function type_name(value: reflect.Type) -> string {
    value.to_string()
}

function round_trip_type(value: reflect.Type) -> reflect.Type {
    value
}

function types_equal(a: reflect.Type, b: reflect.Type) -> bool {
    a == b
}

function reflected_int() -> reflect.Type {
    int.type()
}

function reflected_container() -> reflect.Type {
    reflect.Type.of<map<string, int[]>>()
}

function reflected_union() -> reflect.Type {
    reflect.Type.of<int | string>()
}

function reflected_primitives() -> reflect.Type[] {
    [
        string.type(),
        int.type(),
        bigint.type(),
        float.type(),
        bool.type(),
        reflect.Type.of<null>(),
        uint8array.type(),
        reflect.Type.type(),
    ]
}

function reflected_literals() -> reflect.Type[] {
    [
        reflect.Type.of<"literal">(),
        reflect.Type.of<42>(),
        reflect.Type.of<42n>(),
        reflect.Type.of<true>(),
    ]
}

function get_reflected_class() -> reflect.Type {
    ReflectedClass.type()
}

function get_reflected_enum() -> reflect.Type {
    ReflectedEnum.type()
}

function get_reflected_alias() -> reflect.Type {
    reflect.Type.of<ReflectedAlias>()
}

function reflected_generic_class() -> reflect.Type {
    GenericBox<int>.type()
}

function reflected_rec_alias() -> reflect.Type {
    reflect.Type.of<RecTree>()
}

// Names the recursive alias in a signature, so the export table has it.
function echo_tree(t: RecTree) -> RecTree {
    t
}

function round_trip_optional_type(value: reflect.Type?) -> reflect.Type? {
    value
}

function round_trip_type_list(value: reflect.Type[]) -> reflect.Type[] {
    value
}

function round_trip_type_map(value: map<string, reflect.Type>) -> map<string, reflect.Type> {
    value
}

function round_trip_type_box(value: TypeBox) -> TypeBox {
    value
}

function round_trip_type_or_string(value: reflect.Type | string) -> reflect.Type | string {
    value
}

function call_type_callback(callback: (reflect.Type) -> reflect.Type, value: reflect.Type) -> reflect.Type {
    callback(value)
}
