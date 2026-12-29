enum Color {
    Red,
    Blue,
}

class Min {
    value: int,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(value: int = 0) -> Self throws never {
            Min { value }
        }
    }
}

interface Check {
    function check(self) -> string[] throws never {
        let errors: string[] = [];
        comptime for (let f in reflect.fields<Self>()) {
            comptime if let min: Min = f.tag<Min>() {
                comptime if (f.type != reflect.Type.of<int>()) {
                    comptime_error(`@Min only works on int, but ${f.name} is ${f.type}`);
                };
                if (reflect.field(self, f) < min.value) {
                    errors.push(`${f.name} must be at least ${min.value}`);
                }
            }
        }
        errors
    }
}

class Order {
    id: string,
    @Min(value = 1)
    total: int,
    implements Check {}
}

class User {
    name: string,
    age: int,
}

class Point {
    x: int,
    y: int,
}

function to_map<T>(x: T) -> map<string, string> {
    let out: map<string, string> = {};
    comptime for (let f in reflect.fields<T>()) {
        out[f.name] = reflect.field(x, f).to_string();
    }
    out
}

/// Only calls it.
function twice<T>(x: T) -> int {
    to_map(x).length() * 2
}

function trim_all<T>(x: T) -> void {
    comptime for (let f in reflect.fields<T>()) {
        comptime if (f.type == reflect.Type.of<string>()) {
            reflect.field(x, f) = reflect.field(x, f).trim();
        } else if (f.type == reflect.Type.of<int>()) {
            reflect.field(x, f) += 1;
        }
    }
}

function describe<T>() -> string {
    comptime let fields = reflect.fields<T>();
    comptime let count = fields.length();
    comptime if (count > 1) { `many: ${count}` } else { "few" }
}

function parse<R>(text: string) -> R {
    comptime if (reflect.Type.of<R>() == reflect.Type.of<int>()) {
        int.parse(text) catch (e) {
            _ => -1,
        }
    } else {
        text
    }
}

function from_map<T>(m: map<string, string>) -> T {
    reflect.build<T>((f) -> {
        comptime if (f.type == reflect.Type.of<int>()) {
            int.parse(m[f.name]) catch (e) {
                _ => 0,
            }
        } else {
            m[f.name]
        }
    })
}

function squares(n: int) -> int[] {
    let out: int[] = [];
    for (let i = 0; i < n; i += 1) {
        out.push(i * i);
    }
    out
}

const columns = comptime { reflect.fields<Order>().map((f) -> { f.name }) };
const table = comptime { squares(5) };
const empty = comptime {
    let a: map<string, int[]> = {};
    a
};
const color = comptime { Color.Blue };
const point = comptime { Point { x: -1, y: 2 } };

class Box<T> {
    item: T,
    function names<U>(self, other: U) -> string {
        let out = "";
        comptime for (let f in reflect.fields<U>()) {
            out += f.name + ";";
        }
        out
    }
}

test "all" {
    assert.equal(to_map(Order { id: "a", total: 5 }), {
        "id": "a",
        "total": "5",
    });
    assert.equal(
        to_map(User {
            name: "Bo",
            age: 30,
        }),
        { "name": "Bo", "age": "30" },
    );
    assert.equal(
        to_map<User>(User {
            name: "Bo",
            age: 30,
        }),
        { "name": "Bo", "age": "30" },
    );
    assert.equal(
        twice(User {
            name: "Bo",
            age: 30,
        }),
        4,
    );
    let order = Order {
        id: " a ",
        total: 5,
    };
    trim_all(order);
    assert.equal(order.id, "a");
    assert.equal(order.total, 6);
    assert.equal(describe<Order>(), "many: 2");
    assert.equal(describe<Min>(), "few");
    assert.equal(from_map<Order>({ "id": "x", "total": "7" }).total, 7);
    assert.equal(columns, ["id", "total"]);
    assert.equal(table, [0, 1, 4, 9, 16]);
    assert.equal(empty.length(), 0);
    assert.equal(color, Color.Blue);
    assert.equal(point.x, -1);
    assert.equal(order.check(), []);
    assert.equal(Order { id: "a", total: 0 }.check(), [
        "total must be at least 1",
    ]);
    assert.equal(root.data.Line { text: "a", at: 2 }.check(), []);
    assert.equal(
        tools.to_map(User {
            name: "Bo",
            age: 30,
        }),
        { "name": "Bo", "age": "30" },
    );
    assert.equal(tools.to_map(root.data.Line { text: "a", at: 2 }), {
        "text": "a",
        "at": "2",
    });
    assert.equal(tools.to_map(tools.Tool { name: "saw" }), { "name": "saw" });
    assert.equal(Box { item: 1 }.names(order), "id;total;");
}

/// An ordinary function can use what `comptime` made, and so can a macro.
macro function twice_as_much(f: baml.ast.Function) -> baml.ast.Item[] {
    let body = f.body;
    [
        f.with_body(quote {
            let count = comptime { 1 + 1 };
            let result = $body;
            result * count
        }),
    ]
}

#[twice_as_much]
function fields_of_order() -> int {
    let count = comptime { reflect.fields<Order>().length() };
    count
}

test "comptime code that a macro made" {
    assert.equal(fields_of_order(), 4);
}

test "comptime for over other lists" {
    let total = 0;
    comptime for (let n in squares(4)) {
        total += n;
    }
    assert.equal(total, 14);
    let kind = comptime if (squares(2).length() == 2) {
        "two"
    } else {
        "other"
    };
    assert.equal(kind, "two");
}
