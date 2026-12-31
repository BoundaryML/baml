// A condition on `y` drops `null` even while the rest of its type is open
class Item {
    a: int
}

function first<T>(xs: T[]) -> T? throws never {
    null
}

function in_branch() -> int {
    let y = first([Item { a: 1 }]);
    if (y) {
        return y.a;
            // ^^^ int
    }
    0
}

function after_exit() -> int {
    let y = first([Item { a: 1 }]);
    if (!y) {
        return 0;
    }
    y.a
}
