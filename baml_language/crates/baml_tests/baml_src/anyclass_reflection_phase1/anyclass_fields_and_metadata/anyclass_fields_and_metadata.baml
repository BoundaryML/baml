// `reflect.AnyClass` on statically declared classes: which values narrow to
// it, `requires reflect.AnyClass` and blanket impls bounded by it, a class's
// own members taking precedence over `AnyClass` methods, field access and
// its errors, generic instances, and `@alias`/`@description`/docstring
// metadata on classes, fields, enums and values.

/// Point docs
class Point {
    /// X coord
    x: int @alias("x_coord") @description("horizontal"),
    y: string?,

    @@alias("point_alias")
    @@description("2D point")
}

/// Color docs
enum Color {
    /// Red doc
    Red @alias("r") @description("crimson"),
    Blue,

    @@alias("color_alias")
    @@description("palette")
}

class Box<T> {
    value: T,
}

interface Tagged requires reflect.AnyClass {
    function tag(self) -> string throws never;
}

implements Tagged for Point {
    function tag(self) -> string throws never { `pt:${self.x}` }
}

interface Wrapped {
    function wrapped(self) -> string throws never;
}

implements<T extends reflect.AnyClass> Wrapped for Box<T> {
    function wrapped(self) -> string throws never { `wrapped:${self.value.name()}` }
}

// Fields named like `AnyClass` methods.
class ShadowFields {
    name: string,
    type: int,
    attributes: string,
}

type Callback = (value: int) -> string throws never;

function narrows_anyclass(v: unknown) -> bool throws never {
    let c: reflect.AnyClass = v else { return false; };
    c.type() == reflect.Type.of_value(v)
}

function own(name: string) -> string {
    "anyclass_reflection_phase1.anyclass_fields_and_metadata." + name
}

test "class instances and every kind view narrow to AnyClass" {
    assert.is_true(narrows_anyclass(Point { x: 7, y: "ok" }))
    assert.is_true(narrows_anyclass(Point.type().as_class() ?? throw "c"))
    assert.is_true(narrows_anyclass(Color.type().as_enum() ?? throw "e"))
    assert.is_true(narrows_anyclass(reflect.Type.of<int | string>().as_union() ?? throw "u"))
    assert.is_true(narrows_anyclass(reflect.Type.of<"lit">().as_literal() ?? throw "l"))
    assert.is_true(narrows_anyclass(reflect.Type.of<int[]>().as_array() ?? throw "a"))
    assert.is_true(narrows_anyclass(reflect.Type.of<map<string, int>>().as_map() ?? throw "m"))
    assert.is_true(narrows_anyclass(reflect.Type.of<Tagged>().as_interface() ?? throw "i"))
    assert.is_true(narrows_anyclass(int.type().as_primitive() ?? throw "p"))
    assert.is_true(narrows_anyclass(reflect.Type.of<Callback>().as_function() ?? throw "f"))
    assert.is_true(narrows_anyclass(reflect.Type.of<(int, string)>().as_tuple() ?? throw "t"))
}

test "primitives, enum values and containers do not narrow to AnyClass" {
    assert.is_true(!narrows_anyclass(1))
    assert.is_true(!narrows_anyclass("s"))
    assert.is_true(!narrows_anyclass(Color.Red))
    assert.is_true(!narrows_anyclass([1, 2]))
    assert.is_true(!narrows_anyclass({ "a": 1 }))
}

test "requires AnyClass and a blanket impl bounded by AnyClass" {
    let pt = Point { x: 7, y: "ok" };
    let boxed = Box<Point> { value: pt };
    assert.equal(pt.tag(), "pt:7")
    assert.equal(boxed.wrapped(), "wrapped:" + own("Point"))
    assert.is_true(Point.type().implements(reflect.Type.of<Tagged>()))
    assert.is_true(Box<Point>.type().implements(reflect.Type.of<Wrapped>()))
    assert.is_true(!reflect.Type.of<Box<int>>().implements(reflect.Type.of<Wrapped>()))
}

test "a class's own fields shadow AnyClass methods until narrowed" {
    let sf = ShadowFields { name: "fn", type: 42, attributes: "fa" };
    let sf_any: reflect.AnyClass = sf else { throw "sf"; };
    assert.equal(sf.name, "fn")
    assert.equal(sf.type, 42)
    assert.equal(sf.attributes, "fa")
    assert.equal(sf_any.name(), own("ShadowFields"))
    assert.equal(sf_any.get<string>("name"), "fn")
    assert.equal(sf_any.get<int>("type"), 42)
}

test "AnyClass field access and its errors" {
    let pt_any: reflect.AnyClass = Point { x: 7, y: "ok" } else { throw "pt"; };
    let f_x = pt_any.find_field("x") ?? throw "x";
    let type_side_field = (Point.type().as_class() ?? throw "pt_cls").fields()[0];
    let get_miss = { let _ = pt_any.get<int>("nope"); false } catch (e) {
        reflect.errors.NotFound => true,
        reflect.errors.TypeMismatch => false,
    };
    let get_mismatch = { let _ = pt_any.get<string>("x"); false } catch (e) {
        reflect.errors.TypeMismatch => true,
        reflect.errors.NotFound => false,
    };
    let value_mismatch = { let _ = f_x.value<string>(); false } catch (e) {
        reflect.errors.TypeMismatch => true,
    };
    assert.is_true(pt_any.has_field("x"))
    assert.is_true(!pt_any.has_field("missing"))
    assert.equal(pt_any.find<int>("x"), 7)
    assert.equal(pt_any.find<int>("missing"), null)
    assert.equal(f_x.value<int>(), 7)
    // A field read from the type has no owner, so no value.
    assert.equal(type_side_field.value<int>(), null)
    assert.is_true(get_miss)
    assert.is_true(get_mismatch)
    assert.is_true(value_mismatch)
}

test "generic class instances through AnyClass" {
    let box_i: reflect.AnyClass = Box<int> { value: 9 } else { throw "bi"; };
    let box_s: reflect.AnyClass = Box<string> { value: "hi" } else { throw "bs"; };
    assert.equal(box_i.name(), own("Box<int>"))
    assert.equal(box_s.name(), own("Box<string>"))
    assert.is_true(box_i.get_field("value").type == int.type())
    assert.is_true(box_s.get_field("value").type == string.type())
    assert.equal(box_i.get<int>("value"), 9)
    assert.equal(box_s.get<string>("value"), "hi")
}

test "class, field, enum and value metadata" {
    let pt_any: reflect.AnyClass = Point { x: 7, y: "ok" } else { throw "pt"; };
    let pt_meta = pt_any.attributes();
    let f_x = pt_any.find_field("x") ?? throw "x";
    let en = Color.type().as_enum() ?? throw "en";
    let en_meta = en.metadata();
    let red_meta = en.values()[0].meta;
    assert.equal(pt_meta.alias, "point_alias")
    assert.equal(pt_meta.description, "2D point")
    assert.equal(pt_meta.docstring, "Point docs")
    assert.equal(f_x.meta.alias, "x_coord")
    assert.equal(f_x.meta.description, "horizontal")
    assert.equal(f_x.meta.docstring, "X coord")
    assert.equal(en_meta.alias, "color_alias")
    assert.equal(en_meta.description, "palette")
    assert.equal(en_meta.docstring, "Color docs")
    assert.equal(red_meta.alias, "r")
    assert.equal(red_meta.description, "crimson")
    assert.equal(red_meta.docstring, "Red doc")
}
