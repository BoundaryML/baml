function size(ty: Ty) -> int throws never {
    1 + children(ty).reduce((acc, c) -> { acc + size(c) }, 0)
}

function depth(ty: Ty) -> int throws never {
    1 + children(ty).reduce((acc, c) -> { acc.max(depth(c)) }, 0)
}

function union_width(ty: Ty) -> int throws never {
    let own = match (ty) {
        let u: Union => u.members().length(),
        Prim
        | Never
        | Top
        | Lit
        | EnumLit
        | Array
        | Map
        | Fn
        | Class
        | Enum
        | Iface
        | Alias
        | Var => { 0 },
    };
    children(ty).reduce((acc, c) -> { acc.max(union_width(c)) }, own)
}
