interface Labelled {
    label: string,
}

function main() -> bool {
    own base = reflect.Package.compile({ "base.baml": `interface Labelled { label: string }` });
    own labelled = base.get_interface("root.Labelled");
    let type MountedLabelled = labelled;
    own witness = reflect.Interface.implementation<MountedLabelled>().field("label", class_field = "display_name");
    own person = reflect.Class.new(
        "InternalPerson",
        { "display_name": string.type() },
        implementations = [witness],
    );
    own app = base.with_types({ "PersonAlias": person });
    own compiled = reflect.Package.compile(
        {
            "consumer.baml": `
                function as_label(value: app.PersonAlias) -> app.Labelled {
                  value
                }
            `,
        },
        packages = { "app": app },
    );
    compiled.functions().get("root.as_label") != null
}

test "with_types_carries_runtime_witnesses_into_consumer_compilation" {
    assert.equal(main(), true)
}
