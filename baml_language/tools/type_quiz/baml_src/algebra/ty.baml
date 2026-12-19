enum PrimKind {
    Int,
    Float,
    Bool,
    String,
    Bigint,
    Null,
    Uint8Array,
}

class Prim {
    kind: PrimKind,

    function int() -> Prim throws never {
        Prim { kind: PrimKind.Int }
    }

    function float() -> Prim throws never {
        Prim {
            kind: PrimKind.Float,
        }
    }

    function bool() -> Prim throws never {
        Prim {
            kind: PrimKind.Bool,
        }
    }

    function string() -> Prim throws never {
        Prim {
            kind: PrimKind.String,
        }
    }

    function bigint() -> Prim throws never {
        Prim {
            kind: PrimKind.Bigint,
        }
    }

    function null_ty() -> Prim throws never {
        Prim {
            kind: PrimKind.Null,
        }
    }

    function uint8array() -> Prim throws never {
        Prim {
            kind: PrimKind.Uint8Array,
        }
    }
}

class Never {}

class Top {}

class Lit {
    value: int | string | bool,

    function new(value: int | string | bool) -> Lit throws never {
        Lit { value }
    }
}

class EnumLit {
    decl: EnumDecl,
    variant: string,

    function new(decl: EnumDecl, variant: string) -> EnumLit throws never {
        if (!decl.variants.includes(variant)) {
            throw baml.panics.Unreachable {
                message: `enum ${decl.name} has no variant ${variant}`,
            };
        }
        EnumLit { decl, variant }
    }
}

class Union {
    first: Ty,
    second: Ty,
    rest: Ty[],

    function new(members: Ty[]) -> Union throws never {
        match (members.at(0)) {
            let first: Ty => match (members.at(1)) {
                let second: Ty => Union {
                    first,
                    second,
                    rest: members.slice(2, members.length()),
                },
                null => {
                    throw baml.panics.Unreachable {
                        message: "a union needs at least two members",
                    };
                },
            },
            null => throw baml.panics.Unreachable {
                message: "a union needs at least two members",
            },
        }
    }

    function optional(ty: Ty) -> Union throws never {
        Union {
            first: ty,
            second: Prim.null_ty(),
            rest: [],
        }
    }

    function members(self) -> Ty[] throws never {
        [self.first, self.second].concat(self.rest)
    }
}

class Array {
    element: Ty,

    function new(element: Ty) -> Array throws never {
        Array { element }
    }
}

class Map {
    value: Ty,

    function new(value: Ty) -> Map throws never {
        Map { value }
    }
}

class Named {
    name: string,
    ty: Ty,
    optional: bool,

    function new(name: string, ty: Ty, optional: bool) -> Named throws never {
        Named { name, ty, optional }
    }
}

class Fn {
    positional: Ty[],
    named: Named[],
    ret: Ty,
    error: Ty,

    function new(positional: Ty[], named: Named[], ret: Ty, error: Ty) -> Fn throws never {
        Fn {
            positional,
            named,
            ret,
            error,
        }
    }
}

class Class {
    decl: ClassDecl,
    args: Ty[],

    function new(decl: ClassDecl, args: Ty[]) -> Class throws never {
        if (args.length() != decl.params.length()) {
            throw baml.panics.Unreachable {
                message: `class ${decl.name} takes ${decl.params.length()} type arguments, got ${args.length()}`,
            };
        }
        Class { decl, args }
    }
}

class Enum {
    decl: EnumDecl,

    function new(decl: EnumDecl) -> Enum throws never {
        Enum { decl }
    }
}

class Pin {
    name: string,
    ty: Ty,
}

class Iface {
    decl: IfaceDecl,
    args: Ty[],
    pins: Pin[],

    function new(decl: IfaceDecl, args: Ty[], pins: Pin[]) -> Iface throws never {
        applies(decl, args, pins);
        Iface { decl, args, pins }
    }

    function of(decl: IfaceDecl) -> Iface throws never {
        Iface.new(decl, [], [])
    }
}

function applies(decl: IfaceDecl, args: Ty[], pins: Pin[]) -> void throws never {
    if (args.length() != decl.params.length()) {
        throw baml.panics.Unreachable {
            message: `interface ${decl.name} takes ${decl.params.length()} type arguments, got ${args.length()}`,
        };
    }
    let assoc = decl.assoc.map((a) -> { a.name });
    for (let pin in pins) {
        if (!assoc.includes(pin.name)) {
            throw baml.panics.Unreachable {
                message: `interface ${decl.name} has no associated type ${pin.name}`,
            };
        }
    }
}

class Impl {
    iface: IfaceDecl,
    args: Ty[],
    pins: Pin[],

    function new(decl: IfaceDecl, args: Ty[], pins: Pin[]) -> Impl throws never {
        applies(decl, args, pins);
        Impl {
            iface: decl,
            args,
            pins,
        }
    }

    function of(decl: IfaceDecl) -> Impl throws never {
        Impl.new(decl, [], [])
    }
}

class Alias {
    decl: AliasDecl,
}

class Var {
    name: string,
    bound: Iface?,

    function new(name: string) -> Var throws never {
        Var { name, bound: null }
    }

    function bounded(name: string, bound: Iface) -> Var throws never {
        Var { name, bound }
    }
}

type Ty = Prim
    | Never
    | Top
    | Lit
    | EnumLit
    | Union
    | Array
    | Map
    | Fn
    | Class
    | Enum
    | Iface
    | Alias
    | Var;

function children(ty: Ty) -> Ty[] throws never {
    match (ty) {
        Prim | Never | Top | Lit | EnumLit | Enum | Alias | Var => [],
        let u: Union => u.members(),
        let a: Array => [a.element],
        let m: Map => [m.value],
        let f: Fn => {
            f.positional.concat(f.named.map((n) -> { n.ty })).concat([
                f.ret,
                f.error,
            ])
        },
        let c: Class => c.args,
        let i: Iface => { i.args.concat(i.pins.map((p) -> { p.ty })) },
    }
}

function vars_of(tys: Ty[]) -> Var[] throws never {
    let out: Var[] = [];
    let seen: map<string, Var> = {};
    for (let ty in tys) {
        gather_vars(ty, out, seen);
    }
    out
}

function gather_vars(ty: Ty, out: Var[], seen: map<string, Var>) -> void throws never {
    match (ty) {
        let v: Var => {
            match (seen.get(v.name)) {
                let prior: Var => {
                    if (prior != v) {
                        throw baml.panics.Unreachable {
                            message: `two different type variables named ${v.name} in one case`,
                        };
                    }
                },
                null => {
                    seen.set(v.name, v);
                    out.push(v);
                    match (v.bound) {
                        let i: Iface => gather_vars(i, out, seen),
                        null => {},
                    }
                },
            }
        },
        Prim
        | Never
        | Top
        | Lit
        | EnumLit
        | Union
        | Array
        | Map
        | Fn
        | Class
        | Enum
        | Iface
        | Alias => {},
    }
    for (let child in children(ty)) {
        gather_vars(child, out, seen);
    }
}

function is_target(ty: Ty) -> bool throws never {
    match (ty) {
        Prim | Class | Enum | Array | Map => true,
        Lit | EnumLit | Union | Top | Never | Fn | Var | Iface => false,
        let a: Alias => {
            if (is_recursive(a.decl)) {
                false
            } else {
                is_target(a.decl.body)
            }
        },
    }
}

function mentions_var(ty: Ty) -> bool throws never {
    vars_of([ty]).length() > 0
}

class FieldDecl {
    name: string,
    ty: Ty,
}

class ClassDecl {
    name: string,
    params: string[],
    fields: FieldDecl[],
    impls: Impl[],
}

class EnumDecl {
    name: string,
    variants: string[],
}

class AssocDecl {
    name: string,
    default: Ty?,
}

class IfaceDecl {
    name: string,
    params: string[],
    assoc: AssocDecl[],
    bounds: Iface[],
}

class AliasDecl {
    name: string,
    body: Ty,

    function recursive(name: string, body: (Ty) -> Ty throws never) -> AliasDecl throws never {
        let decl = AliasDecl {
            name,
            body: Never {},
        };
        decl.body = body(Alias { decl });
        decl
    }
}

type Decl = ClassDecl | EnumDecl | IfaceDecl | AliasDecl;

function decl_name(decl: Decl) -> string throws never {
    match (decl) {
        let d: ClassDecl => d.name,
        let d: EnumDecl => d.name,
        let d: IfaceDecl => d.name,
        let d: AliasDecl => d.name,
    }
}
