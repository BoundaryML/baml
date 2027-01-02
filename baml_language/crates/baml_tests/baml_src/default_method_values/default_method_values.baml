// `default.<method>` as a VALUE inside an `implements` block: the interface's
// default body bound to `self`, over the frame an adopted default runs in -
// `[Self, interface args..]` - and never the override. The same target
// `default.<method>(..)` calls, carried as a value.

interface DmvGreeter {
    function greet(self) -> string throws never { "hello" }
    function go(self) -> string throws never
}

class DmvG {
    implements DmvGreeter {
        function greet(self) -> string throws never { "over" }
        function go(self) -> string throws never {
            borrow f = default.greet;
            f()
        }
    }
}

test "a default method value bypasses the override" {
    assert.equal(DmvG {}.go(), "hello");
    assert.equal(DmvG {}.greet(), "over")
}

// A generic class: the frame is `[Self = DmvBox<T>]`, which the receiver's
// own class arguments `[T]` cannot express.
interface DmvShower {
    function show(self) -> string throws never { reflect.Type.of<Self>().to_string() }
    function run(self) -> string throws never
}

class DmvBox<T> {
    v: T
    implements DmvShower {
        function show(self) -> string throws never { "override" }
        function run(self) -> string throws never {
            borrow f = default.show;
            f()
        }
    }
}

test "a default method value on a generic class sees Self" {
    assert.equal(DmvBox { v: 1 }.run(), reflect.Type.of<DmvBox<int>>().to_string());
    assert.equal(DmvBox { v: "s" }.run(), reflect.Type.of<DmvBox<string>>().to_string())
}

// A generic interface: the frame is `[Self, U]`, and the value travels.
interface DmvMaker<U> {
    function make(self) -> U throws never
    function made(self) -> U throws never { self.make() }
    function via(self) -> U throws never
}

class DmvIntMaker {
    implements DmvMaker<int> {
        function make(self) -> int throws never { 7 }
        function made(self) -> int throws never { 0 }
        function via(self) -> int throws never {
            borrow f = default.made;
            dmv_apply(f)
        }
    }
}

function dmv_apply(f: () -> int throws never) -> int {
    f()
}

test "a default method value on a generic interface carries its arguments" {
    assert.equal(DmvIntMaker {}.via(), 7)
}

// A generic default method reached through `default`: its own type arguments,
// written or inferred, follow the adopted default's `[Self, interface args..]`
// frame, called or as a value.
interface DmvPairer<K> {
    function pair<V>(self, key: K, value: V) -> string throws never {
        reflect.Type.of<Self>().to_string() + " " + reflect.Type.of<K>().to_string() + " " + reflect.Type.of<V>().to_string()
    }
    function inferred(self, key: K) -> string throws never
    function written(self, key: K) -> string throws never
    function as_value(self, key: K) -> string throws never
}

class DmvKeyed<T> {
    v: T
    implements DmvPairer<string> {
        function pair<V>(self, key: string, value: V) -> string throws never { "override" }
        function inferred(self, key: string) -> string throws never {
            default.pair(key, true)
        }
        function written(self, key: string) -> string throws never {
            default.pair<float>(key, 1.5)
        }
        function as_value(self, key: string) -> string throws never {
            borrow f: (string, int) -> string throws never = default.pair;
            f(key, 1)
        }
    }
}

function dmv_expected<S, V>() -> string {
    reflect.Type.of<S>().to_string() + " " + reflect.Type.of<string>().to_string() + " " + reflect.Type.of<V>().to_string()
}

test "a generic default method through default gets its own type arguments" {
    own k = DmvKeyed { v: 1 };
    assert.equal(k.inferred("k"), dmv_expected<DmvKeyed<int>, bool>());
    assert.equal(k.written("k"), dmv_expected<DmvKeyed<int>, float>());
    assert.equal(k.as_value("k"), dmv_expected<DmvKeyed<int>, int>())
}

// `default.<field>` reads the interface's field, through its link, and never a
// field of the class that happens to share its name.
interface DmvTitled {
    name: string
    function hi(self) -> string throws never
}

class DmvNicknamed {
    nickname: string
    name: int
    implements DmvTitled {
        name as nickname
        function hi(self) -> string throws never { "hi " + default.name }
    }
}

test "a default field reads the linked field" {
    assert.equal(DmvNicknamed { nickname: "Bo", name: 3 }.hi(), "hi Bo")
}

interface StoredTag {
  function tag(self) -> string throws never { "t" }
  function go(mut self) -> string throws never
}
class StoredTagNote { mut note: string
  implements StoredTag {
    function go(mut self) -> string throws never { self.note = default.tag(); self.note }
  }
}
test "a default call is stored straight into a field" {
  assert.equal(StoredTagNote { note: "" }.go(), "t")
}

// `default` in a lambda is the enclosing method's `self`, captured. A field
// read through it is the interface's, wherever the class links it.
class DmvPoint { x: int, ys: int[] }

interface DmvNamed {
    tag: string
    at: DmvPoint
    function label(self) -> string throws never { "default " + self.tag }
    function place(self) -> string throws never
}

class DmvLinked {
    n: string
    tag: int
    point: DmvPoint
    implements DmvNamed {
        tag as n
        at as point
        function label(self) -> string throws never {
            borrow outer = () -> string {
                borrow inner = () -> string {
                    borrow m = default.label;
                    m() + ", " + default.label() + ", " + default.tag
                };
                inner()
            };
            outer()
        }
        function place(self) -> string throws never {
            borrow x = () -> int { default.at.x };
            `${x()} ${default.at.x} ${default.at.ys.length()} ${default.tag}`
        }
    }
}

test "default in a nested lambda delegates and reads interface fields" {
    own l = DmvLinked { n: "n", tag: 1, point: DmvPoint { x: 4, ys: [1] } };
    assert.equal(l.label(), "default n, default n, n");
    assert.equal(l.place(), "4 4 1 n")
}

// `default.m` is the interface's method on the way to a further member too,
// though the class has a field of that name.
interface DmvShown {
    function shown(self) -> string throws never { "default" }
    function same(self) -> bool throws never
}

class DmvShadowed {
    shown: string
    implements DmvShown {
        function same(self) -> bool throws never {
            borrow f = default.shown;
            default.shown.to_string() == f.to_string() && f() == "default"
        }
    }
}

test "a member of a default method is not one of the field it shares its name with" {
    assert.is_true(DmvShadowed { shown: "field" }.same())
}
