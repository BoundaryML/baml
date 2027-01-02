// `requires` makes an interface a subtype of the interfaces it requires,
// transitively and with matching arguments (including `Self`): a union with
// a required interface collapses to it, and a function returning the
// requiring interface is a function returning the required one, not the
// other way round. Native only: the VM does not treat a requiring interface
// as a subtype of the interfaces it requires.

interface Base { function id(self) -> int throws never }
interface Mid requires Base {}
interface Leaf requires Mid {}
interface GenBase<T> { function get(self) -> T throws never }
interface GenChild<T> requires GenBase<T> {}
interface SelfChild requires GenBase<Self> {}

class ImplLeaf {
    implements Base { function id(self) -> int throws never { 1 } }
    implements Mid {}
    implements Leaf {}
}

class ImplGenInt {
    implements GenBase<int> { function get(self) -> int throws never { 7 } }
    implements GenChild<int> {}
}

function make_leaf() -> Leaf throws never { ImplLeaf {} }
function make_base() -> Base throws never { ImplLeaf {} }
function keep_self_child(own x: SelfChild) -> SelfChild throws never { x }
function make_gen_child() -> GenChild<int> throws never { ImplGenInt {} }

test "a union with a transitively required interface collapses to it" {
    assert.is_true(reflect.Type.of<Leaf | Base>() == reflect.Type.of<Base>())
    assert.is_true(reflect.Type.of<Mid | Base>() == reflect.Type.of<Base>())
    assert.is_true(reflect.Type.of<Leaf | Mid>() == reflect.Type.of<Mid>())
    assert.is_true(reflect.Type.of<Leaf | Base>() != reflect.Type.of<Leaf>())
}

test "a union collapses only when the required arguments match" {
    assert.is_true(reflect.Type.of<GenChild<int> | GenBase<int>>() == reflect.Type.of<GenBase<int>>())
    assert.is_true(reflect.Type.of<GenChild<int> | GenBase<string>>() != reflect.Type.of<GenBase<string>>())
}

test "function return types follow requires in one direction" {
    own f_leaf: unknown = make_leaf;
    own f_base: unknown = make_base;
    assert.is_true(f_leaf is (() -> Base throws never))
    assert.is_true(!(f_base is (() -> Leaf throws never)))
}

test "function return types follow requires with matching arguments" {
    own f_gen: unknown = make_gen_child;
    own f_self: unknown = keep_self_child;
    assert.is_true(f_gen is (() -> GenBase<int> throws never))
    assert.is_true(!(f_gen is (() -> GenBase<string> throws never)))
    assert.is_true(f_self is ((own x: SelfChild) -> GenBase<SelfChild> throws never))
    assert.is_true(!(f_self is ((own x: SelfChild) -> GenBase<int> throws never)))
}
