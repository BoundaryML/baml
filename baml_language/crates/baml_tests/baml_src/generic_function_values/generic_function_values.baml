// A generic function used as a value carries the instantiation its context
// infers: called later, its body sees the type arguments it was specialized
// at, whatever road reaches it.

function wrap<T extends baml.Clone>(x: T) -> T[] {
    [x.clone()]
}

function wrap_tagged<T extends baml.Clone>(x: T, tag: string = "t") -> T[] {
    [x.clone()]
}

class Wrapper {
    function wrap<T extends baml.Clone>(self, x: T) -> T[] {
        [x.clone()]
    }

    function wrap_static<T extends baml.Clone>(x: T) -> T[] {
        [x.clone()]
    }
}

function apply<A, B>(x: A, f: (A) -> B) -> B {
    f(x)
}

test "a free generic function value through a stdlib higher-order function" {
    assert.equal([1, 2].map((x) -> { wrap(x) }), [[1], [2]])
    assert.equal([1, 2].map((x) -> { wrap_tagged(x) }), [[1], [2]])
}

test "a generic function value bound to an annotated local" {
    own f: (int) -> int[] throws never = wrap;
    assert.equal(f(1), [1])
    own g: (int) -> int[] throws never = wrap_tagged;
    assert.equal(g(2), [2])
}

test "a generic function value through a user higher-order function" {
    assert.equal(apply(1, wrap), [1])
}

test "generic method values, bound and static" {
    own w = Wrapper {};
    assert.equal([1, 2].map((x) -> { w.wrap(x) }), [[1], [2]])
    assert.equal([1, 2].map((x) -> { Wrapper.wrap_static(x) }), [[1], [2]])
}

function reflect_elem<T>(x: T) -> reflect.Type {
    reflect.Type.of<T>()
}

test "the value's type argument reaches reflection" {
    own f: (string) -> reflect.Type throws never = reflect_elem;
    assert.is_true(f("a") == reflect.Type.of<string>())
}
