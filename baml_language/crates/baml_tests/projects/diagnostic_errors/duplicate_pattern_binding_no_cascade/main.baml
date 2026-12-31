class Person {
    age: int
    name: string
}

function string_last(person: Person) -> int {
    own Person {
        age: item,
        name: item,
    } = person;
    item
}

function int_last(person: Person) -> string {
    own Person {
        name: item,
        age: item,
    } = person;
    item
}

function if_own_string_last(person: Person | null) -> int {
    if own Person {
        age: item,
        name: item,
    } = person {
        item
    } else {
        0
    }
}

function if_own_int_last(person: Person | null) -> string {
    if own Person {
        name: item,
        age: item,
    } = person {
        item
    } else {
        ""
    }
}
