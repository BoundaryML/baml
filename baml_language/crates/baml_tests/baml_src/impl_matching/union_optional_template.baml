// A generic impl whose self type is `Box<T?>` matches `Box<int?>` and
// `Box<int | null>`, binds `T` to the non-null part, and rejects `Box<int>`.

interface OptMarker { function tag(self) -> string throws never }
class OptBox<T> { item: T }
implement<T> OptMarker for OptBox<T?> {
    function tag(self) -> string throws never { reflect.Type.of<T>().to_string() }
}
function opt_call_marker(m: OptMarker) -> string throws never { m.tag() }

test "optional_template_matches_at_run_time" {
    let b: unknown = OptBox<int?> { item: 42 };
    assert.is_true(b is OptMarker)
}

test "optional_template_matches_nullable_unions_but_not_plain_types" {
    let marker = reflect.Type.of<OptMarker>();
    assert.is_true(reflect.Type.of<OptBox<int?>>().implements(marker));
    assert.is_true(reflect.Type.of<OptBox<int | null>>().implements(marker));
    assert.is_true(!reflect.Type.of<OptBox<int>>().implements(marker))
}

test "optional_template_binds_the_non_null_part" {
    assert.equal(opt_call_marker(OptBox<int?> { item: 42 }), "int");
    assert.equal(opt_call_marker(OptBox<string?> { item: null }), "string")
}
