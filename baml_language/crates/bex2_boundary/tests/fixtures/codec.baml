// The codec fixture (tests/codec_e2e.rs): every value kind in both forms,
// the union rules, refusals, depth, bigints, enums, tuples, maps, thrown
// values, handles and host values.

class Address {
    street: string,
    zip: int,
}

class Person {
    name: string,
    age: int,
    tags: string[],
    address: Address,
    nick: string?,
}

enum Color {
    Red
    Green
    Blue
}

class Boom {
    code: int,
    msg: string,
}

class Node {
    label: string,
    next: Node?,
}

function echo_int(x: int) -> int throws never { x }
function echo_float(x: float) -> float throws never { x }
function echo_bool(x: bool) -> bool throws never { x }
function echo_string(x: string) -> string throws never { x }
function echo_bytes(x: uint8array) -> uint8array throws never { x }
function echo_bigint(x: bigint) -> bigint throws never { x }
function bigint_double(x: bigint) -> bigint throws never { x * 2n }
function echo_null(x: null) -> null throws never { x }
function echo_person(p: Person) -> Person throws never { p }
function birthday(p: Person) -> Person throws never {
    Person { name: p.name, age: p.age + 1, tags: p.tags, address: p.address, nick: p.nick }
}
function echo_color(c: Color) -> Color throws never { c }
function next_color(c: Color) -> Color throws never {
    match (c) {
        Color.Red => Color.Green,
        Color.Green => Color.Blue,
        Color.Blue => Color.Red,
    }
}
function echo_opt(x: int?) -> int? throws never { x }
function echo_list(xs: int[]) -> int[] throws never { xs }
function echo_people(xs: Person[]) -> Person[] throws never { xs }
function echo_map(m: map<string, int>) -> map<string, int> throws never { m }
function echo_color_map(m: map<Color, int>) -> map<Color, int> throws never { m }
function echo_tuple(t: (int, string)) -> (int, string) throws never { t }

// The run-time type of a host tuple: declared, or self-described under
// `unknown` (each slot carries its item's type).
function tuple_has_declared_type(t: (int | string, bool)) -> bool throws never {
    reflect.Type.of_value(t) == reflect.Type.of<(int | string, bool)>()
}

function unknown_tuple_has_item_types(v: unknown) -> bool throws never {
    reflect.Type.of_value(v) == reflect.Type.of<(int, string)>()
}
function echo_union(x: int | string | Person) -> int | string | Person throws never { x }
function pick(flag: bool) -> int | string throws never {
    if (flag) { 1 } else { "one" }
}
function echo_unknown(x: unknown) -> unknown throws never { x }
function make_unknown() -> unknown throws never {
    let m: map<string, unknown> = { "n": 1, "s": "two", "c": Color.Blue };
    let xs: unknown[] = [1, 2.5, true, null, "x", m, Address { street: "Main", zip: 7 }];
    xs
}
function with_default(a: int, b: int = 10) -> int throws never { a + b }
function throws_boom(code: int) -> int throws Boom {
    throw Boom { code: code, msg: "kaboom" }
}
function panics() -> int {
    baml.sys.panic("bad")
}
function divide(a: int, b: int) -> int {
    a / b
}
function exits(code: int) -> int {
    baml.sys.exit(code)
}
function deep(n: int) -> unknown {
    let v: unknown = 0;
    let i = 0;
    while (i < n) {
        let next: unknown[] = [v];
        v = next;
        i += 1;
    }
    v
}
function cyclic() -> unknown {
    let xs: unknown[] = [];
    xs.push(xs);
    xs
}
function chain(n: int) -> Node {
    let head = Node { label: "0", next: null };
    let i = 1;
    while (i < n) {
        head = Node { label: `${i}`, next: head };
        i += 1;
    }
    head
}

class Note {
    text: string,
    meta: string?,
}
class Tag {
    text: string,
}
class Ua {
    n: int,
}
class Ub {
    n: int,
}
function u_int_float(x: int | float) -> int | float throws never { x }
function u_float_str(x: float | string) -> float | string throws never { x }
function u_list_str(x: int[] | string) -> int[] | string throws never { x }
function u_float_unknown(x: float | unknown) -> float | unknown throws never { x }
function u_lists(x: int[] | float[]) -> int[] | float[] throws never { x }
function u_note_tag(x: Note | Tag) -> Note | Tag throws never { x }
function u_amb(x: Ua | Ub) -> Ua | Ub throws never { x }
function u_str_lists(x: int[] | string[]) -> int[] | string[] throws never { x }
function u_color_int(x: Color | int) -> Color | int throws never { x }
function u_opts(x: int? | string?) -> int? | string? throws never { x }
class Cm {
    v: int | string,
}
function u_cm(x: Cm | bool) -> Cm | bool throws never { x }
function u_fl_is(x: float[] | (int | string)[]) -> float[] | (int | string)[] throws never { x }
function u_is_fl(x: (int | string)[] | float[]) -> (int | string)[] | float[] throws never { x }
function u_if_fl(x: (int | float)[] | float[]) -> (int | float)[] | float[] throws never { x }
function u_fl_if(x: float[] | (int | float)[]) -> float[] | (int | float)[] throws never { x }
function u_is_i(x: (int | string)[] | int[]) -> (int | string)[] | int[] throws never { x }
function u_nat_lists(x: (int | string)[] | (int | string | bool)[]) -> (int | string)[] | (int | string | bool)[] throws never { x }
function u_lt(x: int[] | (int, int)) -> int[] | (int, int) throws never { x }
function u_tl(x: (int, int) | int[]) -> (int, int) | int[] throws never { x }
class Hlt {
    v: int[] | (int, int),
}
function u_lt_field(h: Hlt) -> Hlt throws never { h }
function u_lt_elems(xs: (int[] | (int, int))[]) -> (int[] | (int, int))[] throws never { xs }

function echo_lists(x: string[] | int[]) -> string[] | int[] throws never { x }
function lit_big(x: 5n) -> 5n throws never { x }
function big_lit() -> bigint throws never { 9223372036854775808n }
function big_neg_lit() -> bigint throws never { -170141183460469231731687303715884105727n }
function pick_big(flag: bool) -> 1n | 2n throws never {
    if (flag) { 1n } else { 2n }
}
function oob(i: int) -> int {
    let a = [1, 2, 3];
    a[i]
}
function throw_str(s: string) -> int { throw s }
function missing_key(k: string) -> int {
    let m: map<string, int> = { "a": 1 };
    m[k]
}

function opt_union(x: (int | string)?) -> (int | string)? throws never { x }
function union_opt_member(x: (int | string)? | bool) -> (int | string)? | bool throws never { x }
type OptUnionOrBool = (int | string)? | bool;
function alias_ou(x: OptUnionOrBool) -> OptUnionOrBool throws never { x }
class HoldsOU {
    v: (int | string)? | bool,
}
function holds_ou(h: HoldsOU) -> HoldsOU throws never { h }
function list_ou(xs: ((int | string)? | bool)[]) -> ((int | string)? | bool)[] throws never { xs }
function dup_member(x: (int | bool)? | bool) -> (int | bool)? | bool throws never { x }
type A1 = int | bool;
function alias_dup(x: A1 | bool) -> A1 | bool throws never { x }
function null_nested(x: ((bool | null) | int) | bool) -> ((bool | null) | int) | bool throws never { x }
function throw_ou(x: (int | string)? | bool) -> int throws (int | string)? | bool { throw x }
function throw_lists(flag: bool) -> int throws string[] | int[] {
    if (flag) {
        let xs: int[] = [];
        throw xs
    } else {
        throw ["a"]
    }
}

// Lists and maps keep the element types they were built under.
function rt_lists(x: int[] | (int?)[]) -> int[] | (int?)[] throws never { x }
function rt_maps(x: map<string, int> | map<string, int?>) -> map<string, int> | map<string, int?> throws never { x }
function rt_built() -> int[] | (int?)[] throws never {
    let xs: (int?)[] = [1, 2];
    xs
}

// Handles: opaque and Rust-backed objects.
function dur(ms: int) -> baml.time.Duration throws never {
    baml.time.Duration.from_milliseconds(ms)
}
function dur_ns(d: baml.time.Duration) -> bigint throws never { d.to_nanoseconds() }
function durs(n: int) -> baml.time.Duration[] throws never {
    let out: baml.time.Duration[] = [];
    let i = 0;
    while (i < n) {
        out.push(baml.time.Duration.from_milliseconds(i));
        i += 1;
    }
    out
}
function dur_unknown(ms: int) -> unknown throws never {
    let d: unknown = baml.time.Duration.from_milliseconds(ms);
    d
}

// Host values.
function hv_echo(v: baml.host.Value) -> baml.host.Value throws never { v }
function hv_list(vs: baml.host.Value[]) -> baml.host.Value[] throws never { vs }
function hv_opt(v: baml.host.Value?) -> baml.host.Value? throws never { v }
function hv_count(vs: baml.host.Value[]) -> int throws never { vs.length() }

// Generic classes, read by the library.
class Box<T> {
    value: T,
}
function box_int(n: int) -> unknown throws never {
    let b: unknown = Box<int> { value: n };
    b
}

// Generic classes with their type arguments.
function box_of(n: int) -> Box<int> throws never { Box<int> { value: n } }
function unbox(b: Box<int>) -> int throws never { b.value }

// Host functions: what a reply turns into.
function cb_apply(f: (int) -> int, x: int) -> int { f(x) }
function cb_catch(f: (int) -> int) -> string {
    let r = {
        let _ = f(1);
        "no"
    } catch (e) {
        _ => "caught",
    };
    r
}

// Repeated host calls from one task, every answer kept (GC stress moves the
// closure in the caller's frame while the task waits).
function cb_many(f: (int) -> int, n: int) -> int[] {
    let out: int[] = [];
    let i = 0;
    while (i < n) {
        out.push(f(i));
        i += 1;
    }
    out
}

// Runtime Rust-backed objects (not made by the library) cross as handles:
// as a host function's argument and result, and inside `unknown`.
function cb_token(f: (baml.spawn.CancelToken) -> baml.spawn.CancelToken) -> bool {
    let t = baml.spawn.CancelToken.new();
    let back = f(t);
    let _ = back.cancel();
    t.is_cancelled()
}
function token_unknown() -> unknown throws never {
    let t: unknown = baml.spawn.CancelToken.new();
    t
}

// Values nested up to the format's depth limit (256), on every path.
function echo_node(n: Node) -> Node throws never { n }
type DeepTree = int | DeepTree[];
function echo_tree(t: DeepTree) -> DeepTree throws never { t }
function echo_json(j: json) -> json throws never { j }
function cb_unknown(f: () -> unknown) -> unknown { f() }
function cb_json(f: () -> json) -> json { f() }

// json at its self-reference positions: a function value taking json.
function make_jfn() -> (json) -> json throws never {
    (j: json) -> json { j }
}

// Reaches a builtin the native runtime implements now (reflection):
// exported.
function kind_of(x: unknown) -> bool throws never {
    let t = reflect.Type.of_value(x);
    true
}

// Reach builtins the native runtime implements under special dispatch (the
// log emitter and a call through reflection): exported.
function logged(x: int) -> int {
    log.info("logged");
    x + 1
}
function called_any(x: int) -> int {
    reflect.call_any(logged, { "x": x })
}

// Reaches a builtin the native runtime does not implement: not exported.
function span_now() -> bool throws never {
    let _ = reflect.Class.builder("Probe");
    true
}

// A generic function a host instantiates with a recursive alias.
function ident<T>(x: T) -> T throws never { x }

// Generic signatures a host instantiates: the scanner reads them as the
// decoder does (`T?` with T = `int?` is one presence byte).
function g_opt<T>(n: int, x: T?, h: unknown) -> T? throws never { x }
function g_or_int<T>(n: int, x: T | int, h: unknown) -> T | int throws never { x }
function g_list<T>(n: int, x: T[], h: unknown) -> T[] throws never { x }
function g_box<T>(n: int, x: Box<T>, h: unknown) -> Box<T> throws never { x }
class OptBox<T> {
    value: T?,
}
function g_optbox<T>(n: int, x: OptBox<T>, h: unknown) -> OptBox<T> throws never { x }

// json, json?, T? and lists and maps of them in a generic class, in a plain
// class and as parameters and results, and the same shapes for other
// recursive aliases: `describe` gives every one flat, and the codec takes
// the member indexes it lists.
type UJson = null | bool | int | string | UJson[] | map<string, UJson>;
class JBox<T> {
    plain: json,
    maybe: json?,
    value: T?,
    plains: json[],
    maybes: map<string, json?>,
    values: T?[],
    by_key: map<string, T?>,
}
function g_jbox<T>(n: int, x: JBox<T>, h: unknown) -> JBox<T> throws never { x }
class AliasHold {
    maybe: json?,
    maybes: json?[],
    maybe_by_key: map<string, json?>,
    tree: DeepTree?,
    trees: DeepTree?[],
    ujson: UJson?,
    ujsons: map<string, UJson?>,
}
function echo_alias_hold(n: int, x: AliasHold, h: unknown) -> AliasHold throws never { x }
// The same shapes as a parameter and a result.
function opt_json(n: int, x: json?, h: unknown) -> json? throws never { x }
function opt_json_list(n: int, x: json?[], h: unknown) -> json?[] throws never { x }
function opt_json_map(n: int, x: map<string, json?>, h: unknown) -> map<string, json?> throws never { x }
function opt_tree(n: int, x: DeepTree?, h: unknown) -> DeepTree? throws never { x }
function opt_tree_list(n: int, x: DeepTree?[], h: unknown) -> DeepTree?[] throws never { x }
function opt_tree_map(n: int, x: map<string, DeepTree?>, h: unknown) -> map<string, DeepTree?> throws never { x }
function opt_ujson(n: int, x: UJson?, h: unknown) -> UJson? throws never { x }
function opt_ujson_list(n: int, x: UJson?[], h: unknown) -> UJson?[] throws never { x }
function opt_ujson_map(n: int, x: map<string, UJson?>, h: unknown) -> map<string, UJson?> throws never { x }

// A projection through a pinned bound: `T.Item` with `T extends
// PSource<Item = string>` is `string` in the template and in every instance.
interface PSource {
  type Item
  function get(self) -> Self.Item throws never
}

class PText {
  text: string

  implements PSource {
    type Item = string

    function get(self) -> Self.Item {
      return self.text
    }
  }
}

function take_psource<T extends PSource<Item = string>>(source: T) -> T.Item throws never {
  source.get()
}

function give_pitem<T extends PSource<Item = string>>(source: T, item: T.Item) -> T.Item throws never {
  item
}

// Not pinned: `T.Item` is erased in the template and the implementor's
// binding in an instance (`T = PText`: `string`).
function take_open<T extends PSource>(source: T) -> T.Item throws never {
  source.get()
}

// One union written in two orders: one numbering (the canonical order:
// `bool` 0, `string` 1; `int` 0, `float` 1), and each place still matches
// a value that fits both members by its own written order.
function order_sb(x: string | bool) -> string | bool throws never { x }
function order_bs(x: bool | string) -> bool | string throws never { x }
function order_if(x: int | float) -> int | float throws never { x }
function order_fi(x: float | int) -> float | int throws never { x }
function order_la(x: string) -> "a" | string throws never { x }
function order_al(x: string) -> string | "a" throws never { x }

// One object, one handle id: the same object crossing several times. A
// `rust class` crosses as a handle (a cancel token here); every other class
// crosses by its fields.
function tok() -> baml.spawn.CancelToken throws never { baml.spawn.CancelToken.new() }
function tok_cancelled(t: baml.spawn.CancelToken) -> bool throws never { t.is_cancelled() }
// `n` tokens, the odd ones cancelled (so each handle can be told apart).
function toks(n: int) -> baml.spawn.CancelToken[] throws never {
    let out: baml.spawn.CancelToken[] = [];
    let i = 0;
    while (i < n) {
        let t = baml.spawn.CancelToken.new();
        if (i % 2 == 1) {
            let _ = t.cancel();
        }
        out.push(t);
        i += 1;
    }
    out
}
function tok_echo(t: baml.spawn.CancelToken) -> baml.spawn.CancelToken throws never { t }
function tok_twice(t: baml.spawn.CancelToken) -> baml.spawn.CancelToken[] throws never { [t, t] }
class TokPair {
    a: baml.spawn.CancelToken,
    b: baml.spawn.CancelToken,
}
function tok_pair(t: baml.spawn.CancelToken) -> TokPair throws never { TokPair { a: t, b: t } }
function tok_map(t: baml.spawn.CancelToken) -> map<string, baml.spawn.CancelToken> throws never { { "x": t, "y": t } }
function tok_or_int(t: baml.spawn.CancelToken) -> baml.spawn.CancelToken | int throws never { t }
function fn_twice() -> ((int) -> int throws never)[] throws never {
    let f = (x: int) -> int throws never { x + 1 };
    [f, f]
}
function cb_tok(f: (baml.spawn.CancelToken) -> baml.spawn.CancelToken throws never, t: baml.spawn.CancelToken) -> baml.spawn.CancelToken throws never { f(t) }
// A class with a field whose name starts with `_` crosses by its fields
// like any other (a leading underscore means nothing to the bridge).
class Secret {
    name: string,
    _token: string,
}
function echo_secret(s: Secret) -> Secret throws never { s }
