// BEP-066 I-11: canonical source retains witness-backed conformance across
// to_baml() and reflect.Package.compile().

test "witnessed_to_baml_round_trip_preserves_the_definition_tuple" {
    own witness = reflect.Interface.implementation<root.Named<Value = string>>().field(
        "name",
        class_field = "display_name",
    );
    own original = reflect.Class.new(
        "Person",
        { "display_name": string.type() },
        implementations = [witness],
    );
    own source = original.to_baml();
    own checked_source = source
        + `

            function as_named(value: Person) -> Named<Value = string> {
              value
            }
        `;
    own compiled_package = reflect.Package.compile(
        {
            "contract.baml": `
                interface Named {
                    type Value
                    name: Self.Value
                }
            `,
            "person.baml": checked_source,
        },
    );
    own compiled = compiled_package.get_class("root.Person").as_type().as_class()
        ?? throw "expected Person class";

    assert.is_true(original.implements(reflect.Type.of<root.Named<Value = string>>()));
    assert.is_true(original.as_type() != compiled.as_type());
    assert.equal(compiled.fields()[0].name, "display_name");
    assert.not_null(compiled_package.functions().get("root.as_named"))
}

test "same_named_runtime_declarations_are_rejected" {
    own first = reflect.Class.new("Choice", { "left": string.type() });
    own second = reflect.Class.new("Choice", { "right": int.type() });
    own combined = reflect.Union.new([first, second]);
    own result = combined.to_baml() catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code,
        _ => "wrong error",
    };
    assert.equal(result, "E0162")
}

test "minted_and_compiled_same_named_declarations_are_rejected" {
    own package = reflect.Package.compile({ "original.baml": `class Choice { compiled: string }` });
    own compiled_choice = package.get_class("root.Choice");
    own minted_choice = reflect.Class.new("Choice", { "minted": int.type() });
    own combined = reflect.Union.new([compiled_choice, minted_choice]);
    own result = combined.to_baml() catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code,
        _ => "wrong error",
    };
    assert.equal(result, "E0162")
}

test "equivalent_same_named_runtime_declarations_fold_and_round_trip" {
    own first = reflect.Class.new("Choice", { "value": string.type() });
    own second = reflect.Class.new("Choice", { "value": string.type() });
    own combined = reflect.Union.new([first, second]);
    own source = combined.to_baml();
    own round_trip = reflect.Package.compile({ "choices.baml": source });
    assert.equal(source.split("class Choice {").length(), 2);
    assert.not_null(round_trip.find_class("root.Choice"));
    assert.is_true(round_trip.find_class("root.Choice_2") == null);
    assert.equal(round_trip.classes().length(), 1)
}

test "runtime_class_static_dependencies_are_declared_in_round_trip_source" {
    own holder = reflect.Class.new("RuntimeHolder", { "child": root.StaticChild.type() });
    own source = holder.to_baml();
    own round_trip = reflect.Package.compile({ "holder.baml": source });
    assert.not_null(round_trip.find_class("root.RuntimeHolder"));
    assert.not_null(round_trip.find_class("root.StaticChild"))
}
