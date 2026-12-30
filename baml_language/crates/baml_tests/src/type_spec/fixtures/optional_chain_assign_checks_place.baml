// `x?.f = v` checks `v` against the field, not the chain: the chain's
// `| null` means the store is skipped, so only a nullable field takes null.
class Pet {
    name: string,
    nick: string?,
}

function clear(pet: Pet?) -> void {
    pet?.nick = null;
    pet?.name = null;
             // ^^^^ mismatch: expected string, got null
}
