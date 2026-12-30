// `reflect.Type.implements` / `implemented_by` answer for explicit impls,
// impls with pinned associated types, bounded blanket impls, structural
// `Equals` and `reflect.AnyClass`; an interface type does not implement
// itself. `to_baml` renders a class and
// `_validate_renderable` accepts recursive aliases but rejects types that
// have no rendering.

interface Named {
    function label(self) -> string throws never;
}

interface Labeled {
    function tag(self) -> string throws never;
}

interface Container {
    type Item;
    type Meta;
    function first(self) -> Self.Item throws never;
}

class User {
    name: string,
    implements Named {
        function label(self) -> string throws never {
            self.name
        }
    }
}

class Box<T> {
    value: T,
}

implement<T extends Named> Labeled for Box<T> {
    function tag(self) -> string throws never {
        self.value.label()
    }
}

class IntBag {
    head: int,
    implements Container {
        type Item = int;
        type Meta = string;
        function first(self) -> int throws never {
            self.head
        }
    }
}

class CustomEq {
    id: int,
    implements baml.ops.Equals {
        function eq(self, other: CustomEq) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state);
        }
    }
}

type Tree = int | Tree[]
type IntFn = (a: int) -> int throws never

function renders(t: reflect.Type) -> bool throws never {
    {
        t._validate_renderable();
        true
    } catch (e) {
        reflect.errors.CompilationError => false,
    }
}

test "explicit impls answer both directions" {
    assert.is_true(reflect.Type.of<User>().implements(reflect.Type.of<Named>()))
    assert.is_true(reflect.Type.of<Named>().implemented_by(reflect.Type.of<User>()))
    assert.is_true(!reflect.Type.of<int>().implements(reflect.Type.of<Named>()))
}

test "pinned associated types must match the impl" {
    assert.is_true(reflect.Type.of<IntBag>().implements(reflect.Type.of<Container<Item = int, Meta = string>>()))
    assert.is_true(!reflect.Type.of<IntBag>().implements(reflect.Type.of<Container<Item = string, Meta = string>>()))
    assert.is_true(!reflect.Type.of<IntBag>().implements(reflect.Type.of<Container<Item = int, Meta = int>>()))
}

test "a bounded blanket impl applies only when the bound holds" {
    assert.is_true(reflect.Type.of<Box<User>>().implements(reflect.Type.of<Labeled>()))
    assert.is_true(!reflect.Type.of<Box<int>>().implements(reflect.Type.of<Labeled>()))
}

test "primitives, classes, custom impls and function types implement Equals" {
    assert.is_true(reflect.Type.of<int>().implements(reflect.Type.of<baml.ops.Equals>()))
    assert.is_true(reflect.Type.of<User>().implements(reflect.Type.of<baml.ops.Equals>()))
    assert.is_true(reflect.Type.of<CustomEq>().implements(reflect.Type.of<baml.ops.Equals>()))
    assert.is_true(reflect.Type.of<IntFn>().implements(reflect.Type.of<baml.ops.Equals>()))
}

test "classes implement AnyClass and primitives do not" {
    assert.is_true(reflect.Type.of<User>().implements(reflect.Type.of<reflect.AnyClass>()))
    assert.is_true(!reflect.Type.of<int>().implements(reflect.Type.of<reflect.AnyClass>()))
}

test "an interface type does not implement itself" {
    assert.is_true(!reflect.Type.of<Named>().implements(reflect.Type.of<Named>()))
}

test "to_baml renders a class declaration" {
    let source = reflect.Type.of<User>().to_baml() catch (e) {
        reflect.errors.CompilationError => "ERR",
    };
    assert.contains(source, "class type_kinds.implements_and_renderable.User")
    assert.contains(source, "name: string")
}

test "validate_renderable accepts a recursive alias" {
    assert.is_true(renders(reflect.Type.of<Tree>()))
}

test "validate_renderable rejects unknown, interfaces, null and bytes" {
    assert.is_true(!renders(reflect.Type.of<unknown>()))
    assert.is_true(!renders(reflect.Type.of<Named>()))
    assert.is_true(!renders(reflect.Type.of<null>()))
    assert.is_true(!renders(reflect.Type.of<uint8array>()))
}
