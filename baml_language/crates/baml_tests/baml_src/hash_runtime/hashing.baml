class RecordingState {
    mut bytes: int[]
    mut writes: int
}

class RecordingHasher {
    inner: baml.sync.Mutex<RecordingState>

    implements baml.hash.Hasher {
        function write(self, bytes: uint8array) -> void throws never {
            self.inner.with((g) -> {
            for (borrow byte in bytes.to_array()) {
                g.bytes.push(byte);
            }
            g.writes += 1;
            })
        }

        function finish(self) -> int throws never {
            self.inner.with((g) -> {
            g.bytes.length()
            })
        }
    }
}

function feed<T extends baml.ops.Equals>(value: T) -> int[] throws never {
    own state = RecordingHasher {
        inner: baml.sync.Mutex.new(RecordingState { bytes: [], writes: 0 }),
    };
    value.hash(state);
    state.inner.with((g) -> {
    g.bytes.take_all()
    })
}

function digest<T extends baml.ops.Equals>(value: T) -> int throws never {
    own state = baml.hash.DefaultHasher.new();
    value.hash(state);
    state.finish()
}

class Data<T> {
    first: T
    rest: T[]
}

class SameFields {
    first: int
    rest: int[]
}

enum Color {
    Red
    Blue
}

enum OtherColor {
    Red
    Blue
}

test "scalar equality produces identical bytes and hashes" {
    assert.equal(feed(0.0), feed(-0.0))
    assert.equal(feed(float.nan()), feed(-float.nan()))
    assert.equal(feed(float.nan()), feed(float.parse("NaN")))
    assert.equal(feed(123456789012345678901234567890n), feed(bigint.parse("123456789012345678901234567890")))
    assert.equal(feed(-123456789012345678901234567890n), feed(bigint.parse("-123456789012345678901234567890")))
    assert.equal(feed(uint8array.from_array([0, 1, 255])), feed(uint8array.from_array([0, 1, 255])))
    assert.equal(digest("same"), digest("same"))
    assert.equal(digest(null), digest(null))
    assert.equal(digest(true), digest(true))
}

test "type tags lengths and positions frame structural bytes" {
    assert.is_true(feed(1) != feed(1n))
    assert.is_true(feed(1) != feed("1"))
    assert.is_true(feed(["ab", "c"]) != feed(["a", "bc"]))
    assert.is_true(feed([1, 2]) != feed([2, 1]))
    assert.is_true(feed(Data<int> { first: 1, rest: [2] }) != feed(SameFields { first: 1, rest: [2] }))
    assert.is_true(feed(Color.Red) != feed(Color.Blue))
    assert.is_true(feed(Color.Red) != feed(OtherColor.Red))
}

test "map bytes ignore insertion order" {
    own a: map<string, int[]> = { "z": [3, 4], "a": [1, 2] };
    own b: map<string, int[]> = { "a": [1, 2], "z": [3, 4] };
    assert.equal(a, b)
    assert.equal(feed(a), feed(b))
    assert.equal(digest(a), digest(b))
}

class Key {
    id: int
    ignored: string

    implements baml.Clone {}

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never { self.id == other.id }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state);
        }
    }
}

test "nested custom hash and user hasher suspend and resume" {
    own a = Key { id: 7, ignored: "left" };
    own b = Key { id: 7, ignored: "right" };
    assert.equal(feed(a), feed(b))
    assert.equal(feed(Data<Key> { first: a.clone(), rest: [a.clone(), b.clone()] }), feed(Data<Key> { first: b.clone(), rest: [b.clone(), a.clone()] }))
    own left: map<string, Key> = { "x": a.clone() };
    own right: map<string, Key> = { "x": b.clone() };
    assert.equal(feed(left), feed(right))
    assert.equal(digest(left), digest(right))
    own state = RecordingHasher {
        inner: baml.sync.Mutex.new(RecordingState { bytes: [], writes: 0 }),
    };
    [a.clone(), b.clone()].hash(state);
    state.inner.with((g) -> {
    assert.is_true(g.writes > 1)
    assert.equal(g.bytes, feed([a, b]))
    })
}

class DefaultEq {
    value: int
}

test "implicit Equals retains structural hash" {
    assert.equal(feed(DefaultEq { value: 3 }), feed(DefaultEq { value: 3 }))
}

class Node {
    value: int
    next: Node?
}

test "shared subtrees hash like duplicated equal subtrees" {
    own shared = Node { value: 2, next: null };
    borrow a = [shared, shared];
    own b = [Node { value: 2, next: null }, Node { value: 2, next: null }];
    assert.equal(a, b)
    assert.equal(feed(a), feed(b))
}

test "cyclic structural values panic" {
    // Under ownership, constructing a cyclic owned object graph (`node.next = own node`)
    // is rejected at compile time.
    own rejected = {
        own _ = reflect.Package.compile({ "main.baml": `
            class CycNode {
                value: int
                mut next: CycNode?
            }
            function f() -> void throws never {
                own node = CycNode { value: 1, next: null };
                node.next = node;
            }
        ` });
        false
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics.some((d) -> bool {
            d.message.includes("was given")
        }),
        _ => false,
    };
    assert.is_true(rejected)
}

function membership(value: unknown) -> bool { value is baml.ops.Equals }

class OpaqueField {
    value: unknown
}

test "runtime Equals membership covers every value universally" {
    assert.is_true(membership(1))
    assert.is_true(membership([1, 2]))
    assert.is_true(membership(Node { value: 1, next: null }))
    assert.is_true(membership(DefaultEq { value: 3 }))
    assert.is_true(membership(Key { id: 1, ignored: "x" }))
    assert.is_true(membership(OpaqueField { value: 1 }))
    assert.is_true(membership((x: int) -> int throws never { x }))
    assert.is_true(membership(reflect.Type.of<int>()))
    assert.is_true(membership((1, "a")))
}

test "universal default hashing works for types tuples closures and rust instances" {
    // Equivalent types hash identically.
    assert.equal(digest(reflect.Type.of<int | string>()), digest(reflect.Type.of<string | int>()))
    assert.is_true(digest(reflect.Type.of<int>()) != digest(reflect.Type.of<string>()))
    // Tuples hash structurally.
    assert.equal(digest((1, "a")), digest((1, "a")))
    assert.is_true(digest((1, "a")) != digest((2, "a")))
    // Closures have stable identity-based hashes across GC.
    own f = (x: int) -> int throws never { x + 1 };
    own g = (x: int) -> int throws never { x + 1 };
    own hf1 = digest(f);
    baml.sys.collect_garbage();
    assert.equal(digest(f), hf1)
    assert.is_true(hf1 != digest(g))
    // Rust instances (DefaultHasher) have stable identity hashes across GC.
    own h1 = baml.hash.DefaultHasher.new();
    own h2 = baml.hash.DefaultHasher.new();
    own hh1 = digest(h1);
    baml.sys.collect_garbage();
    assert.equal(digest(h1), hh1)
    assert.is_true(hh1 != digest(h2))
}
