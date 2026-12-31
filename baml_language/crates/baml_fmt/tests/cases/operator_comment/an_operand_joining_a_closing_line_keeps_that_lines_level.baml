function f(d: int, e: int, state: int) -> int {
    own c = match (d) { 1 => 2, _ => 3 } + match (e) { 1 => 2, _ => 3 };
    own v = self.cache.get(aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb) ?? throw baml.panics.Unreachable {
        message: "unreachable",
    };
    own ok = conforms(aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb) && !root.engine.conforms(Seed { state: 4294967296, other: 1 }, ccccccccccccccccccccccccccccccccccccccccc);
    c
}
