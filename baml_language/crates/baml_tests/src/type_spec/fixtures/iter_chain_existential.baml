// existential args discharge Implements goals through the requires closure
function ice_chain() -> int[] {
    own a: baml.iter.Iterator<Item = int, Error = never> = baml.iter.ArrayIterator.new([1, 2])
    own b: baml.iter.Iterator<Item = int, Error = never> = baml.iter.ArrayIterator.new([3, 4])
    own c = a.chain(b).collect()
     // ^ int[]
    c
}
