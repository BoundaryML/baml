class NameIndex {
    types: map<string, string>,
    all: map<string, string>,
}

function index_put(names: map<string, string>, key: string, id: string) -> null {
    if (key.length() == 0) {
        return null;
    }
    match (names.get(key)) {
        null => {
            let _ = names.set(key, id);
        },
        let existing: string => {
            if (existing != id) {
                let _ = names.set(key, "");
            }
        },
    }
    null
}

function index_get(names: map<string, string>, key: string) -> string? {
    let out: string? = null;
    if let found: string = names.get(key) {
        if (found.length() > 0) {
            out = found;
        }
    }
    out
}

function is_name_char(c: string) -> bool {
    c.is_ascii_alphanumeric() || c == "_" || c == "$" || c == "."
}

function trim_dots(name: string) -> string {
    let start = 0;
    let end = name.length();
    while (start < end && name.at(start) == ".") {
        start += 1;
    }
    while (end > start && name.at(end - 1) == ".") {
        end -= 1;
    }
    name.slice(start, end)
}

function type_names(text: string) -> string[] {
    let names: string[] = [];
    let current = "";
    for (let c in text.chars()) {
        if (is_name_char(c)) {
            current = `${current}${c}`;
        } else {
            let name = trim_dots(current);
            if (name.length() > 0) {
                names.push(name);
            }
            current = "";
        }
    }
    let last = trim_dots(current);
    if (last.length() > 0) {
        names.push(last);
    }
    names
}

function resolve_reference(index: NameIndex, name: string, scope: string[]) -> string? {
    let depth = scope.length();
    let found: string? = null;
    while (depth > 0 && found == null) {
        found = index_get(index.types, `${scope.slice(0, depth).join(".")}.${name}`);
        depth -= 1;
    }
    if (found == null) {
        found = index_get(index.types, name);
    }
    if (found == null && name.includes(".")) {
        found = index_get(index.all, name);
    }
    found
}

function resolve_all(
    index: NameIndex,
    texts: string[],
    scope: string[],
    shadowed: string[],
    self_id: string,
) -> string[] {
    let ids: string[] = [];
    let seen: map<string, bool> = {};
    for (let text in texts) {
        for (let name in type_names(text)) {
            if (name == "Self" || shadowed.includes(name)) {
                continue;
            }
            if let id: string = resolve_reference(index, name, scope) {
                if (id != self_id && !seen.has(id)) {
                    let _ = seen.set(id, true);
                    ids.push(id);
                }
            }
        }
    }
    ids
}

function generic_param_name(declared: string) -> string {
    let out = declared;
    if let cut: int = declared.index_of(":") {
        out = declared.slice(0, cut);
    }
    out.trim()
}

function generic_param_bound(declared: string) -> string {
    let out = "";
    if let cut: int = declared.index_of(":") {
        out = declared.slice(cut + 1, declared.length()).trim();
    }
    out
}

function id_path(id: string) -> string {
    let path = strip_kind_prefix(id);
    if (path.includes("[") || path.starts_with("(")) {
        ""
    } else {
        path
    }
}

function baml_name_index(symbols: BamlSymbol[]) -> NameIndex {
    let index = NameIndex { types: {}, all: {} };
    for (let symbol in symbols) {
        let path = id_path(symbol.id);
        let _ = index_put(index.all, path, symbol.id);
        if (symbol.origin != "type") {
            continue;
        }
        let _ = index_put(index.types, path, symbol.id);
        if (symbol.display != last_segment(path)) {
            let _ = index_put(index.types, symbol.display, symbol.id);
            if let open: int = symbol.display.index_of("<") {
                let _ = index_put(index.types, symbol.display.slice(0, open), symbol.id);
            }
        }
    }
    index
}

function baml_reference_texts(symbol: BamlSymbol) -> string[] {
    let texts: string[] = [];
    if let ty: string = symbol.ty {
        texts.push(ty);
    }
    if let resolved: string = symbol.resolved {
        texts.push(resolved);
    }
    if let fallback: string = symbol.default {
        texts.push(fallback);
    }
    for (let declared in symbol.generics) {
        let bound = generic_param_bound(declared);
        if (bound.length() > 0) {
            texts.push(bound);
        }
    }
    if let signature: SymbolSignature = symbol.signature {
        for (let arg in signature.args) {
            texts.push(arg.ty);
        }
        for (let name in signature.kwargs.keys()) {
            texts.push(signature.kwargs.get(name) ?? "");
        }
        texts.push(signature.returns);
        texts.push(signature.errors);
        for (let declared in signature.generic_params) {
            let bound = generic_param_bound(declared);
            if (bound.length() > 0) {
                texts.push(bound);
            }
        }
    }
    texts
}

function baml_scope(symbol: BamlSymbol) -> string[] {
    let names: string[] = [];
    for (let step in symbol.symbol) {
        match (step) {
            let plain: string => {
                names.push(plain);
            },
            _ => {},
        }
    }
    if (names.length() > 1) {
        names.slice(0, names.length() - 1)
    } else {
        let empty: string[] = [];
        empty
    }
}

function baml_shadowed(symbol: BamlSymbol) -> string[] {
    let names: string[] = [];
    for (let declared in symbol.generics) {
        names.push(generic_param_name(declared));
    }
    if let signature: SymbolSignature = symbol.signature {
        for (let declared in signature.generic_params) {
            names.push(generic_param_name(declared));
        }
    }
    names
}

function attach_baml_references(symbols: BamlSymbol[]) -> null {
    let index = baml_name_index(symbols);
    for (let symbol in symbols) {
        symbol.references
            = resolve_all(
                index,
                baml_reference_texts(symbol),
                baml_scope(symbol),
                baml_shadowed(symbol),
                symbol.id,
            );
    }
    null
}

function ts_name_index(symbols: TsSymbol[]) -> NameIndex {
    let index = NameIndex { types: {}, all: {} };
    for (let symbol in symbols) {
        let _ = index_put(index.all, symbol.id, symbol.id);
        if (symbol.origin == "container") {
            let _ = index_put(index.types, symbol.id, symbol.id);
            let module = symbol.symbol.at(0) ?? "";
            if (module == "(globals)" || module == "(web)") {
                let _ = index_put(index.types, symbol.symbol.at(1) ?? "", symbol.id);
            }
        }
    }
    index
}

function attach_ts_references(symbols: TsSymbol[]) -> null {
    let index = ts_name_index(symbols);
    let nothing: string[] = [];
    for (let symbol in symbols) {
        let texts: string[] = [symbol.signature];
        let scope: string[] = [symbol.symbol.at(0) ?? ""];
        symbol.references = resolve_all(index, texts, scope, nothing, symbol.id);
    }
    null
}
