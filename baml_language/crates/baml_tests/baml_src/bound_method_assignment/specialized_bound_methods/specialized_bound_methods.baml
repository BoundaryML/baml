// Bound methods taken from generic receivers, generic methods specialized
// at the binding site (`e.id<int>`), virtual bound methods on an interface
// value (including a generic default method), and a bounded `let type`
// that checks a runtime type against an interface.

class Box<T extends baml.Clone> {
    v: T,
    function get(self) -> T throws never { self.v.clone() }
    function pair<U>(self, u: U) -> string throws never {
        `${reflect.Type.of<T>().to_string()}:${self.v.to_string()}:${reflect.Type.of<U>().to_string()}:${u.to_string()}`
    }
}

class Echo {
    function id<T extends baml.Clone>(self, x: T) -> T throws never { x.clone() }
}

interface Area {
    function area(self) -> int throws never;
    function scale<T>(self, factor: int, tag: T) -> string throws never {
        `${self.area() * factor}:${reflect.Type.of<T>().to_string()}:${tag.to_string()}`
    }
}

class Sq {
    s: int,
    implements Area {
        function area(self) -> int throws never { self.s * self.s }
    }
}

interface Marker {
    function tag(self) -> string throws never;
}

class Marked {
    label: string,
    implements Marker {
        function tag(self) -> string throws never { self.label }
    }
}

function check_bound(t: reflect.Type) -> bool throws never {
    let type T extends Marker = t else {
        return false;
    };
    own _ = reflect.Type.of<T>();
    true
}

type IntGetter = () -> int throws never;
type IntId = (x: int) -> int throws never;
type StrPair = (u: string) -> string throws never;

test "a bound method of a generic receiver is a typed function value" {
    own b = Box<int> { v: 7 };
    borrow m_get = b.get;
    assert.equal(m_get(), 7)
    assert.is_true(reflect.Type.of_value(m_get) == reflect.Type.of<IntGetter>())
    borrow m_get_sf: reflect.SharedFunction<Returns = int, Throws = never> = m_get;
    assert.equal(m_get_sf.call_dynamic({}), 7)
}

test "a generic method specialized at the binding site" {
    own e = Echo {};
    borrow m_id: IntId = e.id<int>;
    assert.equal(m_id(9), 9)
    assert.is_true(reflect.Type.of_value(m_id) == reflect.Type.of<IntId>())
    borrow m_id_sf: reflect.SharedFunction<Returns = int, Throws = never> = m_id;
    assert.equal(m_id_sf.call_dynamic({ "x": 11 }), 11)
}

test "a generic method of a generic receiver keeps both type args" {
    own b = Box<int> { v: 7 };
    borrow m_pair: StrPair = b.pair<string>;
    assert.equal(m_pair("hi"), "int:7:string:hi")
    assert.is_true(reflect.signature(m_pair).returns == reflect.Type.of<string>())
}

test "virtual bound methods on an interface value" {
    own a: Area = Sq { s: 4 };
    borrow m_area = a.area;
    assert.equal(m_area(), 16)
    borrow m_scale: (factor: int, tag: bool) -> string throws never = a.scale<bool>;
    assert.equal(m_scale(3, true), "48:bool:true")
}

test "a bounded let type accepts only implementors" {
    assert.is_true(!check_bound(int.type()))
    assert.is_true(check_bound(Marked.type()))
}
