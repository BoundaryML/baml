// Tests for the remaining `reflect` type introspection APIs across Native
// (Cranelift), WebAssembly, and VM backends:
//   1. `reflect.TypeAlias` in `reflect.TypeKind` + `reflect.Type.as_type_alias()`
//   2. `reflect.Class.class_kind()` -> `reflect.class.Kind` (`Baml` | `Rust`)
//   3. `reflect.Class.type_args()` -> `reflect.Type[]`
//   4. `reflect.Class.same_declaration(other)` + `reflect.Class.declaration_name()`
//   5. `reflect.Type.associated_type(iface, name)` -> `reflect.Type?`

// ----------------------------------------------------------------------------
// Fixtures
// ----------------------------------------------------------------------------

type JsonValue = null | int | string | JsonValue[] | map<string, JsonValue>;

type NodeTree = int | NodeTree[];

class Empty {}

class User {
    id: int,
    name: string,
}

class Box<T> {
    value: T,
}

class Other<T> {
    value: T,
}

class Pair<A, B> {
    first: A,
    second: B,
}

interface HasShape {
    type Shape;
}

interface Codec {
    type Wire;
    type Err = never;
}

class CustomErr {
    reason: string,
}

class Money {
    cents: int,

    implements HasShape {
        type Shape = string;
    }

    implements Codec {
        type Wire = string;
    }
}

class StrictToken {
    raw: string,

    implements Codec {
        type Wire = int;
        type Err = CustomErr;
    }
}

class Wrapped<T> {
    inner: T,

    implements HasShape {
        type Shape = T[];
    }
}

class Plain {
    x: int,
}

class IntSeq {
    cur: int,

    implements baml.iter.Iterable {
        type Item = int;

        function iter(self) -> baml.iter.Iterator<Item = int> throws never {
            self
        }
    }

    implements baml.iter.Iterator {
        type Item = int;

        function next(self) -> int | baml.iter.Done throws never {
            baml.iter.Done {}
        }
    }
}

type SampleFn = (x: int) -> string throws CustomErr;

function classify_all(t: reflect.Type) -> string throws never {
    match (t.kind()) {
        reflect.Class => "class",
        reflect.Enum => "enum",
        reflect.Union => "union",
        reflect.Literal => "literal",
        reflect.Array => "array",
        reflect.Map => "map",
        reflect.Interface => "interface",
        reflect.Primitive => "primitive",
        reflect.Function => "function",
        reflect.Tuple => "tuple",
        reflect.TypeAlias => "type_alias",
    }
}

// Walks a recursive type graph, tracking visited type-alias names to guarantee
// cycle termination without unfolding endlessly.
function count_nodes(t: reflect.Type, seen_aliases: map<string, bool>) -> int throws never {
    match (t.kind()) {
        let alias_view: reflect.TypeAlias => {
            let alias_name = alias_view.name();
            if (seen_aliases.has(alias_name)) {
                return 0;
            }
            seen_aliases[alias_name] = true;
            1 + count_nodes(alias_view.target(), seen_aliases)
        },
        let union_view: reflect.Union => {
            let total = 1;
            for (let m in union_view.member_types()) {
                total += count_nodes(m, seen_aliases);
            }
            total
        },
        let array_view: reflect.Array => 1 + count_nodes(array_view.element_type(), seen_aliases),
        let map_view: reflect.Map => {
            1 + count_nodes(map_view.key_type(), seen_aliases)
                + count_nodes(map_view.value_type(), seen_aliases)
        },
        _ => 1,
    }
}

// ----------------------------------------------------------------------------
// 1. `reflect.TypeAlias`
// ----------------------------------------------------------------------------

test "recursive type alias classifies as reflect.TypeAlias and exposes name and target" {
    let ty = reflect.Type.of<JsonValue>();
    assert.equal(classify_all(ty), "type_alias");
    assert.is_true(ty.as_primitive() == null);

    let alias_view = ty.as_type_alias() ?? throw "expected JsonValue to be a TypeAlias";
    assert.equal(alias_view.as_type(), ty);
    assert.equal(alias_view.name(), "reflect_introspection.JsonValue");
    assert.equal(alias_view.to_string(), "reflect_introspection.JsonValue");

    let target = alias_view.target();
    let target_union = target.as_union() ?? throw "expected JsonValue target to be a Union";
    let members = target_union.member_types();
    assert.equal(members.length(), 5);

    // Non-alias types return null from `as_type_alias()`.
    assert.is_true(int.type().as_type_alias() == null);
    assert.is_true(User.type().as_type_alias() == null);
    assert.is_true(reflect.Type.of<int | string>().as_type_alias() == null);
}

test "walking a recursive type alias terminates cleanly via target() and name()" {
    let seen_json: map<string, bool> = {};
    let json_count = count_nodes(reflect.Type.of<JsonValue>(), seen_json);
    assert.is_true(seen_json.has("reflect_introspection.JsonValue"));
    // JsonValue(1) -> Union(1) -> [null(1), int(1), string(1), Array(1)->JsonValue(0), Map(1)->string(1)+JsonValue(0)] = 8
    assert.equal(json_count, 8);

    let seen_tree: map<string, bool> = {};
    let tree_count = count_nodes(reflect.Type.of<NodeTree>(), seen_tree);
    assert.is_true(seen_tree.has("reflect_introspection.NodeTree"));
    // NodeTree(1) -> Union(1) -> [int(1), Array(1)->NodeTree(0)] = 4
    assert.equal(tree_count, 4);
}

// ----------------------------------------------------------------------------
// 2. `reflect.Class.class_kind()` -> `reflect.class.Kind`
// ----------------------------------------------------------------------------

test "Class.class_kind distinguishes Baml classes from Rust classes" {
    let user_cls = User.type().as_class() ?? throw "expected User class";
    let empty_cls = Empty.type().as_class() ?? throw "expected Empty class";
    let box_cls = Box<int>.type().as_class() ?? throw "expected Box<int> class";
    let file_cls = baml.fs.File.type().as_class() ?? throw "expected baml.fs.File class";
    let regex_cls = baml.regex.Regex.type().as_class() ?? throw "expected baml.regex.Regex class";
    let chan_cls = baml.sync.Channel<int>.type().as_class()
        ?? throw "expected baml.sync.Channel<int> class";

    assert.equal(user_cls.class_kind(), reflect.class.Kind.Baml);
    assert.equal(empty_cls.class_kind(), reflect.class.Kind.Baml);
    assert.equal(box_cls.class_kind(), reflect.class.Kind.Baml);

    assert.equal(file_cls.class_kind(), reflect.class.Kind.Rust);
    assert.equal(regex_cls.class_kind(), reflect.class.Kind.Rust);
    assert.equal(chan_cls.class_kind(), reflect.class.Kind.Rust);

    // `TypeView.kind()` on `reflect.Class` must remain untouched.
    assert.is_true(user_cls.kind() is reflect.Class);
    assert.is_true(file_cls.kind() is reflect.Class);
}

// ----------------------------------------------------------------------------
// 3. `reflect.Class.type_args()`
// ----------------------------------------------------------------------------

test "Class.type_args returns realized generic arguments for Baml and Rust classes" {
    let user_cls = User.type().as_class() ?? throw "expected User class";
    assert.equal(user_cls.type_args().length(), 0);

    let empty_cls = Empty.type().as_class() ?? throw "expected Empty class";
    assert.equal(empty_cls.type_args().length(), 0);

    let box_int = Box<int>.type().as_class() ?? throw "expected Box<int> class";
    let box_args = box_int.type_args();
    assert.equal(box_args.length(), 1);
    assert.equal(box_args[0], int.type());

    let pair_cls = Pair<string, int[]>.type().as_class() ?? throw "expected Pair class";
    let pair_args = pair_cls.type_args();
    assert.equal(pair_args.length(), 2);
    assert.equal(pair_args[0], string.type());
    assert.equal(pair_args[1], reflect.Type.of<int[]>());

    let nested = Box<Pair<int, string>>.type().as_class() ?? throw "expected nested Box class";
    let nested_args = nested.type_args();
    assert.equal(nested_args.length(), 1);
    assert.equal(nested_args[0], Pair<int, string>.type());

    let chan_cls = baml.sync.Channel<string>.type().as_class() ?? throw "expected Channel class";
    let chan_args = chan_cls.type_args();
    assert.equal(chan_args.length(), 1);
    assert.equal(chan_args[0], string.type());
}

// ----------------------------------------------------------------------------
// 4. Declaration identity (`same_declaration` and `declaration_name`)
// ----------------------------------------------------------------------------

test "Class.same_declaration and declaration_name compare nominal class identity across instantiations" {
    let box_int = Box<int>.type().as_class() ?? throw "expected Box<int>";
    let box_str = Box<string>.type().as_class() ?? throw "expected Box<string>";
    let other_int = Other<int>.type().as_class() ?? throw "expected Other<int>";
    let user_cls = User.type().as_class() ?? throw "expected User";
    let empty_cls = Empty.type().as_class() ?? throw "expected Empty";

    assert.is_true(box_int.same_declaration(box_str));
    assert.is_true(box_str.same_declaration(box_int));
    assert.is_true(box_int.same_declaration(box_int));
    assert.equal(box_int.same_declaration(other_int), false);
    assert.equal(box_int.same_declaration(user_cls), false);
    assert.is_true(user_cls.same_declaration(user_cls));
    assert.equal(user_cls.same_declaration(empty_cls), false);

    assert.equal(box_int.name(), "reflect_introspection.Box<int>");
    assert.equal(box_int.declaration_name(), "reflect_introspection.Box");
    assert.equal(box_str.declaration_name(), "reflect_introspection.Box");
    assert.equal(other_int.declaration_name(), "reflect_introspection.Other");
    assert.equal(user_cls.declaration_name(), "reflect_introspection.User");
}

// ----------------------------------------------------------------------------
// 5. `reflect.Type.associated_type(iface, name)`
// ----------------------------------------------------------------------------

test "Type.associated_type resolves unpinned and generic interface associated types" {
    let pkg = reflect.Package.current();
    let has_shape = pkg.find_interface("reflect_introspection.HasShape")
        ?? throw "expected HasShape interface";
    let codec = pkg.find_interface("reflect_introspection.Codec")
        ?? throw "expected Codec interface";

    // Non-generic class implementing an interface with an unpinned associated type.
    assert.equal(Money.type().associated_type(has_shape, "Shape"), string.type());
    // Also works when called directly on a `reflect.Class` (`TypeView` default method).
    let money_cls = Money.type().as_class() ?? throw "expected Money class";
    assert.equal(money_cls.associated_type(has_shape, "Shape"), string.type());
    // Also works when `iface` is obtained with a pinned placeholder type via `reflect.Type.of`.
    assert.equal(
        Money.type().associated_type(reflect.Type.of<HasShape<Shape = unknown>>(), "Shape"),
        string.type(),
    );

    // Generic class implementing `HasShape { type Shape = T[]; }`.
    assert.equal(
        Wrapped<int>.type().associated_type(has_shape, "Shape"),
        reflect.Type.of<int[]>(),
    );
    assert.equal(
        Wrapped<string>.type().associated_type(has_shape, "Shape"),
        reflect.Type.of<string[]>(),
    );

    // Interface with a required associated type + a defaulted associated type.
    assert.equal(Money.type().associated_type(codec, "Wire"), string.type());
    assert.equal(Money.type().associated_type(codec, "Err"), reflect.Type.of<never>());
    assert.equal(StrictToken.type().associated_type(codec, "Wire"), int.type());
    assert.equal(StrictToken.type().associated_type(codec, "Err"), CustomErr.type());

    // Stdlib `baml.iter.Iterator` associated types (`Item` and default `Error = never`).
    let any_iter = reflect.Type.of<baml.iter.Iterator<Item = unknown>>();
    assert.equal(IntSeq.type().associated_type(any_iter, "Item"), int.type());
    assert.equal(IntSeq.type().associated_type(any_iter, "Error"), reflect.Type.of<never>());

    // Builtin `reflect.AnyFunction` associated types (`Returns`, `Throws`).
    let fn_ty = reflect.Type.of<SampleFn>();
    assert.equal(
        fn_ty.associated_type(reflect.Type.of<reflect.AnyFunction>(), "Returns"),
        string.type(),
    );
    assert.equal(
        fn_ty.associated_type(reflect.Type.of<reflect.AnyFunction>(), "Throws"),
        CustomErr.type(),
    );

    // Negative cases return `null`.
    assert.is_true(Plain.type().associated_type(has_shape, "Shape") == null);
    assert.is_true(Money.type().associated_type(has_shape, "Missing") == null);
    assert.is_true(Money.type().associated_type(int.type(), "Shape") == null);
    assert.is_true(has_shape.associated_type(has_shape, "Shape") == null);
}
