// `baml.hash.DefaultHasher` keeps its state in Rust (`rust class`). It is
// still an instance of its class: `match` and `==` treat it as one, it hashes
// the same whichever way it is reached, and it prints as its class.

function hasher_kind(v: unknown) -> string {
    match (v) {
        borrow h: baml.hash.DefaultHasher => "hasher",
        borrow s: string => "string",
        _ => "other",
    }
}

test "a DefaultHasher is an instance of its class" {
    own h = baml.hash.DefaultHasher.new();
    assert.equal(hasher_kind(h), "hasher")
    assert.equal(hasher_kind("x"), "string")
}

test "equal input hashes equally through fresh hashers" {
    own a = baml.hash.DefaultHasher.new();
    "hello".hash(a);
    own b = baml.hash.DefaultHasher.new();
    "hello".hash(b);
    assert.equal(a.finish(), b.finish())
    // Repeated calls without writes return the same value.
    assert.equal(a.finish(), a.finish())
}

test "hashers compare by identity" {
    own a = baml.hash.DefaultHasher.new();
    own b = baml.hash.DefaultHasher.new();
    assert.is_true(a == a)
    assert.is_true(a != b)
}

test "a hasher prints as its class" {
    assert.equal(`${baml.hash.DefaultHasher.new()}`, "DefaultHasher")
}

// A hasher's state is its own: a deep copy is a second hasher that starts
// where the original stood and goes on independently of it.

function hash_of_a() -> int {
    own h = baml.hash.DefaultHasher.new();
    "a".hash(h);
    h.finish()
}

function hash_of_a_then_b() -> int {
    own h = baml.hash.DefaultHasher.new();
    "a".hash(h);
    "b".hash(h);
    h.finish()
}

test "different inputs produce different digests" {
    assert.is_true(hash_of_a() != hash_of_a_then_b())
}
