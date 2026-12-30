// In a class field, `Self` is the class applied to its own parameters.
class SicfNode<T> {
    value: T
    next: Self?
}

function sicf_rest(n: SicfNode<int>) -> int throws never {
    let next = n.next;
     // ^^^^ user.SicfNode<int> | null
    if (next != null) { next.value } else { 0 }
}

function sicf_build() -> SicfNode<int> throws never {
    SicfNode { value: 1, next: SicfNode { value: 2, next: null } }
}
