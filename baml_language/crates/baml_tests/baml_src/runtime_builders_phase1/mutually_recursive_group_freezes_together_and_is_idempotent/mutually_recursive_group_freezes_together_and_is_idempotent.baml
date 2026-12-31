function main() -> string {
    own left = reflect.Class.builder("Left");
    own right = reflect.Class.builder("Right");
    own left_p = left.type();
    own right_p = right.type();
    own lefts_p = left_p.array();
    own either_p = left_p.union([string.type()]);
    own pending_starts_null = left_p.resolved() == null;

    left.field("right", right_p.optional());
    right.field("lefts", lefts_p);
    right.field("either", either_p);

    own left_t = left.build();
    own right_t = right.build();
    own left_again = left.build();
    own right_again = right.build();
    own right_fields = right_t.fields();
    return pending_starts_null.to_string()
        + "|"
        + (left_t.as_type() == left_again.as_type()).to_string()
        + "|"
        + (right_t.as_type() == right_again.as_type()).to_string()
        + "|"
        + (left_p.resolved() == left_t.as_type()).to_string()
        + "|"
        + (right_p.resolved() == right_t.as_type()).to_string()
        + "|"
        + (lefts_p.resolved() == right_fields[0].type).to_string()
        + "|"
        + (either_p.resolved() == right_fields[1].type).to_string();
}

test "mutually_recursive_group_freezes_together_and_is_idempotent" {
    assert.equal(main(), "true|true|true|true|true|true|true")
}
