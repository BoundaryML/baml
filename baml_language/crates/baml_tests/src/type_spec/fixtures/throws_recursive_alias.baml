// Throwing a value of a recursive alias
//
// A legal recursive alias (TYPE_SYSTEM.md, Productivity) may name itself as a
// bare union member. Splitting a thrown type into panics and errors follows
// aliases, and must not follow such a member forever.
type Nested = int | Nested | Nested[]

function throw_nested(n: Nested) -> int throws Nested {
    throw n
}

function catch_nested(n: Nested) -> int throws never {
    let r = throw_nested(n) catch (e) {
     // ^ int
        _ => 0
    };
    r
}
