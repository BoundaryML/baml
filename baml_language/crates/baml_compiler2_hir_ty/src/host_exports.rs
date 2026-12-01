//! What a host may call.
//!
//! A host (a generated SDK, a native library) calls a program's functions by
//! name. [`host_exports`] is the one answer to which functions those are and
//! whether their types can cross the boundary: the SDK symbol pool reads it,
//! and a backend reads it beside `baml_compiler2_mir`'s `runtime_signature` for the run-time
//! signature, which is not copied here.

use baml_base::{Name, SourceRoot};
use baml_compiler2_ast::{BuiltinKind, FunctionOrigin, is_injected_llm_param};
use baml_compiler2_hir::{
    body::{FunctionBody, function_body},
    compiler2_all_files, file_package,
    item_data::{
        class_data, file_classes, file_functions, file_impls, file_interfaces, function_data,
        function_llm_meta, impl_block_data, interface_data, method_interface_target,
    },
    loc::{ClassLoc, FunctionLoc},
};
use baml_type::{HostVerdict, Package, TypeName};

use crate::{facts::Facts, lower::function_signature, render::Viewpoint};

/// One function a host may call.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct HostExport<'db> {
    pub loc: FunctionLoc<'db>,
    /// The class whose method it is, for a static or instance method.
    pub class: Option<ClassLoc<'db>>,
    /// The name the program descriptor gives it: the package, namespace and
    /// name of its symbol-pool key, and a method's as its class's name, `.`,
    /// and the method name.
    pub fqn: String,
    /// Declared by the program's own package, not by a dependency (the
    /// standard library is a dependency).
    pub local: bool,
    /// The compiler injected its `client` and `on_event` parameters: it is an
    /// LLM function, or a `@stream` or `@build_request` companion.
    injects_llm_params: bool,
    pub verdict: HostVerdict,
}

/// What a host sees of one parameter of an export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostParam {
    /// The function's own: part of the host's call.
    Own,
    /// The `client` override the compiler injects. It is typed as an
    /// interface, a BAML-side detail no host language can represent, so it
    /// is never part of a host's call.
    InjectedClient,
    /// The `on_event` listener the compiler injects: part of the host's call,
    /// marked as injected.
    InjectedListener,
}

impl HostExport<'_> {
    /// What a host sees of the parameter called `name`.
    pub fn param(&self, name: &str) -> HostParam {
        if !(self.injects_llm_params && is_injected_llm_param(name)) {
            HostParam::Own
        } else if name == "client" {
            HostParam::InjectedClient
        } else {
            HostParam::InjectedListener
        }
    }
}

/// Every function a host of the program rooted at `root` may call, in file
/// order: each file's class methods, then its free functions. The standard
/// library's and every dependency's functions are included.
///
/// A host does not see:
/// - language-internal functions, auto-derived methods and internal free
///   functions (runtime plumbing such as `<Client>$new`);
/// - companions other than `@spec` and `@stream`, which stay callable inside
///   BAML through their own `@...` symbols;
/// - anything in `baml.sync` ([`host_has_no_operations`]);
/// - intrinsic builtins;
/// - interface methods and the methods of `implements` blocks.
///
/// An export whose types cannot cross is still listed, with a
/// [`HostVerdict::Withheld`] verdict.
#[salsa::tracked(returns(ref))]
pub fn host_exports(db: &dyn baml_compiler2_hir::Db, root: SourceRoot) -> Vec<HostExport<'_>> {
    let viewpoint = Viewpoint::user_facing(db, root);
    let mut exports = Vec::new();
    for file in compiler2_all_files(db) {
        let pkg_info = file_package::file_package(db, file);
        // The package of every pool key, by the rule `Viewpoint::wire_head`
        // applies: `Local` for the program's own package, by identity.
        let local = pkg_info.root == root;
        let pkg = if local {
            Package::Local
        } else {
            Package::Dep(viewpoint.display_label(pkg_info.root))
        };
        let ns_path = &pkg_info.namespace_path;
        let no_operations = host_has_no_operations(&pkg, ns_path);
        let qualified =
            |name: &Name| TypeName::qualified(pkg.clone(), ns_path.clone(), name.clone());

        // Class methods, interface methods (default and required alike) and
        // the methods of every `implements` block are functions of the file,
        // but none is callable as `<pkg>.<ns>.<name>`.
        let mut non_free_function_locs = std::collections::HashSet::new();

        for &class_loc in file_classes(db, file) {
            let class = class_data(db, class_loc);
            let class_fqn = qualified(&class.name).to_string();
            for &method_loc in &class.methods {
                non_free_function_locs.insert(method_loc);
                let method = function_data(db, method_loc);
                // Auto-derived methods (`to_json` / `from_json`) are
                // language-level plumbing, not API.
                if method.metadata.is_language_internal
                    || matches!(method.metadata.origin, FunctionOrigin::AutoDerive)
                    || hide_from_host_sdk(method.name.as_str())
                    || no_operations
                    || is_intrinsic(db, method_loc)
                {
                    continue;
                }
                // Interfaces are never emitted (host languages differ too
                // much on trait semantics), so a method that only satisfies
                // one has nothing to attach to. `class.methods` already
                // excludes them: an `implements`-block method is Impl-owned.
                debug_assert!(
                    method_interface_target(db, method_loc).is_none(),
                    "interface targets are recorded on impl-block methods, which never appear \
                     in `class.methods`",
                );
                let fqn = format!("{class_fqn}.{}", method.name.as_str());
                exports.push(host_export(
                    db,
                    method_loc,
                    Some(class_loc),
                    &method.name,
                    fqn,
                    local,
                ));
            }
        }
        for &iface_loc in file_interfaces(db, file) {
            non_free_function_locs.extend(interface_data(db, iface_loc).methods.iter().copied());
        }
        for &impl_loc in file_impls(db, file) {
            non_free_function_locs.extend(impl_block_data(db, impl_loc).methods.iter().copied());
        }

        for &func_loc in file_functions(db, file) {
            if non_free_function_locs.contains(&func_loc) {
                continue;
            }
            let func = function_data(db, func_loc);
            if func.metadata.is_language_internal
                || matches!(func.metadata.origin, FunctionOrigin::Internal)
                || hide_from_host_sdk(func.name.as_str())
                || no_operations
                || is_intrinsic(db, func_loc)
            {
                continue;
            }
            let fqn = qualified(&func.name).to_string();
            exports.push(host_export(db, func_loc, None, &func.name, fqn, local));
        }
    }
    exports
}

fn host_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    loc: FunctionLoc<'db>,
    class: Option<ClassLoc<'db>>,
    name: &Name,
    fqn: String,
    local: bool,
) -> HostExport<'db> {
    let injects_llm_params = function_llm_meta(db, loc).is_some()
        || name.as_str().ends_with("@stream")
        || name.as_str().ends_with("@build_request");
    let mut export = HostExport {
        loc,
        class,
        fqn,
        local,
        injects_llm_params,
        verdict: HostVerdict::Crosses,
    };
    export.verdict = verdict(db, &export);
    export
}

/// Whether a host may call `export`: every parameter a host passes, and the
/// result, must be able to cross ([`HostVerdict::of_signature`]).
fn verdict(db: &dyn baml_compiler2_hir::Db, export: &HostExport<'_>) -> HostVerdict {
    let signature = function_signature(db, export.loc);
    let params = signature
        .params
        .iter()
        .filter(|param| export.param(param.name.as_str()) != HostParam::InjectedClient)
        .map(|param| (&param.name, &param.ty));
    HostVerdict::of_signature(params, &signature.ret, &Facts::new(db))
}

fn is_intrinsic(db: &dyn baml_compiler2_hir::Db, function: FunctionLoc<'_>) -> bool {
    matches!(
        function_body(db, function).as_ref(),
        FunctionBody::Builtin(BuiltinKind::Intrinsic)
    )
}

/// `baml.sync` has no host surface: its functions and methods are not part of
/// generated SDKs, and its classes cross only as opaque handles. Every host
/// call is its own task, so a key `atomic` held for it would be released as
/// the call returned, and a host callback run inside `atomic` could deadlock
/// re-entering BAML for the same key.
fn host_has_no_operations(pkg: &Package, ns_path: &[Name]) -> bool {
    matches!(pkg, Package::Dep(label) if label.as_str() == "baml")
        && matches!(ns_path, [ns] if ns.as_str() == "sync")
}

/// Only the spec and stream callable companions are part of generated host
/// SDKs. The remaining companions stay available inside BAML through their
/// ordinary `@...` function symbols.
fn hide_from_host_sdk(name: &str) -> bool {
    name.split_once('@')
        .is_some_and(|(_, suffix)| !matches!(suffix, "spec" | "stream"))
}
