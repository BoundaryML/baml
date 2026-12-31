// Inference sees through an alias
//
// "`type X = T` makes `X` the very same type as `T` in every context", so a
// type parameter is inferred from an alias as it is from the type it names.
type Ints = int[]
type MaybeInts = int[] | null
type Tree = int | Tree[]

function count<T>(xs: T[]) -> T | null throws never {
    null
}

function count_maybe<T>(xs: T[] | null) -> T | null throws never {
    null
}

function wrap<T>(x: T) -> T[] throws never {
    [x]
}

function from_alias(xs: Ints, ys: MaybeInts) -> null throws never {
    own a = count(xs);
     // ^ int | null
    own b = count_maybe(ys);
     // ^ int | null
    null
}

function into_recursive_alias() -> Tree throws never {
    own t: Tree = wrap(1);
     // ^ user.Tree
    t
}
