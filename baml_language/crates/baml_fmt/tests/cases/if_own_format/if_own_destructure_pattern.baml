class User {
    name: string,
    age: int,
}

function f(u: User) -> string {
    if own User { name, age } = u {
        name
    } else {
        "none"
    }
}
