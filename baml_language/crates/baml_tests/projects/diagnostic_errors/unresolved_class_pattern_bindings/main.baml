class Address {
    zip: int,
}

class Person {
    age: int,
    address: Address,
}

function own_shorthand(person: Person) -> int {
    own Missing { age } = person;
    age
}

function own_renamed(person: Person) -> int {
    own Missing { age: years } = person;
    years
}

function own_nested(person: Person) -> int {
    own Missing { address: Address { zip } } = person;
    zip;
    zip.missing
}

function own_else_binding(person: Person) -> int {
    own Missing { age } = person else {
        return 0;
    };
    age
}

function if_own_binding(person: Person) -> int {
    if own Missing { age } = person {
        age
    } else {
        0
    }
}

function while_own_binding(person: Person) -> int {
    while own Missing { age } = person {
        return age;
    }
    0
}

function for_binding(person: Person) -> int {
    for (own Missing { age } in [person]) {
        return age;
    }
    0
}

function match_binding(person: Person) -> int {
    match (person) {
        own Missing { age } => age,
        _ => 0,
    }
}

function throws_person(person: Person) -> int throws Person {
    throw person
}

function catch_arm_binding(person: Person) -> int {
    throws_person(person) catch (error) {
        own Missing { age } => age,
        _ => 0
    }
}
