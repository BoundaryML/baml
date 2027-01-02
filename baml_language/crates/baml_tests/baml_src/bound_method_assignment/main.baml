// B-1868: projection stores must materialize callables just like local bindings.
type F = once (x: int) -> int throws never;
type SharedF = (x: int) -> int throws never;

class Holder {
    mut f: F?,
}

class SharedHolder {
    mut f: SharedF?,
}

class G {
    function twice(own self, x: int) -> int {
        x * 2
    }
}

function field_assignment() -> int {
    own g = G {};
    own h = Holder { f: null };
    h.f = g.twice;
    own Holder { f } = h;
    match (own f) {
        null => -1,
        own fn_val => fn_val(3),
    }
}

test "field_assignment_invokes_stored_method" {
    assert.equal(field_assignment(), 6)
}

function map_assignment() -> int {
    own g = G {};
    own m: map<string, once (x: int) -> int throws never> = {};
    m["a"] = g.twice;
    own f = m.delete("a");
    match (own f) {
        null => -1,
        own fn_val => fn_val(4),
    }
}

test "map_assignment_invokes_stored_method" {
    assert.equal(map_assignment(), 8)
}

function array_assignment() -> int {
    own g1 = G {};
    own g2 = G {};
    own values: F[] = [g1.twice];
    values[0] = g2.twice;
    own f = values.pop();
    match (own f) {
        null => -1,
        own fn_val => fn_val(5),
    }
}

test "array_projection_invokes_stored_method" {
    assert.equal(array_assignment(), 10)
}

function apply(own f: F) -> int {
    f(5)
}

function working_controls() -> int[] {
    own g1 = G {};
    own g2 = G {};
    own g3 = G {};
    own h = Holder { f: null };
    own t: F = g1.twice;
    h.f = t;
    own literal = Holder { f: g2.twice };
    own Holder { f: own hf } = h;
    own Holder { f: own lf } = literal;
    own r1 = match (own hf) {
        null => -1,
        own fn_val => fn_val(2),
    };
    own r2 = match (own lf) {
        null => -1,
        own fn_val => fn_val(3),
    };
    [r1, r2, apply(g3.twice)]
}

test "typed_local_workaround_class_literal_and_argument" {
    assert.equal(working_controls(), [4, 6, 10])
}

class Counter {
    value: baml.sync.Mutex<int>,
    function new(value: int) -> Counter {
        Counter { value: baml.sync.Mutex.new(value) }
    }
    function get(self) -> int {
        self.value.with((g) -> {
        g
        })
    }
    function set(self, v: int) -> void {
        self.value.with((g) -> {
        g = v;
        })
    }
    function add(self, x: int) -> int {
        self.value.with((g) -> {
        g += x;
        g
        })
    }
    function add_once(own self, x: int) -> int {
        self.add(x)
    }
    implements baml.Clone {
        function clone(self) -> Self throws never {
            Counter { value: self.value.clone() }
        }
    }
}

// A call-produced receiver exercises the stack-carry simulator as well as emission.
function receiver(evaluations: Counter, value: Counter) -> Counter {
    evaluations.add(1);
    value.clone()
}

function capture_receiver() -> int[] {
    own evaluations = Counter.new(0);
    own original = Counter.new(1);
    own current = original.clone();
    own h = Holder { f: null };
    h.f = receiver(evaluations, current).add_once;
    own m: map<string, F> = {};
    m["a"] = receiver(evaluations, current).add_once;
    current = Counter.new(100);
    original.set(10);
    own Holder { f: own hf } = h;
    own r1 = match (own hf) {
        null => -1,
        own fn_val => fn_val(2),
    };
    own mf = m.delete("a");
    own r2 = match (own mf) {
        null => -1,
        own fn_val => fn_val(3),
    };
    [r1, r2, original.get(), current.get(), evaluations.get()]
}

test "receiver_is_evaluated_once_and_retained_by_value" {
    assert.equal(capture_receiver(), [12, 15, 15, 100, 2])
}

class Box<T> {
    value: T,
    function describe(own self, value: T) -> string {
        reflect.Type.of<T>().to_string() + ":" + self.value.to_string() + ":" + value.to_string()
    }
}

class GenericHolder<T> {
    mut f: (once (value: T) -> string throws never)?,
}

function generic_assignment<T extends baml.Clone>(value: T) -> string[] {
    own box1 = Box { value: value.clone() };
    own box2 = Box { value: value.clone() };
    own h = GenericHolder<T> { f: null };
    h.f = box1.describe;
    own m: map<string, once (value: T) -> string throws never> = {};
    m["a"] = box2.describe;
    own GenericHolder<T> { f: own hf } = h;
    own r1 = match (own hf) {
        null => "missing",
        own fn_val => fn_val(value),
    };
    own mf = m.delete("a");
    own r2 = match (own mf) {
        null => "missing",
        own fn_val => fn_val(value),
    };
    [r1, r2]
}

test "generic_receiver_frame_survives_storage" {
    assert.equal(generic_assignment<int>(7), ["int:7:7", "int:7:7"]);
    assert.equal(generic_assignment<string>("hi"), ["string:hi:hi", "string:hi:hi"])
}

class GenericMethodWorker {
    prefix: string,
    function describe<T>(own self, value: T) -> string {
        self.prefix + ":" + reflect.Type.of<T>().to_string() + ":" + value.to_string()
    }
}

function invoke_description<T>(own f: once (value: T) -> string throws never, value: T) -> string {
    f(value)
}

function generic_method_assignment<T>(value: T) -> string[] {
    own w1 = GenericMethodWorker { prefix: "receiver" };
    own w2 = GenericMethodWorker { prefix: "receiver" };
    own w3 = GenericMethodWorker { prefix: "receiver" };
    own w4 = GenericMethodWorker { prefix: "receiver" };
    own w5 = GenericMethodWorker { prefix: "receiver" };
    own h = GenericHolder<T> { f: null };
    h.f = w1.describe;
    own m: map<string, once (value: T) -> string throws never> = {};
    m["a"] = w2.describe;
    own explicit = GenericHolder<T> { f: null };
    explicit.f = w3.describe<T>;
    own local: once (value: T) -> string throws never = w4.describe;
    own GenericHolder<T> { f: own hf } = h;
    own r1 = match (own hf) {
        null => "missing",
        own fn_val => fn_val(value),
    };
    own mf = m.delete("a");
    own r2 = match (own mf) {
        null => "missing",
        own fn_val => fn_val(value),
    };
    own GenericHolder<T> { f: own ef } = explicit;
    own r3 = match (own ef) {
        null => "missing",
        own fn_val => fn_val(value),
    };
    [
        r1,
        r2,
        r3,
        local(value),
        invoke_description(w5.describe, value),
    ]
}

test "generic_method_on_non_generic_receiver_survives_storage" {
    assert.equal(
        generic_method_assignment<int>(7),
        ["receiver:int:7", "receiver:int:7", "receiver:int:7", "receiver:int:7", "receiver:int:7"],
    );
    assert.equal(
        generic_method_assignment<string>("hi"),
        [
            "receiver:string:hi",
            "receiver:string:hi",
            "receiver:string:hi",
            "receiver:string:hi",
            "receiver:string:hi",
        ],
    )
}

class GenericMethodBox<T> {
    value: T,
    function describe<U>(own self, other: U) -> string {
        reflect.Type.of<T>().to_string()
            + ":"
            + self.value.to_string()
            + ":"
            + reflect.Type.of<U>().to_string()
            + ":"
            + other.to_string()
    }
}

function make_generic_method_box() -> GenericMethodBox<int> {
    GenericMethodBox { value: 7 }
}

test "generic_method_arguments_append_to_receiver_arguments" {
    own h = GenericHolder<string> { f: null };
    h.f = make_generic_method_box().describe;
    own GenericHolder<string> { f: own hf } = h;
    own r = match (own hf) {
        null => "missing",
        own fn_val => fn_val("hi"),
    };
    assert.equal(r, "int:7:string:hi")
}

interface Transform {
    function transform(own self, x: int) -> int throws never;
}

implements Transform for Counter {
    function transform(own self, x: int) -> int { self.get() + x }
}

function interface_assignment(own v1: Transform, own v2: Transform) -> int[] {
    own h = Holder { f: null };
    h.f = v1.transform;
    own m: map<string, F> = {};
    m["a"] = v2.transform;
    own Holder { f: own hf } = h;
    own r1 = match (own hf) {
        null => -1,
        own fn_val => fn_val(2),
    };
    own mf = m.delete("a");
    own r2 = match (own mf) {
        null => -1,
        own fn_val => fn_val(3),
    };
    [r1, r2]
}

test "interface_bound_method_survives_storage" {
    assert.equal(interface_assignment(Counter.new(10), Counter.new(10)), [12, 13])
}

type Throwing = once (x: int) -> int throws string;

class ThrowingHolder {
    mut f: Throwing?,
}

class Worker {
    factor: int,
    function run(own self, x: int) -> int throws string {
        if (x < 0) {
            throw "negative"
        }
        self.factor * x
    }
}

function throwing_assignment() -> int[] {
    own w1 = Worker { factor: 3 };
    own w2 = Worker { factor: 3 };
    own w3 = Worker { factor: 3 };
    own h = ThrowingHolder { f: null };
    h.f = w1.run;
    own h_err = ThrowingHolder { f: null };
    h_err.f = w2.run;
    own m: map<string, Throwing> = {};
    m["a"] = w3.run;
    own ThrowingHolder { f: own hf } = h;
    own good = match (own hf) {
        null => -1,
        own fn_val => fn_val(4) catch (e) {
            _ => -1,
        },
    };
    own ThrowingHolder { f: own hf_err } = h_err;
    own field_error = match (own hf_err) {
        null => -6,
        own fn_val => fn_val(-1) catch (e) {
            "negative" => -2,
            _ => -3,
        },
    };
    own mf = m.delete("a");
    own map_error = match (own mf) {
        null => -6,
        own fn_val => fn_val(-1) catch (e) {
            "negative" => -4,
            _ => -5,
        },
    };
    [good, field_error, map_error]
}

test "stored_method_preserves_result_and_throws_contract" {
    assert.equal(throwing_assignment(), [12, -2, -4])
}

function closure_assignment() -> int[] {
    own x = baml.sync.Mutex.new(1);
    own x_h = x.clone();
    own h = SharedHolder { f: null };
    h.f
        = (n: int) -> int |own x_h| {
            x_h.with((g) -> {
            g += n;
            g
            })
        };
    own x_m = x.clone();
    own m: map<string, SharedF> = {};
    m["a"]
        = (n: int) -> int |own x_m| {
            x_m.with((g) -> {
            g += n;
            g
            })
        };
    x.with((g) -> {
        g = 10;
    });
    own a = h.f?.(2) ?? -1;
    own b = m["a"](3);
    x.with((g) -> {
    [a, b, g]
    })
}

test "projection_stores_preserve_closure_cells" {
    assert.equal(closure_assignment(), [12, 15, 15])
}
