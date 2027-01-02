// Which types an `implements` head applies to.

interface ThMarker {}
class ThPair<A, B> {}
class ThBox<T> {}
class ThCell<T> {}
enum ThSide { Left Right }
enum ThCoin { Heads Tails }
type ThInts = int[]
implements<T> ThMarker for ThPair<T, T> {}
implements<T> ThMarker for ThBox<T[]> {}
implements<T> ThMarker for ThCell<T | string> {}
implements ThMarker for ThSide {}

function th_implements(t: reflect.Type) -> bool throws never {
    t.implements(reflect.Type.of<ThMarker>())
}

test "a repeated type parameter needs one type" {
    assert.is_true(th_implements(reflect.Type.of<ThPair<int, int>>()));
    assert.is_true(!th_implements(reflect.Type.of<ThPair<int, string>>()))
}

test "a head sees through an alias and ignores union order" {
    assert.is_true(th_implements(reflect.Type.of<ThBox<ThInts>>()));
    assert.is_true(!th_implements(reflect.Type.of<ThBox<int>>()));
    assert.is_true(th_implements(reflect.Type.of<ThCell<string | int>>()))
}

test "an enum's head covers its variants only" {
    assert.is_true(th_implements(reflect.Type.of<ThSide.Left>()));
    assert.is_true(!th_implements(reflect.Type.of<ThCoin.Heads>()))
}

test "an implementation is found in the package of an interface argument" {
    own conv = root.compiler.CompileFixturePackage({
        "main.baml": "interface Conv<T> { function conv(self) -> T throws never }",
    });
    own units = root.compiler.CompileFixturePackage({
        "main.baml": `
            class Meters { n: int }
            implement conv.Conv<Meters> for int {
                function conv(self) -> Meters throws never { Meters { n: self } }
            }
        `,
    }, packages = { "conv": conv });
    own source = "function f(x: conv.Conv<units.Meters>) -> int { x.conv().n }\nfunction g() -> int { f(1) }";
    root.compiler.AssertCompiles({ "main.baml": source }, packages = { "conv": conv, "units": units });
    own aliased = "type M = units.Meters\nfunction f<T extends conv.Conv<M>>(x: T) -> int { 1 }\nfunction g() -> int { f(1) }";
    root.compiler.AssertCompiles({ "main.baml": aliased }, packages = { "conv": conv, "units": units })
}

class ThMeters { v: int }
implements baml.ops.Index<ThMeters> for bool {
    type Output = int
    function index(self, key: ThMeters) -> int lends { self } throws never {
        lend (key.v + 0)
    }
}

function th_index_keys<K, T extends baml.ops.Index<K>>(x: T) -> K[] { [] }

test "an implementation is found by an interface argument that it infers" {
    own keys = th_index_keys(true);
    assert.equal(keys.length(), 0)
}

type ThTree = int | ThTree[]
implements<T> ThMarker for ThTagged<T, ThTree> {}
class ThTagged<T, U> { items: T, tree: U }

function th_accept(m: ThMarker) -> bool throws never { true }

test "a recursive alias in a head matches a receiver that is still being inferred" {
    own tree: ThTree = [1];
    own items: int[] = [];
    assert.is_true(th_accept(ThTagged { items: items, tree: tree }));
    assert.is_true(th_implements(reflect.Type.of<ThTagged<int, ThTree>>()))
}
