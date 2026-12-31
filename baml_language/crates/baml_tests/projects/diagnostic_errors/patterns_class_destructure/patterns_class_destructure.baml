// Class destructure pattern diagnostics.

class Address {
    zip: int
}

class Person {
    age: int
    flexible_age: int | string
    address: Address
}

class SameNameInner {
    field: int
}

class SameNameOuter {
    field: SameNameInner
    other: SameNameInner
}

class Box<T> {
    value: T
}

// ============================================================================
// Field validation
// ============================================================================

function class_destructure_unknown_field_in_own() -> int {
    own Person { missing } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    0
}

function class_destructure_duplicate_field_key_in_own() -> int {
    own Person {
        age: first,
        age: second
    } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    first + second
}

function class_destructure_duplicate_field_key_with_wildcards() -> int {
    match (Person { age: 1, flexible_age: 2, address: Address { zip: 3 } }) {
        Person { age: _, age: _ } => 1
    }
}

function class_destructure_duplicate_binding_name_across_fields() -> int {
    own Person {
        age,
        flexible_age: age
    } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    0
}

function nested_class_destructure_duplicate_binding_name_in_field_chain() -> int {
    own SameNameOuter {
        field: field: own SameNameInner { field }
    } = SameNameOuter {
        field: SameNameInner { field: 1 },
        other: SameNameInner { field: 2 }
    };
    0
}

function nested_class_destructure_duplicate_binding_name_across_nested_fields() -> int {
    own SameNameOuter {
        field: SameNameInner { field },
        other: SameNameInner { field }
    } = SameNameOuter {
        field: SameNameInner { field: 1 },
        other: SameNameInner { field: 2 }
    };
    0
}

function nested_class_destructure_unknown_field_in_own() -> int {
    own Person {
        address: Address { missing }
    } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    0
}

function match_class_destructure_unknown_field() -> int {
    match (Person { age: 1, flexible_age: 2, address: Address { zip: 3 } }) {
        own Person { missing } => 1,
        _ => 0
    }
}

function class_destructure_unresolved_class() -> int {
    own MissingClass { age } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    0
}

function class_destructure_field_pattern_type_mismatch() -> int {
    match (Person { age: 1, flexible_age: 2, address: Address { zip: 3 } }) {
        Person { age: string } => 1,
        _ => 0
    }
}

function class_destructure_invalid_chain_type() -> int {
    own Person { age } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    age
}

function generic_class_type_pattern_requires_type_args(boxed: Box<int>) -> int {
    match (boxed) {
        Box => 1
    }
}

function generic_class_type_pattern_in_chain_requires_type_args(boxed: Box<int>) -> int {
    match (boxed) {
        own value: Box => 1
    }
}

function generic_class_destructure_requires_type_args(boxed: Box<int>) -> int {
    own Box { value } = boxed;
    value
}

function class_destructure_box(boxed: Box<int>) -> int {
    own Box<int> { value } = boxed;
    value
}

// ============================================================================
// Refutability
// ============================================================================

class OptionalPerson {
    age: int?
}

function own_top_level_class_narrows_union_scrutinee_is_refutable(v: Person | int) -> int {
    own Person { age } = v;
    age
}

function for_top_level_class_narrows_union_element_is_refutable() -> int {
    for (own Person { age } in [
        Person { age: 1, flexible_age: 2, address: Address { zip: 3 } },
        2
    ]) {
        age
    };
    1
}

function own_class_field_type_narrower_than_field_is_refutable() -> int {
    own Person { flexible_age: _: int } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    1
}

function own_class_field_literal_narrower_than_field_is_refutable() -> int {
    own Person { age: 1 } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    1
}

function nested_class_field_type_narrower_than_field_is_refutable() -> int {
    own Person {
        address: Address { zip: 1 }
    } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    1
}

function for_class_field_type_narrower_than_field_is_refutable() -> int {
    for (own Person { flexible_age: _: int } in [
        Person { age: 1, flexible_age: 2, address: Address { zip: 3 } }
    ]) {
        1
    };
    1
}

function own_optional_class_field_narrower_than_field_is_refutable() -> int {
    own OptionalPerson { age: _: int } = OptionalPerson { age: 1 };
    1
}

function own_generic_class_field_type_narrower_than_substituted_field_is_refutable() -> int {
    own boxed: Box<string> = Box { value: "ready" };
    own Box<string> { value: _: int } = boxed;
    1
}

// ============================================================================
// Or-patterns
// ============================================================================

class Admin {
    age: string
}

function class_destructure_or_pattern_must_bind_same_names(v: Person | int) -> int {
    match (v) {
        own Person { age } | int => age
    }
}

function class_destructure_or_pattern_same_binding_conflicting_types(v: Person | Admin) -> int {
    match (v) {
        own Person { age } | Admin { age } => age
    }
}

function class_destructure_or_pattern_same_binding_conflicting_types_reversed(v: Person | Admin) -> int {
    match (v) {
        own Admin { age } | Person { age } => age
    }
}

function generic_class_destructure_or_pattern_same_binding_conflicting_types(v: Box<int> | Box<string>) -> int {
    match (v) {
        own Box<int> { value: value } | Box<string> { value: value } => 1
    }
}

function nested_generic_class_destructure_duplicate_binding_name() -> int {
    own boxed: Box<SameNameInner> = Box {
        value: SameNameInner { field: 1 }
    };
    own Box<SameNameInner> {
        value: value: own SameNameInner { field: value }
    } = boxed;
    0
}

function nested_class_destructure_field_pattern_type_mismatch() -> int {
    match (Person { age: 1, flexible_age: 2, address: Address { zip: 3 } }) {
        Person { address: Address { zip: string } } => 1,
        _ => 0
    }
}

function class_destructure_unknown_renamed_field_span() -> int {
    own Person {
        missing: renamed
    } = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    renamed
}

function lambda_class_destructure_field_pattern_type_mismatch_span() -> int {
    own f: (Person) -> int throws never = (p: Person) -> int {
        own Person { age: _: string } = p;
        1
    };
    f(Person { age: 1, flexible_age: 2, address: Address { zip: 3 } })
}

// ============================================================================
// Formatter trivia
// ============================================================================

function class_destructure_formatter_trivia_preserved() -> int {
    own input = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    own Person { /* open */ age /* before colon */ : /* after colon */ years /* before comma */, /* after comma */ address: Address { /* nested */ zip } /* before close */ } = input;
    years + zip
}

function class_destructure_formatter_empty_and_trailing_comma_trivia() -> int {
    own input = Person {
        age: 1,
        flexible_age: 2,
        address: Address { zip: 3 }
    };
    own Person { /* empty */ } = input;
    match (input) {
        own Person { /* match open */ age: years /* trailing field */, /* trailing comma */ } => years,
    }
}
