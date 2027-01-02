// BEP-066 I-2: declarations in a compiled Package have one created-once
// identity across every access path.

test "compiled_package_declarations_share_one_identity_across_all_access_paths" {
    own pkg = reflect.Package.compile(
        {
            "pkg.baml": `
                class Item { value: int }
                enum State { Ready }
                function ReflectedItem() -> reflect.Type { Item.type() }
                function ReflectedState() -> reflect.Type { State.type() }
            `,
        },
    );

    own item = pkg.get_class("root.Item");
    own state = pkg.get_enum("root.State");
    own classes = pkg.classes();
    own enums = pkg.enums();
    borrow listed_item = classes.get("root.Item") ?? throw "Item not enumerated";
    borrow listed_state = enums.get("root.State") ?? throw "State not enumerated";
    own reflected_item = pkg.get_function<() -> reflect.Type>("root.ReflectedItem");
    own reflected_state = pkg.get_function<() -> reflect.Type>("root.ReflectedState");

    assert.equal(item.as_type(), reflected_item());
    assert.equal(item.as_type(), listed_item.as_type());
    assert.equal(state.as_type(), reflected_state());
    assert.equal(state.as_type(), listed_state.as_type())
}
