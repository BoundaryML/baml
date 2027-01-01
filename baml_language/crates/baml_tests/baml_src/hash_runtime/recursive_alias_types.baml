type NestedIntsA = int | NestedIntsA[]
type NestedIntsB = int | NestedIntsB[]

function identity_of<T>(x: T) -> T { x }

function type_digest(v: unknown) -> int {
    let s = baml.hash.DefaultHasher.new();
    baml._hash_structural_default(v, s);
    s.finish()
}

test "equal recursive alias types hash equally and find each other in a map" {
    let a = reflect.Type.of<NestedIntsA>();
    let b = reflect.Type.of<NestedIntsB>();
    assert.is_true(a == b)
    assert.equal(type_digest(a), type_digest(b))
    let m: map<reflect.Type, int> = {};
    m[a] = 1;
    assert.is_true(m.has(b))
}

test "equal generic function values over recursive aliases hash equally" {
    let f: unknown = identity_of<NestedIntsA>;
    let g: unknown = identity_of<NestedIntsB>;
    assert.is_true(f == g)
    assert.equal(type_digest(f), type_digest(g))
}
