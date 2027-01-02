// End-to-end tests: class type-args threaded through instances, methods, and
// runtime class matching.
//
// Converted from crates/baml_tests/tests/class_type_args_at_runtime.rs.
// All test bodies are moved into top-level helper functions to avoid the
// test-block local-boxing VM bug (locals holding instances behave incorrectly
// when passed to calls or compared in test blocks).

class Box<T> {
    value: T

    function describe(self) -> string {
        reflect.Type.of<T>().to_string()
    }
}

class Box2<T> {
    function make_describer(self) -> () -> string throws never {
        return () -> string { reflect.Type.of<T>().to_string() }
    }
}

class Foo<T> { value: T }

// ─── Issue #2: method can read class-level type arg ───────────────────────────

function method_sees_class_type_arg_int_fn() -> string {
    own b: Box<int> = Box { value: 42 };
    b.describe()
}

test "method_sees_class_type_arg_int" {
    assert.equal(method_sees_class_type_arg_int_fn(), "int")
}

function method_sees_class_type_arg_string_fn() -> string {
    own b: Box<string> = Box { value: "hi" };
    b.describe()
}

test "method_sees_class_type_arg_string" {
    assert.equal(method_sees_class_type_arg_string_fn(), "string")
}

function method_sees_composite_class_type_arg_fn() -> string {
    own inner: Box<int> = Box { value: 1 };
    own outer: Box<Box<int>> = Box { value: inner };
    outer.describe()
}

// NOTE: reflect.Type.of<T>().to_string() includes the namespace segment, so
// the result is "class_type_args_at_runtime.Box<int>", not bare "Box<int>".
test "method_sees_composite_class_type_arg" {
    assert.equal(method_sees_composite_class_type_arg_fn(), "class_type_args_at_runtime.Box<int>")
}

// ─── Issue #9: union dispatch disambiguates by class type args ────────────────

function pick(x: Foo<int> | Foo<string>) -> string {
    match (x) {
        Foo<int>    => "int",
        Foo<string> => "string",
    }
}

function union_dispatch_generic_class_int_fn() -> string {
    pick(Foo<int> { value: 7 })
}

test "union_dispatch_generic_class_int" {
    assert.equal(union_dispatch_generic_class_int_fn(), "int")
}

function union_dispatch_generic_class_string_fn() -> string {
    pick(Foo<string> { value: "x" })
}

test "union_dispatch_generic_class_string" {
    assert.equal(union_dispatch_generic_class_string_fn(), "string")
}

// ─── Issue #9: match-type dispatch respects class type args ──────────────────

function check_foo(f: Foo<int> | Foo<string>) -> bool {
    match (f) {
        Foo<int> => true,
        Foo<string> => false,
    }
}

function is_type_parametric_class_same_args_fn() -> bool {
    check_foo(Foo<int> { value: 1 })
}

test "is_type_parametric_class_same_args" {
    assert.is_true(is_type_parametric_class_same_args_fn())
}

function is_type_parametric_class_different_args_fn() -> bool {
    check_foo(Foo<string> { value: "x" })
}

test "is_type_parametric_class_different_args" {
    assert.is_true(!is_type_parametric_class_different_args_fn())
}

function check_foo_bare(f: Foo<int> | string) -> bool {
    match (f) {
        Foo<int> => true,
        _ => false,
    }
}

function is_type_bare_class_still_matches_fn() -> bool {
    check_foo_bare(Foo<int> { value: 1 })
}

test "is_type_bare_class_still_matches" {
    assert.is_true(is_type_bare_class_still_matches_fn())
}

// ─── Closure inside method captures class T ──────────────────────────────────

function closure_inside_method_captures_class_type_arg_fn() -> string {
    own b: Box2<int> = Box2 { };
    own describe = b.make_describer();
    describe()
}

test "closure_inside_method_captures_class_type_arg" {
    assert.equal(closure_inside_method_captures_class_type_arg_fn(), "int")
}

function closure_inside_method_survives_gc_fn() -> string {
    own b: Box2<int> = Box2 { };
    own describe = b.make_describer();

    // Trigger allocation pressure with many short-lived arrays so the
    // GC has chances to run and move objects, including the closure's
    // captured class type args.
    own i = 0;
    while (i < 500) {
        own tmp = [i, i + 1, i + 2];
        i = i + 1;
    }

    describe()
}

test "closure_inside_method_survives_gc" {
    assert.equal(closure_inside_method_survives_gc_fn(), "int")
}

// ─── Repeated interface calls into a generic impl ────────────────────────────
// After its first call, a dispatch site remembers the callee, and later calls'
// frames share the impl's type arguments with that memo. A `let type` in the
// body writes the frame's type arguments; the write must stay in that call.
// Two instantiations alternate at one site, and allocation in between gives
// the collector chances to run while frames hold shared arguments.

interface DescribesWith {
    function describe_with(self, extra: reflect.Type) -> string throws never
}

class Tagged<T> {
    value: T

    implements DescribesWith {
        function describe_with(self, extra: reflect.Type) -> string {
            own before = reflect.Type.of<T>().to_string();
            let type X = extra;
            own tmp = [before, before];
            before + "/" + reflect.Type.of<X>().to_string() + "/" + reflect.Type.of<T>().to_string()
        }
    }
}

function repeated_generic_impl_calls_fn() -> string {
    own items: DescribesWith[] = [Tagged<int> { value: 1 }, Tagged<string> { value: "a" }];
    own out = "";
    for (own i = 0; i < 6; i += 1) {
        out += items[i % 2].describe_with(bool.type()) + ";";
    }
    out
}

test "repeated_generic_impl_calls_keep_their_type_args" {
    assert.equal(
        repeated_generic_impl_calls_fn(),
        "int/bool/int;string/bool/string;int/bool/int;string/bool/string;int/bool/int;string/bool/string;",
    )
}

// ─── Generic class runtime hooks (ToString, ToJson, Equals, Hash, Drop) ───

class HookLog {
    entries: baml.sync.Mutex<string[]>,

    implements baml.Clone {}
}

class HookBox<T> {
    id: int,
    value: T,
    log: HookLog,

    implements baml.ToString {
        function to_string(self) -> string throws never {
            `HookBox<${reflect.Type.of<T>().to_string()}>(${self.id})`
        }
    }

    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws never {
            { "ty": reflect.Type.of<T>().to_string(), "id": self.id }
        }
    }

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.log.entries.with((g) -> {
                g.push(`eq:${reflect.Type.of<T>().to_string()}`);
            });
            self.id == other.id && (self.value is T) && (other.value is T)
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.log.entries.with((g) -> {
                g.push(`hash:${reflect.Type.of<T>().to_string()}`);
            });
            self.id.hash(state);
        }
    }
}

function generic_hooks_see_class_type_args_fn() -> string {
    own log = HookLog { entries: baml.sync.Mutex.new([]) };
    own bi: HookBox<int> = HookBox { id: 7, value: 42, log: log.clone() };
    own bs: HookBox<string> = HookBox { id: 8, value: "hi", log: log.clone() };
    own j = `${baml.json.stringify(bi)},${baml.json.stringify(bs)}`;
    own s = `${bi},${bs}`;

    own m: map<HookBox<int>, int> = {};
    own k1: HookBox<int> = HookBox { id: 5, value: 100, log: log.clone() };
    own k2: HookBox<int> = HookBox { id: 5, value: 200, log: log.clone() };
    own eq_ok = k1 == k2;
    m[k1] = 555;
    own m_hit = m[k2];
    log.entries.with((entries) -> {
    own has_eq = entries.some((e: string) -> bool { e == "eq:int" });
    own has_hash = entries.some((e: string) -> bool { e == "hash:int" });
    `${s}|${j}|${m_hit},${eq_ok},${has_eq},${has_hash}`
    })
}

test "generic_hooks_see_class_type_args" {
    assert.equal(
        generic_hooks_see_class_type_args_fn(),
        "HookBox<int>(7),HookBox<string>(8)|{\"ty\":\"int\",\"id\":7},{\"ty\":\"string\",\"id\":8}|555,true,true,true",
    )
}

// ─── Non-zero `self` parameter position on generic interface dispatch ────────

interface Pairable {
    function later(n: int, x: Self) -> string throws never
}

class LaterTagged<T> {
    value: T,

    implements Pairable {
        function later(n: int, x: Self) -> string throws never {
            borrow _ = x;
            `${n}:${reflect.Type.of<T>().to_string()}`
        }
    }
}

function call_later_fn(p: Pairable, n: int) -> string throws never {
    Pairable.later(n, p)
}

function non_first_self_generic_dispatch_fn() -> string {
    own a: Pairable = LaterTagged<int> { value: 1 };
    own b: Pairable = LaterTagged<string> { value: "x" };
    `${call_later_fn(a, 7)},${call_later_fn(b, 9)}`
}

test "non_first_self_generic_dispatch" {
    assert.equal(non_first_self_generic_dispatch_fn(), "7:int,9:string")
}

// ─── Nested generic Envelope<Tag> reflection & JSON decode ───────────────────

class Tag {
    id: int,
    note: string,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            Tag { id: baml.json.to<int>(j), note: "decoded" }
        }
    }
}

class Envelope<T> {
    item: T,
}

function parse_envelope<T>(raw: string) -> T {
    baml.json.to<T>(baml.json.parse(raw))
}

function nested_generic_envelope_reflect_and_json_fn() -> string {
    own e1 = baml.json.to<Envelope<Tag>>(baml.json.parse("{\"item\":1}"));
    own e2 = parse_envelope<Envelope<Tag>>("{\"item\":2}");
    own cls = reflect.Type.of<Envelope<Tag>>().as_class() ?? throw "Envelope<Tag> is a class";
    own field_ty = cls.fields()[0].type.to_string();
    `${e1.item.id}:${e1.item.note},${e2.item.id}:${e2.item.note}|${field_ty}`
}

test "nested_generic_envelope_reflect_and_json" {
    assert.equal(
        nested_generic_envelope_reflect_and_json_fn(),
        "1:decoded,2:decoded|class_type_args_at_runtime.Tag",
    )
}
