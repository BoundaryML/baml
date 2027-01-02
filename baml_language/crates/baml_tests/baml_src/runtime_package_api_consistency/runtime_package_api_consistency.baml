// Native coverage for the BEP-066 reflect.Package lookup and enumeration APIs.

function rpac_all_finders_and_enumerators_are_available(pkg: reflect.Package) -> bool {
    pkg.find_enum("root.E") == null
        && pkg.find_interface("root.I") == null
        && pkg.enums().length() == 0
        && pkg.interfaces().length() == 0
}

function rpac_kind_specific_finders_are_available(pkg: reflect.Package) -> bool {
    pkg.find_class("root.E") == null
        && pkg.find_enum("root.E") == null
        && pkg.find_interface("root.I") == null
}

class PurchaseOrder {
    id: string,
}

class OrderedItem {
    sku: string,
}

test "p8_requires_all_precise_type_finders_and_enumerators" {
    own pkg = reflect.Package.compile({ "empty.baml": "" });
    assert.is_true(rpac_all_finders_and_enumerators_are_available(pkg))
}

test "kind_specific_finders_return_null_on_a_miss" {
    own pkg = reflect.Package.compile({ "empty.baml": "" });
    assert.is_true(rpac_kind_specific_finders_are_available(pkg))
}

test "package_type_finders_and_enumerators_are_precise_by_kind" {
    own source = `
        class C { value: string }
        enum E { A }
        interface I {}
        type Alias = C
        function F() -> null { null }
    `;
    own first = reflect.Package.compile({ "types.baml": source });
    own second = reflect.Package.compile({ "types.baml": source });

    own class_t = first.get_class("root.C");
    own enum_t = first.get_enum("root.E");
    own interface_t = first.get_interface("root.I");
    own first_classes = first.classes();
    own first_enums = first.enums();
    own first_interfaces = first.interfaces();
    borrow listed_class = first_classes.get("root.C") ?? throw "class not enumerated";
    borrow listed_enum = first_enums.get("root.E") ?? throw "enum not enumerated";
    borrow listed_interface = first_interfaces.get("root.I") ?? throw "interface not enumerated";
    own second_enum = second.get_enum("root.E");
    own second_interface = second.get_interface("root.I");

    assert.is_true(first.find_class("root.E") == null);
    assert.is_true(first.find_enum("root.C") == null);
    assert.is_true(first.find_interface("root.C") == null);
    assert.is_true(first.find_enum("root.I") == null);
    assert.is_true(first.find_class("root.Alias") == null);
    assert.is_true(first.find_enum("root.Missing") == null);
    assert.equal(first.classes().length(), 1);
    assert.equal(first.enums().length(), 1);
    assert.equal(first.interfaces().length(), 1);
    assert.equal(first.functions().length(), 1);
    assert.equal(class_t.as_type(), listed_class.as_type());
    assert.equal(enum_t.as_type(), listed_enum.as_type());
    assert.equal(interface_t.as_type(), listed_interface.as_type());
    assert.equal(enum_t.values()[0].name, "A");
    assert.is_true(enum_t.as_type() != second_enum.as_type());
    assert.is_true(interface_t.as_type() != second_interface.as_type())
}

test "package_class_enumeration_preserves_declaration_order" {
    // The native corpus is one package, so isolate this namespace before
    // comparing the same two declarations the former standalone test saw.
    own current = reflect.Package.current()
        .classes()
        .keys()
        .filter((name) -> {
            name.starts_with("root.runtime_package_api_consistency.")
        })
        .collect().join("|");
    own compiled = reflect.Package
        .compile(
            {
                "types.baml": `
                    class PurchaseOrder { id: string }
                    class OrderedItem { sku: string }
                `,
            },
        )
        .classes()
        .keys()
        .collect().join("|");
    assert.equal(
        current,
        "root.runtime_package_api_consistency.PurchaseOrder|root.runtime_package_api_consistency.OrderedItem",
    );
    assert.equal(compiled, "root.PurchaseOrder|root.OrderedItem")
}
