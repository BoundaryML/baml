// A pattern matches when any part of it may: a union pattern claims each
// member the scrutinee can hold, and types that one value may have both of
// are never disjoint
class Dog {
    name: string
    implements Named {}
    implements Converts<int> {}
    implements Converts<string> {}
}
class Rock {
    weight: int
}
interface Named {
    name: string
}
interface Converts<T> {}
interface Produces {
    type Out
}
type RockOrInt = Rock | int

function claims_what_it_can(x: bool | int) -> int {
    match (x) {
        false => 0,
        let y: true | string => 1,
        let i: int => i,
    }
}

function union_against_interface(x: Named) -> int {
    match (x) {
        let y: Dog | Rock => 1,
        _ => 2,
    }
}

function alias_against_literal(x: 1 | 2) -> bool {
    if (x is RockOrInt) {
        return true;
    }
    false
}

// One class may implement an interface at two argument lists.
function other_interface_arguments(x: Converts<int>) -> bool {
    if (x is Converts<string>) {
        return true;
    }
    false
}

// A function of `int | string` is both.
function other_parameter_type(x: (x: int) -> int throws never) -> bool {
    if (x is ((x: string) -> int throws never)) {
        return true;
    }
    false
}

// At one argument list an associated type has one value.
function other_associated_type(x: Produces<Out = int>) -> bool {
    if (x is Produces<Out = string>) {
        return true;
    }
    false
}
