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

        function iter(own self) -> baml.iter.Iterator<Item = int> throws never {
            self
        }
    }

    implements baml.iter.Iterator {
        type Item = int;

        function next(mut self) -> int | baml.iter.Done throws never {
            baml.iter.Done {}
        }
    }
}

type SampleFn = (x: int) -> string throws CustomErr;

/// Primary color enum.
enum Shade {
    /// Crimson shade.
    @sap.Alias(name = "r")
    @sap.Description(text = "red shade")
    Red,
    Blue,
}

/// A generic container.
@sap.Alias(name = "TBox")
class TaggedBox<T> {
    value: T,
}

interface Converter<To> {
    function convert(self) -> To throws never;
}

interface PlainMarker {}

function classify_all(t: reflect.Type) -> string throws never {
    match (t.kind()) {
        reflect.Class => "class",
        reflect.GenericClass => "generic_class",
        reflect.Enum => "enum",
        reflect.EnumVariant => "enum_variant",
        reflect.Union => "union",
        reflect.Literal => "literal",
        reflect.Array => "array",
        reflect.Map => "map",
        reflect.Interface => "interface",
        reflect.GenericInterface => "generic_interface",
        reflect.Primitive => "primitive",
        reflect.Function => "function",
        reflect.Tuple => "tuple",
        reflect.TypeAlias => "type_alias",
    }
}

// Walks a recursive type graph, tracking visited type-alias names to guarantee
// cycle termination without unfolding endlessly.
function count_nodes(t: reflect.Type, mut seen_aliases: map<string, bool>) -> int throws never {
    match (t.kind()) {
        borrow alias_view: reflect.TypeAlias => {
            own alias_name = alias_view.name();
            if (seen_aliases.has(alias_name)) {
                return 0;
            }
            seen_aliases[alias_name] = true;
            1 + count_nodes(alias_view.target(), mut seen_aliases)
        },
        borrow union_view: reflect.Union => {
            own total = 1;
            for (borrow m in union_view.member_types()) {
                total += count_nodes(m, mut seen_aliases);
            }
            total
        },
        borrow array_view: reflect.Array => 1 + count_nodes(array_view.element_type(), mut seen_aliases),
        borrow map_view: reflect.Map => {
            1 + count_nodes(map_view.key_type(), mut seen_aliases)
                + count_nodes(map_view.value_type(), mut seen_aliases)
        },
        _ => 1,
    }
}

// ----------------------------------------------------------------------------
// 1. `reflect.TypeAlias`
// ----------------------------------------------------------------------------

test "recursive type alias classifies as reflect.TypeAlias and exposes name and target" {
    own ty = reflect.Type.of<JsonValue>();
    assert.equal(classify_all(ty), "type_alias");
    assert.is_true(ty.as_primitive() == null);

    own alias_view = ty.as_type_alias() ?? throw "expected JsonValue to be a TypeAlias";
    assert.equal(alias_view.as_type(), ty);
    assert.equal(alias_view.name(), "reflect_introspection.JsonValue");
    assert.equal(alias_view.to_string(), "reflect_introspection.JsonValue");

    own target = alias_view.target();
    own target_union = target.as_union() ?? throw "expected JsonValue target to be a Union";
    own members = target_union.member_types();
    assert.equal(members.length(), 5);

    // Non-alias types return null from `as_type_alias()`.
    assert.is_true(int.type().as_type_alias() == null);
    assert.is_true(User.type().as_type_alias() == null);
    assert.is_true(reflect.Type.of<int | string>().as_type_alias() == null);
}

test "walking a recursive type alias terminates cleanly via target() and name()" {
    own seen_json: map<string, bool> = {};
    own json_count = count_nodes(reflect.Type.of<JsonValue>(), mut seen_json);
    assert.is_true(seen_json.has("reflect_introspection.JsonValue"));
    // JsonValue(1) -> Union(1) -> [null(1), int(1), string(1), Array(1)->JsonValue(0), Map(1)->string(1)+JsonValue(0)] = 8
    assert.equal(json_count, 8);

    own seen_tree: map<string, bool> = {};
    own tree_count = count_nodes(reflect.Type.of<NodeTree>(), mut seen_tree);
    assert.is_true(seen_tree.has("reflect_introspection.NodeTree"));
    // NodeTree(1) -> Union(1) -> [int(1), Array(1)->NodeTree(0)] = 4
    assert.equal(tree_count, 4);
}

// ----------------------------------------------------------------------------
// 2. `reflect.Class.class_kind()` -> `reflect.class.Kind`
// ----------------------------------------------------------------------------

test "Class.class_kind distinguishes Baml classes from Rust classes" {
    own user_cls = User.type().as_class() ?? throw "expected User class";
    own empty_cls = Empty.type().as_class() ?? throw "expected Empty class";
    own box_cls = Box<int>.type().as_class() ?? throw "expected Box<int> class";
    own file_cls = baml.fs.File.type().as_class() ?? throw "expected baml.fs.File class";
    own regex_cls = baml.regex.Regex.type().as_class() ?? throw "expected baml.regex.Regex class";
    own chan_cls = baml.sync.Channel<int>.type().as_class()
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
    own user_cls = User.type().as_class() ?? throw "expected User class";
    assert.equal(user_cls.type_args().length(), 0);

    own empty_cls = Empty.type().as_class() ?? throw "expected Empty class";
    assert.equal(empty_cls.type_args().length(), 0);

    own box_int = Box<int>.type().as_class() ?? throw "expected Box<int> class";
    own box_args = box_int.type_args();
    assert.equal(box_args.length(), 1);
    assert.equal(box_args[0], int.type());

    own pair_cls = Pair<string, int[]>.type().as_class() ?? throw "expected Pair class";
    own pair_args = pair_cls.type_args();
    assert.equal(pair_args.length(), 2);
    assert.equal(pair_args[0], string.type());
    assert.equal(pair_args[1], reflect.Type.of<int[]>());

    own nested = Box<Pair<int, string>>.type().as_class() ?? throw "expected nested Box class";
    own nested_args = nested.type_args();
    assert.equal(nested_args.length(), 1);
    assert.equal(nested_args[0], Pair<int, string>.type());

    own chan_cls = baml.sync.Channel<string>.type().as_class() ?? throw "expected Channel class";
    own chan_args = chan_cls.type_args();
    assert.equal(chan_args.length(), 1);
    assert.equal(chan_args[0], string.type());
}

// ----------------------------------------------------------------------------
// 4. Declaration identity (`same_declaration` and `declaration_name`)
// ----------------------------------------------------------------------------

test "Class.same_declaration and declaration_name compare nominal class identity across instantiations" {
    own box_int = Box<int>.type().as_class() ?? throw "expected Box<int>";
    own box_str = Box<string>.type().as_class() ?? throw "expected Box<string>";
    own other_int = Other<int>.type().as_class() ?? throw "expected Other<int>";
    own user_cls = User.type().as_class() ?? throw "expected User";
    own empty_cls = Empty.type().as_class() ?? throw "expected Empty";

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
    own pkg = reflect.Package.current();
    own has_shape = pkg.find_interface("reflect_introspection.HasShape")
        ?? throw "expected HasShape interface";
    own codec = pkg.find_interface("reflect_introspection.Codec")
        ?? throw "expected Codec interface";

    // Non-generic class implementing an interface with an unpinned associated type.
    assert.equal(Money.type().associated_type(has_shape, "Shape"), string.type());
    // Also works when called directly on a `reflect.Class` (`TypeView` default method).
    own money_cls = Money.type().as_class() ?? throw "expected Money class";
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
    own any_iter = reflect.Type.of<baml.iter.Iterator<Item = unknown>>();
    assert.equal(IntSeq.type().associated_type(any_iter, "Item"), int.type());
    assert.equal(IntSeq.type().associated_type(any_iter, "Error"), reflect.Type.of<never>());

    // Builtin `reflect.AnyFunction` associated types (`Returns`, `Throws`).
    own fn_ty = reflect.Type.of<SampleFn>();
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

// ----------------------------------------------------------------------------
// 6. `reflect.EnumVariant` (and primitive-only `reflect.Literal`)
// ----------------------------------------------------------------------------

test "EnumVariant classifies enum variant types and exposes enum, descriptor, name, and value" {
    own red_ty = reflect.Type.of<Shade.Red>();
    assert.equal(classify_all(red_ty), "enum_variant");
    assert.is_true(red_ty.as_literal() == null);
    assert.is_true(red_ty.as_enum() == null);

    own ev = red_ty.as_enum_variant() ?? throw "expected Shade.Red to be an EnumVariant";
    assert.equal(ev.as_type(), red_ty);
    assert.equal(ev.name(), "Red");
    assert.equal(ev.to_string(), red_ty.to_string());
    assert.equal(ev.enum_type().as_type(), Shade.type());
    assert.equal(ev.variant_value(), Shade.Red);

    own desc = ev.value();
    assert.equal(desc.name, "Red");
    assert.equal(desc.docstring(), "Crimson shade.");
    own alias_tag = desc.tag<sap.Alias>();
    own desc_tag = desc.tag<sap.Description>();
    assert.equal(if (alias_tag != null) { alias_tag.name } else { null }, "r");
    assert.equal(if (desc_tag != null) { desc_tag.text } else { null }, "red shade");

    // Non-enum-variant types return null from `as_enum_variant()`.
    assert.is_true(Shade.type().as_enum_variant() == null);
    assert.is_true(reflect.Type.of<"Red">().as_enum_variant() == null);

    // `Literal.value()` is narrowed to `string | int | bigint | float | bool`.
    own lit = reflect.Type.of<42>().as_literal() ?? throw "expected int literal";
    own rendered = match (lit.value()) {
        borrow s: string => "s:" + s,
        borrow i: int => "i:" + i.to_string(),
        borrow b: bigint => "n:" + b.to_string(),
        borrow f: float => "f:" + f.to_string(),
        borrow flag: bool => if (flag) { "b:true" } else { "b:false" },
    };
    assert.equal(rendered, "i:42");
}

// ----------------------------------------------------------------------------
// 7. `reflect.GenericClass`
// ----------------------------------------------------------------------------

test "GenericClass separates uninstantiated generic class declarations from concrete Class" {
    own pkg = reflect.Package.current();
    own raw_box = pkg.find_class("reflect_introspection.TaggedBox")
        ?? throw "expected TaggedBox in package";
    own raw_other = pkg.find_class("reflect_introspection.Other")
        ?? throw "expected Other in package";
    own raw_pair = pkg.find_class("reflect_introspection.Pair")
        ?? throw "expected Pair in package";
    own raw_user = pkg.find_class("reflect_introspection.User")
        ?? throw "expected User in package";

    assert.equal(classify_all(raw_box.as_type()), "generic_class");
    assert.is_true(raw_box.as_type().as_class() == null);
    own gc = raw_box.as_type().as_generic_class() ?? throw "expected GenericClass";
    own gc_other = raw_other.as_type().as_generic_class() ?? throw "expected Other GenericClass";
    own gc_pair = raw_pair.as_type().as_generic_class() ?? throw "expected Pair GenericClass";

    assert.equal(gc.as_type(), raw_box.as_type());
    assert.equal(gc.declaration_name(), "reflect_introspection.TaggedBox");
    assert.equal(gc.name(), "reflect_introspection.TaggedBox");
    assert.equal(gc.to_string(), "reflect_introspection.TaggedBox");
    assert.equal(gc.type_param_count(), 1);
    assert.equal(gc_pair.type_param_count(), 2);
    assert.equal(gc.class_kind(), reflect.class.Kind.Baml);
    assert.equal(gc.docstring(), "A generic container.");
    assert.is_true(gc.has_tag<sap.Alias>());
    own alias_tag = gc.tag<sap.Alias>();
    assert.equal(if (alias_tag != null) { alias_tag.name } else { null }, "TBox");
    assert.equal(gc.tags().length(), 1);
    assert.is_true(gc.same_declaration(gc));
    assert.equal(gc.same_declaration(gc_other), false);

    // Concrete instantiations and non-generic classes stay `reflect.Class`.
    assert.equal(classify_all(raw_user.as_type()), "class");
    assert.is_true(raw_user.as_type().as_generic_class() == null);
    assert.equal(classify_all(TaggedBox<int>.type()), "class");
    assert.is_true(TaggedBox<int>.type().as_generic_class() == null);
}

// ----------------------------------------------------------------------------
// 8. `reflect.Interface` & `reflect.GenericInterface`
// ----------------------------------------------------------------------------

test "Interface exposes name, declaration_name, type_args, and same_declaration; GenericInterface handles unpinned/uninstantiated declarations" {
    own pkg = reflect.Package.current();

    // Concrete / pinned interfaces classify as `reflect.Interface`.
    own plain_if = reflect.Type.of<PlainMarker>().as_interface()
        ?? throw "expected PlainMarker Interface";
    assert.equal(plain_if.name(), "reflect_introspection.PlainMarker");
    assert.equal(plain_if.declaration_name(), "reflect_introspection.PlainMarker");
    assert.equal(plain_if.type_args().length(), 0);
    assert.is_true(plain_if.same_declaration(plain_if));

    own shape_str = reflect.Type.of<HasShape<Shape = string>>().as_interface()
        ?? throw "expected pinned HasShape<Shape = string>";
    own shape_int = reflect.Type.of<HasShape<Shape = int>>().as_interface()
        ?? throw "expected pinned HasShape<Shape = int>";
    assert.equal(shape_str.declaration_name(), "reflect_introspection.HasShape");
    assert.equal(shape_str.type_args().length(), 0);
    assert.is_true(shape_str.same_declaration(shape_int));
    assert.equal(shape_str.same_declaration(plain_if), false);

    own conv_int = reflect.Type.of<Converter<int>>().as_interface()
        ?? throw "expected Converter<int>";
    own conv_str = reflect.Type.of<Converter<string>>().as_interface()
        ?? throw "expected Converter<string>";
    assert.equal(conv_int.declaration_name(), "reflect_introspection.Converter");
    assert.equal(conv_int.name(), "reflect_introspection.Converter<int>");
    assert.equal(conv_int.type_args().length(), 1);
    assert.equal(conv_int.type_args()[0], int.type());
    assert.equal(conv_str.type_args()[0], string.type());
    assert.is_true(conv_int.same_declaration(conv_str));
    assert.equal(conv_int.same_declaration(plain_if), false);

    // Uninstantiated / unpinned interfaces from `Package` classify as `reflect.GenericInterface`.
    own raw_conv = pkg.find_interface("reflect_introspection.Converter")
        ?? throw "expected Converter in package";
    own raw_shape = pkg.find_interface("reflect_introspection.HasShape")
        ?? throw "expected HasShape in package";
    own raw_plain = pkg.find_interface("reflect_introspection.PlainMarker")
        ?? throw "expected PlainMarker in package";

    assert.equal(classify_all(raw_conv.as_type()), "generic_interface");
    assert.is_true(raw_conv.as_type().as_interface() == null);
    own gi_conv = raw_conv.as_type().as_generic_interface() ?? throw "expected GenericInterface";
    assert.equal(gi_conv.declaration_name(), "reflect_introspection.Converter");
    assert.equal(gi_conv.name(), "reflect_introspection.Converter");
    assert.equal(gi_conv.to_string(), "reflect_introspection.Converter");
    assert.equal(gi_conv.type_param_count(), 1);

    assert.equal(classify_all(raw_shape.as_type()), "generic_interface");
    own gi_shape = raw_shape.as_type().as_generic_interface()
        ?? throw "expected HasShape GenericInterface";
    assert.equal(gi_shape.declaration_name(), "reflect_introspection.HasShape");
    assert.equal(gi_shape.type_param_count(), 0);
    assert.is_true(gi_shape.same_declaration(gi_shape));
    assert.equal(gi_shape.same_declaration(gi_conv), false);

    // A non-generic, assoc-free interface from `Package` is concrete `reflect.Interface`.
    assert.equal(classify_all(raw_plain.as_type()), "interface");
    assert.is_true(raw_plain.as_type().as_generic_interface() == null);

    // `Type.associated_type` accepts `GenericInterface` via `TypeView`.
    assert.equal(Money.type().associated_type(gi_shape, "Shape"), string.type());
}

// ----------------------------------------------------------------------------
// 9. `reflect.Primitive.kind()`
// ----------------------------------------------------------------------------

test "Primitive.kind distinguishes all primitive kinds" {
    assert.equal((int.type().as_primitive() ?? throw "int").kind(), reflect.primitive.Kind.Int);
    assert.equal((bigint.type().as_primitive() ?? throw "bigint").kind(), reflect.primitive.Kind.Bigint);
    assert.equal((float.type().as_primitive() ?? throw "float").kind(), reflect.primitive.Kind.Float);
    assert.equal((string.type().as_primitive() ?? throw "string").kind(), reflect.primitive.Kind.String);
    assert.equal((bool.type().as_primitive() ?? throw "bool").kind(), reflect.primitive.Kind.Bool);
    assert.equal((reflect.Type.of<null>().as_primitive() ?? throw "null").kind(), reflect.primitive.Kind.Null);
    assert.equal((reflect.Type.of<never>().as_primitive() ?? throw "never").kind(), reflect.primitive.Kind.Never);
    assert.equal((reflect.Type.of<unknown>().as_primitive() ?? throw "unknown").kind(), reflect.primitive.Kind.Unknown);
    assert.equal((reflect.Type.of<uint8array>().as_primitive() ?? throw "bytes").kind(), reflect.primitive.Kind.Uint8Array);
    assert.equal((reflect.Type.of<reflect.Type>().as_primitive() ?? throw "type").kind(), reflect.primitive.Kind.Type);
    assert.equal((reflect.Type.of<baml.future.Future<int, never>>().as_primitive() ?? throw "future").kind(), reflect.primitive.Kind.Future);
}

// ----------------------------------------------------------------------------
// 10. `reflect.TypeAlias.same_declaration`
// ----------------------------------------------------------------------------

test "TypeAlias.same_declaration compares nominal alias identity" {
    own json_a = reflect.Type.of<JsonValue>().as_type_alias() ?? throw "expected JsonValue";
    own json_b = reflect.Type.of<JsonValue>().as_type_alias() ?? throw "expected JsonValue";
    own tree = reflect.Type.of<NodeTree>().as_type_alias() ?? throw "expected NodeTree";

    assert.is_true(json_a.same_declaration(json_b));
    assert.equal(json_a.same_declaration(tree), false);
    assert.is_true(tree.same_declaration(tree));
}
