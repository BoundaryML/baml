class Order {
    id: string,
    total: int,
}

class Box<T> {
    item: T,
    tags: string[],
}

class Tree {
    value: int,
    kids: Tree[],
}

enum Color {
    Red,
    Blue,
}

class Deep {
    box: Box<int>,
    color: Color?,
    price: float,
    big: bigint,
    map: map<string, Order>,
}

class Empty {}

const text = comptime { "a\n\"q\" \\ `b` $x é 😀" };
const numbers = comptime { [1.0, -2.5, 1e100, 0.1] };
const nothing = comptime {
    let x: string? = null;
    x
};
const deep = comptime {
    Deep {
        box: Box {
            item: 1,
            tags: ["a"],
        },
        color: Color.Red,
        price: 1.5,
        big: 12n,
        map: { "k": Order { id: "x", total: 1 } },
    }
};
const tree = comptime {
    Tree {
        value: 1,
        kids: [Tree { value: 2, kids: [] }],
    }
};
const mixed = comptime {
    let m: (int | string)[] = [1, "a"];
    m
};

function names<T>(x: T) -> string {
    let out = "";
    comptime for (let f in reflect.fields<T>()) {
        let part = f.name;
        let add = () -> { `${f.name}=${reflect.field(x, f).to_string()} ` };
        out += add();
    }
    out
}

function count<T>(x: T, n: int) -> int {
    comptime let size = reflect.fields<T>().length();
    if (n == 0) {
        0
    } else {
        size + count(x, n - 1)
    }
}

function shadow<T>(f: T) -> string {
    let out = "";
    comptime for (let g in reflect.fields<T>()) {
        let g2 = g.name.length();
        out += `${g.name}${g2}`;
    }
    let g = "end";
    out + g
}

function kind<T>() -> string {
    comptime if (reflect.Type.of<T>() == reflect.Type.of<int>()) {
        return "int";
    }
    "other"
}

function nested<A, B>(a: A, b: B) -> int {
    let n = 0;
    comptime for (let f in reflect.fields<A>()) {
        comptime for (let g in reflect.fields<B>()) {
            comptime if (f.name == g.name) {
                n += 1;
            }
        }
    }
    n
}

class Shop {
    orders: Order[],
    function total<T>(self, extra: T) -> int {
        self.orders.length() + count(extra, 1)
    }
}

test "values" {
    assert.equal(text, "a\n\"q\" \\ `b` $x é 😀");
    assert.equal(numbers, [1.0, -2.5, 1e100, 0.1]);
    assert.equal(nothing, null);
    assert.equal(deep.box.item, 1);
    assert.equal(deep.map["k"].id, "x");
    assert.equal(deep.color, Color.Red);
    assert.equal(tree.kids[0].value, 2);
    assert.equal(mixed.length(), 2);
}

test "functions" {
    assert.equal(names(Order { id: "a", total: 5 }), "id=a total=5 ");
    assert.equal(names(Box { item: 1, tags: [] }), "item=1 tags=[] ");
    assert.equal(names(Empty {}), "");
    assert.equal(count(Order { id: "a", total: 5 }, 3), 6);
    assert.equal(shadow(Order { id: "a", total: 5 }), "id2total5end");
    assert.equal(kind<int>(), "int");
    assert.equal(kind<string>(), "other");
    assert.equal(
        nested(Order { id: "a", total: 5 }, Order { id: "a", total: 5 }),
        2,
    );
    assert.equal(Shop { orders: [] }.total(Order { id: "a", total: 5 }), 2);
    assert.equal([Order { id: "a", total: 5 }].map((o) -> { names(o) }), [
        "id=a total=5 ",
    ]);
}
