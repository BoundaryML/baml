class TyRef {
    display: string,
    head: string?,
    unresolved: bool?,
}

class ExportGeneric {
    name: string,
    bounds: string[],
}

class ExportParam {
    name: string,
    ty: TyRef,
    optional: bool?,
}

class ExportSignature {
    generics: ExportGeneric[]?,
    params: ExportParam[],
    returns: TyRef?,
    throws_spec: TyRef?,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            ExportSignature {
                generics: baml.json.to<ExportGeneric[]?>(baml.json.field(j, "generics")),
                params: baml.json.to<ExportParam[]>(baml.json.field(j, "params")),
                returns: baml.json.to<TyRef?>(baml.json.field(j, "returns")),
                throws_spec: baml.json.to<TyRef?>(baml.json.field(j, "throws")),
            }
        }
    }
}

class ExportField {
    id: string,
    name: string,
    docstring: string?,
    ty: TyRef?,
}

class ExportMethod {
    id: string,
    name: string,
    docstring: string?,
    signature: ExportSignature?,
}

class ExportVariant {
    id: string,
    name: string,
    docstring: string?,
}

class ExportAssocType {
    id: string,
    name: string,
    default: TyRef?,
}

class ExportItem {
    id: string,
    kind: string,
    name: string,
    generics: ExportGeneric[]?,
    docstring: string?,
    fields: ExportField[]?,
    variants: ExportVariant[]?,
    methods: ExportMethod[]?,
    impls: string[]?,
    signature: ExportSignature?,
    resolved: TyRef?,
    assoc_types: ExportAssocType[]?,
    required_methods: ExportMethod[]?,
    default_methods: ExportMethod[]?,
}

class ExportImplMethod {
    id: string,
    declared_by: string?,
    name: string,
    docstring: string?,
    signature: ExportSignature?,
    from_default: bool?,
}

class ExportImpl {
    id: string,
    interface: string,
    for_ty: TyRef,
    methods: ExportImplMethod[],
}

class PackageExportDoc {
    format_version: int,
    package: string,
    items: ExportItem[],
    impls: ExportImpl[],
}

class TsMember {
    name: string,
    static: bool,
    signatures: string[],
    doc: string?,
    since: string,
}

class TsContainer {
    name: string,
    kind: string,
    singleton: bool?,
    doc: string?,
    since: string,
    members: TsMember[],
}

class TsFunction {
    name: string,
    signatures: string[],
    doc: string?,
    since: string,
}

class TsModule {
    name: string,
    kind: string,
    containers: TsContainer[],
    functions: TsFunction[],
}

class TsSurfaceDoc {
    format_version: int,
    typescript_version: string,
    types_node_version: string?,
    modules: TsModule[],
}

class MatrixProvenance {
    baml_surface_sha256: string,
    export_format_version: int,
    typescript_version: string,
    types_node_version: string?,
}

class BaselineComparison {
    up_to_date: bool,
    baseline_present: bool,
    counts_differ: bool,
    input_changes: string[],
    regressions: string[],
    improvements: string[],
    neutral: string[],
}
