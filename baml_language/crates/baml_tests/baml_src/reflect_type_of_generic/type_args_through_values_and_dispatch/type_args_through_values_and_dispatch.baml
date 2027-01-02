// Runtime type arguments reach `reflect.Type.of<T>()` and `x is T` through
// forwarding calls, generic class methods, closures, generic function
// values called indirectly, interface dispatch with a scoped `let type`, and
// interface dispatch where `self` is not the first parameter.

class Tag {
    name: string,
}

// Checks the reflected type and `is T` agree, so a lost type argument shows
// up as "WRONG" rather than a plausible label.
function ty_label<T>() -> string throws never {
    own t = reflect.Type.of<T>();
    if (t == reflect.Type.of<int>() && (1 is T) && !("a" is T)) {
        "int"
    } else if (t == reflect.Type.of<string>() && ("a" is T) && !(1 is T)) {
        "string"
    } else if (t == reflect.Type.of<bool>() && (true is T) && !(1 is T)) {
        "bool"
    } else if (t == reflect.Type.of<Tag>() && (Tag { name: "x" } is T) && !(1 is T)) {
        "Tag"
    } else {
        "WRONG"
    }
}

function fwd_label<T>() -> string throws never {
    ty_label<T>()
}

function make_fn_describer<T>() -> () -> string throws never {
    return () -> string throws never { ty_label<T>() }
}

function reflect_elem<T>(x: T) -> reflect.Type throws never {
    borrow _ = x;
    reflect.Type.of<T>()
}

class Box2<T> {
    value: T,

    function describe(self) -> string throws never {
        ty_label<T>()
    }

    function make_describer(self) -> () -> string throws never {
        return () -> string throws never { ty_label<T>() }
    }
}

interface DescribesWith {
    function describe_with(self, extra: reflect.Type) -> string throws never
}

interface Pairable {
    function later(n: int, x: Self) -> string throws never
}

class Tagged<T> {
    value: T,

    implements DescribesWith {
        // The class `T` must survive a scoped `let type X` binding in the
        // same frame, before and after it.
        function describe_with(self, extra: reflect.Type) -> string throws never {
            own before = ty_label<T>();
            let type X = extra;
            own _tmp = [before, before];
            own mid = ty_label<X>();
            own after = ty_label<T>();
            `${before}/${mid}/${after}`
        }
    }

    implements Pairable {
        function later(n: int, x: Self) -> string throws never {
            borrow _ = x;
            `${n}:${ty_label<T>()}`
        }
    }
}

// The receiver is the second argument of the interface function.
function call_later(p: Pairable, n: int) -> string throws never {
    Pairable.later(n, p)
}

function closures_after_allocation() -> string throws never {
    own b_int: Box2<int> = Box2 { value: 42 };
    own b_str: Box2<string> = Box2 { value: "hi" };
    own c_fn = make_fn_describer<Tag>();
    own c_cls = b_int.make_describer();
    // Allocate between making the closures and calling them, so a collection
    // can run while they hold their captured type arguments.
    own i = 0;
    while (i < 100) {
        own _pad = [i, i + 1, i + 2];
        i += 1;
    }
    `${b_int.describe()},${b_str.describe()},${c_fn()},${c_cls()}`
}

function alternating_interface_calls() -> string throws never {
    own items: DescribesWith[] = [Tagged<int> { value: 1 }, Tagged<string> { value: "a" }];
    own out = "";
    own k = 0;
    while (k < 4) {
        out = `${out}${items[k % 2].describe_with(bool.type())};`;
        k += 1;
    }
    out
}

test "type args reach direct and forwarded generic calls" {
    assert.equal(ty_label<int>(), "int")
    assert.equal(fwd_label<string>(), "string")
    assert.equal(fwd_label<Tag>(), "Tag")
}

test "generic methods and closures keep captured type args" {
    assert.equal(closures_after_allocation(), "int,string,Tag,int")
}

test "generic function values called indirectly keep their instantiation" {
    own f_str: (string) -> reflect.Type throws never = reflect_elem;
    own f_int: (int) -> reflect.Type throws never = reflect_elem;
    assert.is_true(f_str("a") == reflect.Type.of<string>())
    assert.is_true(f_int(7) == reflect.Type.of<int>())
    assert.is_true(f_str("a") != reflect.Type.of<int>())
}

test "alternating interface calls keep class type args around a let type" {
    assert.equal(alternating_interface_calls(), "int/bool/int;string/bool/string;int/bool/int;string/bool/string;")
}

test "interface dispatch with self not at parameter zero keeps type args" {
    own p1: Pairable = Tagged<int> { value: 10 };
    own p2: Pairable = Tagged<Tag> { value: Tag { name: "ok" } };
    assert.equal(call_later(p1, 7), "7:int")
    assert.equal(call_later(p2, 9), "9:Tag")
}
