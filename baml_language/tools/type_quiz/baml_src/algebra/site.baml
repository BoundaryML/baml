enum SiteKind {
    Let,
    CallArgument,
    Return,
    Field,
    ArrayElement,
    Coherence,
}

function compiles_when(site: SiteKind, relation: Relation) -> bool throws never {
    match (site) {
        SiteKind.Let
        | SiteKind.CallArgument
        | SiteKind.Return
        | SiteKind.Field
        | SiteKind.ArrayElement => { flows(relation) },
        SiteKind.Coherence => relation != Relation.Equiv,
    }
}

function directed(site: SiteKind) -> bool throws never {
    match (site) {
        SiteKind.Let
        | SiteKind.CallArgument
        | SiteKind.Return
        | SiteKind.Field
        | SiteKind.ArrayElement => { true },
        SiteKind.Coherence => false,
    }
}

class SiteNames {
    function_name: string,
    value: string,
    target: string,
    sink: string,
    instance: string,
    holder: string,
    contract: string,
}

class Probe {
    source: string,
    start: int,
    end: int,
}

function around(head: string, expr: string, tail: string) -> Probe throws never {
    let start = head.to_utf8().length();
    Probe {
        source: `${head}${expr}${tail}`,
        start,
        end: start + expr.to_utf8().length(),
    }
}

function binds_target(site: SiteKind) -> bool throws never {
    match (site) {
        SiteKind.Let => true,
        SiteKind.Return => true,
        SiteKind.ArrayElement => true,
        SiteKind.CallArgument => false,
        SiteKind.Field => false,
        SiteKind.Coherence => false,
    }
}

function nests_union(ty: Ty) -> bool throws never {
    match (ty) {
        let u: Union => { u.members().some((m) -> { m is Union }) },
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
        | Var => { false },
    }
}

function sites_for(sites: SiteKind[], source: Ty, target: Ty) -> SiteKind[] throws never {
    let spellable = if (!mentions_var(source) && !mentions_var(target)) {
        sites
    } else {
        sites.filter((site) -> { binds_target(site) })
    };
    let bindable = if (nests_union(source) || nests_union(target)) {
        spellable.filter((site) -> { site != SiteKind.Let })
    } else {
        spellable
    };
    if (is_target(source) && is_target(target)) {
        bindable
    } else {
        bindable.filter((site) -> { site != SiteKind.Coherence })
    }
}

function probe(site: SiteKind, source: Ty, target: Ty, names: SiteNames) -> Probe throws never {
    if (mentions_var(target) && !binds_target(site)) {
        throw baml.panics.Unreachable {
            message: `${render(target)} mentions a type variable, and ${site_phrase(site)} declares it outside the probe`,
        };
    }
    if (site == SiteKind.Coherence && (!is_target(source) || !is_target(target))) {
        throw baml.panics.Unreachable {
            message: `${render(source)} and ${render(target)} cannot both name an implementation target`,
        };
    }
    let decls = render_decls(decls_of_all([source, target]));
    let binders = render_binders(vars_of([source, target]));
    let s = render(source);
    let t = render(target);
    let t_array = render(Array.new(target));
    let v = names.value;
    match (site) {
        SiteKind.Let => {
            around(
                `${decls}function ${names.function_name}${binders}(${v}: ${s}) -> void {\n    let ${names.target}: ${t} = `,
                v,
                `;\n}\n`,
            )
        },
        SiteKind.CallArgument => {
            around(
                `${decls}function ${names.sink}(${names.target}: ${t}) -> void {\n}\n\nfunction ${names.function_name}${binders}(${v}: ${s}) -> void {\n    ${names.sink}(`,
                v,
                `);\n}\n`,
            )
        },
        SiteKind.Return => {
            around(
                `${decls}function ${names.function_name}${binders}(${v}: ${s}) -> ${t} `,
                `{\n    ${v}\n}`,
                `\n`,
            )
        },
        SiteKind.Field => {
            around(
                `${decls}class ${names.holder} {\n    ${names.target}: ${t},\n}\n\nfunction ${names.function_name}${binders}(${v}: ${s}) -> void {\n    let ${names.instance} = ${names.holder} { ${names.target}: `,
                v,
                ` };\n}\n`,
            )
        },
        SiteKind.ArrayElement => {
            around(
                `${decls}function ${names.function_name}${binders}(${v}: ${s}) -> void {\n    let ${names.target}: ${t_array} = [`,
                v,
                `];\n}\n`,
            )
        },
        SiteKind.Coherence => {
            let contract = render_decl(IfaceDecl {
                name: names.contract,
                params: [],
                assoc: [],
                bounds: [],
            });
            around(
                `${decls}${contract}\n\nimplement ${names.contract} for ${s} {}\n\n`,
                `implement ${names.contract} for ${t} {}`,
                `\n`,
            )
        },
    }
}

function all_sites() -> SiteKind[] throws never {
    [
        SiteKind.Let,
        SiteKind.CallArgument,
        SiteKind.Return,
        SiteKind.Field,
        SiteKind.ArrayElement,
        SiteKind.Coherence,
    ]
}

function site_phrase(site: SiteKind) -> string throws never {
    match (site) {
        SiteKind.Let => "the initializer of an annotated binding",
        SiteKind.CallArgument => "a call argument",
        SiteKind.Return => "a function's return value",
        SiteKind.Field => "a field initializer",
        SiteKind.ArrayElement => "an element of an annotated array",
        SiteKind.Coherence => "two `implements` blocks for one interface",
    }
}
