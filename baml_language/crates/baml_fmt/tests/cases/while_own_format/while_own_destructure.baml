class Item {
    value: int,
}

function f(it: Item | null) -> int {
    while own Item { value } = it {
        break;
    }
    0
}
