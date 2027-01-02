// A class field typed by an alias of a class is read and written through a
// chained path (`holder.box.id`) the same way as a field typed by the class
// written out. The cases cover aliases whose expansion reaches a recursive
// alias, which the runtime type keeps as an alias name: `baml.json.json`, a
// user-defined recursive union, a recursive alias reached through a second
// alias, and an alias that is itself recursive (`type Tree = Box<Tree[]>`).
//
// A chained path that does not resolve the alias to its class reads the field
// as a map key ("expected map, got instance" at run time) and has no place to
// assign to (an internal compiler error).

class Box<T> {
    mut id: int,
    mut value: T,
}

type MyJson = int | string | MyJson[] | map<string, MyJson>;

type JsonList = baml.json.json[];

type IntBox = Box<int>;

type JsonBox = Box<baml.json.json>;

type MyJsonBox = Box<MyJson>;

type JsonListBox = Box<JsonList>;

type Tree = Box<Tree[]>;

class IntBoxHolder {
    mut box: IntBox,
}

class JsonBoxHolder {
    mut box: JsonBox,
}

class MyJsonBoxHolder {
    mut box: MyJsonBox,
}

class JsonListBoxHolder {
    mut box: JsonListBox,
}

class TreeHolder {
    mut box: Tree,
}

class Outer {
    mut holder: JsonBoxHolder,
}

function json_box() -> Box<baml.json.json> {
    Box<baml.json.json> {
        id: 7,
        value: { "a": 1 },
    }
}

function tree(id: int, own children: Tree[]) -> Tree {
    Box<Tree[]> {
        id: id,
        value: children,
    }
}

function read_id_through_parameter(holder: JsonBoxHolder) -> int {
    holder.box.id
}

function write_id_through_parameter(mut holder: JsonBoxHolder, id: int) -> int {
    holder.box.id = id;
    holder.box.id
}

test "chained_read_through_an_alias_of_a_class" {
    own holder = IntBoxHolder {
        box: Box<int> { id: 7, value: 1 },
    };
    assert.equal(holder.box.id, 7);
    assert.equal(holder.box.value, 1)
}

test "chained_write_through_an_alias_of_a_class" {
    own holder = IntBoxHolder {
        box: Box<int> { id: 7, value: 1 },
    };
    holder.box.id = 8;
    holder.box.value = 2;
    borrow box = holder.box;
    assert.equal(box.id, 8);
    assert.equal(box.value, 2)
}

test "chained_read_through_an_alias_of_a_class_of_json" {
    own holder = JsonBoxHolder { box: json_box() };
    assert.equal(holder.box.id, 7)
}

test "chained_read_of_the_generic_field_through_an_alias_of_a_class_of_json" {
    own holder = JsonBoxHolder { box: json_box() };
    assert.equal(holder.box.value, { "a": 1 })
}

test "chained_write_through_an_alias_of_a_class_of_json" {
    own holder = JsonBoxHolder { box: json_box() };
    holder.box.id = 8;
    holder.box.value = [1, "two"];
    borrow box = holder.box;
    assert.equal(box.id, 8);
    assert.equal(box.value, [1, "two"])
}

test "chained_compound_assignment_through_an_alias_of_a_class_of_json" {
    own holder = JsonBoxHolder { box: json_box() };
    holder.box.id += 1;
    borrow box = holder.box;
    assert.equal(box.id, 8)
}

test "chained_read_through_a_parameter" {
    assert.equal(
        read_id_through_parameter(JsonBoxHolder { box: json_box() }),
        7,
    )
}

test "chained_write_through_a_parameter" {
    own holder = JsonBoxHolder { box: json_box() };
    assert.equal(
        write_id_through_parameter(mut holder, 8),
        8,
    )
}

test "four_segment_read_and_write_through_an_alias_of_a_class_of_json" {
    own outer = Outer {
        holder: JsonBoxHolder { box: json_box() },
    };
    assert.equal(outer.holder.box.id, 7);
    outer.holder.box.id = 8;
    assert.equal(outer.holder.box.id, 8)
}

test "chained_read_through_an_alias_of_a_class_of_a_recursive_union" {
    own holder = MyJsonBoxHolder {
        box: Box<MyJson> {
            id: 7,
            value: [1, "two"],
        },
    };
    assert.equal(holder.box.id, 7);
    assert.equal(holder.box.value, [1, "two"])
}

test "chained_write_through_an_alias_of_a_class_of_a_recursive_union" {
    own holder = MyJsonBoxHolder {
        box: Box<MyJson> { id: 7, value: 1 },
    };
    holder.box.id = 8;
    holder.box.value = { "k": [2] };
    borrow box = holder.box;
    assert.equal(box.id, 8);
    assert.equal(box.value, { "k": [2] })
}

test "chained_read_through_an_alias_that_reaches_json_through_a_second_alias" {
    own holder = JsonListBoxHolder {
        box: Box<JsonList> {
            id: 7,
            value: [1, null],
        },
    };
    assert.equal(holder.box.id, 7);
    assert.equal(holder.box.value.length(), 2)
}

test "chained_write_through_an_alias_that_reaches_json_through_a_second_alias" {
    own holder = JsonListBoxHolder {
        box: Box<JsonList> { id: 7, value: [] },
    };
    holder.box.id = 8;
    borrow box = holder.box;
    assert.equal(box.id, 8)
}

test "chained_read_through_a_self_recursive_alias" {
    own holder = TreeHolder {
        box: tree(7, [tree(1, [])]),
    };
    assert.equal(holder.box.id, 7);
    assert.equal(holder.box.value.length(), 1);
    assert.equal(holder.box.value[0].id, 1)
}

test "chained_write_through_a_self_recursive_alias" {
    own holder = TreeHolder { box: tree(7, []) };
    holder.box.id = 8;
    holder.box.value = [tree(2, [])];
    borrow box = holder.box;
    assert.equal(box.id, 8);
    assert.equal(box.value[0].id, 2)
}

test "method_call_on_a_chained_path_through_a_recursive_alias_mutates_the_field" {
    own json_holder = JsonListBoxHolder {
        box: Box<baml.json.json[]> { id: 1, value: [1] },
    };
    json_holder.box.value.push("two");
    assert.equal(json_holder.box.value.length(), 2);
    assert.equal(json_holder.box.value, [1, "two"]);

    own tree_holder = TreeHolder { box: tree(1, []) };
    tree_holder.box.value.push(tree(2, []));
    tree_holder.box.value[0].value.push(tree(3, []));
    assert.equal(tree_holder.box.value.length(), 1);
    assert.equal(tree_holder.box.value[0].value[0].id, 3)
}
