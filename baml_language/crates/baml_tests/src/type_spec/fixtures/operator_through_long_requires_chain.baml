// An operator reaches the interface it needs through the whole `requires`
// closure of its operand's type, however long the chain.
interface OrLink0 requires baml.ops.Add<int, Output = int> {}
interface OrLink1 requires OrLink0 {}
interface OrLink2 requires OrLink1 {}
interface OrLink3 requires OrLink2 {}
interface OrLink4 requires OrLink3 {}
interface OrLink5 requires OrLink4 {}
interface OrLink6 requires OrLink5 {}
interface OrLink7 requires OrLink6 {}
interface OrLink8 requires OrLink7 {}
interface OrLink9 requires OrLink8 {}
interface OrLink10 requires OrLink9 {}

function or_add(x: OrLink10) -> void {
    let sum = x + 1;
     // ^^^ int
}
