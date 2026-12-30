// `to_baml` renders a generic class with its type argument substituted and
// leaves out `@sap.Skip` fields and values. Native only: the VM renders the
// declared `T[]` and keeps skipped fields and values.

class Holder<T> {
    items: T[],
}

class User {
    name: string,
    @sap.Skip
    secret: string,
}

enum Status {
    Active,
    @sap.Skip
    Hidden,
}

test "to_baml substitutes a generic class's type argument" {
    assert.contains(reflect.Type.of<Holder<int>>().to_baml(), "items: int[]")
}

test "to_baml leaves out skipped fields" {
    let source = reflect.Type.of<User>().to_baml();
    assert.contains(source, "name: string")
    assert.is_true(!source.includes("secret"))
}

test "to_baml leaves out skipped enum values" {
    let source = reflect.Type.of<Status>().to_baml();
    assert.contains(source, "Active")
    assert.is_true(!source.includes("Hidden"))
}
