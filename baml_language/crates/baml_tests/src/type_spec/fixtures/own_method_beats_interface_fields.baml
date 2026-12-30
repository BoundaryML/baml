// Interface fields of a concrete receiver are read through a view, so they
// never compete with the class's own method: neither one nor several.
interface OmA {
    x: int
}

interface OmB {
    x: int
}

class OmC {
    n: int
    implements OmA { x as n }
    implements OmB { x as n }

    function x(self) -> string throws never {
        "own"
    }
}

function om_call(c: OmC) -> string throws never {
    let s = c.x();
     // ^ string
    s
}
