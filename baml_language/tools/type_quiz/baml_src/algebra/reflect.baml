// The bridge between the `Ty` model and the compiler's reflection of types.
//
// Two exhaustive matches make this file the tripwire for language growth: a
// new member of `reflect.TypeKind` breaks `kind_of`, and a new `Ty` variant
// breaks `expected_kind`, so neither can be added without deciding what the
// other side means.

/// The kinds the compiler classifies types into, mirroring `reflect.TypeKind`.
///
/// Classification is syntactic: the compiler files `unknown`, `never`, and the
/// metatype under `Primitive`, recursive aliases under `TypeAlias`, and reports
/// the kind of a spelling rather than of the canonical type (`1 | int` is a
/// `Union` although it equals `int`). `expected_kind` encodes that, so the
/// conformance suite notices if the classification of a spelling changes.
enum Kind {
    Class,
    GenericClass,
    Enum,
    EnumVariant,
    Union,
    Literal,
    Array,
    Map,
    Interface,
    GenericInterface,
    Primitive,
    Function,
    Tuple,
    TypeAlias,
}

function kind_of(t: reflect.Type) -> Kind throws never {
    match (t.kind()) {
        reflect.Class => Kind.Class,
        reflect.GenericClass => Kind.GenericClass,
        reflect.Enum => Kind.Enum,
        reflect.EnumVariant => Kind.EnumVariant,
        reflect.Union => Kind.Union,
        reflect.Literal => Kind.Literal,
        reflect.Array => Kind.Array,
        reflect.Map => Kind.Map,
        reflect.Interface => Kind.Interface,
        reflect.GenericInterface => Kind.GenericInterface,
        reflect.Primitive => Kind.Primitive,
        reflect.Function => Kind.Function,
        reflect.Tuple => Kind.Tuple,
        reflect.TypeAlias => Kind.TypeAlias,
    }
}

/// The kind the compiler should report for `ty`'s spelling, or `null` for a
/// type variable, which has no realized reflection.
function expected_kind(ty: Ty) -> Kind? throws never {
    match (ty) {
        Prim | Never | Top => Kind.Primitive,
        Lit => Kind.Literal,
        EnumLit => Kind.EnumVariant,
        Union => Kind.Union,
        Array => Kind.Array,
        Map => Kind.Map,
        Fn => Kind.Function,
        Class => Kind.Class,
        Enum => Kind.Enum,
        Iface => Kind.Interface,
        // A recursive alias survives lowering as a name and reflects as a
        // `TypeAlias`; a non-recursive one is transparent and reflects as its body.
        let a: Alias => {
            if (is_recursive(a.decl)) {
                Kind.TypeAlias
            } else {
                expected_kind(a.decl.body)
            }
        },
        Var => null,
    }
}

/// `ty` built through reflection's constructors instead of through source,
/// for the structural subset the constructors cover: primitives, literals of
/// builtins, unions, arrays, and maps. `null` for anything else.
///
/// This is the independent side of the render round trip: a type built here
/// never passes through `render`, so agreement with the parsed rendering is
/// evidence about `render` alone.
function to_reflect(ty: Ty) -> reflect.Type? throws never {
    match (ty) {
        let p: Prim => match (p.kind) {
            PrimKind.Int => int.type(),
            PrimKind.Float => float.type(),
            PrimKind.Bool => bool.type(),
            PrimKind.String => string.type(),
            PrimKind.Bigint => bigint.type(),
            PrimKind.Null => reflect.Type.of<null>(),
            PrimKind.Uint8Array => uint8array.type(),
        },
        Never => reflect.Type.of<never>(),
        Top => reflect.Type.of<unknown>(),
        let l: Lit => reflect.Literal.new(l.value).as_type(),
        let u: Union => {
            let members = u.members().filter_map((m) -> { to_reflect(m) });
            if (members.length() != u.members().length()) {
                return null;
            }
            reflect.Union.new(members).as_type() catch (e) {
                reflect.errors.CompilationError => null,
            }
        },
        let a: Array => to_reflect(a.element)?.array().as_type(),
        let m: Map => match (to_reflect(m.value)) {
            let v: reflect.Type => reflect.Map.new(string.type(), v).as_type(),
            null => null,
        },
        EnumLit | Fn | Class | Enum | Iface | Alias | Var => null,
    }
}
