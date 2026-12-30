// An associated type's default may name its own interface, as long as the
// reference pins every member: no default is needed to complete it.
interface AdnoNode {
    type Value
    type Peer = AdnoNode<Value = int, Peer = int>
}

function adno_value(n: AdnoNode<Value = int>) -> int throws never {
    let one = 1;
     // ^^^ int
    one
}
