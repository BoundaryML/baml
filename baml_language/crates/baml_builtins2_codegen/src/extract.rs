//! Extract the `rust function`s of the compiler2 `.baml` stdlib files.
//!
//! Iterates `baml_builtins2::ALL`, parses each file through the compiler2
//! front-end (lex → parse → lower), and collects every function whose body is
//! `FunctionBodyDef::Builtin(BuiltinKind::Vm)` or `BuiltinKind::Io` into a
//! `NativeBuiltin` record. The `//rust:` directives a rust function declares
//! travel on the lowered function as [`baml_compiler2_ast::ast::RustDirectives`].

use baml_base::FileId;
use baml_compiler_diagnostics::typed_parse_error_diagnostic;
use baml_compiler2_ast::ast::{
    BuiltinKind, ClassDef, FunctionBodyDef, FunctionDef, Item, RustDirective, TypeExpr,
    TypeExprKind,
};

use crate::types::{
    BamlType, BuiltinPipeline, NativeBuiltin, NativeClassBody, NativeClassDef, NativeClassField,
    NativeEnum, Param, Receiver, ReceiverType, VmUsage,
};

/// Convert a byte offset in source text to a 1-based `(line, column)` pair.
fn offset_to_line_col(source: &str, offset: u32) -> (usize, usize) {
    let offset = (offset as usize).min(source.len());
    let prefix = &source[..offset];
    let line = prefix.matches('\n').count() + 1;
    let col = offset - prefix.rfind('\n').map_or(0, |p| p + 1) + 1;
    (line, col)
}

/// Returned when a builtin `.baml` file has parse errors or HIR lowering diagnostics.
pub struct ExtractNativeBuiltinsError {
    message: String,
}

impl std::fmt::Debug for ExtractNativeBuiltinsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::fmt::Display for ExtractNativeBuiltinsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExtractNativeBuiltinsError {}

/// Stdlib packages outside `baml` that also declare IO `rust function`
/// sys-ops, and so contribute to the generated IO dispatch surface (`SysOp`,
/// the `IoNamespace*` traits, `RuntimeIo`).
///
/// Scanning is deliberately narrow: only the files that declare an IO rust
/// function ([`declares_io_builtin`]) are kept, and only their IO builtins
/// and class defs. A package's VM rust functions keep coming from its own
/// per-package extraction (`extract_native_builtins_for`, used by `bex_vm`'s
/// build script), so nothing else about these packages is dragged into the
/// IO codegen.
const EXTRA_IO_PACKAGES: &[&str] = &["ai", "reflect"];

/// Whether `items` declare a rust function that lowers to an IO builtin
/// (`//rust:async` without `//rust:allow_object_writes`), at the top level or in a class.
fn declares_io_builtin(items: &[Item]) -> bool {
    let is_io = |f: &FunctionDef| matches!(f.body, Some(FunctionBodyDef::Builtin(BuiltinKind::Io)));
    items.iter().any(|item| match item {
        Item::Function(f) => is_io(f),
        Item::Class(c) => c.methods.iter().any(is_io),
        _ => false,
    })
}

/// Parse, lower, and extract every `rust function` from the `.baml` stdlib.
///
/// Returns `(vm_builtins, io_builtins, class_defs)`:
/// - `vm_builtins`: VM rust functions of the `baml` package (run inline in
///   the VM)
/// - `io_builtins`: IO rust functions (async, dispatched via engine) of the
///   `baml` package plus `EXTRA_IO_PACKAGES`
/// - `class_defs`: `baml`-package class definitions with fields (for view/owned
///   struct generation)
///
/// Fails with [`ExtractNativeBuiltinsError`] if any file has parse errors or non-empty HIR
/// diagnostics (so codegen never runs on a silently broken stdlib).
#[allow(clippy::type_complexity)]
pub fn extract_native_builtins()
-> Result<(Vec<NativeBuiltin>, Vec<NativeBuiltin>, Vec<NativeClassDef>), ExtractNativeBuiltinsError>
{
    let (vm_builtins, mut io_builtins, mut class_defs) =
        extract_native_builtins_for(baml_builtins2::PACKAGE_BAML)?;
    for package in EXTRA_IO_PACKAGES {
        let (_vm, extra_io, extra_classes) =
            extract_scoped(package, |_, items| declares_io_builtin(items))?;
        io_builtins.extend(extra_io);
        // Classes declared alongside extra-package IO builtins (e.g. the
        // `ai.Context` render-context surface) participate in owned/view
        // struct generation so receiver methods and typed returns marshal
        // through generated structs, exactly like `baml`-package classes.
        // `filter_io_class_defs` still drops anything in a namespace without
        // IO builtins, and `sys_op_variant_name` keys are package-qualified,
        // so this cannot collide with `baml` names.
        class_defs.extend(extra_classes);
    }
    Ok((vm_builtins, io_builtins, class_defs))
}

/// [`extract_native_builtins`] scoped to one stdlib package, so each package
/// with Rust-implemented builtins gets its own generated dispatch surface.
#[allow(clippy::type_complexity)]
pub fn extract_native_builtins_for(
    package: &str,
) -> Result<(Vec<NativeBuiltin>, Vec<NativeBuiltin>, Vec<NativeClassDef>), ExtractNativeBuiltinsError>
{
    extract_scoped(package, |_, _| true)
}

/// [`extract_native_builtins_for`] restricted to the package's files matching
/// `keep_file`.
#[allow(clippy::type_complexity)]
fn extract_scoped(
    package: &str,
    keep_file: impl Fn(&baml_builtins2::BuiltinFile, &[Item]) -> bool,
) -> Result<(Vec<NativeBuiltin>, Vec<NativeBuiltin>, Vec<NativeClassDef>), ExtractNativeBuiltinsError>
{
    let mut vm_builtins = Vec::new();
    let mut io_builtins = Vec::new();
    let mut class_defs = Vec::new();
    let mut enums = PackageEnums::new();
    let mut diagnostic_lines: Vec<String> = Vec::new();

    // Every file of the package is read for the enums it declares, which a
    // kept file's signatures may name; only a kept file's builtins and
    // classes are extracted.
    for builtin_file in baml_builtins2::ALL.iter().filter(|f| f.package == package) {
        let path = builtin_file.virtual_path();
        // Real filesystem path for diagnostic messages (clickable in editors).
        let diag_path = format!(
            "{}/{}/{}",
            baml_builtins2::BAML_STD_DIR,
            builtin_file.package,
            builtin_file.relative_path
        );
        let parsed = baml_parser::parse(builtin_file.contents);
        for e in &parsed.errors {
            let d = typed_parse_error_diagnostic(e, FileId::new(0));
            let location = d
                .primary_span()
                .map(|span| {
                    let (line, col) =
                        offset_to_line_col(builtin_file.contents, span.range.start().into());
                    format!("{diag_path}:{line}:{col}")
                })
                .unwrap_or_else(|| diag_path.clone());
            diagnostic_lines.push(format!("  {location}: [{}] {}", d.id.code(), d.message));
        }
        if !parsed.errors.is_empty() {
            continue;
        }

        // Lower the tree to AST items.
        let (items, diags, _) =
            baml_compiler2_ast::lower_tree::lower_file_with_stdlib(&parsed.tree, None, None, true);
        for ld in &diags {
            let d = ld.to_diagnostic(FileId::new(0));
            let location = d
                .primary_span()
                .map(|span| {
                    let (line, col) =
                        offset_to_line_col(builtin_file.contents, span.range.start().into());
                    format!("{diag_path}:{line}:{col}")
                })
                .unwrap_or_else(|| diag_path.clone());
            diagnostic_lines.push(format!("  {location}: [{}] {}", d.id.code(), d.message));
        }
        if !diags.is_empty() {
            continue;
        }

        // Build the namespace prefix from the file's package and path-derived namespace.
        // e.g. package="baml", path=["sys"] → "baml.sys"
        //      package="baml", path=[]       → "baml"
        let namespace_prefix = builtin_file
            .namespace_path()
            .iter()
            .fold(builtin_file.package.to_string(), |path, name| {
                format!("{path}.{name}")
            });

        for item in &items {
            if let Item::Enum(enum_def) = item {
                let path = format!("{namespace_prefix}.{}", enum_def.name);
                let variants = enum_def
                    .variants
                    .iter()
                    .map(|variant| variant.name.to_string())
                    .collect();
                enums.insert(path.clone(), NativeEnum { path, variants });
            }
        }
        if !keep_file(builtin_file, &items) {
            continue;
        }
        for item in &items {
            match item {
                Item::Class(class_def) => {
                    extract_from_class(
                        class_def,
                        &namespace_prefix,
                        &path,
                        &mut vm_builtins,
                        &mut io_builtins,
                    );
                    if let Some(class_def_record) =
                        extract_class_fields(class_def, &namespace_prefix, &path)
                    {
                        class_defs.push(class_def_record);
                    }
                }
                Item::Function(func_def) => {
                    extract_from_free_function(
                        func_def,
                        &namespace_prefix,
                        &path,
                        &mut vm_builtins,
                        &mut io_builtins,
                    );
                }
                _ => {}
            }
        }
    }

    if !diagnostic_lines.is_empty() {
        return Err(ExtractNativeBuiltinsError {
            message: format!(
                "extract_native_builtins failed (fix stdlib .baml sources):\n{}",
                diagnostic_lines.join("\n")
            ),
        });
    }

    for builtin in vm_builtins.iter_mut().chain(io_builtins.iter_mut()) {
        let scope = if builtin.namespace.is_empty() {
            package.to_string()
        } else {
            format!("{package}.{}", builtin.namespace)
        };
        for param in &mut builtin.params {
            resolve_enums(&mut param.ty, package, &scope, &enums);
        }
        resolve_enums(&mut builtin.return_type, package, &scope, &enums);
    }
    for class_def in &mut class_defs {
        if let NativeClassBody::Fields(fields) = &mut class_def.body {
            for field in fields {
                resolve_enums(
                    &mut field.field_type,
                    package,
                    &class_def.namespace_prefix,
                    &enums,
                );
            }
        }
    }

    Ok((vm_builtins, io_builtins, class_defs))
}

/// Every enum a package declares, by its dotted path.
type PackageEnums = std::collections::BTreeMap<String, NativeEnum>;

/// Turn each path in `ty` that names one of the package's `enums` into that
/// enum. `scope` is the dotted namespace the type is written in.
fn resolve_enums(ty: &mut BamlType, package: &str, scope: &str, enums: &PackageEnums) {
    match ty {
        BamlType::Named(written) => {
            if let Some(enm) = enums.get(&written_path(written, package, scope)) {
                *ty = BamlType::Enum(enm.clone());
            }
        }
        BamlType::Optional(inner) | BamlType::List(inner) => {
            resolve_enums(inner, package, scope, enums);
        }
        BamlType::Map(key, value) => {
            resolve_enums(key, package, scope, enums);
            resolve_enums(value, package, scope, enums);
        }
        BamlType::Union(members) | BamlType::Tuple(members) => {
            for member in members {
                resolve_enums(member, package, scope, enums);
            }
        }
        BamlType::String
        | BamlType::Int
        | BamlType::Bigint
        | BamlType::Float
        | BamlType::Bool
        | BamlType::Null
        | BamlType::Generic(_)
        | BamlType::Uint8Array
        | BamlType::Enum(_)
        | BamlType::StringLiteral(_) => {}
    }
}

/// The dotted path a type path written in `scope` names: a written `root.`
/// is the package, and a bare name is in `scope`.
pub(crate) fn written_path(written: &str, package: &str, scope: &str) -> String {
    if let Some(rest) = written.strip_prefix("root.") {
        format!("{package}.{rest}")
    } else if written.contains('.') {
        written.to_string()
    } else {
        format!("{scope}.{written}")
    }
}

/// Extract the `rust function` methods of a class definition.
fn extract_from_class(
    class_def: &ClassDef,
    namespace_prefix: &str,
    source_file: &str,
    vm_builtins: &mut Vec<NativeBuiltin>,
    io_builtins: &mut Vec<NativeBuiltin>,
) {
    let class_name = class_def.name.as_str();
    let class_generics: Vec<String> = class_def
        .generic_params
        .iter()
        .map(|param| param.name.as_str().to_string())
        .collect();

    for method in &class_def.methods {
        let class_segment = class_name.to_string();
        let path = format!(
            "{namespace_prefix}.{class_segment}.{}",
            method.name.as_str()
        );
        let Some((pipeline, vm_usage, may_yield)) = extract_builtin_binding(method, &path) else {
            continue;
        };

        // Merge class generics with method-level generics.
        let method_generics: Vec<String> = method
            .generic_params
            .iter()
            .map(|param| param.name.as_str().to_string())
            .collect();
        let mut all_generics = class_generics.clone();
        for g in &method_generics {
            if !all_generics.contains(g) {
                all_generics.push(g.clone());
            }
        }

        let fn_name = path_to_fn_name(&path);

        let has_self = method
            .params
            .first()
            .map(|p| p.name.as_str() == "self")
            .unwrap_or(false);

        let throws = extract_throws(method);

        // Always set receiver for class methods — even static methods (no `self`)
        // need it for dispatch routing. The runtime path is
        // "sap._ParseCache._new" which dispatches via class name.
        let receiver_type = if has_self {
            ReceiverType::RefSelf
        } else {
            ReceiverType::Static
        };
        let receiver = Some(Receiver {
            class_name: class_name.to_string(),
            // The prefix's first segment is the PACKAGE (`baml.media`,
            // `reflect.array`); the receiver namespace is everything after it.
            namespace: namespace_prefix
                .split_once('.')
                .map_or("", |(_, namespaces)| namespaces)
                .to_string(),
            instance_backed: class_is_instance_backed(class_def, namespace_prefix),
            rust_type: rust_type_of(class_def, namespace_prefix),
            class_generics: class_generics.clone(),
            receiver_type,
            builtin: package_of(namespace_prefix) == baml_builtins2::PACKAGE_BAML,
        });
        let params = if has_self {
            extract_params_skip_self(method, &all_generics)
        } else {
            method
                .params
                .iter()
                .map(|p| Param {
                    name: p.name.as_str().to_string(),
                    ty: p
                        .type_expr
                        .as_ref()
                        .map(|te| type_expr_to_baml_type(te, &all_generics))
                        .unwrap_or(BamlType::Named("unknown".to_string())),
                })
                .collect()
        };

        let return_type = method
            .return_type
            .as_ref()
            .map(|te| type_expr_to_baml_type(te, &all_generics))
            .unwrap_or(BamlType::Null);

        let builtin = NativeBuiltin {
            path,
            namespace: namespace_only(namespace_prefix),
            class_segment: Some(class_segment),
            fn_name,
            params,
            return_type,
            generics: all_generics,
            receiver,
            vm_usage,
            may_yield,
            pipeline,
            throws,
            source_file: source_file.to_string(),
        };

        match pipeline {
            BuiltinPipeline::Vm => vm_builtins.push(builtin),
            BuiltinPipeline::Io => io_builtins.push(builtin),
        }
    }
}

/// Whether `class_def`'s values are instances with a generated `view::` struct:
/// an `Object::Instance` of its fields, or the `Object::RustInstance` of a
/// `rust class`. The `baml` package's classes that keep dedicated
/// `Object` variants (Array, Map, String, `Uint8Array`) are not, and neither
/// are field-less untagged classes (pure namespace markers, method-only
/// classes). The ONE rule behind [`extract_class_fields`] and every receiver
/// built for the class, so a receiver can never promise a view struct that was
/// not generated.
fn class_is_instance_backed(class_def: &ClassDef, namespace_prefix: &str) -> bool {
    let dedicated_variant = package_of(namespace_prefix) == baml_builtins2::PACKAGE_BAML
        && matches!(
            class_def.name.as_str(),
            "Array" | "Map" | "String" | "Uint8Array"
        );
    !dedicated_variant && (!class_def.fields.is_empty() || class_def.is_rust)
}

/// The kind of Rust state of `class_def` if it is a `rust class`, looked up
/// by its path.
fn rust_type_of(
    class_def: &ClassDef,
    namespace_prefix: &str,
) -> Option<baml_base::RustPayloadKind> {
    class_def.is_rust.then(|| {
        baml_base::RustPayloadKind::of_class(&format!(
            "{namespace_prefix}.{}",
            class_def.name.as_str()
        ))
    })
}

/// Extract field definitions from a class, producing a `NativeClassDef`.
///
/// Returns `None` for classes that are not instance-backed
/// ([`class_is_instance_backed`]).
fn extract_class_fields(
    class_def: &ClassDef,
    namespace_prefix: &str,
    source_file: &str,
) -> Option<NativeClassDef> {
    let class_name = class_def.name.as_str();

    if !class_is_instance_backed(class_def, namespace_prefix) {
        return None;
    }

    let generic_params: Vec<String> = class_def
        .generic_params
        .iter()
        .map(|param| param.name.as_str().to_string())
        .collect();

    let body = match rust_type_of(class_def, namespace_prefix) {
        Some(kind) => {
            assert!(
                class_def.fields.is_empty(),
                "`rust class` `{class_name}` declares fields"
            );
            NativeClassBody::RustType(kind)
        }
        None => NativeClassBody::Fields(
            class_def
                .fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    let field_type = type_expr_to_baml_type(&field.type_expr, &generic_params);
                    NativeClassField {
                        name: field.name.as_str().to_string(),
                        field_type,
                        index,
                    }
                })
                .collect(),
        ),
    };

    Some(NativeClassDef {
        name: class_name.to_string(),
        namespace_prefix: namespace_prefix.to_string(),
        generic_params,
        body,
        source_file: source_file.to_string(),
    })
}

/// Extract a `rust function` or IO `rust function` free function (not inside a class).
fn extract_from_free_function(
    func_def: &FunctionDef,
    namespace_prefix: &str,
    source_file: &str,
    vm_builtins: &mut Vec<NativeBuiltin>,
    io_builtins: &mut Vec<NativeBuiltin>,
) {
    let path = format!("{namespace_prefix}.{}", func_def.name.as_str());
    let Some((pipeline, vm_usage, may_yield)) = extract_builtin_binding(func_def, &path) else {
        return;
    };

    let generics: Vec<String> = func_def
        .generic_params
        .iter()
        .map(|param| param.name.as_str().to_string())
        .collect();

    let fn_name = path_to_fn_name(&path);

    let throws = extract_throws(func_def);

    let params: Vec<Param> = func_def
        .params
        .iter()
        .map(|p| Param {
            name: p.name.as_str().to_string(),
            ty: p
                .type_expr
                .as_ref()
                .map(|te| type_expr_to_baml_type(te, &generics))
                .unwrap_or(BamlType::Named("unknown".to_string())),
        })
        .collect();

    let return_type = func_def
        .return_type
        .as_ref()
        .map(|te| type_expr_to_baml_type(te, &generics))
        .unwrap_or(BamlType::Null);

    let builtin = NativeBuiltin {
        path,
        namespace: namespace_only(namespace_prefix),
        class_segment: None,
        fn_name,
        params,
        return_type,
        generics,
        receiver: None,
        vm_usage,
        may_yield,
        pipeline,
        throws,
        source_file: source_file.to_string(),
    };

    match pipeline {
        BuiltinPipeline::Vm => vm_builtins.push(builtin),
        BuiltinPipeline::Io => io_builtins.push(builtin),
    }
}

/// The pipeline, VM usage, and yield capability of a native stdlib function.
///
/// Covers both `rust function` declarations and `//baml:trust_me_bro` stdlib
/// functions that lower via `HeapOp` on Cranelift while keeping legacy
/// `bex_vm` / `sys_ops` trait generation byte-for-byte identical.
fn extract_builtin_binding(
    func: &FunctionDef,
    path: &str,
) -> Option<(BuiltinPipeline, VmUsage, bool)> {
    match &func.body {
        Some(FunctionBodyDef::Builtin(BuiltinKind::Vm)) => {
            let (vm_usage, may_yield) = rust_binding(func);
            Some((BuiltinPipeline::Vm, vm_usage, may_yield))
        }
        Some(FunctionBodyDef::Builtin(BuiltinKind::Io)) => {
            let (vm_usage, may_yield) = rust_binding(func);
            Some((BuiltinPipeline::Io, vm_usage, may_yield))
        }
        _ if func.trust_me_bro.is_some() => legacy_trust_me_bro_binding(path),
        _ => None,
    }
}

/// DELETE WHEN `bex_vm` IS REMOVED (along with the rest of `baml_builtins2_codegen`).
///
/// Legacy `bex_vm` / `sys_ops` binding metadata for stdlib functions migrated
/// from `rust function` to `//baml:trust_me_bro` inline MIR heap ops.
fn legacy_trust_me_bro_binding(path: &str) -> Option<(BuiltinPipeline, VmUsage, bool)> {
    match path {
        // Legacy IO sys-ops (`//rust:async` without `//rust:allow_object_writes`).
        "baml.future._task_report"
        | "baml.future._task_stack"
        | "baml.host._call_host_value"
        | "baml.sync._wait"
        | "baml.sync._wait_permit"
        | "baml.sys._sleep"
        | "baml.sys.collect_garbage" => Some((BuiltinPipeline::Io, VmUsage::None, false)),

        // Legacy VM natives with `//rust:allow_object_writes` + `//rust:async` (`may_yield = true`).
        "baml.Array.join"
        | "baml.Map.has"
        | "baml.Map.set"
        | "baml.Map.get"
        | "baml.Map.index"
        | "baml.Map.delete"
        | "baml.Map.get_or_insert"
        | "baml._to_string_default"
        | "baml._to_json_default"
        | "baml._from_json_structural_default"
        | "baml._equals_structural_default"
        | "baml._compare_structural_default"
        | "baml._hash_structural_default"
        | "baml._rust_sort"
        | "baml.future.__await_any"
        | "baml.json._decode"
        | "baml.json._stringify"
        | "baml.json._from"
        | "baml.json._to"
        | "baml.ops.equals_equals"
        | "baml.ops.__dispatch_binary" => Some((BuiltinPipeline::Vm, VmUsage::MutRef, true)),

        // Legacy VM natives with `//rust:allow_object_writes` (`may_yield = false`).
        "baml.Array.push"
        | "baml.Array.pop"
        | "baml.Array.remove_at"
        | "baml.Array.clear"
        | "baml.Array.insert"
        | "baml.Array.splice"
        | "baml.Map.clear"
        | "baml.Uint8Array.sort"
        | "baml._to_string_primitive"
        | "baml._cleanup_begin"
        | "baml.deep_copy"
        | "baml._is_primitive_array"
        | "baml.errors.Context._to_string_impl"
        | "baml.errors.StackTrace._to_string_impl"
        | "baml.errors.UnknownError._preserve_context"
        | "baml.future.Future.state"
        | "baml.spawn.CancelToken.new"
        | "baml.spawn.CancelToken.any"
        | "baml.spawn.CancelToken.cancel"
        | "baml.spawn.CancelToken.is_cancelled"
        | "baml.sync._held"
        | "baml.sync._enter"
        | "baml.sync._exit"
        | "baml.sync.Semaphore.new"
        | "baml.sync.Semaphore.capacity"
        | "baml.sync.Semaphore.active_count"
        | "baml.sync.Semaphore.queued_count"
        | "baml.sync.Semaphore._admit"
        | "baml.sync.Permit.release"
        | "baml.sync._admitted"
        | "baml.Map._entries" => Some((BuiltinPipeline::Vm, VmUsage::MutRef, false)),

        // Legacy VM natives without directives (`VmUsage::None`, `may_yield = false`).
        "baml.Array.at"
        | "baml.Array.filled"
        | "baml.Array.concat"
        | "baml.Array.reverse"
        | "baml.Array.slice"
        | "baml.Map._entry_at"
        | "baml.future.Future.cancel"
        | "baml.future.Future._id"
        | "baml.String.length"
        | "baml.String.byte_length"
        | "baml.String.chars"
        | "baml.String.slice"
        | "baml.String.to_utf8"
        | "baml.String.from_utf8"
        | "baml.Uint8Array.concat"
        | "baml.Uint8Array.slice"
        | "baml.Uint8Array.zeroes"
        | "baml.Uint8Array._to_string_impl" => Some((BuiltinPipeline::Vm, VmUsage::None, false)),

        _ => None,
    }
}

/// How a `rust function`'s glue reaches the VM, from its `//rust:`
/// directives: `//rust:allow_object_writes` takes the VM mutably, and `//rust:allow_object_writes` with
/// `//rust:async` may yield to it.
fn rust_binding(func: &FunctionDef) -> (VmUsage, bool) {
    let gc = func.directives.has(RustDirective::ObjectWrites);
    let vm_usage = if gc { VmUsage::MutRef } else { VmUsage::None };
    (vm_usage, gc && func.directives.has(RustDirective::Async))
}

/// Extract error categories from the `throws` clause of an IO function.
///
/// The `throws` field is `Option<SpannedTypeExpr>`. For a single error like
/// `throws root.errors.Io`, it's `TypeExprKind::Path(["root", "errors", "Io"])`.
/// For multiple errors like `throws root.errors.Io | root.errors.Timeout`,
/// it's `TypeExprKind::Union([Path(...), Path(...)])`.
/// The error categories of a builtin's `throws` clause: none for
/// `throws never` (the `Never` type yields no categories) or for an omitted
/// clause, which on a rust function means `throws never`.
fn extract_throws(func: &FunctionDef) -> Vec<String> {
    func.throws
        .as_ref()
        .map_or_else(Vec::new, extract_throw_categories)
}

#[allow(clippy::redundant_closure_for_method_calls)]
fn extract_throw_categories(ty: &TypeExpr) -> Vec<String> {
    match &ty.kind {
        TypeExprKind::Path {
            path: type_path, ..
        } => {
            let path: Vec<&str> = type_path.iter().map(|s| s.as_str()).collect();
            if path.len() >= 3 && (path[0] == "baml" || path[0] == "root") && path[1] == "errors" {
                vec![path[2..].join(".")]
            } else {
                vec![
                    type_path
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join("."),
                ]
            }
        }
        TypeExprKind::Union { variants, .. } => {
            variants.iter().flat_map(extract_throw_categories).collect()
        }
        _ => vec![],
    }
}

/// The package of a `{package}` or `{package}.{ns…}` prefix: the stdlib
/// package's fixed name, which a native key spells a written `root.` as.
fn package_of(namespace_prefix: &str) -> &str {
    namespace_prefix
        .split_once('.')
        .map_or(namespace_prefix, |(package, _)| package)
}

/// The namespace-only part of a `{package}` or `{package}.{ns…}` prefix.
fn namespace_only(namespace_prefix: &str) -> String {
    let ns = namespace_prefix
        .split_once('.')
        .map_or(String::new(), |(_, rest)| rest.to_string());
    // The generated dispatch idents (`__dispatch_{ns}`, `IoNamespace{Ns}`)
    // take the namespace as one identifier segment; a NESTED namespace
    // would reach `format_ident!` as a dotted string and panic
    // inscrutably inside syn. Fail here with the actual reason instead.
    assert!(
        !ns.contains('.'),
        "nested builtin namespace `{ns}` is unsupported by the sys-op ident scheme"
    );
    ns
}

/// Convert a dotted path to a Rust function name.
///
/// Examples:
/// - `"baml.Array.length"` → `"baml_array_length"`
/// - `"baml.deep_copy"` → `"baml_deep_copy"`
/// - `"baml.sys.argv"` → `"baml_sys_argv"`
/// - `"baml.media.Pdf.url"` → `"baml_media_pdf_url"`
fn path_to_fn_name(path: &str) -> String {
    // `$` appears in impl-block method paths (`{iface}$for${Class}.method`)
    // and is not a valid identifier character.
    path.replace(['.', '$'], "_").to_lowercase()
}

/// Extract parameters from a method, skipping the first `self` parameter.
fn extract_params_skip_self(func: &FunctionDef, generics: &[String]) -> Vec<Param> {
    func.params
        .iter()
        .skip(1) // skip `self`
        .map(|p| Param {
            name: p.name.as_str().to_string(),
            ty: p
                .type_expr
                .as_ref()
                .map(|te| type_expr_to_baml_type(te, generics))
                .unwrap_or(BamlType::Named("unknown".to_string())),
        })
        .collect()
}

/// A union that is not `T?`: its members, a string literal member as itself.
fn union_type(variants: &[TypeExpr], member: &dyn Fn(&TypeExpr) -> BamlType) -> BamlType {
    BamlType::Union(
        variants
            .iter()
            .map(|variant| match &variant.kind {
                TypeExprKind::Literal {
                    value: baml_base::Literal::String(choice),
                } => BamlType::StringLiteral(choice.clone()),
                _ => member(variant),
            })
            .collect(),
    )
}

/// Convert a `TypeExpr` from the AST to a `BamlType`.
///
/// `generics` is the combined set of type parameter names in scope (class + method).
#[allow(clippy::redundant_closure_for_method_calls)]
fn type_expr_to_baml_type(ty: &TypeExpr, generics: &[String]) -> BamlType {
    match &ty.kind {
        TypeExprKind::Int => BamlType::Int,
        TypeExprKind::Bigint => BamlType::Bigint,
        TypeExprKind::Float => BamlType::Float,
        TypeExprKind::String => BamlType::String,
        TypeExprKind::Bool => BamlType::Bool,
        TypeExprKind::Null => BamlType::Null,
        TypeExprKind::Never => BamlType::Null,

        TypeExprKind::Uint8Array => BamlType::Uint8Array,

        TypeExprKind::Optional { inner, .. } => {
            BamlType::Optional(Box::new(type_expr_to_baml_type(inner, generics)))
        }

        TypeExprKind::List { inner, .. } => {
            BamlType::List(Box::new(type_expr_to_baml_type(inner, generics)))
        }

        TypeExprKind::ReadOnly { inner } => type_expr_to_baml_type(inner, generics),

        TypeExprKind::Map { key, value, .. } => BamlType::Map(
            Box::new(type_expr_to_baml_type(key, generics)),
            Box::new(type_expr_to_baml_type(value, generics)),
        ),

        TypeExprKind::Path { path, .. } => {
            // Single-segment path may be a generic type param or a named type.
            if path.len() == 1 {
                let name = path[0].as_str();
                if generics.iter().any(|g| g == name) {
                    BamlType::Generic(name.to_string())
                } else {
                    BamlType::Named(name.to_string())
                }
            } else {
                // Multi-segment path (e.g. `baml.errors.Io`) — treat as Named.
                let name = path
                    .iter()
                    .map(baml_base::Name::as_str)
                    .collect::<Vec<_>>()
                    .join(".");
                BamlType::Named(name)
            }
        }

        TypeExprKind::Union { variants, .. } => {
            let non_null: Vec<_> = variants
                .iter()
                .filter(|v| !matches!(v.kind, TypeExprKind::Null))
                .collect();
            if non_null.len() == 1 && non_null.len() < variants.len() {
                BamlType::Optional(Box::new(type_expr_to_baml_type(non_null[0], generics)))
            } else {
                union_type(variants, &|member| type_expr_to_baml_type(member, generics))
            }
        }
        TypeExprKind::Literal { .. } => BamlType::Named("literal".to_string()),
        TypeExprKind::Function { .. } => BamlType::Named("function".to_string()),
        TypeExprKind::Tuple { elements, .. } => BamlType::Tuple(
            elements
                .iter()
                .map(|ty| type_expr_to_baml_type(ty, generics))
                .collect(),
        ),
        TypeExprKind::AssociatedTypeProjection { .. }
        | TypeExprKind::Unknown
        | TypeExprKind::Missing
        | TypeExprKind::Error
        | TypeExprKind::Infer => BamlType::Named("unknown".to_string()),
        TypeExprKind::Type => BamlType::Named("type".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build the expected `throws` categories for assertions. `throws(&[])`
    /// is `throws never`.
    fn throws(cats: &[&str]) -> Vec<String> {
        cats.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn test_extract_class_fields() {
        let (_vm, _io, class_defs) = extract_native_builtins().unwrap();

        let pdf = class_defs
            .iter()
            .find(|c| c.name == "Pdf")
            .expect("missing Pdf");
        assert_eq!(pdf.namespace_prefix, "baml.media");
        let fields = pdf.fields();
        assert_eq!(fields.len(), 5);
        assert_eq!(fields[0].name, "_url");
        assert_eq!(fields[0].index, 0);
        assert!(matches!(fields[0].field_type, BamlType::Optional(_)));

        assert!(
            class_defs.iter().any(|c| c.name == "Audio"),
            "missing Audio"
        );
        assert!(
            class_defs.iter().any(|c| c.name == "Video"),
            "missing Video"
        );
        assert!(
            class_defs.iter().any(|c| c.name == "Image"),
            "missing Image"
        );

        assert!(
            !class_defs.iter().any(|c| c.name == "Array"),
            "Array should be excluded"
        );
        assert!(
            !class_defs.iter().any(|c| c.name == "Map"),
            "Map should be excluded"
        );
        assert!(
            !class_defs.iter().any(|c| c.name == "String"),
            "String should be excluded"
        );

        // IO class fields
        let file = class_defs
            .iter()
            .find(|c| c.name == "File")
            .expect("missing File");
        assert_eq!(file.namespace_prefix, "baml.fs");
        assert!(matches!(
            file.body,
            NativeClassBody::RustType(baml_base::RustPayloadKind::File)
        ));

        let socket = class_defs
            .iter()
            .find(|c| c.name == "TcpStream")
            .expect("missing TcpStream");
        assert_eq!(socket.namespace_prefix, "baml.net");
        assert!(matches!(
            socket.body,
            NativeClassBody::RustType(baml_base::RustPayloadKind::TcpStream)
        ));

        // UDP datagram is a plain data class (payload + sender address).
        let datagram = class_defs
            .iter()
            .find(|c| c.name == "Datagram")
            .expect("missing Datagram");
        assert_eq!(datagram.namespace_prefix, "baml.net");
        assert_eq!(datagram.fields().len(), 2);
        assert_eq!(datagram.fields()[0].name, "data");
        assert!(matches!(
            datagram.fields()[0].field_type,
            BamlType::Uint8Array
        ));
        assert_eq!(datagram.fields()[1].name, "addr");
        assert!(matches!(datagram.fields()[1].field_type, BamlType::String));

        let response = class_defs
            .iter()
            .find(|c| c.name == "Response")
            .expect("missing Response");
        assert_eq!(response.namespace_prefix, "baml.http");
        assert_eq!(response.fields().len(), 4);
        assert_eq!(response.fields()[0].name, "status_code");
        assert!(matches!(response.fields()[0].field_type, BamlType::Int));
        assert_eq!(response.fields()[1].name, "headers");
        assert!(matches!(
            response.fields()[1].field_type,
            BamlType::Map(_, _)
        ));
        assert_eq!(response.fields()[2].name, "url");
        assert!(matches!(response.fields()[2].field_type, BamlType::String));
        assert_eq!(response.fields()[3].name, "_body");
        assert!(matches!(
            &response.fields()[3].field_type,
            BamlType::Named(name) if name == "_ResponseBody"
        ));

        let request = class_defs
            .iter()
            .find(|c| c.name == "Request")
            .expect("missing Request");
        assert_eq!(request.namespace_prefix, "baml.http");
        // method, url, headers, body, timeout, connect_timeout
        assert_eq!(request.fields().len(), 6);

        // Both `ai.Prompt` and `ai.OutputFormat` live in the ai package as
        // pure-BAML classes.
        let (_ai_vm, _ai_io, ai_class_defs) = extract_native_builtins_for("ai").unwrap();
        let prompt = ai_class_defs
            .iter()
            .find(|c| c.name == "Prompt")
            .expect("missing ai.Prompt");
        assert_eq!(prompt.namespace_prefix, "ai");
        assert_eq!(prompt.fields().len(), 1);
        assert_eq!(prompt.fields()[0].name, "_messages");

        let output_format = ai_class_defs
            .iter()
            .find(|c| c.name == "OutputFormat")
            .expect("missing ai.OutputFormat");
        assert_eq!(output_format.namespace_prefix, "ai");
        assert_eq!(output_format.fields().len(), 1);
        assert_eq!(output_format.fields()[0].name, "_content");
    }

    #[test]
    fn test_path_to_fn_name() {
        assert_eq!(path_to_fn_name("baml.Array.length"), "baml_array_length");
        assert_eq!(path_to_fn_name("baml.deep_copy"), "baml_deep_copy");
        assert_eq!(path_to_fn_name("baml.sys.argv"), "baml_sys_argv");
        assert_eq!(path_to_fn_name("baml.media.Pdf.url"), "baml_media_pdf_url");
        assert_eq!(path_to_fn_name("baml.Array.push"), "baml_array_push");
    }

    #[test]
    fn test_sys_op_variant_name() {
        let make = |path: &str| NativeBuiltin {
            path: path.to_string(),
            namespace: String::new(),
            class_segment: None,
            fn_name: String::new(),
            params: vec![],
            return_type: BamlType::Null,
            generics: vec![],
            receiver: None,
            vm_usage: VmUsage::None,
            may_yield: false,
            pipeline: BuiltinPipeline::Io,
            throws: Vec::new(),
            source_file: String::new(),
        };
        assert_eq!(make("baml.fs.open").sys_op_variant_name(), "BamlFsOpen");
        assert_eq!(
            make("baml.fs.File.read").sys_op_variant_name(),
            "BamlFsFileRead"
        );
        assert_eq!(make("baml.env.get").sys_op_variant_name(), "BamlEnvGet");
        assert_eq!(
            make("baml.http.fetch").sys_op_variant_name(),
            "BamlHttpFetch"
        );
        assert_eq!(make("baml.sys.panic").sys_op_variant_name(), "BamlSysPanic");
        assert_eq!(make("ai.Prompt.text").sys_op_variant_name(), "AiPromptText");
        assert_eq!(
            make("ai.internal.render_output_format").sys_op_variant_name(),
            "AiInternalRenderOutputFormat"
        );
    }

    #[test]
    fn test_extract_vm_builtins_unchanged() {
        let (vm_builtins, _io, _class_defs) = extract_native_builtins().unwrap();
        assert!(
            vm_builtins.len() >= 24,
            "Expected at least 24 VM builtins, got {}",
            vm_builtins.len()
        );

        // All VM builtins should have pipeline == Vm. They MAY declare a `throws`
        // clause (e.g. `Array.map<U, E>(... throws E)` carries `E` through, and
        // `Uint8Array.from_hex` throws `InvalidArgument`). Codegen consumes the
        // declared throws to decide whether the trait method returns a `Result`.
        for b in &vm_builtins {
            assert_eq!(b.pipeline, BuiltinPipeline::Vm, "{} should be Vm", b.path);
        }

        let array_reverse = vm_builtins
            .iter()
            .find(|b| b.path == "baml.Array.reverse")
            .expect("missing Array.reverse");
        assert_eq!(array_reverse.fn_name, "baml_array_reverse");
        assert!(array_reverse.receiver.is_some());
        assert_eq!(array_reverse.params.len(), 0);
        // Infallible builtin declares `throws never` -> `Some([])` (otherwise
        // codegen would wrap it in a spurious `Result`).
        assert_eq!(array_reverse.throws, throws(&[]));

        // Concrete-error throws: `Uint8Array.from_hex` rejects malformed input
        // with `InvalidArgument`. Pin this so a regression in throws extraction
        // (or in the .baml signature) trips this test instead of silently
        // dropping the `Result` wrapper from the generated trait method.
        let from_hex = vm_builtins
            .iter()
            .find(|b| b.path == "baml.Uint8Array.from_hex")
            .expect("missing Uint8Array.from_hex");
        assert_eq!(from_hex.throws, throws(&["InvalidArgument"]));

        let deep_copy = vm_builtins
            .iter()
            .find(|b| b.path == "baml.deep_copy")
            .expect("missing deep_copy");
        assert!(deep_copy.receiver.is_none());
        assert_eq!(deep_copy.generics, vec!["T"]);

        let array_push = vm_builtins
            .iter()
            .find(|b| b.path == "baml.Array.push")
            .expect("missing Array.push");
        assert_eq!(array_push.vm_usage, VmUsage::MutRef);

        // `String.char_count` is a BAML-bodied alias for `length`; the native
        // builtin behind both is `length`.
        let string_length = vm_builtins
            .iter()
            .find(|b| b.path == "baml.String.length")
            .expect("missing String.length");
        assert_eq!(string_length.fn_name, "baml_string_length");

        let regex_escape = vm_builtins
            .iter()
            .find(|b| b.path == "baml.regex.escape")
            .expect("missing baml.regex.escape");
        assert!(regex_escape.receiver.is_none());
        assert_eq!(regex_escape.params.len(), 1);
        assert!(matches!(regex_escape.params[0].ty, BamlType::String));

        assert_eq!(deep_copy.vm_usage, VmUsage::MutRef);

        // A free function pins `//rust:allow_object_writes` being read.
        let to_string_primitive = vm_builtins
            .iter()
            .find(|b| b.path == "baml._to_string_primitive")
            .expect("missing baml._to_string_primitive");
        assert_eq!(to_string_primitive.vm_usage, VmUsage::MutRef);

        assert_eq!(array_reverse.vm_usage, VmUsage::None);
        assert_eq!(regex_escape.vm_usage, VmUsage::None);

        let string_split = vm_builtins
            .iter()
            .find(|b| b.path == "baml.String.split")
            .expect("missing String.split");
        assert_eq!(string_split.vm_usage, VmUsage::None);
    }

    #[test]
    fn test_io_builtin_throws() {
        let (_vm, io_builtins, _class_defs) = extract_native_builtins().unwrap();

        let fs_open = io_builtins
            .iter()
            .find(|b| b.path == "baml.fs.open")
            .unwrap();
        assert_eq!(fs_open.throws, throws(&["Io", "InvalidArgument"]));

        // `connect`/`fetch` are now thin BAML wrappers that resolve the optional
        // `timeout` default; the underlying sys-ops are the `_`-prefixed forms.
        let net_connect = io_builtins
            .iter()
            .find(|b| b.path == "baml.net.TcpStream._connect")
            .unwrap();
        assert_eq!(net_connect.throws, throws(&["Io", "Timeout"]));

        let http_fetch = io_builtins
            .iter()
            .find(|b| b.path == "baml.http._fetch")
            .unwrap();
        assert_eq!(http_fetch.throws, throws(&["Io", "Timeout"]));
    }

    /// Schema-aligned parsing does no IO, so its 2 Rust helpers are sync VM natives.
    #[test]
    fn test_sap_parse_is_a_vm_builtin() {
        let (vm_builtins, io_builtins, _class_defs) = extract_native_builtins_for("sap").unwrap();

        assert!(io_builtins.is_empty());
        let jsonish_parse = vm_builtins
            .iter()
            .find(|b| b.path == "sap._jsonish_parse")
            .unwrap();
        assert!(jsonish_parse.throws.is_empty());
        let remove_accents = vm_builtins
            .iter()
            .find(|b| b.path == "sap._remove_accents")
            .unwrap();
        assert!(remove_accents.throws.is_empty());
    }

    /// Keys and glue names derive from the path by `.`/`$` → `_` +
    /// lowercase — the exact spelling the hand-written sys-op glue in
    /// `crates/sys_ops` must carry.
    #[test]
    fn path_to_fn_name_sanitizes_impl_block_segments() {
        assert_eq!(
            super::path_to_fn_name("baml.Array.length"),
            "baml_array_length"
        );
        assert_eq!(super::path_to_fn_name("baml.deep_copy"), "baml_deep_copy");
        assert_eq!(
            super::path_to_fn_name("baml.random.Rng$for$SystemRandom.random"),
            "baml_random_rng_for_systemrandom_random"
        );
        assert_eq!(
            super::path_to_fn_name("baml.fs.baml.io.Read$for$File.read"),
            "baml_fs_baml_io_read_for_file_read"
        );
    }

    #[test]
    fn namespace_only_strips_the_package() {
        assert_eq!(super::namespace_only("baml.fs"), "fs");
        assert_eq!(super::namespace_only("baml"), "");
        assert_eq!(super::namespace_only("ai.internal"), "internal");
    }

    /// Nested namespaces would reach `format_ident!` as dotted strings and
    /// panic inside syn; `namespace_only` refuses them with the reason.
    #[test]
    #[should_panic(expected = "nested builtin namespace")]
    fn namespace_only_rejects_nested_namespaces() {
        let _ = super::namespace_only("baml.sys.io");
    }
}
