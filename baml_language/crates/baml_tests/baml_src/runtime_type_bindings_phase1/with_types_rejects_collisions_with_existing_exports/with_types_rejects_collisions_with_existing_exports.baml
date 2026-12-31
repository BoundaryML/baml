type ExistingAlias = string;

function ExistingFunction() -> null {
    null
}

function main() -> string {
    own dynamic_t = reflect.Class.new("Dynamic", { "value": string.type() });
    own base = reflect.Package.compile(
        {
            "base.baml": `
                type ExistingAlias = string
                function ExistingFunction() -> null { null }
            `,
        },
    );
    // A non-recursive alias has no runtime object, so the view is built and
    // the collision surfaces where the view's exports are read: the compile
    // of a package mounting it.
    own alias_collision = reflect.Package.compile(
        { "consumer.baml": "" },
        packages = { "app": base.with_types({ "ExistingAlias": dynamic_t }) },
    ) catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code
    };
    own function_collision = base.with_types({ "ExistingFunction": dynamic_t }) catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code
    };
    own first_view = base.with_types({ "Mounted": dynamic_t });
    own view_collision = first_view.with_types({ "Mounted": dynamic_t }) catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code
    };
    own a = if (alias_collision is string) {
        alias_collision
    } else {
        "alias collision accepted"
    };
    own f = if (function_collision is string) {
        function_collision
    } else {
        "function collision accepted"
    };
    own v = if (view_collision is string) {
        view_collision
    } else {
        "view collision accepted"
    };
    a + "|" + f + "|" + v
}

test "with_types_rejects_collisions_with_existing_exports" {
    assert.equal(main(), "E0011|E0011|E0011")
}
