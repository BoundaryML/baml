// Objects from data, for any class: nested, in lists and generic.

class Line {
    sku: string,
    count: int,
}

class Box<T> {
    item: T,
    label: string?,
}

class Order {
    id: string,
    first: Line,
    lines: Line[],
    note: string?,
    box: Box<int>,
}

function decode_list<E>(data: unknown) -> E[] throws unknown {
    let out: E[] = [];
    match (data) {
        let items: unknown[] => {
            for (let item in items) {
                out.push(decode<E>(item));
            }
        },
        _ => throw "expected a list",
    };
    out
}

function decode_optional<E>(data: unknown) -> E? throws unknown {
    if (data == null) {
        null
    } else {
        decode<E>(data)
    }
}

function decode_class<T>(data: unknown) -> T throws unknown {
    let row: map<string, unknown> = match (data) {
        let row: map<string, unknown> => row,
        _ => throw "expected an object",
    };
    reflect.build<T>((f) -> { decode(row[f.name]) })
}

function decode<T>(data: unknown) -> T throws unknown {
    comptime if (reflect.Type.of<T>().as_class() != null) {
        decode_class(data)
    } else if (reflect.Type.of<T>().as_array() != null) {
        decode_list(data)
    } else {
        match (data) {
            let value: T => value,
            _ => throw `expected ${reflect.Type.of<T>()}`,
        }
    }
}

function make(ty: reflect.Type, fields: map<string, unknown>) -> unknown {
    let type T = ty;
    reflect.Class.instantiate<T>(fields)
}

test "objects of a type that is known at compile time" {
    let line: map<string, unknown> = { "sku": "a", "count": 2 };
    let lines: unknown[] = [line, line];
    let box: map<string, unknown> = { "item": 5, "label": null };
    let row: map<string, unknown> = {
        "id": "x",
        "first": line,
        "lines": lines,
        "note": null,
        "box": box,
    };
    let order = decode<Order>(row);
    assert.equal(order.lines[1].count, 2);
    assert.equal(order.box.item, 5);
    assert.equal(order.note, null);
    let mixed: map<string, unknown> = { "sku": 1, "count": 2 };
    let wrong = decode<Line>(mixed) catch (e) {
        _ => Line {
            sku: `${e}`,
            count: 0,
        },
    };
    assert.equal(wrong.sku, "expected string");
}

test "objects of a type that is only known when the program runs" {
    let line = make(reflect.Type.of<Line>(), { "sku": "a", "count": 2 });
    assert.equal(line.to_string(), Line { sku: "a", count: 2 }.to_string());
    let wrong = make(reflect.Type.of<Line>(), { "sku": 1, "count": 2 }) catch (e) {
        _ => "refused",
    };
    assert.equal(wrong, "refused");
}
