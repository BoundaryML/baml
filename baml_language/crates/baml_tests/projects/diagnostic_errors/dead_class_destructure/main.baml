// A destructure of a class or interface that the scrutinee can never be is
// dead code, like a type test for it
class Dog {
    name: string
    implements Named {}
}
class Rock {
    weight: int
}
class Box<T> {
    v: T
}
interface Named {
    name: string
}

function dead_arm(x: Dog) -> int {
    match (x) {
        own Rock { weight } => weight,
        _ => 0,
    }
}

function dead_interface_arm(x: int | string) -> int {
    match (x) {
        Named {} => 1,
        _ => 0,
    }
}

function dead_arguments(x: Box<int>) -> int {
    match (x) {
        own Box<string> { v } => 1,
        _ => 0,
    }
}

function dead_condition(x: Dog | null) -> int {
    if (x is Rock { weight: 0 }) {
        return 1;
    }
    if own Rock { weight } = x {
        return weight;
    }
    0
}

// Asking is fine where the answer is a value.
function dead_value(x: Dog | null) -> bool {
    x is Rock { weight: 0 }
}

function live(x: Dog | int, named: Named) -> int {
    own a = match (x) {
        Named { name: "rex" } => 1,
        _ => 2,
    };
    own b = match (named) {
        Dog { name: "rex" } => 3,
        _ => 4,
    };
    a + b
}
