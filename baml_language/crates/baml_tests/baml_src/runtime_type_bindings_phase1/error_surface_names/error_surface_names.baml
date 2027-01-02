function compiled_messages() -> string {
    own pkg = reflect.Package.compile({ "items.baml": `class Item { value: string, count: int }` });
    own item_type = pkg.get_class("root.Item").as_type();
    let type Item = item_type;

    own sap = sap.parse<Item>("null") catch (e) {
        baml.errors.ParseError => e.message,
        _ => "not a ParseError",
    };
    own sap_message = if (sap is string) {
        sap
    } else {
        "sap accepted a null"
    };
    own decoded = baml.json.decode<Item>("[1, 2]") catch (e) {
        baml.json.DecodeError => e.message,
        _ => "not a DecodeError",
    };
    own decode_message = if (decoded is string) {
        decoded
    } else {
        "decode accepted a list"
    };
    `${sap_message}~${decode_message}`
}

function minted_messages() -> string {
    own item_type = reflect.Class
        .new("Item", { "value": string.type(), "count": int.type() })
        .as_type();
    let type Item = item_type;

    own sap = sap.parse<Item>("null") catch (e) {
        baml.errors.ParseError => e.message,
        _ => "not a ParseError",
    };
    own sap_message = if (sap is string) {
        sap
    } else {
        "sap accepted a null"
    };
    own decoded = baml.json.decode<Item>("[1, 2]") catch (e) {
        baml.json.DecodeError => e.message,
        _ => "not a DecodeError",
    };
    own decode_message = if (decoded is string) {
        decoded
    } else {
        "decode accepted a list"
    };
    `${sap_message}~${decode_message}`
}

test "a_coercion_error_names_a_runtime_class_as_its_source_spelled_it" {
    own compiled = compiled_messages().split("~");
    own minted = minted_messages().split("~");
    assert.contains(compiled[0], "Expected user.Item");
    assert.contains(minted[0], "Expected Item")
}

test "a_decode_error_names_a_runtime_class_as_its_source_spelled_it" {
    own compiled = compiled_messages().split("~")[1];
    own minted = minted_messages().split("~")[1];
    assert.is_true(!compiled.includes("$dyn") && !minted.includes("$dyn"));
    assert.contains(compiled, "expected JSON object for class `Item`");
    assert.contains(minted, "expected JSON object for class `Item`")
}
