// A generic argument beside a type parameter is compared by its meaning
//
// "Alias names, unfolding depth, and spelling never contribute identity": the
// pieces of an invariant argument are equal when they are the same type, with
// or without a parameter to infer next to them.
class Box<T> {
    v: T
}

class Pair<A, B> {
    a: A
    b: B
}

type Id = int
type Rose = int | Rose[]

function second_by_order<T>(b: Box<Pair<int | string, T>>) -> T throws never {
    b.v.b
}

function second_by_alias<T>(b: Box<Pair<Id, T>>) -> T throws never {
    b.v.b
}

function second_by_unfolding<T>(b: Box<Pair<Rose, T>>) -> T throws never {
    b.v.b
}

function nullable<T>(b: Box<T?>, d: T) -> T throws never {
    b.v ?? d
}

function element<T>(b: Box<T[] | int>) -> T | null throws never {
    null
}

function result<T>(b: Box<(x: int) -> T throws never>) -> T throws never {
    let f = b.v;
    f(1)
}

function check(
    by_order: Box<Pair<string | int, bool>>,
    by_alias: Box<Pair<int, bool>>,
    by_unfolding: Box<Pair<int | Rose[], bool>>,
    null_first: Box<null | int>,
    list_last: Box<int | string[]>,
    renamed: Box<(y: int) -> string throws never>,
) -> null throws never {
    let a = second_by_order(by_order);
     // ^ bool
    let b = second_by_alias(by_alias);
     // ^ bool
    let c = second_by_unfolding(by_unfolding);
     // ^ bool
    let d = nullable(null_first, 0);
     // ^ int
    let e = element(list_last);
     // ^ string | null
    let f = result(renamed);
     // ^ string
    null
}
