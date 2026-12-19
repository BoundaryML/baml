class TsSymbol {
    id: string,
    symbol: string[],
    display: string,
    kind: string,
    origin: string,
    signature: string,
    doc: string?,
    since: string,
    references: string[],
}

function ts_module_prefix(module: TsModule) -> string {
    if (module.kind == "node") {
        `${module.name}.`
    } else {
        ""
    }
}

function ts_container_id(module: TsModule, container: TsContainer) -> string {
    `${ts_module_prefix(module)}${container.name}`
}

function ts_function_id(module: TsModule, declared: TsFunction) -> string {
    `${ts_module_prefix(module)}${declared.name}`
}

function ts_member_id(module: TsModule, container: TsContainer, member: TsMember) -> string {
    let owner = ts_container_id(module, container);
    if ((container.singleton ?? false) || member.static) {
        `${owner}.${member.name}`
    } else {
        `${owner}.prototype.${member.name}`
    }
}

function ts_display_of(id: string) -> string {
    if (id.starts_with("node:")) {
        id.slice(5, id.length())
    } else {
        id
    }
}

function ts_is_callable(signatures: string[]) -> bool {
    let out = false;
    if let first: string = signatures.at(0) {
        if let paren: int = first.index_of("(") {
            if let colon: int = first.index_of(":") {
                out = paren < colon;
            } else {
                out = true;
            }
        }
    }
    out
}

function ts_member_origin(member: TsMember) -> string {
    if (!ts_is_callable(member.signatures)) {
        "property"
    } else if (member.static) {
        "static_method"
    } else {
        "method"
    }
}

function ts_member_kind(origin: string) -> string {
    match (origin) {
        "static_method" => "static method",
        "property" => "property",
        _ => "method",
    }
}

function ts_signature_of(signatures: string[]) -> string {
    signatures.join("\n")
}

function ts_container_signature(container: TsContainer) -> string {
    `${container.kind} ${container.name}`
}

function extract_ts_symbols(doc: TsSurfaceDoc) -> TsSymbol[] {
    let symbols: TsSymbol[] = [];
    for (let module in doc.modules) {
        for (let container in module.containers) {
            let container_id = ts_container_id(module, container);
            symbols.push(
                TsSymbol {
                    id: container_id,
                    symbol: [module.name, container.name],
                    display: ts_display_of(container_id),
                    kind: container.kind,
                    origin: "container",
                    signature: ts_container_signature(container),
                    doc: container.doc,
                    since: container.since,
                    references: [],
                },
            );
            for (let member in container.members) {
                let origin = ts_member_origin(member);
                let member_id = ts_member_id(module, container, member);
                symbols.push(
                    TsSymbol {
                        id: member_id,
                        symbol: [module.name, container.name, member.name],
                        display: ts_display_of(member_id),
                        kind: ts_member_kind(origin),
                        origin: origin,
                        signature: ts_signature_of(member.signatures),
                        doc: member.doc,
                        since: member.since,
                        references: [],
                    },
                );
            }
        }
        for (let declared in module.functions) {
            let function_id = ts_function_id(module, declared);
            symbols.push(
                TsSymbol {
                    id: function_id,
                    symbol: [module.name, declared.name],
                    display: ts_display_of(function_id),
                    kind: if (ts_is_callable(declared.signatures)) {
                        "function"
                    } else {
                        "property"
                    },
                    origin: "free",
                    signature: ts_signature_of(declared.signatures),
                    doc: declared.doc,
                    since: declared.since,
                    references: [],
                },
            );
        }
    }
    attach_ts_references(symbols);
    symbols
}

function dump_ts_symbols(
    ts_surface_file: string = "tools/stdlib-matrix/data/ts_surface.json",
) -> TsSymbol[] {
    extract_ts_symbols(load_ts_surface(ts_surface_file))
}
