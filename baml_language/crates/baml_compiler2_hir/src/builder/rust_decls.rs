//! Rules on declarations implemented in Rust or by the compiler (`rust`
//! functions and classes, `builtin function`).

use super::*;

impl SemanticIndexBuilder<'_> {
    pub(super) fn validate_rust_crate_name(&mut self, crate_name: &Name, span: TextRange) {
        let is_stdlib =
            self.file.source_root(self.db).kind(self.db) == baml_base::SourceRootKind::Stdlib;
        if !Self::is_valid_rust_crate_name(crate_name.as_str())
            || (!is_stdlib && crate_name.as_str() == "baml_runtime")
        {
            self.diagnostics.push(Hir2Diagnostic::InvalidRustCrateName {
                crate_name: crate_name.clone(),
                span,
            });
        }
    }

    pub(super) fn validate_rust_class(&mut self, c: &ast::ClassDef) {
        if !c.is_rust {
            return;
        }
        if let Some(ref crate_name) = c.rust_crate {
            self.validate_rust_crate_name(crate_name, c.rust_crate_span.unwrap_or(c.span));
        }
        if let Some(first) = c.fields.first() {
            self.diagnostics.push(Hir2Diagnostic::RustClassHasFields {
                class_name: c.name.clone(),
                span: first.name_span,
            });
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
                self.diagnostics
                    .push(Hir2Diagnostic::RustMethodCrateMismatch {
                        class_name: c.name.clone(),
                        method_name: method.name.clone(),
                        class_crate: Name::new(class_crate),
                        method_crate: method_crate.clone(),
                        span: method.rust_crate_span.unwrap_or(method.name_span),
                    });
            }
        }
    }

    /// Valid Rust/Cargo crate identifier: non-empty ASCII `[a-z][a-z0-9_]*`.
    pub(super) fn is_valid_rust_crate_name(name: &str) -> bool {
        let mut bytes = name.bytes();
        let Some(first) = bytes.next() else {
            return false;
        };
        first.is_ascii_lowercase()
            && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    }

    pub(super) fn validate_phase1_builtin_contracts(&mut self, items: &[ast::Item]) {
        let is_builtin_file =
            self.file.source_root(self.db).kind(self.db) == baml_base::SourceRootKind::Stdlib;
        for item in items {
            self.validate_item_phase1(item, is_builtin_file);
        }
    }

    pub(super) fn validate_item_phase1(&mut self, item: &ast::Item, is_builtin_file: bool) {
        match item {
            ast::Item::Function(function) => {
                self.validate_function_phase1(function, is_builtin_file);
                if Self::is_rust_function(function) {
                    let namespace = file_package(self.db, self.file).namespace_path;
                    if let Some(reserved) = namespace
                        .iter()
                        .find(|segment| Self::is_reserved_rust_name(segment))
                    {
                        self.diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                            diagnostic_id: DiagnosticId::RustNameReserved,
                            message: format!(
                                "a namespace that declares a rust function cannot be named \
                                 `{reserved}`: the name is reserved for generated Rust code"
                            ),
                            span: function.name_span,
                        });
                    }
                }
            }
            ast::Item::Class(class) => {
                for method in &class.methods {
                    self.validate_function_phase1(method, is_builtin_file);
                }
                if Self::is_reserved_rust_name(&class.name)
                    && let Some(method) = class.methods.iter().find(|m| Self::is_rust_function(m))
                {
                    self.diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                        diagnostic_id: DiagnosticId::RustNameReserved,
                        message: format!(
                            "a class that declares a rust function cannot be named `{}`: the \
                             name is reserved for generated Rust code",
                            class.name
                        ),
                        span: method.name_span,
                    });
                }
            }
            ast::Item::ImplementsFor(implements) => {
                for method in &implements.methods {
                    self.validate_function_phase1(method, is_builtin_file);
                }
            }
            _ => {}
        }
    }

    /// Whether `function` is a `rust function`: implemented in Rust, as
    /// opposed to a `builtin function` the compiler implements.
    pub(super) fn is_rust_function(function: &ast::FunctionDef) -> bool {
        matches!(
            function.body,
            Some(ast::FunctionBodyDef::Builtin(
                ast::BuiltinKind::Vm | ast::BuiltinKind::Io
            ))
        )
    }

    /// `Rust` and `Natives`, the names generated Rust bindings take for
    /// themselves (BEP-092).
    pub(super) fn is_reserved_rust_name(name: &Name) -> bool {
        matches!(name.as_str(), "Rust" | "Natives")
    }

    pub(super) fn validate_function_phase1(
        &mut self,
        function: &ast::FunctionDef,
        is_builtin_file: bool,
    ) {
        let is_stdlib =
            self.file.source_root(self.db).kind(self.db) == baml_base::SourceRootKind::Stdlib;
        if function.metadata.explicit_trace_passthrough && !is_stdlib {
            self.diagnostics.push(Hir2Diagnostic::BuiltinOnlySyntax {
                feature: "//baml:trace_passthrough".to_owned(),
                span: function.span,
            });
        }
        if let Some(ast::FunctionBodyDef::Builtin(kind)) = function.body {
            if !is_builtin_file
                && matches!(kind, ast::BuiltinKind::Intrinsic | ast::BuiltinKind::Spawn)
            {
                self.diagnostics.push(Hir2Diagnostic::BuiltinOnlySyntax {
                    feature: "builtin function".to_string(),
                    span: function.span,
                });
                return;
            }

            // Only a body can compute a default the caller left out, and a
            // call through a value does not know which function it reaches,
            // so it cannot compute it either.
            if matches!(kind, ast::BuiltinKind::Vm | ast::BuiltinKind::Io) {
                for param in function
                    .params
                    .iter()
                    .filter(|param| param.default.is_some())
                {
                    self.diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                        diagnostic_id: DiagnosticId::RustFunctionDefault,
                        message: format!(
                            "`{}` is written in Rust and cannot give `{}` a default: declare \
                             the default on a BAML function that calls it",
                            function.name, param.name
                        ),
                        span: param.span,
                    });
                }
            }

            if is_stdlib && let Some(throws) = &function.throws {
                let mut invalid = Vec::new();
                let generic_param_names: Vec<Name> = function
                    .generic_params
                    .iter()
                    .map(|param| param.name.clone())
                    .collect();
                Self::collect_invalid_builtin_throw_types(
                    throws,
                    &generic_param_names,
                    &mut invalid,
                );
                if !invalid.is_empty() {
                    self.diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                        diagnostic_id: DiagnosticId::ThrowsContractViolation,
                        message: format!(
                            "Host-bound builtin `{}` may only declare `throws` using builtin error types and function generic vars; invalid entries: {}",
                            function.name,
                            invalid.join(", ")
                        ),
                        span: throws.span,
                    });
                }
            }
        }
    }

    pub(super) fn collect_invalid_builtin_throw_types(
        type_expr: &ast::TypeExpr,
        allowed_generic_params: &[Name],
        invalid: &mut Vec<String>,
    ) {
        match &type_expr.kind {
            ast::TypeExprKind::Path {
                path, generic_args, ..
            } => {
                // Allow `baml.errors.*`, `root.errors.*`, `baml.json.*`, and
                // BEP-066's `reflect.errors.*` (fully qualified).
                // `baml.json.ParseError` / `baml.json.DecodeError` /
                // `baml.json.SerializationError` are stdlib error types just like
                // `baml.errors.*` ones; they need the same exemption.
                let is_core_builtin_error = path.len() >= 3
                    && (path[0].as_str() == "baml" || path[0].as_str() == "root")
                    && (path[1].as_str() == "errors" || path[1].as_str() == "json");
                let is_reflection_error = path.len() >= 3
                    && path[0].as_str() == "reflect"
                    && path[1].as_str() == "errors";
                let is_builtin_error = is_core_builtin_error || is_reflection_error;
                // Allow single-segment class names (e.g. `ParseError`) in
                // builtin files — the class is resolvable in the current namespace
                // and TIR will type-check it.  This allows builtin functions to
                // declare `throws` for classes defined in the same stdlib namespace
                // without requiring the full `baml.json.ParseError` path.
                let is_builtin_class_ref = path.len() == 1
                    && generic_args.is_empty()
                    && path[0]
                        .as_str()
                        .chars()
                        .next()
                        .is_some_and(char::is_uppercase);
                let is_allowed_generic = path.len() == 1
                    && generic_args.is_empty()
                    && !is_builtin_class_ref
                    && allowed_generic_params.iter().any(|name| name == &path[0]);
                // A projection off one of the function's own generic params —
                // e.g. `T.Error` for `<T extends Iface>`, which parses as a
                // dotted path at this phase. The concrete error is the
                // implementor's associated type, resolved at the call site; the
                // host fn just propagates whatever the dispatched method throws
                // (the declared `throws` is erased for builtins). Lets a builtin
                // declare `throws T.Error` instead of an unconstrained error
                // param that call sites cannot pin.
                let is_generic_param_projection = path.len() >= 2
                    && generic_args.is_empty()
                    && allowed_generic_params.iter().any(|name| name == &path[0]);
                if !is_builtin_error
                    && !is_builtin_class_ref
                    && !is_allowed_generic
                    && !is_generic_param_projection
                {
                    invalid.push(Self::render_type_expr(type_expr));
                }
            }
            ast::TypeExprKind::Union { variants, .. } => {
                for ty in variants {
                    Self::collect_invalid_builtin_throw_types(ty, allowed_generic_params, invalid);
                }
            }
            // A projection off one of the function's own generic params — e.g.
            // `T.Error` for `<T extends Iface>`. The concrete error is the
            // implementor's associated type, resolved at the call site; the host
            // fn just propagates whatever the dispatched method throws (the
            // declared `throws` is erased for builtins), so this is sound. Lets a
            // builtin declare `throws T.Error` rather than an unconstrained error
            // param that call sites cannot pin.
            ast::TypeExprKind::AssociatedTypeProjection { base, .. }
                if matches!(
                    &base.kind,
                    ast::TypeExprKind::Path { path, generic_args, .. }
                        if generic_args.is_empty()
                            && path.len() == 1
                            && allowed_generic_params.iter().any(|name| name == &path[0])
                ) => {}
            // `throws never` and `throws unknown` are the two explicit effect
            // bounds and are both valid for host-bound functions. The latter
            // is needed by continuations that execute user bytecode.
            ast::TypeExprKind::Never | ast::TypeExprKind::Unknown => {}
            _ => invalid.push(Self::render_type_expr(type_expr)),
        }
    }

    pub(super) fn render_type_expr(type_expr: &ast::TypeExpr) -> String {
        match &type_expr.kind {
            ast::TypeExprKind::Path { path, .. } => {
                path.iter().map(Name::as_str).collect::<Vec<_>>().join(".")
            }
            ast::TypeExprKind::AssociatedTypeProjection { .. } => type_expr.to_string(),
            ast::TypeExprKind::Int => "int".to_string(),
            ast::TypeExprKind::Bigint => "bigint".to_string(),
            ast::TypeExprKind::Float => "float".to_string(),
            ast::TypeExprKind::String => "string".to_string(),
            ast::TypeExprKind::Bool => "bool".to_string(),
            ast::TypeExprKind::Null => "null".to_string(),
            ast::TypeExprKind::Never => "never".to_string(),
            ast::TypeExprKind::Uint8Array => "uint8array".to_string(),
            ast::TypeExprKind::Optional { inner, .. } => {
                format!("{}?", Self::render_type_expr(inner))
            }
            ast::TypeExprKind::List { inner, .. } => format!("{}[]", Self::render_type_expr(inner)),
            ast::TypeExprKind::Map { key, value, .. } => format!(
                "map<{}, {}>",
                Self::render_type_expr(key),
                Self::render_type_expr(value)
            ),
            ast::TypeExprKind::Union { variants, .. } => variants
                .iter()
                .map(Self::render_type_expr)
                .collect::<Vec<_>>()
                .join(" | "),
            ast::TypeExprKind::Tuple { elements } => {
                let trailing = if elements.len() == 1 { "," } else { "" };
                format!(
                    "({}{trailing})",
                    elements
                        .iter()
                        .map(Self::render_type_expr)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
            ast::TypeExprKind::Literal { value, .. } => value.to_string(),
            ast::TypeExprKind::Function {
                params,
                ret,
                throws,
                ..
            } => {
                let throws = throws
                    .as_deref()
                    .map(Self::render_type_expr)
                    .map(|throws| format!(" throws {throws}"))
                    .unwrap_or_default();
                format!(
                    "({}) -> {}{}",
                    params
                        .iter()
                        .map(|param| match &param.name {
                            Some(name) => {
                                format!("{}: {}", name, Self::render_type_expr(&param.ty))
                            }
                            None => Self::render_type_expr(&param.ty),
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                    Self::render_type_expr(ret),
                    throws
                )
            }
            ast::TypeExprKind::Unknown => "unknown".to_string(),
            ast::TypeExprKind::Type => "reflect.Type".to_string(),
            ast::TypeExprKind::Error => "<error>".to_string(),
            ast::TypeExprKind::Missing => "<unknown>".to_string(),
            ast::TypeExprKind::Infer => "_".to_string(),
        }
    }
}
