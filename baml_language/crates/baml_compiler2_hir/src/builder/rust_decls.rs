//! Rules on declarations implemented in Rust or by the compiler (`rust`
//! functions and classes, `builtin function`).

use super::{
    DiagnosticId, Hir2Diagnostic, Name, SemanticIndexBuilder, TextRange, ast, file_package,
};

impl SemanticIndexBuilder<'_> {
    /// Whether the file is the standard library's, where builtin-only syntax
    /// is allowed.
    fn is_stdlib(&self) -> bool {
        self.file.source_root(self.db).kind(self.db) == baml_base::SourceRootKind::Stdlib
    }

    /// A crate name is an ASCII `[a-z][a-z0-9_]*`, and `baml_runtime` is the
    /// standard library's.
    pub(super) fn validate_rust_crate_name(&mut self, crate_name: &Name, span: TextRange) {
        let is_valid = crate_name.starts_with(|c: char| c.is_ascii_lowercase())
            && crate_name
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'));
        if crate_name == "baml_runtime" {
            if !self.is_stdlib() {
                self.report(
                    DiagnosticId::InvalidRustCrateName,
                    "rust crate name `baml_runtime` is reserved for the BAML standard library",
                    span,
                    "reserved rust crate name",
                );
            }
        } else if !is_valid {
            self.report(
                DiagnosticId::InvalidRustCrateName,
                format!(
                    "invalid rust crate name `{crate_name}`: must be a non-empty ASCII \
                     identifier matching `[a-z][a-z0-9_]*`"
                ),
                span,
                "invalid rust crate name",
            );
        }
    }

    /// A `rust class` declares no fields, and its `self` methods live in its
    /// own crate.
    pub(super) fn validate_rust_class(&mut self, c: &ast::ClassDef) {
        if !c.is_rust {
            return;
        }
        if let Some(ref crate_name) = c.rust_crate {
            self.validate_rust_crate_name(crate_name, c.rust_crate_span.unwrap_or(c.span));
        }
        if let Some(first) = c.fields.first() {
            self.report(
                DiagnosticId::RustClassHasFields,
                format!(
                    "`{}` is a rust class and cannot declare fields: its state is a Rust value",
                    c.name
                ),
                first.name_span,
                "field on a rust class",
            );
        }
        let root = file_package(self.db, self.file).root;
        let default_crate = (root.kind(self.db) == baml_base::SourceRootKind::Stdlib)
            .then(|| root.self_name(self.db))
            .flatten()
            .and_then(|name| baml_base::LangPackage::from_manifest_name(name.as_str()))
            .and_then(baml_base::LangPackage::default_rust_crate)
            .unwrap_or("default");
        let class_crate = c.rust_crate.as_deref().unwrap_or(default_crate);
        for method in &c.methods {
            let is_self_method = method
                .params
                .first()
                .is_some_and(|p| p.name.as_str() == "self");
            if is_self_method
                && let Some(ref method_crate) = method.rust_crate
                && method_crate.as_str() != class_crate
            {
                self.report(
                    DiagnosticId::RustMethodCrateMismatch,
                    format!(
                        "`self` method `{0}.{1}` specifies rust crate `{method_crate}`, but \
                         enclosing `rust class` `{0}` uses `{class_crate}`",
                        c.name, method.name
                    ),
                    method.rust_crate_span.unwrap_or(method.name_span),
                    format!("conflicts with enclosing class crate `{class_crate}`"),
                );
            }
        }
    }

    pub(super) fn validate_phase1_builtin_contracts(&mut self, items: &[ast::Item]) {
        let is_stdlib = self.is_stdlib();
        let reserved_namespace = self.namespace_path.iter().find(|n| is_reserved(n)).cloned();
        for item in items {
            let (functions, reserved) = match item {
                ast::Item::Function(function) => (
                    std::slice::from_ref(function),
                    reserved_namespace.as_ref().map(|name| ("namespace", name)),
                ),
                ast::Item::Class(class) => (
                    class.methods.as_slice(),
                    is_reserved(&class.name).then_some(("class", &class.name)),
                ),
                ast::Item::ImplementsFor(implements) => (implements.methods.as_slice(), None),
                ast::Item::Interface(interface) => (interface.default_methods.as_slice(), None),
                _ => continue,
            };
            for function in functions {
                self.validate_rust_decl(function, is_stdlib);
            }
            if let Some((kind, name)) = reserved
                && let Some(function) = functions.iter().find(|f| is_rust_function(f))
            {
                self.report(
                    DiagnosticId::RustNameReserved,
                    format!(
                        "a {kind} that declares a rust function cannot be named `{name}`: the \
                         name is reserved for generated Rust code"
                    ),
                    function.name_span,
                    "invalid builtin declaration",
                );
            }
        }
    }

    fn validate_rust_decl(&mut self, function: &ast::FunctionDef, is_stdlib: bool) {
        if function.metadata.explicit_trace_passthrough && !is_stdlib {
            self.index
                .diagnostics
                .push(Hir2Diagnostic::BuiltinOnlySyntax {
                    feature: "//baml:trace_passthrough".to_owned(),
                    span: function.span,
                });
        }
        if !matches!(function.body, Some(ast::FunctionBodyDef::Builtin(_))) {
            return;
        }
        if is_rust_function(function) {
            // Only a body can compute a default the caller left out, and a
            // call through a value does not know which function it reaches,
            // so it cannot compute it either.
            for param in function.params.iter().filter(|p| p.default.is_some()) {
                self.report(
                    DiagnosticId::RustFunctionDefault,
                    format!(
                        "`{}` is written in Rust and cannot give `{}` a default: declare \
                         the default on a BAML function that calls it",
                        function.name, param.name
                    ),
                    param.span,
                    "invalid builtin declaration",
                );
            }
        } else if !is_stdlib {
            self.index
                .diagnostics
                .push(Hir2Diagnostic::BuiltinOnlySyntax {
                    feature: "builtin function".to_owned(),
                    span: function.span,
                });
        }

        if is_stdlib && let Some(throws) = &function.throws {
            let mut invalid = Vec::new();
            collect_invalid_throws(throws, &function.generic_params, &mut invalid);
            if !invalid.is_empty() {
                self.report(DiagnosticId::ThrowsContractViolation, format!(
                        "Host-bound builtin `{}` may only declare `throws` using builtin error types and function generic vars; invalid entries: {}",
                        function.name,
                        invalid.join(", ")
                    ), throws.span, "invalid builtin declaration");
            }
        }
    }
}

/// Whether `function` is a `rust function`: implemented in Rust, as opposed
/// to a `builtin function` the compiler implements.
fn is_rust_function(function: &ast::FunctionDef) -> bool {
    matches!(
        function.body,
        Some(ast::FunctionBodyDef::Builtin(
            ast::BuiltinKind::Vm | ast::BuiltinKind::Io
        ))
    )
}

/// `Rust` and `Natives`, the names generated Rust bindings take for themselves
/// (BEP-092).
fn is_reserved(name: &Name) -> bool {
    matches!(name.as_str(), "Rust" | "Natives")
}

/// Collects the members of a standard-library builtin's `throws` that it may
/// not declare.
fn collect_invalid_throws(
    ty: &ast::TypeExpr,
    generic_params: &[ast::GenericParam],
    invalid: &mut Vec<String>,
) {
    let is_generic_param = |name: &Name| generic_params.iter().any(|param| param.name == *name);
    let is_allowed = match &ty.kind {
        ast::TypeExprKind::Union { variants } => {
            for variant in variants {
                collect_invalid_throws(variant, generic_params, invalid);
            }
            return;
        }
        ast::TypeExprKind::Path {
            path, generic_args, ..
        } => match &path[..] {
            // The language's own error types, fully qualified.
            [package, namespace, _, ..]
                if matches!(
                    (package.as_str(), namespace.as_str()),
                    ("baml" | "root", "errors" | "json") | ("reflect", "errors")
                ) =>
            {
                true
            }
            // A class of the same namespace, which type checking resolves.
            [class] if class.starts_with(char::is_uppercase) => generic_args.is_empty(),
            // The function's own type parameter, or a projection off one
            // (`T.Error`): the call site resolves it, and the host function
            // only propagates what the dispatched method throws.
            [head, ..] => generic_args.is_empty() && is_generic_param(head),
            [] => false,
        },
        ast::TypeExprKind::AssociatedTypeProjection { base, .. } => matches!(
            &base.kind,
            ast::TypeExprKind::Path { path, generic_args, .. }
                if generic_args.is_empty()
                    && matches!(&path[..], [name] if is_generic_param(name))
        ),
        // The two explicit effect bounds; continuations that run user bytecode
        // need `unknown`.
        ast::TypeExprKind::Never | ast::TypeExprKind::Unknown => true,
        _ => false,
    };
    if !is_allowed {
        invalid.push(ty.to_string());
    }
}
