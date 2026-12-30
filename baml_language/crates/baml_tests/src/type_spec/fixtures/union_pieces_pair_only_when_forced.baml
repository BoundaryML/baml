// The members of two equal unions pair up only where one choice is left
//
// Inferring through `Box<A | B>` has to say which member of the given union is
// `A`. A member decides a pairing when it and its partner fit nothing else; a
// piece already known to differ is no fit, and an alias counts as the members
// it names. The rest pair in order.
class Box<T> {
    v: T
}

class Pair<A, B> {
    a: A
    b: B
}

type Rose = int | Rose[]
type List<T> = T[]

function either_list<U, V>(b: Box<V | U[]>, u: U) -> V throws never {
    either_list(b, u)
}

function by_first<A, B>(b: Box<Pair<int, A> | Pair<string, B>>) -> Pair<A, B> throws never {
    by_first(b)
}

function beside_recursive<T>(b: Box<Rose | T>) -> T throws never {
    beside_recursive(b)
}

function beside_list<T, U>(b: Box<U | List<T>>) -> Pair<T, U> throws never {
    beside_list(b)
}

// The members an alias names are spoken for one by one, whatever is left over.
function rest_of_recursive(b: Box<Rose>) -> int throws never {
    beside_recursive(b)
}

function rest_of_spelled_out(b: Box<int | string | bool | Rose[]>) -> string | bool throws never {
    beside_recursive(b)
}

function check(
    lists: Box<int[] | string[]>,
    pairs: Box<Pair<string, float> | Pair<int, bool>>,
    spelled_out: Box<int | string | Rose[]>,
    list_first: Box<int[] | string>,
) -> null throws never {
    let a = either_list(lists, "x");
     // ^ int[]
    let b = by_first(pairs);
     // ^ user.Pair<bool, float>
    let c = beside_recursive(spelled_out);
     // ^ string
    let d = beside_list(list_first);
     // ^ user.Pair<int, string>
    null
}
