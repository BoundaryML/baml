// A `reflect.Union` made at run time lists flat, distinct members.

function uv_members(view: reflect.Union) -> string {
    view.member_types().map((t) -> { t.to_string() }).join(", ")
}

test "union_new_flattens_and_deduplicates_its_members" {
    let view = reflect.Union.new([
        reflect.Type.of<int | string>(),
        reflect.Type.of<int>(),
        reflect.Type.of<bool?>(),
    ]);
    assert.equal(uv_members(view), "int, string, bool, null")
}

test "optional_of_a_union_holding_a_nullable_member_has_one_null" {
    let nullable = reflect.Union.new([reflect.Type.of<int?>(), reflect.Type.of<string>()]);
    assert.equal(
        uv_members(nullable.as_type().optional()),
        "int, null, string",
    )
}

test "a_union_of_one_distinct_member_is_still_a_union_view" {
    let view = reflect.Union.new([reflect.Type.of<int>(), reflect.Type.of<int>()]);
    assert.equal(uv_members(view), "int");
    assert.is_true(view.as_type() == reflect.Type.of<int>())
}
