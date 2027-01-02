// `reflect.Type` equality is equality of canonical types: parametric types
// built from a type argument, reordered or collapsed unions, complete enum
// literal unions, equal recursive aliases and builder-made types all compare
// equal to the spelled type. `reflect.Type.of_value` reports the concrete
// runtime type of a value (never a literal type), including futures.

enum Color {
    Red,
    Green,
    Blue,
}

class User {
    name: string,
    age: int,
}

class Box<T> {
    item: T,
}

type TreeA = int | TreeA[]
type TreeB = int | TreeB[]
type AddFn = (a: int, b: int) -> int throws never

function wrap_box<T>() -> reflect.Type throws never {
    reflect.Type.of<Box<T>>()
}

function wrap_arr<T>() -> reflect.Type throws never {
    reflect.Type.of<T[]>()
}

function add(a: int, b: int) -> int throws never {
    a + b
}

function spawn_val<T>(own x: T) -> baml.future.Future<T, never> throws never {
    scope { spawn |own x| { x } }
}

test "parametric types built from a type argument equal the spelled type" {
    assert.is_true(wrap_box<int>() == reflect.Type.of<Box<int>>())
    assert.is_true(wrap_box<int>() != reflect.Type.of<Box<string>>())
    assert.is_true(wrap_arr<User>() == reflect.Type.of<User[]>())
}

test "type equality is canonical" {
    assert.is_true(reflect.Type.of<int | string>() == reflect.Type.of<string | int>())
    assert.is_true(reflect.Type.of<true | false>() == reflect.Type.of<bool>())
    assert.is_true(reflect.Type.of<string?>() == reflect.Type.of<string | null>())
    assert.is_true(reflect.Type.of<Color.Red | Color.Green | Color.Blue>() == reflect.Type.of<Color>())
    assert.is_true(reflect.Type.of<TreeA>() == reflect.Type.of<TreeB>())
    assert.is_true(int.type().array().as_type() == reflect.Type.of<int[]>())
    assert.is_true(int.type().optional().as_type() == reflect.Type.of<int?>())
}

test "of_value reports concrete runtime types" {
    assert.is_true(reflect.Type.of_value(42) == reflect.Type.of<int>())
    assert.is_true(reflect.Type.of_value("hi") == reflect.Type.of<string>())
    assert.is_true(reflect.Type.of_value(true) == reflect.Type.of<bool>())
    assert.is_true(reflect.Type.of_value(null) == reflect.Type.of<null>())
    assert.is_true(reflect.Type.of_value(3.5) == reflect.Type.of<float>())
    assert.is_true(reflect.Type.of_value(Color.Red) == reflect.Type.of<Color>())
    assert.is_true(reflect.Type.of_value(Color.Red) != reflect.Type.of<Color.Red>())
    assert.is_true(reflect.Type.of_value(User { name: "Ada", age: 36 }) == reflect.Type.of<User>())
    assert.is_true(reflect.Type.of_value(Box { item: "hello" }) == reflect.Type.of<Box<string>>())
    assert.is_true(reflect.Type.of_value(reflect.Type.of<User>()) == reflect.Type.of<reflect.Type>())
    assert.is_true(reflect.Type.of_value(add) == reflect.Type.of<AddFn>())
}

test "of_value reports container element types" {
    own arr: int[] = [1, 2];
    own mp: map<string, int> = { "a": 1 };
    own tup: (int, string) = (1, "x");
    assert.is_true(reflect.Type.of_value(arr) == reflect.Type.of<int[]>())
    assert.is_true(reflect.Type.of_value(mp) == reflect.Type.of<map<string, int>>())
    assert.is_true(reflect.Type.of_value(tup) == reflect.Type.of<(int, string)>())
}

test "of_value reports future types for plain, generic and rooted spawns" {
    scope {
        own fut_plain = spawn { 42 };
        own fut_generic = spawn_val<string>("hi");
        own fut_root = spawn with baml.spawn.Root.new() { true };
        assert.is_true(reflect.Type.of_value(fut_plain) == reflect.Type.of<baml.future.Future<int, never>>())
        assert.is_true(reflect.Type.of_value(fut_generic) == reflect.Type.of<baml.future.Future<string, never>>())
        assert.is_true(reflect.Type.of_value(fut_root) == reflect.Type.of<baml.future.Future<bool, never>>())
        assert.is_true(reflect.Type.of_value(fut_plain) != reflect.Type.of<baml.future.Future<string, never>>())
        {
            borrow fut_opaque: unknown = fut_plain;
            assert.is_true(fut_opaque is baml.future.Future<int, never>)
            assert.is_true(!(fut_opaque is baml.future.Future<string, never>))
        }
        assert.equal(await fut_plain, 42)
        assert.equal(await fut_generic, "hi")
        assert.equal(await fut_root, true)
    }
}

test "a generic class type renders with its argument" {
    assert.equal(
        reflect.Type.of<Box<User>>().to_string(),
        "reflect_type_of.equality_and_of_value.Box<reflect_type_of.equality_and_of_value.User>",
    )
}
