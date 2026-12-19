type PathStep = string | ImplStep;

class ImplStep {
    base: string,
    iface: string[],

    implements baml.ToJson {
        function to_json(self) -> baml.json.json {
            let segments: baml.json.json[] = [];
            for (let segment in self.iface) {
                segments.push(segment);
            }
            let out: map<string, baml.json.json> = {};
            let _ = out.set("base", self.base);
            let _ = out.set("interface", segments);
            out
        }
    }

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            ImplStep {
                base: baml.json.to<string>(baml.json.field(j, "base")),
                iface: baml.json.to<string[]>(baml.json.field(j, "interface")),
            }
        }
    }
}

class SignatureArg {
    name: string,
    ty: string,
}

class SymbolSignature {
    display: string,
    generic_params: string[],
    args: SignatureArg[],
    kwargs: map<string, string>,
    returns: string,
    errors: string,
}

class BamlSymbol {
    id: string,
    declared_by: string?,
    symbol: PathStep[],
    display: string,
    kind: string,
    origin: string,
    generics: string[],
    ty: string?,
    resolved: string?,
    default: string?,
    signature: SymbolSignature?,
    doc: string?,
    references: string[],
}

function path_steps(qualified: string) -> PathStep[] {
    let steps: PathStep[] = [];
    for (let segment in qualified.split(".")) {
        steps.push(segment);
    }
    steps
}

function member_steps(qualified: string, member: string) -> PathStep[] {
    let steps = path_steps(qualified);
    steps.push(member);
    steps
}

function declared_generics(generics: ExportGeneric[]?) -> string[] {
    let out: string[] = [];
    let declared: ExportGeneric[] = generics ?? [];
    for (let generic in declared) {
        if (generic.bounds.length() == 0) {
            out.push(generic.name);
        } else {
            out.push(`${generic.name}: ${generic.bounds.join(" + ")}`);
        }
    }
    out
}

function normalize_optional_ty(ty: TyRef?) -> string? {
    let out: string? = null;
    if let present: TyRef = ty {
        out = normalize_ty_display(present.display);
    }
    out
}

function origin_of_method(signature: ExportSignature?) -> string {
    if (is_static_member(signature)) {
        "static_method"
    } else {
        "method"
    }
}

function render_symbol_signature(
    generic_params: string[],
    args: SignatureArg[],
    kwargs: map<string, string>,
    returns: string,
    errors: string,
) -> string {
    let parts: string[] = [];
    for (let arg in args) {
        parts.push(`${arg.name}: ${arg.ty}`);
    }
    for (let name in kwargs.keys()) {
        parts.push(`${name}: ${kwargs.get(name) ?? "unknown"} = …`);
    }
    let generics = "";
    if (generic_params.length() > 0) {
        generics = `<${generic_params.join(", ")}>`;
    }
    let throws_suffix = "";
    if (errors != "never") {
        throws_suffix = ` throws ${errors}`;
    }
    `${generics}(${parts.join(", ")}) -> ${returns}${throws_suffix}`
}

function symbol_signature(signature: ExportSignature?) -> SymbolSignature? {
    let out: SymbolSignature? = null;
    if let sig: ExportSignature = signature {
        let args: SignatureArg[] = [];
        let kwargs: map<string, string> = {};
        for (let param in sig.params) {
            if (param.optional ?? false) {
                let _ = kwargs.set(param.name, normalize_ty_display(param.ty.display));
            } else {
                args.push(
                    SignatureArg { name: param.name, ty: normalize_ty_display(param.ty.display) },
                );
            }
        }
        let generics: string[] = [];
        let declared: ExportGeneric[] = sig.generics ?? [];
        for (let generic in declared) {
            if (generic.bounds.length() == 0) {
                generics.push(generic.name);
            } else {
                generics.push(`${generic.name}: ${generic.bounds.join(" + ")}`);
            }
        }
        let errors = normalize_ty_display(sig.throws_spec?.display ?? "never");
        let returns = normalize_ty_display(sig.returns?.display ?? "null");
        out
            = SymbolSignature {
                display: render_symbol_signature(generics, args, kwargs, returns, errors),
                generic_params: generics,
                args: args,
                kwargs: kwargs,
                returns: returns,
                errors: errors,
            };
    }
    out
}

function extract_symbols(doc: PackageExportDoc) -> BamlSymbol[] {
    let symbols: BamlSymbol[] = [];
    for (let item in doc.items) {
        if (item.name.includes("$")) {
            continue;
        }
        let qualified = strip_kind_prefix(item.id);
        let owner_path = path_steps(qualified);
        let owner_display = type_display_name(qualified);

        if (item.kind == "function") {
            symbols.push(
                BamlSymbol {
                    id: item.id,
                    declared_by: null,
                    symbol: owner_path,
                    display: qualified,
                    kind: "function",
                    origin: "free",
                    generics: [],
                    ty: null,
                    resolved: null,
                    default: null,
                    signature: symbol_signature(item.signature),
                    doc: item.docstring,
                    references: [],
                },
            );
            continue;
        }

        symbols.push(
            BamlSymbol {
                id: item.id,
                declared_by: null,
                symbol: owner_path,
                display: owner_display,
                kind: if (item.kind == "type_alias") {
                    "type"
                } else {
                    item.kind
                },
                origin: "type",
                generics: declared_generics(item.generics),
                ty: null,
                resolved: normalize_optional_ty(item.resolved),
                default: null,
                signature: null,
                doc: item.docstring,
                references: [],
            },
        );

        let fields: ExportField[] = item.fields ?? [];
        for (let field in fields) {
            if (field.name.includes("$")) {
                continue;
            }
            symbols.push(
                BamlSymbol {
                    id: field.id,
                    declared_by: null,
                    symbol: member_steps(qualified, field.name),
                    display: `${owner_display}.${field.name}`,
                    kind: "field",
                    origin: "field",
                    generics: [],
                    ty: normalize_optional_ty(field.ty),
                    resolved: null,
                    default: null,
                    signature: null,
                    doc: field.docstring,
                    references: [],
                },
            );
        }

        let variants: ExportVariant[] = item.variants ?? [];
        for (let variant in variants) {
            symbols.push(
                BamlSymbol {
                    id: variant.id,
                    declared_by: null,
                    symbol: member_steps(qualified, variant.name),
                    display: `${owner_display}.${variant.name}`,
                    kind: "variant",
                    origin: "variant",
                    generics: [],
                    ty: null,
                    resolved: null,
                    default: null,
                    signature: null,
                    doc: variant.docstring,
                    references: [],
                },
            );
        }

        let assoc_types: ExportAssocType[] = item.assoc_types ?? [];
        for (let assoc in assoc_types) {
            symbols.push(
                BamlSymbol {
                    id: assoc.id,
                    declared_by: null,
                    symbol: member_steps(qualified, assoc.name),
                    display: `${owner_display}.${assoc.name}`,
                    kind: "associated type",
                    origin: "assoc_type",
                    generics: [],
                    ty: null,
                    resolved: null,
                    default: normalize_optional_ty(assoc.default),
                    signature: null,
                    doc: null,
                    references: [],
                },
            );
        }

        let methods: ExportMethod[] = item.methods ?? [];
        let required: ExportMethod[] = item.required_methods ?? [];
        let defaults: ExportMethod[] = item.default_methods ?? [];
        for (let method in methods.concat(required).concat(defaults)) {
            if (method.name.includes("$")) {
                continue;
            }
            symbols.push(
                BamlSymbol {
                    id: method.id,
                    declared_by: null,
                    symbol: member_steps(qualified, method.name),
                    display: `${owner_display}.${method.name}`,
                    kind: "function",
                    origin: origin_of_method(method.signature),
                    generics: [],
                    ty: null,
                    resolved: null,
                    default: null,
                    signature: symbol_signature(method.signature),
                    doc: method.docstring,
                    references: [],
                },
            );
        }
    }

    for (let impl_record in doc.impls) {
        let step = ImplStep { base: impl_record.for_ty.display, iface: impl_record.interface.split(".") };
        for (let method in impl_record.methods) {
            if (method.name.includes("$")) {
                continue;
            }
            let impl_path: PathStep[] = [step];
            impl_path.push(method.name);
            symbols.push(
                BamlSymbol {
                    id: method.id,
                    declared_by: method.declared_by,
                    symbol: impl_path,
                    display: `(${impl_record.for_ty.display} as ${impl_record.interface}).${method.name}`,
                    kind: "function",
                    origin: "impl_method",
                    generics: [],
                    ty: null,
                    resolved: null,
                    default: null,
                    signature: symbol_signature(method.signature),
                    doc: method.docstring,
                    references: [],
                },
            );
        }
    }

    attach_baml_references(symbols);
    symbols
}

function dump_symbols(
    baml_surface_file: string = "tools/stdlib-matrix/data/baml_surface.json",
) -> BamlSymbol[] {
    extract_symbols(load_baml_surface(baml_surface_file))
}
