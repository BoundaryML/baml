#![allow(clippy::format_push_string)]

use std::collections::BTreeSet;

use baml_sdkgen_types::{Class, CodegenFunctionParamMode, Enum, Function, Ty};

use crate::{
    routing::{java_identifier, java_method_identifier},
    translate_ty::{
        CallbackInterface, CallbackReturn, TranslateCtx, TyPosition, UnionSink, translate_ty,
    },
};

#[derive(Default)]
pub(crate) struct DescriptorPool {
    exprs: Vec<String>,
}

impl DescriptorPool {
    fn intern(&mut self, expr: String) -> String {
        let idx = self
            .exprs
            .iter()
            .position(|e| *e == expr)
            .unwrap_or_else(|| {
                self.exprs.push(expr);
                self.exprs.len() - 1
            });
        format!("$RET{idx}")
    }

    fn constants(&self) -> String {
        let mut out = String::new();
        for (i, expr) in self.exprs.iter().enumerate() {
            out.push_str(&format!(
                "    private static final baml_bridge.BamlType $RET{i} = {expr};\n"
            ));
        }
        out
    }
}

fn async_sibling_ident(ident: &str, declared: &BTreeSet<String>) -> String {
    let mut name = format!("{ident}_async");
    while declared.contains(&name) {
        name.push('$');
    }
    name
}

pub(crate) fn render_javadoc(docstring: Option<&str>, indent: &str) -> String {
    render_javadoc_with_throws(docstring, &[], indent)
}

pub(crate) fn render_javadoc_with_throws(
    docstring: Option<&str>,
    throws_names: &[String],
    indent: &str,
) -> String {
    if docstring.is_none() && throws_names.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push_str(indent);
    out.push_str("/**\n");
    if let Some(doc) = docstring {
        for line in doc.lines() {
            let safe = neutralize_unicode_escapes(line).replace("*/", "* /");
            out.push_str(indent);
            if safe.is_empty() {
                out.push_str(" *\n");
            } else {
                out.push_str(" * ");
                out.push_str(&safe);
                out.push('\n');
            }
        }
    }
    if !throws_names.is_empty() {
        if docstring.is_some() {
            out.push_str(indent);
            out.push_str(" *\n");
        }
        for name in throws_names {
            out.push_str(indent);
            out.push_str(" * @throws ");
            out.push_str(name);
            out.push('\n');
        }
    }
    out.push_str(indent);
    out.push_str(" */\n");
    out
}

pub(crate) fn format_rolled_docstring(
    summary: Option<&str>,
    members: &[(String, Option<String>)],
    section_label: &str,
) -> Option<String> {
    let summary = summary.filter(|s| !s.is_empty());
    let any_member_doc = members.iter().any(|(_, d)| d.is_some());

    if summary.is_none() && !any_member_doc {
        return None;
    }
    if !any_member_doc {
        return summary.map(std::string::ToString::to_string);
    }

    let mut lines: Vec<String> = Vec::new();
    if let Some(s) = summary {
        lines.extend(s.lines().map(std::string::ToString::to_string));
        lines.push(String::new());
    }
    lines.push(format!("{section_label}:"));
    for (name, doc) in members {
        match doc.as_deref().filter(|d| !d.is_empty()) {
            Some(d) => {
                let mut member_lines = d.lines();
                let first = member_lines.next().unwrap_or("");
                lines.push(format!("    {name}: {first}"));
                for line in member_lines {
                    lines.push(format!("        {line}"));
                }
            }
            None => lines.push(format!("    {name}")),
        }
    }
    Some(lines.join("\n"))
}

fn neutralize_unicode_escapes(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' {
            let run_start = i;
            while i < chars.len() && chars[i] == '\\' {
                out.push('\\');
                i += 1;
            }
            let run_len = i - run_start;
            if run_len % 2 == 1 && starts_unicode_escape(&chars, i) {
                out.push(' ');
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn starts_unicode_escape(chars: &[char], mut i: usize) -> bool {
    let mut saw_u = false;
    while i < chars.len() && chars[i] == 'u' {
        saw_u = true;
        i += 1;
    }
    saw_u && i + 4 <= chars.len() && chars[i..i + 4].iter().all(char::is_ascii_hexdigit)
}

pub(crate) fn collect_raises_names(throws: Option<&Ty>) -> Vec<String> {
    fn walk(ty: &Ty, out: &mut Vec<String>) {
        match ty {
            Ty::Class(name, ..) | Ty::Enum(name, ..) | Ty::TypeAlias(name, ..) => {
                let n = name.name().as_str().to_string();
                if !out.contains(&n) {
                    out.push(n);
                }
            }
            Ty::Union(members) => members.iter().for_each(|m| walk(m, out)),
            _ => {}
        }
    }

    let mut out = Vec::new();
    if let Some(ty) = throws {
        walk(ty, &mut out);
    }
    out
}

enum FieldEq {
    Primitive,
    Double,
    ByteArray,
    Reference,
}

fn field_eq(java_ty: &str) -> FieldEq {
    match java_ty {
        "long" | "boolean" => FieldEq::Primitive,
        "double" => FieldEq::Double,
        "byte[]" => FieldEq::ByteArray,
        _ => FieldEq::Reference,
    }
}

pub(crate) fn render_class(
    class: &Class,
    class_fqn: &str,
    anchor_fqn: &str,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    debug_assert!(
        !matches!(class.crossing, baml_sdkgen_types::ClassCrossing::Opaque),
        "{class_fqn} crosses as an opaque reference, not by its fields"
    );
    let doc_members: Vec<(String, Option<String>)> = class
        .properties
        .iter()
        .map(|p| (java_identifier(p.name.as_str()), p.docstring.clone()))
        .collect();
    let rolled = format_rolled_docstring(class.docstring.as_deref(), &doc_members, "Attributes");
    let mut out = render_javadoc(rolled.as_deref(), "");
    let ident = java_identifier(class.name.name().as_str());
    let generics = if class.generic_params.is_empty() {
        String::new()
    } else {
        let params: Vec<String> = class
            .generic_params
            .iter()
            .map(|p| java_identifier(p.as_str()))
            .collect();
        format!("<{}>", params.join(", "))
    };

    let fields: Vec<(String, String)> = class
        .properties
        .iter()
        .map(|p| {
            (
                java_identifier(p.name.as_str()),
                translate_ty(&p.ty, TyPosition::TopLevel, ctx, sink),
            )
        })
        .collect();

    let display_fields: Vec<(String, String)> = class
        .properties
        .iter()
        .zip(&fields)
        .map(|(p, (f_ident, raw))| {
            let ty = if crate::translate_ty::is_nullable(&p.ty, ctx.aliases) {
                crate::translate_ty::annotate_nullable(raw)
            } else {
                raw.clone()
            };
            (f_ident.clone(), ty)
        })
        .collect();

    out.push_str(&format!("public final class {ident}{generics} {{\n"));

    let has_bindings = !class.static_methods.is_empty() || !class.instance_methods.is_empty();
    if has_bindings {
        out.push_str(&format!(
            "    static {{\n        {anchor_fqn}.ensure();\n    }}\n\n"
        ));
    }

    for (f_ident, f_ty) in &display_fields {
        out.push_str(&format!("    private final {f_ty} {f_ident};\n"));
    }

    let params: Vec<String> = display_fields
        .iter()
        .map(|(f_ident, f_ty)| format!("{f_ty} {f_ident}"))
        .collect();
    out.push_str(&format!("\n    public {ident}({}) {{\n", params.join(", ")));
    for (f_ident, _) in &fields {
        out.push_str(&format!("        this.{f_ident} = {f_ident};\n"));
    }
    out.push_str("    }\n");

    for (f_ident, f_ty) in &display_fields {
        let accessor = java_method_identifier(f_ident);
        out.push_str(&format!(
            "\n    public {f_ty} {accessor}() {{\n        return this.{f_ident};\n    }}\n"
        ));
    }

    if !class.generic_params.is_empty() {
        out.push_str(&render_reified_factory(
            &ident,
            &generics,
            class.generic_params.len(),
            &display_fields,
        ));
        let claimed = display_fields
            .iter()
            .map(|(f_ident, _)| java_method_identifier(f_ident))
            .chain(class_method_identifiers(class))
            .collect();
        out.push_str(&render_baml_type_args_readback(&claimed));
    }

    out.push_str(&render_method_bindings(class, class_fqn, ctx, sink));

    out.push_str(&format!(
        "\n    @Override\n    public boolean equals(java.lang.Object o) {{\n        if (this == o) {{\n            return true;\n        }}\n        if (!(o instanceof {ident})) {{\n            return false;\n        }}\n        {ident}{wild} other = ({ident}{wild}) o;\n",
        ident = ident,
        wild = if class.generic_params.is_empty() {
            String::new()
        } else {
            format!("<{}>", vec!["?"; class.generic_params.len()].join(", "))
        },
    ));
    if fields.is_empty() {
        out.push_str("        return true;\n");
    } else {
        let clauses: Vec<String> = fields
            .iter()
            .map(|(f_ident, f_ty)| match field_eq(f_ty) {
                FieldEq::Primitive => format!("this.{f_ident} == other.{f_ident}"),
                FieldEq::Double => {
                    format!("java.lang.Double.compare(this.{f_ident}, other.{f_ident}) == 0")
                }
                FieldEq::ByteArray => {
                    format!("java.util.Arrays.equals(this.{f_ident}, other.{f_ident})")
                }
                FieldEq::Reference => {
                    format!("java.util.Objects.equals(this.{f_ident}, other.{f_ident})")
                }
            })
            .collect();
        out.push_str(&format!(
            "        return {};\n",
            clauses.join("\n            && ")
        ));
    }
    out.push_str("    }\n");

    let hash_members: Vec<String> = fields
        .iter()
        .map(|(f_ident, f_ty)| match field_eq(f_ty) {
            FieldEq::ByteArray => format!("java.util.Arrays.hashCode(this.{f_ident})"),
            FieldEq::Double => format!("java.lang.Double.hashCode(this.{f_ident})"),
            _ => format!("this.{f_ident}"),
        })
        .collect();
    out.push_str(&format!(
        "\n    @Override\n    public int hashCode() {{\n        return java.util.Objects.hash({});\n    }}\n",
        hash_members.join(", ")
    ));

    out.push_str("}\n");
    out
}

pub(crate) fn render_opaque_class(
    class: &Class,
    class_fqn: &str,
    anchor_fqn: &str,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    debug_assert!(
        matches!(class.crossing, baml_sdkgen_types::ClassCrossing::Opaque),
        "{class_fqn} does not cross as an opaque reference"
    );
    let mut out = render_javadoc(class.docstring.as_deref(), "");
    let ident = java_identifier(class.name.name().as_str());
    let generics = if class.generic_params.is_empty() {
        String::new()
    } else {
        let params: Vec<String> = class
            .generic_params
            .iter()
            .map(|p| java_identifier(p.as_str()))
            .collect();
        format!("<{}>", params.join(", "))
    };
    let trace_selection = matches!(class_fqn, "trace.Options" | "trace.ReservedSpan");
    let implements = if trace_selection {
        " implements baml_sdk.vendor.trace.TraceSelection"
    } else {
        ""
    };
    out.push_str(&format!(
        "public final class {ident}{generics} extends baml_bridge.BamlOpaque{implements} {{\n    static {{\n        {anchor_fqn}.ensure();\n        baml_bridge.TypeRegistry.bindOpaqueFactory({class_fqn:?}, {ident}::new);\n    }}\n\n    private {ident}(baml_bridge.BamlHandle handle) {{\n        super(handle);\n    }}\n"
    ));
    if trace_selection {
        out.push_str(
            "\n    public baml_bridge.BamlHandle bamlTraceHandle() { return bamlHandle(); }\n",
        );
    }
    if !class.generic_params.is_empty() {
        out.push_str(&render_baml_type_args_readback(
            &class_method_identifiers(class).collect(),
        ));
    }
    let bindings = render_method_bindings(class, class_fqn, ctx, sink);
    if !bindings.is_empty() {
        out.push('\n');
        out.push_str(&bindings);
    }
    out.push_str("}\n");
    out
}

fn render_method_bindings(
    class: &Class,
    class_fqn: &str,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    let method_idents: BTreeSet<String> = class
        .static_methods
        .iter()
        .chain(&class.instance_methods)
        .map(|m| java_method_identifier(m.name.as_str()))
        .collect();

    let mut pool = DescriptorPool::default();
    let mut methods = String::new();
    let mut statics: Vec<&Function> = class.static_methods.iter().collect();
    statics.sort_by(|a, b| {
        (a.origin.span_start, a.name.as_str()).cmp(&(b.origin.span_start, b.name.as_str()))
    });
    for m in statics {
        let fqn = format!("{class_fqn}.{}", m.name.as_str());
        methods.push_str(&render_callable_pair(
            &fqn,
            m,
            Receiver::None,
            true,
            &class.generic_params,
            &method_idents,
            &mut pool,
            ctx,
            sink,
        ));
    }
    let mut instances: Vec<&Function> = class.instance_methods.iter().collect();
    instances.sort_by(|a, b| {
        (a.origin.span_start, a.name.as_str()).cmp(&(b.origin.span_start, b.name.as_str()))
    });
    for m in instances {
        let fqn = format!("{class_fqn}.{}", m.name.as_str());
        methods.push_str(&render_callable_pair(
            &fqn,
            m,
            Receiver::This,
            false,
            &class.generic_params,
            &method_idents,
            &mut pool,
            ctx,
            sink,
        ));
    }
    let mut out = pool.constants();
    out.push_str(&methods);
    out
}

fn render_reified_factory(
    ident: &str,
    generics: &str,
    n_type_params: usize,
    fields: &[(String, String)],
) -> String {
    let ret_ty = format!("{ident}{generics}");
    let mut params: Vec<String> = Vec::with_capacity(n_type_params + fields.len());
    let mut token_names: Vec<String> = Vec::with_capacity(n_type_params);
    for i in 0..n_type_params {
        let tok = format!("$t{i}");
        params.push(format!("baml_bridge.BamlType {tok}"));
        token_names.push(tok);
    }
    for (f_ident, f_ty) in fields {
        params.push(format!("{f_ty} {f_ident}"));
    }
    let field_args: Vec<String> = fields.iter().map(|(f_ident, _)| f_ident.clone()).collect();

    format!(
        "\n    /**\n     * Reified factory: constructs a {ident} bound to the given type-arg\n     * tokens (one per class type parameter, in declaration order), binding\n     * them in the runtime side-table so the value carries its concrete\n     * {{@code class_ty.type_args}} on the wire and {{@link #bamlTypeArgs()}}\n     * reads them back. The plain constructor leaves an instance unbound.\n     */\n    public static {generics} {ret_ty} of({}) {{\n        {ret_ty} $instance = new {ident}<>({});\n        baml_bridge.TypeRegistry.bindTypeArgs($instance, java.util.List.of({}));\n        return $instance;\n    }}\n",
        params.join(", "),
        field_args.join(", "),
        token_names.join(", "),
    )
}

fn class_method_identifiers(class: &Class) -> impl Iterator<Item = String> + '_ {
    class
        .static_methods
        .iter()
        .chain(&class.instance_methods)
        .map(|method| java_method_identifier(method.name.as_str()))
}

fn render_baml_type_args_readback(claimed: &BTreeSet<String>) -> String {
    let name = if claimed.contains("bamlTypeArgs") {
        "bamlTypeArgs$"
    } else {
        "bamlTypeArgs"
    };
    format!(
        "\n    /**\n     * The reified generic type-arg tokens bound on this instance (in\n     * declaration order), or an empty list when it is unbound (constructed\n     * via the plain constructor, or decoded without wire type-args).\n     */\n    public java.util.List<baml_bridge.BamlType> {name}() {{\n        return baml_bridge.TypeRegistry.typeArgsOf(this);\n    }}\n"
    )
}

pub(crate) fn render_enum(enum_: &Enum) -> String {
    let doc_members: Vec<(String, Option<String>)> = enum_
        .variants
        .iter()
        .map(|v| (java_identifier(v.name.as_str()), v.docstring.clone()))
        .collect();
    let rolled = format_rolled_docstring(enum_.docstring.as_deref(), &doc_members, "Members");
    let mut out = render_javadoc(rolled.as_deref(), "");
    let ident = java_identifier(enum_.name.name().as_str());
    out.push_str("public enum ");
    out.push_str(&ident);
    out.push_str(" {\n");
    for variant in &enum_.variants {
        out.push_str("    ");
        out.push_str(&java_identifier(variant.name.as_str()));
        out.push_str(",\n");
    }
    out.push_str("}\n");
    out
}

pub(crate) fn render_fns_holder(
    holder_ident: &str,
    java_package: &str,
    anchor_fqn: &str,
    functions: &[(String, &Function)],
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    let mut out = format!(
        "/**\n * Free functions declared in the BAML namespace backing\n * `{java_package}`.\n */\npublic final class {holder_ident} {{\n    private {holder_ident}() {{}}\n\n    static {{\n        {anchor_fqn}.ensure();\n    }}\n"
    );
    let fn_idents: BTreeSet<String> = functions
        .iter()
        .map(|(_, f)| java_identifier(f.name.as_str()))
        .collect();
    let mut pool = DescriptorPool::default();
    let mut methods = String::new();
    for (fqn, function) in functions {
        methods.push_str(&render_function_pair(
            fqn, function, &fn_idents, &mut pool, ctx, sink,
        ));
    }
    out.push_str(&pool.constants());
    out.push_str(&methods);
    out.push_str("}\n");
    out
}

#[derive(Clone, Copy)]
enum Receiver {
    None,
    This,
}

fn render_function_pair(
    fqn: &str,
    function: &Function,
    sibling_idents: &BTreeSet<String>,
    pool: &mut DescriptorPool,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    render_callable_pair(
        fqn,
        function,
        Receiver::None,
        true,
        &[],
        sibling_idents,
        pool,
        ctx,
        sink,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_callable_pair(
    fqn: &str,
    function: &Function,
    receiver: Receiver,
    is_static: bool,
    class_generic_params: &[baml_base::Name],
    sibling_idents: &BTreeSet<String>,
    pool: &mut DescriptorPool,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    let is_generic = !function.generic_params.is_empty();
    let is_instance = matches!(receiver, Receiver::This);
    let receiver_guard: Option<String> = if is_instance && !class_generic_params.is_empty() {
        Some(
            "        if (baml_bridge.TypeRegistry.typeArgsOf(this).isEmpty()) {\n            throw new java.lang.IllegalArgumentException(\"explicit type bindings on a generic method require a reified receiver so the class type args can be recovered\");\n        }\n"
                .to_string(),
        )
    } else {
        None
    };
    let ident = java_method_identifier(function.name.as_str());
    let is_stream_companion = function.name.as_str().ends_with("@stream");
    let async_ident = async_sibling_ident(&ident, sibling_idents);
    let required: Vec<_> = function
        .arguments
        .iter()
        .filter(|a| a.default.is_none())
        .collect();
    let optionals: Vec<_> = function
        .arguments
        .iter()
        .filter(|a| a.default.is_some())
        .collect();

    let param_decls: Vec<String> = required
        .iter()
        .map(|a| {
            let mut ty = translate_ty(&a.ty, TyPosition::TopLevel, ctx, sink);
            if crate::translate_ty::is_nullable(&a.ty, ctx.aliases) {
                ty = crate::translate_ty::annotate_nullable(&ty);
            }
            format!("{} {}", ty, java_identifier(a.name.as_str()))
        })
        .collect();

    let mut param_names_java: Vec<String> = Vec::new();
    let mut arg_exprs: Vec<String> = Vec::new();
    if matches!(receiver, Receiver::This) {
        param_names_java.push(format!("{:?}", "self"));
        arg_exprs.push("this".to_string());
    }
    param_names_java.extend(required.iter().map(|a| format!("{:?}", a.name.as_str())));
    let taken: Vec<String> = required
        .iter()
        .map(|a| java_identifier(a.name.as_str()))
        .collect();
    for a in &required {
        let value = java_identifier(a.name.as_str());
        let mut type_vars = Vec::new();
        crate::translate_ty::collect_type_vars(&a.ty, &mut type_vars);
        let encoded = if let Some(expr) = typed_callable_expr(&a.ty, &value, pool, ctx, sink) {
            expr
        } else if !type_vars.is_empty() || needs_inbound_descriptor(&a.ty, ctx) {
            match crate::translate_ty::descriptor_expr_opt(&a.ty, ctx, sink) {
                Some(expr) => format!(
                    "new baml_bridge.BamlTypedValue({value}, {})",
                    pool.intern(expr)
                ),
                None => value.clone(),
            }
        } else {
            value.clone()
        };
        arg_exprs.push(encoded);
    }

    if let Ty::Function { params, .. } = &function.return_type {
        if params
            .iter()
            .any(|parameter| parameter.mode == CodegenFunctionParamMode::Optional)
        {
            panic!(
                "Java generation does not yet support optional parameters on returned callable `{fqn}`"
            );
        }
    }

    let returns_unit = function.return_type.is_unit();
    let mut ret_top = match &function.return_type {
        _ if returns_unit => "void".to_string(),
        Ty::Function { params, ret, .. } => {
            crate::translate_ty::translate_return_callable(params, ret, ctx, sink)
        }
        ty => translate_ty(ty, TyPosition::TopLevel, ctx, sink),
    };
    let mut ret_boxed = match &function.return_type {
        Ty::Function { params, ret, .. } => {
            crate::translate_ty::translate_return_callable(params, ret, ctx, sink)
        }
        ty => translate_ty(ty, TyPosition::Boxed, ctx, sink),
    };
    if !returns_unit && crate::translate_ty::is_nullable(&function.return_type, ctx.aliases) {
        ret_top = crate::translate_ty::annotate_nullable(&ret_top);
        ret_boxed = crate::translate_ty::annotate_nullable(&ret_boxed);
    }

    let descriptor = match &function.return_type {
        Ty::Function {
            params,
            ret,
            throws,
        } => Some(crate::translate_ty::function_expr(
            &ret_boxed, params, ret, throws, ctx, sink,
        )),
        ty => crate::translate_ty::descriptor_expr_opt(ty, ctx, sink),
    }
    .map_or_else(|| "null".to_string(), |expr| pool.intern(expr));

    let names_literal = format!("new java.lang.String[] {{{}}}", param_names_java.join(", "));
    let args_literal = format!("new java.lang.Object[] {{{}}}", arg_exprs.join(", "));

    let raises = collect_raises_names(function.throws.as_ref());
    let doc = render_javadoc_with_throws(function.docstring.as_deref(), &raises, "    ");
    let static_kw = if is_static { "static " } else { "" };

    let mut generic_names: Vec<String> = Vec::new();
    if is_static {
        generic_names.extend(
            class_generic_params
                .iter()
                .map(|p| java_identifier(p.as_str())),
        );
    }
    for p in &function.generic_params {
        let id = java_identifier(p.as_str());
        if !generic_names.contains(&id) {
            generic_names.push(id);
        }
    }
    let generics_kw = if generic_names.is_empty() {
        String::new()
    } else {
        format!("<{}> ", generic_names.join(", "))
    };

    let async_ret = format!("java.util.concurrent.CompletableFuture<{ret_boxed}>");
    let params = param_decls.join(", ");

    let mut out = render_overload_family(
        &doc,
        static_kw,
        &generics_kw,
        &ident,
        &async_ident,
        &params,
        "",
        &ret_top,
        &ret_boxed,
        &async_ret,
        fqn,
        &names_literal,
        &args_literal,
        &descriptor,
        is_generic,
        receiver_guard.as_deref(),
        &taken,
    );

    if !optionals.is_empty() || is_stream_companion {
        out.push_str(&render_optional_configurator(
            &ident,
            &async_ident,
            &optionals,
            &doc,
            static_kw,
            &generics_kw,
            &ret_top,
            &ret_boxed,
            &async_ret,
            fqn,
            &descriptor,
            &names_literal,
            &args_literal,
            &param_decls,
            &taken,
            is_generic,
            receiver_guard.as_deref(),
            ctx,
            sink,
            pool,
            is_stream_companion,
        ));
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn render_overload_family(
    doc: &str,
    static_kw: &str,
    generics_kw: &str,
    ident: &str,
    async_ident: &str,
    params: &str,
    prologue: &str,
    ret_top: &str,
    ret_boxed: &str,
    async_ret: &str,
    fqn: &str,
    call_names: &str,
    call_args: &str,
    descriptor: &str,
    is_generic: bool,
    receiver_guard: Option<&str>,
    taken: &[String],
) -> String {
    let ctx_name = synthetic_param_name("baml", taken);

    let mut out = render_method_pair(
        doc,
        static_kw,
        generics_kw,
        ident,
        async_ident,
        params,
        prologue,
        ret_top,
        ret_boxed,
        async_ret,
        fqn,
        call_names,
        call_args,
        descriptor,
        None,
        None,
    );
    out.push_str(&render_method_pair(
        doc,
        static_kw,
        generics_kw,
        ident,
        async_ident,
        params,
        prologue,
        ret_top,
        ret_boxed,
        async_ret,
        fqn,
        call_names,
        call_args,
        descriptor,
        None,
        Some(&ctx_name),
    ));

    if is_generic {
        let types_name = synthetic_param_name("types", taken);
        let types_prologue = match receiver_guard {
            Some(guard) => format!("{prologue}{guard}"),
            None => prologue.to_string(),
        };
        out.push_str(&render_method_pair(
            doc,
            static_kw,
            generics_kw,
            ident,
            async_ident,
            params,
            &types_prologue,
            ret_top,
            ret_boxed,
            async_ret,
            fqn,
            call_names,
            call_args,
            descriptor,
            Some(&types_name),
            None,
        ));
        out.push_str(&render_method_pair(
            doc,
            static_kw,
            generics_kw,
            ident,
            async_ident,
            params,
            &types_prologue,
            ret_top,
            ret_boxed,
            async_ret,
            fqn,
            call_names,
            call_args,
            descriptor,
            Some(&types_name),
            Some(&ctx_name),
        ));
    }

    out
}

fn synthetic_param_name(base: &str, taken: &[String]) -> String {
    let mut name = base.to_string();
    while taken.iter().any(|t| t == &name) {
        name.push('$');
    }
    name
}

#[allow(clippy::too_many_arguments)]
fn render_method_pair(
    doc: &str,
    static_kw: &str,
    generics_kw: &str,
    ident: &str,
    async_ident: &str,
    params: &str,
    prologue: &str,
    ret_top: &str,
    ret_boxed: &str,
    async_ret: &str,
    fqn: &str,
    call_names: &str,
    call_args: &str,
    descriptor: &str,
    types_name: Option<&str>,
    ctx_name: Option<&str>,
) -> String {
    let mut trailing = String::new();
    if let Some(name) = types_name {
        trailing.push_str(&format!(", baml_bridge.BamlTypes {name}"));
    }
    if let Some(name) = ctx_name {
        trailing.push_str(&format!(", @BAML_OPTIONS_FACADE@ {name}"));
    }
    let sig_params = if params.is_empty() {
        trailing.strip_prefix(", ").unwrap_or("").to_string()
    } else {
        format!("{params}{trailing}")
    };

    let call_suffix = match (ctx_name, types_name) {
        (None, None) => String::new(),
        (Some(c), None) => format!(", {c}"),
        (None, Some(t)) => format!(", null, {t}"),
        (Some(c), Some(t)) => format!(", {c}, {t}"),
    };

    let sync_call = if fqn == "trace.current_context" {
        format!("baml_bridge.BamlFfi.currentTraceContext({descriptor})")
    } else {
        format!(
            "baml_bridge.BamlFfi.callSync({fqn:?}, {call_names}, {call_args}, {descriptor}{call_suffix})"
        )
    };
    let sync_body = if ret_top == "void" {
        format!("{prologue}        {sync_call};")
    } else {
        format!("{prologue}        return ({ret_boxed}) {sync_call};")
    };
    let async_call = if fqn == "trace.current_context" {
        format!(
            "java.util.concurrent.CompletableFuture.completedFuture(baml_bridge.BamlFfi.currentTraceContext({descriptor}))"
        )
    } else {
        format!(
            "(java.util.concurrent.CompletableFuture<java.lang.Object>) (java.util.concurrent.CompletableFuture<?>) baml_bridge.BamlFfi.callAsync({fqn:?}, {call_names}, {call_args}, {descriptor}{call_suffix})"
        )
    };
    let async_body = format!(
        "{prologue}        return (java.util.concurrent.CompletableFuture<{ret_boxed}>) (java.util.concurrent.CompletableFuture<?>) {async_call};"
    );

    format!(
        "\n{doc}    public {static_kw}{generics_kw}{ret_top} {ident}({sig_params}) {{\n{sync_body}\n    }}\n\n{doc}    @SuppressWarnings(\"unchecked\")\n    public {static_kw}{generics_kw}{async_ret} {async_ident}({sig_params}) {{\n{async_body}\n    }}\n"
    )
}

#[allow(clippy::too_many_arguments)]
fn render_optional_configurator(
    ident: &str,
    async_ident: &str,
    optionals: &[&baml_sdkgen_types::FunctionArgument],
    doc: &str,
    static_kw: &str,
    generics_kw: &str,
    ret_top: &str,
    ret_boxed: &str,
    async_ret: &str,
    fqn: &str,
    descriptor: &str,
    names_literal: &str,
    args_literal: &str,
    param_decls: &[String],
    taken: &[String],
    is_generic: bool,
    receiver_guard: Option<&str>,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
    pool: &mut DescriptorPool,
    include_stream_client: bool,
) -> String {
    let mut opt_tvs: Vec<String> = Vec::new();
    for a in optionals {
        crate::translate_ty::collect_type_vars(&a.ty, &mut opt_tvs);
    }
    let gu = if opt_tvs.is_empty() {
        String::new()
    } else {
        format!("<{}>", opt_tvs.join(", "))
    };
    let opts_ty = format!("{ident}$Opts{gu}");
    let cfg_ty = format!("java.util.function.Consumer<{opts_ty}>");

    let mut overload_params: Vec<String> = param_decls.to_vec();
    overload_params.push(format!("{cfg_ty} $cfg"));
    let params = overload_params.join(", ");

    let mut taken_cfg = taken.to_vec();
    taken_cfg.push("$cfg".to_string());
    taken_cfg.push("$opts".to_string());

    let prologue =
        format!("        {opts_ty} $opts = new {opts_ty}();\n        $cfg.accept($opts);\n");
    let call_names = format!("$opts.$names({names_literal})");
    let call_args = format!("$opts.$args({args_literal})");

    let mut out = render_overload_family(
        doc,
        static_kw,
        generics_kw,
        ident,
        async_ident,
        &params,
        &prologue,
        ret_top,
        ret_boxed,
        async_ret,
        fqn,
        &call_names,
        &call_args,
        descriptor,
        is_generic,
        receiver_guard,
        &taken_cfg,
    );

    let mut setters = String::new();
    if include_stream_client {
        setters.push_str(&format!(
            "\n        public {opts_ty} client(java.lang.Object v) {{\n            this.$values.put(\"client\", v);\n            this.$touched.add(\"client\");\n            return this;\n        }}\n"
        ));
    }
    for a in optionals {
        let mut boxed = translate_ty(&a.ty, TyPosition::Boxed, ctx, sink);
        if crate::translate_ty::is_nullable(&a.ty, ctx.aliases) {
            boxed = crate::translate_ty::annotate_nullable(&boxed);
        }
        let wire = a.name.as_str();
        let setter = java_identifier(wire);
        let mut type_vars = Vec::new();
        crate::translate_ty::collect_type_vars(&a.ty, &mut type_vars);
        let stored = if let Some(expr) = typed_callable_expr(&a.ty, "v", pool, ctx, sink) {
            expr
        } else if !type_vars.is_empty() || needs_inbound_descriptor(&a.ty, ctx) {
            match crate::translate_ty::descriptor_expr_opt(&a.ty, ctx, sink) {
                Some(expr) => format!("new baml_bridge.BamlTypedValue(v, {})", pool.intern(expr)),
                None => "v".to_string(),
            }
        } else {
            "v".to_string()
        };
        setters.push_str(&format!(
            "\n        public {opts_ty} {setter}({boxed} v) {{\n            this.$values.put({wire:?}, {stored});\n            this.$touched.add({wire:?});\n            return this;\n        }}\n"
        ));
    }

    out.push_str(&format!(
        "\n    /**\n     * Configurator for the optional arguments of {{@code {ident}}}. Each\n     * fluent setter records one optional; only touched optionals reach the\n     * engine (untouched ⇒ BAML default, touched-with-{{@code null}} ⇒\n     * explicit BAML {{@code null}}).\n     */\n    public static final class {ident}$Opts{gu} {{\n        private final java.util.LinkedHashMap<java.lang.String, java.lang.Object> $values = new java.util.LinkedHashMap<>();\n        private final java.util.LinkedHashSet<java.lang.String> $touched = new java.util.LinkedHashSet<>();\n{setters}\n        java.lang.String[] $names(java.lang.String[] base) {{\n            java.lang.String[] out = java.util.Arrays.copyOf(base, base.length + this.$touched.size());\n            int i$ = base.length;\n            for (java.lang.String n$ : this.$touched) {{\n                out[i$++] = n$;\n            }}\n            return out;\n        }}\n\n        java.lang.Object[] $args(java.lang.Object[] base) {{\n            java.lang.Object[] out = java.util.Arrays.copyOf(base, base.length + this.$touched.size());\n            int i$ = base.length;\n            for (java.lang.String n$ : this.$touched) {{\n                out[i$++] = this.$values.get(n$);\n            }}\n            return out;\n        }}\n    }}\n"
    ));
    out
}

fn typed_callable_expr(
    ty: &Ty,
    value: &str,
    pool: &mut DescriptorPool,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> Option<String> {
    let mut resolved = ty;
    let mut nullable = false;
    loop {
        match resolved {
            Ty::TypeAlias(name) => match ctx.aliases.get(name) {
                Some((inner, false)) => resolved = inner,
                _ => return None,
            },
            Ty::Union(members) => {
                let mut non_null = members.iter().filter(|member| !matches!(member, Ty::Null));
                let inner = non_null.next()?;
                if non_null.next().is_some() {
                    return None;
                }
                nullable |= members.iter().any(|member| matches!(member, Ty::Null));
                resolved = inner;
            }
            Ty::Function { .. } => break,
            _ => return None,
        }
    }
    let Ty::Function {
        params,
        ret,
        throws,
    } = resolved
    else {
        return None;
    };
    let host = translate_ty(resolved, TyPosition::Boxed, ctx, sink);
    let function_type = pool.intern(crate::translate_ty::function_expr(
        &host, params, ret, throws, ctx, sink,
    ));
    Some(if nullable {
        format!("baml_bridge.BamlTypedCallable.orNull({value}, {function_type})")
    } else {
        format!("new baml_bridge.BamlTypedCallable({value}, {function_type})")
    })
}

fn needs_inbound_descriptor(ty: &Ty, ctx: &TranslateCtx<'_>) -> bool {
    match ty {
        Ty::List(..) | Ty::Map { .. } | Ty::Union(..) | Ty::Literal(..) | Ty::Tuple(..) => true,
        Ty::Class(_, args) => !args.is_empty(),
        Ty::TypeAlias(name) => ctx.aliases.get(name).is_none_or(|(resolved, recursive)| {
            *recursive || needs_inbound_descriptor(resolved, ctx)
        }),
        _ => false,
    }
}

pub(crate) fn render_callback_interface(iface: &CallbackInterface) -> String {
    let has_opts = !iface.optionals.is_empty();

    let mut apply_params: Vec<String> = iface
        .required
        .iter()
        .map(|(id, ty)| format!("{ty} {id}"))
        .collect();
    if has_opts {
        apply_params.push("Opts $opts".to_string());
    }

    let mut apply_args: Vec<String> = iface
        .required
        .iter()
        .enumerate()
        .map(|(i, (_, ty))| format!("({ty}) $positional.get({i})"))
        .collect();
    if has_opts {
        let opts_args: Vec<String> = iface
            .optionals
            .iter()
            .map(|(wire, ty)| format!("({ty}) $optional.get({wire:?})"))
            .collect();
        apply_args.push(format!("new Opts({})", opts_args.join(", ")));
    }

    let mut out = String::from("@FunctionalInterface\n");
    out.push_str(&format!(
        "public interface {} extends baml_bridge.BamlHostCallable {{\n",
        iface.name
    ));
    let (sam_ret, future_ret) = match &iface.ret {
        CallbackReturn::Unit => ("void", "java.lang.Void"),
        CallbackReturn::Value(ty) => (ty.as_str(), ty.as_str()),
    };
    out.push_str(&format!(
        "    {sam_ret} apply({});\n\n",
        apply_params.join(", ")
    ));
    out.push_str(
        "    /**\n     * Bridge dispatch: reshape the engine's flat declared-order arg list\n     * into this callable's SAM. Required args arrive positionally; supplied\n     * optionals fold into the always-non-null {@code Opts} bag.\n     */\n    @Override\n    default java.lang.Object __bamlDispatch(java.util.List<java.lang.Object> $positional, java.util.Map<java.lang.String, java.lang.Object> $optional) {\n",
    );
    out.push_str(&match iface.ret {
        CallbackReturn::Unit => format!(
            "        apply({});\n        return null;\n    }}\n",
            apply_args.join(", ")
        ),
        CallbackReturn::Value(_) => {
            format!("        return apply({});\n    }}\n", apply_args.join(", "))
        }
    });

    let bare_names = iface
        .required
        .iter()
        .map(|(name, _)| name.clone())
        .chain(has_opts.then(|| "$opts".to_string()))
        .collect::<Vec<_>>()
        .join(", ");
    let params = apply_params.join(", ");
    let controlled = format!(
        "{params}{}@BAML_OPTIONS_FACADE@ $baml",
        if params.is_empty() { "" } else { ", " }
    );
    let (call_body, async_body) = match iface.ret {
        CallbackReturn::Unit => (
            format!("apply({bare_names});"),
            format!(
                "call({bare_names}); return java.util.concurrent.CompletableFuture.completedFuture(null);"
            ),
        ),
        CallbackReturn::Value(_) => (
            format!("return apply({bare_names});"),
            format!(
                "return java.util.concurrent.CompletableFuture.completedFuture(call({bare_names}));"
            ),
        ),
    };
    let _ = std::fmt::Write::write_fmt(
        &mut out,
        format_args!(
            "    default {sam_ret} call({params}) {{ {call_body} }}\n    default {sam_ret} call({controlled}) {{ throw new UnsupportedOperationException(\"Controls require a returned BAML callable\"); }}\n    default java.util.concurrent.CompletableFuture<{future_ret}> callAsync({params}) {{ {async_body} }}\n    default java.util.concurrent.CompletableFuture<{future_ret}> callAsync({controlled}) {{ throw new UnsupportedOperationException(\"Controls require a returned BAML callable\"); }}\n",
        ),
    );

    if has_opts {
        out.push_str(&render_opts_bag(&iface.optionals));
    }
    out.push_str("}\n");
    out
}

fn render_opts_bag(optionals: &[(String, String)]) -> String {
    let fields: Vec<(String, String)> = optionals
        .iter()
        .map(|(wire, ty)| (java_identifier(wire), ty.clone()))
        .collect();

    let mut out = String::from(
        "\n    /**\n     * Optional-argument bag. Each accessor is {@code null} when BAML omitted\n     * the optional (the callable then applies its own fallback). Always\n     * constructed non-null \u{2014} a Java SAM is fixed-arity.\n     */\n    final class Opts {\n",
    );
    for (id, ty) in &fields {
        out.push_str(&format!("        private final {ty} {id};\n"));
    }
    let ctor_params: Vec<String> = fields.iter().map(|(id, ty)| format!("{ty} {id}")).collect();
    out.push_str(&format!("\n        Opts({}) {{\n", ctor_params.join(", ")));
    for (id, _) in &fields {
        out.push_str(&format!("            this.{id} = {id};\n"));
    }
    out.push_str("        }\n");
    for (id, ty) in &fields {
        let ret = crate::translate_ty::annotate_nullable(ty);
        out.push_str(&format!(
            "\n        public {ret} {id}() {{\n            return this.{id};\n        }}\n"
        ));
    }
    out.push_str("    }\n");
    out
}

pub(crate) fn render_tuple_record(
    decl: &crate::tuples::TupleDecl,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    let ident = &decl.ident;
    let tuple = Ty::Tuple(decl.items.clone().into_boxed_slice());
    let mut out = render_javadoc(
        Some(&format!(
            "The BAML tuple type `{tuple}`: one component per slot, in order (`item0` is `t.0`)."
        )),
        "",
    );
    let fields: Vec<(String, String)> = decl
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            (
                format!("item{i}"),
                translate_ty(item, TyPosition::TopLevel, ctx, sink),
            )
        })
        .collect();
    let components: Vec<String> = decl
        .items
        .iter()
        .zip(&fields)
        .map(|(item, (f_ident, raw))| {
            let ty = if crate::translate_ty::is_nullable(item, ctx.aliases) {
                crate::translate_ty::annotate_nullable(raw)
            } else {
                raw.clone()
            };
            format!("{ty} {f_ident}")
        })
        .collect();
    out.push_str(&format!(
        "public record {ident}({}) {{",
        components.join(", ")
    ));
    if !fields
        .iter()
        .any(|(_, ty)| matches!(field_eq(ty), FieldEq::ByteArray))
    {
        out.push_str(
            "}
",
        );
        return out;
    }
    let clauses: Vec<String> = fields
        .iter()
        .map(|(f_ident, f_ty)| match field_eq(f_ty) {
            FieldEq::Primitive => format!("this.{f_ident} == other.{f_ident}"),
            FieldEq::Double => {
                format!("java.lang.Double.compare(this.{f_ident}, other.{f_ident}) == 0")
            }
            FieldEq::ByteArray => {
                format!("java.util.Arrays.equals(this.{f_ident}, other.{f_ident})")
            }
            FieldEq::Reference => {
                format!("java.util.Objects.equals(this.{f_ident}, other.{f_ident})")
            }
        })
        .collect();
    let hash_members: Vec<String> = fields
        .iter()
        .map(|(f_ident, f_ty)| match field_eq(f_ty) {
            FieldEq::ByteArray => format!("java.util.Arrays.hashCode(this.{f_ident})"),
            FieldEq::Double => format!("java.lang.Double.hashCode(this.{f_ident})"),
            _ => format!("this.{f_ident}"),
        })
        .collect();
    out.push_str(&format!(
        "
    @Override
    public boolean equals(java.lang.Object o) {{
        if (this == o) {{
            return true;
        }}
        if (!(o instanceof {ident} other)) {{
            return false;
        }}
        return {};
    }}

    @Override
    public int hashCode() {{
        return java.util.Objects.hash({});
    }}
}}
",
        clauses.join(
            "
            && "
        ),
        hash_members.join(", ")
    ));
    out
}

pub(crate) fn render_union(
    ident: &str,
    arms: &[Ty],
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    let arm_tokens = crate::translate_ty::union_arm_tokens(arms, ctx.crossings);
    let arm_infos: Vec<(String, String)> = arms
        .iter()
        .zip(&arm_tokens)
        .map(|(arm, token)| {
            (
                format!("{token}Value"),
                translate_ty(arm, TyPosition::Boxed, ctx, sink),
            )
        })
        .collect();

    let mut tvs: Vec<String> = Vec::new();
    for arm in arms {
        crate::translate_ty::collect_type_vars(arm, &mut tvs);
    }
    let generics = if tvs.is_empty() {
        String::new()
    } else {
        format!("<{}>", tvs.join(", "))
    };

    let permits: Vec<String> = arm_infos
        .iter()
        .map(|(record, _)| format!("{ident}.{record}"))
        .collect();

    let mut out = format!(
        "/**\n * Generated union type. Arms are records; switch on them (or use\n * `instanceof` pattern matching) to narrow.\n */\npublic sealed interface {ident}{generics} permits {} {{\n",
        permits.join(", ")
    );
    for (record, java_ty) in &arm_infos {
        out.push_str(&format!(
            "    record {record}{generics}({java_ty} value) implements {ident}{generics} {{}}\n"
        ));
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javadoc_neutralizes_unicode_escape_star_slash() {
        let doc = "danger \\u002a\\u002f end";
        let rendered = render_javadoc(Some(doc), "");
        assert!(!rendered.contains("\\u002a"), "{rendered}");
        assert!(!rendered.contains("\\u002f"), "{rendered}");
        assert!(rendered.contains("\\ u002a"), "{rendered}");
        assert!(rendered.contains("\\ u002f"), "{rendered}");
        assert_eq!(rendered.matches("/**").count(), 1, "{rendered}");
        assert_eq!(rendered.matches("*/").count(), 1, "{rendered}");
    }

    #[test]
    fn javadoc_handles_multi_u_and_odd_backslash_runs() {
        assert_eq!(neutralize_unicode_escapes("\\uu002a"), "\\ uu002a");
        assert_eq!(neutralize_unicode_escapes("\\\\u002a"), "\\\\u002a");
        assert_eq!(neutralize_unicode_escapes("\\\\\\u002a"), "\\\\\\ u002a");
    }

    #[test]
    fn javadoc_leaves_ordinary_text_untouched() {
        assert_eq!(neutralize_unicode_escapes("path C:\\temp"), "path C:\\temp");
        assert_eq!(neutralize_unicode_escapes("\\university"), "\\university");
        assert_eq!(
            neutralize_unicode_escapes("no escapes here"),
            "no escapes here"
        );
    }

    fn doc(name: &str, text: Option<&str>) -> (String, Option<String>) {
        (name.to_string(), text.map(std::string::ToString::to_string))
    }

    #[test]
    fn rolled_docstring_none_when_nothing_to_render() {
        assert_eq!(
            format_rolled_docstring(None, &[doc("a", None), doc("b", None)], "Attributes"),
            None
        );
        assert_eq!(format_rolled_docstring(Some(""), &[], "Attributes"), None);
    }

    #[test]
    fn rolled_docstring_summary_plus_attributes_section() {
        let out = format_rolled_docstring(
            Some("A document with a title and an optional body."),
            &[
                doc("title", Some("Title shown in lists and search results.")),
                doc("body", Some("Free-form body text.")),
            ],
            "Attributes",
        );
        assert_eq!(
            out.as_deref(),
            Some(
                "A document with a title and an optional body.\n\
                 \n\
                 Attributes:\n\
                 \x20   title: Title shown in lists and search results.\n\
                 \x20   body: Free-form body text."
            )
        );
    }

    #[test]
    fn rolled_docstring_multiline_summary_and_bare_undocumented_member() {
        let out = format_rolled_docstring(
            Some("A multi-line summary.\nContinuation line."),
            &[doc("id", Some("Stable identifier.")), doc("text", None)],
            "Attributes",
        )
        .unwrap();
        assert!(
            out.starts_with("A multi-line summary.\nContinuation line."),
            "{out}"
        );
        assert!(
            out.contains("\n\nAttributes:\n    id: Stable identifier."),
            "{out}"
        );
        assert!(out.ends_with("\n    text"), "{out}");
    }

    #[test]
    fn rolled_docstring_enum_members_section() {
        let out = format_rolled_docstring(
            Some("Sentiment labels surfaced by the model."),
            &[
                doc("HAPPY", Some("Smiling face.")),
                doc("SAD", Some("Frowning face.")),
                doc("NEUTRAL", None),
            ],
            "Members",
        );
        assert_eq!(
            out.as_deref(),
            Some(
                "Sentiment labels surfaced by the model.\n\
                 \n\
                 Members:\n\
                 \x20   HAPPY: Smiling face.\n\
                 \x20   SAD: Frowning face.\n\
                 \x20   NEUTRAL"
            )
        );
    }

    #[test]
    fn rolled_docstring_summary_only_suppresses_section() {
        let out = format_rolled_docstring(
            Some("Summary only, no member rollup:\nsecond line."),
            &[doc("HIGH", None), doc("MEDIUM", None), doc("LOW", None)],
            "Members",
        );
        assert_eq!(
            out.as_deref(),
            Some("Summary only, no member rollup:\nsecond line.")
        );
        assert!(!out.unwrap().contains("Members:"));
    }

    #[test]
    fn rolled_docstring_member_continuation_lines_indent_under_name() {
        let out = format_rolled_docstring(
            None,
            &[doc("field", Some("first line\nsecond line"))],
            "Attributes",
        )
        .unwrap();
        assert_eq!(
            out,
            "Attributes:\n    field: first line\n        second line"
        );
    }

    #[test]
    fn javadoc_blank_body_line_has_no_trailing_space() {
        let rendered = render_javadoc(Some("summary\n\nAttributes:\n    a: x"), "");
        assert!(rendered.contains("\n *\n"), "{rendered}");
        assert!(!rendered.contains(" * \n"), "{rendered}");
    }
}
