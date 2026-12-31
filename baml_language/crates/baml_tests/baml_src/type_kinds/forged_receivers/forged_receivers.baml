// A kind view whose wrapped type was overwritten with a type of another kind
// panics with a catchable `baml.panics.Panic` when a method reads it. Each
// reading method is called in the tail of a helper so its result is used.

class C { x: int }
enum E { A }
interface I { function f(self) -> int throws never; }
type FnT = (x: int) -> int throws never;

function class_fields(v: reflect.Class) -> int { v.fields().length() }
function class_name(v: reflect.Class) -> string { v.name() }
function enum_values(v: reflect.Enum) -> int { v.values().length() }
function union_members(v: reflect.Union) -> reflect.Type[] { v.member_types() }
function literal_value(v: reflect.Literal) -> unknown { v.value() }
function array_element(v: reflect.Array) -> reflect.Type { v.element_type() }
function map_key(v: reflect.Map) -> reflect.Type { v.key_type() }
function interface_type(v: reflect.Interface) -> reflect.Type { v.as_type() }
function primitive_type(v: reflect.Primitive) -> reflect.Type { v.as_type() }
function function_return(v: reflect.Function) -> reflect.Type { v.return_type() }
function function_throws(v: reflect.Function) -> reflect.Type { v.throws_type() }
function tuple_elements(v: reflect.Tuple) -> reflect.Type[] { v.element_types() }

test "a forged class view panics" {
    own c = C.type().as_class() ?? throw "c";
    c._ty = int.type();
    assert.is_true({ own _ = class_fields(c); false } catch (e) { baml.panics.Panic => true })
    assert.is_true({ own _ = class_name(c); false } catch (e) { baml.panics.Panic => true })
}

test "a forged enum view panics" {
    own en = E.type().as_enum() ?? throw "e";
    en._ty = int.type();
    assert.is_true({ own _ = enum_values(en); false } catch (e) { baml.panics.Panic => true })
}

test "a forged union view panics" {
    own u = reflect.Type.of<int | string>().as_union() ?? throw "u";
    u._ty = int.type();
    assert.is_true({ own _ = union_members(u); false } catch (e) { baml.panics.Panic => true })
}

test "a forged literal view panics" {
    own l = reflect.Type.of<"hi">().as_literal() ?? throw "l";
    l._ty = int.type();
    assert.is_true({ own _ = literal_value(l); false } catch (e) { baml.panics.Panic => true })
}

test "a forged array view panics" {
    own a = reflect.Type.of<int[]>().as_array() ?? throw "a";
    a._ty = int.type();
    assert.is_true({ own _ = array_element(a); false } catch (e) { baml.panics.Panic => true })
}

test "a forged map view panics" {
    own m = reflect.Type.of<map<string, int>>().as_map() ?? throw "m";
    m._ty = int.type();
    assert.is_true({ own _ = map_key(m); false } catch (e) { baml.panics.Panic => true })
}

test "a forged interface view panics" {
    own i = reflect.Type.of<I>().as_interface() ?? throw "i";
    i._ty = int.type();
    assert.is_true({ own _ = interface_type(i); false } catch (e) { baml.panics.Panic => true })
}

test "a forged primitive view panics" {
    own p = int.type().as_primitive() ?? throw "p";
    p._ty = C.type();
    assert.is_true({ own _ = primitive_type(p); false } catch (e) { baml.panics.Panic => true })
}

test "a forged function view panics" {
    own f = reflect.Type.of<FnT>().as_function() ?? throw "f";
    f._ty = int.type();
    assert.is_true({ own _ = function_return(f); false } catch (e) { baml.panics.Panic => true })
    assert.is_true({ own _ = function_throws(f); false } catch (e) { baml.panics.Panic => true })
}

test "a forged tuple view panics" {
    own t = reflect.Type.of<(int, string)>().as_tuple() ?? throw "t";
    t._ty = int.type();
    assert.is_true({ own _ = tuple_elements(t); false } catch (e) { baml.panics.Panic => true })
}
