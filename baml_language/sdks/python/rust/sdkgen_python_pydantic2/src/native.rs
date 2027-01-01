//! The native back end (`backend = "native"`): the SDK calls the program
//! compiled to a shared library (`baml pack --native --shared`) instead of
//! the embedded engine behind `baml_bridge`.
//!
//! Everything that does not depend on how calls are made (classes, enums,
//! aliases, `.pyi` stubs, names, layout) is emitted by the shared code
//! unchanged. Under Format v7 (flat handles-only wire protocol), this module
//! adds:
//!
//! - `_baml_native.py`: the runtime, the same file for every program
//!   (`native_runtime.py`). It loads the library, runs calls via flat Format v7
//!   slots, manages single-type `BamlRef` live handles, pumps events into
//!   asyncio, and maps call statuses to exceptions.
//! - `_baml_codecs.py`: lightweight program metadata (`FUNCS`, `FUNC_ARITY`,
//!   `WHY`, `GENERIC`, `NAMES`, `FN_PARAM_NAMES`, `REF_CLASSES`, `_bind_classes`,
//!   `SHAPES`) — no composite value-over-the-wire codecs.
//! - a body for each function/method the library can run, calling
//!   `_baml_rt.function_spec(...)` / `_baml_rt.method(...)`.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
};

use baml_base::{Literal, MediaKind};
use baml_sdkgen_types::{
    ClassCrossing, NFn, NTy, Name, NativeCaps, NativePlan, Symbol, SymbolPool, Ty, describe_name,
};
use serde_json::{Value as Json, json};

use crate::{
    emit::{
        EmittedSymbol,
        function::{PyFunction, SyncAsync},
        typemap_file::{SDK_PACKAGE, module_path_expression},
    },
    leaf::LeafBody,
    names::PythonNames,
    py_string,
    routing::LeafPath,
};

/// What the native back end knows while rendering.
pub(crate) struct NativeCtx {
    pub(crate) plan: NativePlan,
    /// Supported free functions and methods, by FQN, to their index in `FUNCS`.
    pub(crate) function_index: BTreeMap<String, usize>,
    /// `(FQN, describe name, parameter count)` in index order.
    functions: Vec<(String, String, usize)>,
    /// FQN of every function and method → whether it is the project's own.
    local: HashMap<String, bool>,
    /// FQNs of the methods of interface implementations (any package): the
    /// runtime gives their own reason when one cannot run.
    exported: HashSet<String>,
    /// Every function type a supported function takes, returns, or nests, so
    /// keyword-argument calls on returned `FnRef` closures keep parameter names.
    fn_specs: Vec<NFn>,
}

/// Every function type inside `t`, skipping a top-level `Function` when
/// `skip_outer` is set.
fn collect_fn_specs(
    plan: &NativePlan,
    t: &NTy,
    out: &mut Vec<NFn>,
    seen_unions: &mut HashSet<usize>,
) {
    match t {
        NTy::Function(sig) => {
            if !out.contains(sig) {
                out.push((**sig).clone());
            }
            for (_, p) in &sig.params {
                collect_fn_specs(plan, p, out, seen_unions);
            }
            collect_fn_specs(plan, &sig.ret, out, seen_unions);
            if let baml_sdkgen_types::NThrows::Ty(t) = &sig.throws {
                collect_fn_specs(plan, t, out, seen_unions);
            }
        }
        NTy::Optional(a) | NTy::List(a) => collect_fn_specs(plan, a, out, seen_unions),
        NTy::Map(k, v) => {
            collect_fn_specs(plan, k, out, seen_unions);
            collect_fn_specs(plan, v, out, seen_unions);
        }
        NTy::Tuple(xs) | NTy::Class(_, xs) => {
            for x in xs {
                collect_fn_specs(plan, x, out, seen_unions);
            }
        }
        NTy::Interface(_, args, assoc) => {
            for x in args {
                collect_fn_specs(plan, x, out, seen_unions);
            }
            for (_, x) in assoc {
                collect_fn_specs(plan, x, out, seen_unions);
            }
        }
        NTy::Union(i) if seen_unions.insert(*i) => {
            for m in &plan.unions[*i].members {
                collect_fn_specs(plan, m, out, seen_unions);
            }
        }
        NTy::Future(ok, _) => collect_fn_specs(plan, ok, out, seen_unions),
        _ => {}
    }
}

impl NativeCtx {
    pub(crate) fn build(pool: &SymbolPool, exported: &[baml_sdkgen_types::ExportedMethod]) -> Self {
        // Python implements everything the library has.
        let plan = NativePlan::build_with_exports(pool, NativeCaps::ALL, exported);
        let mut functions = Vec::new();
        let mut function_index = BTreeMap::new();
        let mut local = HashMap::new();
        for (name, symbol) in pool {
            local.insert(name.to_string(), name.is_local());
            if let baml_sdkgen_types::Symbol::Class(c) = symbol {
                for m in c.static_methods.iter().chain(&c.instance_methods) {
                    local.insert(format!("{name}.{}", m.name), name.is_local());
                }
            }
        }
        for method in exported {
            local.insert(method.fqn.clone(), method.class.is_local());
        }
        let exported_fqns = exported
            .iter()
            .map(|m| m.fqn.clone())
            .chain(
                exported
                    .iter()
                    .filter(|m| m.access == baml_sdkgen_types::MethodAccess::Plain)
                    .map(|m| format!("{}.{}", m.class, m.function.name)),
            )
            .collect();
        // Free functions and methods, by FQN (methods as `<class>.<name>`).
        for (fqn, f) in &plan.functions {
            if let Ok(f) = f {
                function_index.insert(fqn.clone(), functions.len());
                functions.push((fqn.clone(), f.describe_name.clone(), f.params.len()));
            }
        }
        let mut fn_specs = Vec::new();
        let mut seen_unions = HashSet::new();
        for (fqn, _, _) in &functions {
            let f = plan.function(fqn).expect("supported");
            for (_, t) in &f.params {
                collect_fn_specs(&plan, t, &mut fn_specs, &mut seen_unions);
            }
            collect_fn_specs(&plan, &f.ret, &mut fn_specs, &mut seen_unions);
        }
        for c in &plan.classes {
            for (_, t) in &c.fields {
                collect_fn_specs(&plan, t, &mut fn_specs, &mut seen_unions);
            }
        }
        Self {
            plan,
            function_index,
            functions,
            local,
            exported: exported_fqns,
            fn_specs,
        }
    }

    /// Functions the native library cannot run: `(FQN, local, reason)`.
    pub(crate) fn unsupported(&self) -> Vec<(String, bool, String)> {
        self.plan
            .unsupported()
            .map(|(f, r)| {
                let local = self.local.get(f).copied().unwrap_or(false);
                (f.to_string(), local, r.to_string())
            })
            .collect()
    }
}

/// The banner of a native-back-end file.
pub(crate) const PYTHON_BANNER: &str = "\
# ruff: noqa
# flake8: noqa
# pylint: skip-file
# mypy: ignore-errors
# pyright: reportPrivateUsage=false, reportUnknownArgumentType=false
# fmt: off
# isort: skip_file

# ----------------------------------------------------------------------------
#
#  Welcome to Baml! This SDK calls the program compiled to a shared library
#  (`baml build --shared`). Zero third-party dependencies (standard library
#  only; cffi, when installed, makes calls faster).
#
# ----------------------------------------------------------------------------

# This file was generated by BAML: please do not edit it. Instead, edit the
# BAML files and re-generate this code using `baml bridge build`

";

/// Error classes the native runtime adds to today's (`BamlError`,
/// `BamlPanic`), exported next to them from the `baml` package.
const EXTRA_ERRORS: &[&str] = &[
    "BamlCancelledError",
    "BamlTimeoutError",
    "BamlRefusedError",
    "ReleasedHandleError",
    "TypeMismatchError",
    "FieldNotFoundError",
    "NativeUnavailableError",
    // Not an error class: why a cancelled async call ended, on every
    // supported Python (3.10 hides it in `__context__`).
    "cancellation_reason",
];

pub(crate) const BRIDGE3_ROOT_EXPORTS: &[&str] = &[
    "abi_info",
    "BamlRef",
    "BamlInterface",
    "ListRef",
    "MapRef",
    "TupleRef",
    "FutureRef",
    "FnRef",
    "WeakRef",
    "ReleasedHandleError",
    "TypeMismatchError",
    "FieldNotFoundError",
];

/// The native back end's additions to the package's public names: the
/// loader in the root stub, Bridge3 handle types, and the error classes next to `BamlError` in the
/// `baml` package (code catching them should not import a private module).
pub(crate) fn extend_public_surface(out: &mut HashMap<std::path::PathBuf, String>) {
    use std::path::Path;
    if let Some(pyi) = out.get_mut(Path::new("__init__.pyi")) {
        if !pyi.contains("import typing") {
            pyi.push_str("\nimport typing\n");
        }
        let b3_imports = BRIDGE3_ROOT_EXPORTS
            .iter()
            .map(|n| format!("{n} as {n}"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(pyi, "\nfrom ._baml_native import {b3_imports}");
        pyi.push_str(
            "\ndef init_native(path: str | None = None, *, workers: int = 0, max_calls: int = 0, sysops: dict[str, typing.Any] | None = None) -> object:\n    \"\"\"Loads the program's library (optional: the first call loads it). `path`\n    defaults to $BAML_NATIVE_LIBRARY, else `baml_program.<so|dylib|dll>` next to\n    this package. `sysops` optionally overrides host capabilities.\"\"\"\n    ...\n",
        );
    }
    if let Some(py) = out.get_mut(Path::new("__init__.py")) {
        let _ = writeln!(
            py,
            "__all__ = list(globals().get(\"__all__\", [])) + [{}]",
            BRIDGE3_ROOT_EXPORTS
                .iter()
                .map(|n| py_string(n))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let imports = EXTRA_ERRORS
        .iter()
        .map(|n| format!("{n} as {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(py) = out.get_mut(Path::new("baml/__init__.py")) {
        let _ = writeln!(py, "\nfrom .._baml_native import {imports}");
        let _ = writeln!(
            py,
            "__all__ = list(globals().get(\"__all__\", [])) + [{}]",
            EXTRA_ERRORS
                .iter()
                .map(|n| py_string(n))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(pyi) = out.get_mut(Path::new("baml/__init__.pyi")) {
        let _ = writeln!(pyi, "\nfrom .._baml_native import {imports}");
    }
}

/// The SDK root `__init__.py` header for the native back end: no engine to
/// start (the library loads on the first call, or through `init_native`).
pub(crate) fn render_root_init_native() -> String {
    let mut out = String::new();
    out.push_str("from __future__ import annotations\n\n");
    out.push_str(
        "# This SDK calls the program compiled to a shared library\n\
         # (`baml build --shared`). The library loads on the first call:\n\
         # from `init_native(path)` when called first, else from\n\
         # $BAML_NATIVE_LIBRARY, else from `baml_program.<so|dylib|dll>` next to\n\
         # this file.\n",
    );
    out.push_str("from ._baml_native import init as init_native\n");
    out.push_str("from ._baml_native import (\n");
    for name in BRIDGE3_ROOT_EXPORTS {
        let _ = writeln!(out, "    {name} as {name},");
    }
    out.push_str(")\n\n");
    out.push_str("def get_baml_source_files() -> dict[str, str]:\n");
    out.push_str("    from ._baml_sources import FILES\n");
    out.push_str("    return FILES\n\n");
    out.push_str("from ._invocation_types import BamlOptions as BamlOptions\n");
    out
}

/// The body of a free function the library can run, replacing its
/// `_define_function(...)` line. `None` when it cannot run natively. The
/// names it uses besides the parameters (`_baml_rt`, `_baml_UNSET`,
/// `_baml_extra`) are reserved by `PythonNames`, so no parameter can shadow
/// them.
pub(crate) fn render_function(
    f: &PyFunction,
    ctx: &NativeCtx,
    leaf_used: &mut HashSet<String>,
) -> Option<String> {
    let fi = *ctx.function_index.get(&f.baml_fqn)?;
    let mut params = Vec::new();
    let mut keyword_only = false;
    for (name, default) in f.param_names.iter().zip(&f.arg_defaults) {
        if default.is_some() && !keyword_only {
            params.push("*".to_string());
            keyword_only = true;
        }
        params.push(format!("{name}=_baml_UNSET"));
    }
    if !keyword_only {
        params.push("*".to_string());
    }
    params.push("_baml=None".to_string());
    params.push("**_baml_extra".to_string());
    let fqn = py_string(&f.baml_fqn);
    let check = format!("    if _baml_extra: _baml_rt.unknown_arguments({fqn}, _baml_extra)\n");
    let spec = function_spec_line(ctx, fi, &f.baml_fqn, matches!(f.mode, SyncAsync::Async));
    let args = if f.param_names.is_empty() {
        "()".to_string()
    } else {
        format!("({}, )", f.param_names.join(", "))
    };
    let mut var = format!("_baml_f_{}", f.py_name);
    while leaf_used.contains(&var)
        || f.param_names.iter().any(|p| p == &var)
        || matches!(var.as_str(), "_baml" | "_baml_extra")
    {
        var.push('_');
    }
    leaf_used.insert(var.clone());
    Some(match f.mode {
        SyncAsync::Sync => format!(
            "{var} = {spec}\ndef {name}({params}):\n{check}    return {var}({args}, _baml)\n",
            name = f.py_name,
            params = params.join(", "),
        ),
        SyncAsync::Async => format!(
            "{var} = {spec}\nasync def {name}({params}):\n{check}    return await {var}({args}, _baml)\n",
            name = f.py_name,
            params = params.join(", "),
        ),
    })
}

/// `_baml_rt.function_spec(...)` of function `fi` (Format v7: flat slots
/// guided by `describe`, no generated composite codecs).
fn function_spec_line(ctx: &NativeCtx, fi: usize, fqn: &str, asynchronous: bool) -> String {
    let (names, defaults) = function_params(ctx, fqn);
    format!(
        "_baml_rt.function_spec({fi}, {}, ({names}), ({defaults}){})",
        py_string(fqn),
        if asynchronous { ", \"async\"" } else { "" },
    )
}

/// A function's parameter names and default flags as Python tuple items.
fn function_params(ctx: &NativeCtx, fqn: &str) -> (String, String) {
    let f = ctx.plan.function(fqn).expect("supported");
    let names = py_tuple_items(f.params.iter().map(|(n, _)| py_string(n)));
    let defaults = py_tuple_items(f.defaults.iter().map(|d| {
        if *d {
            "True".to_string()
        } else {
            "False".to_string()
        }
    }));
    (names, defaults)
}

/// The class-body line of a method the library can run, replacing its
/// `_define_function(...)` binding. `None` when it cannot run natively.
pub(crate) fn render_method(
    m: &crate::emit::method::PyMethodBinding,
    ctx: &NativeCtx,
) -> Option<String> {
    use crate::emit::method::MethodKind;
    let fi = *ctx.function_index.get(&m.baml_fqn)?;
    let names: Vec<String> = m
        .required_args
        .iter()
        .map(|a| py_string(&a.name))
        .chain(m.optional_args.iter().map(|a| py_string(&a.name)))
        .collect();
    let mode = match m.mode {
        SyncAsync::Sync => "sync",
        SyncAsync::Async => "async",
    };
    let instance = matches!(m.kind, MethodKind::Instance);
    let (pnames, defaults) = function_params(ctx, &m.baml_fqn);
    let inner = format!(
        "_baml_rt.method({fi}, \"{mode}\", {fqn}, ({names}), {npos}, {inst}, {name}, ({pnames}), ({defaults}))",
        fqn = py_string(&m.baml_fqn),
        names = py_tuple_items(names.into_iter()),
        npos = m.required_args.len(),
        inst = if instance { "True" } else { "False" },
        name = py_string(&m.py_name),
    );
    Some(match m.kind {
        MethodKind::Static => format!("    {} = staticmethod({inner})", m.py_name),
        MethodKind::Instance => format!("    {} = {inner}", m.py_name),
    })
}

/// Imports a leaf with native function bodies needs.
pub(crate) fn leaf_imports(depth: usize) -> String {
    let dots = ".".repeat(depth + 1);
    format!(
        "from {dots} import _baml_native as _baml_rt\nfrom {dots}_baml_native import UNSET as _baml_UNSET\n"
    )
}

/// Renders `_baml_codecs.py` (Format v7 metadata only — no composite wire codecs).
pub(crate) fn render_codecs(
    ctx: &NativeCtx,
    projected: &SymbolPool,
    bodies: &BTreeMap<LeafPath, LeafBody>,
    names: &PythonNames,
    interface_tokens: &std::collections::BTreeSet<Name>,
) -> String {
    let plan = &ctx.plan;
    let mut classes: HashMap<&Name, (&LeafPath, &crate::emit::class::PyClass)> = HashMap::new();
    let mut enums: HashMap<&Name, (&LeafPath, &crate::emit::enum_::PyEnum)> = HashMap::new();
    for (leaf, body) in bodies {
        for (sym, _) in &body.symbols {
            match sym {
                EmittedSymbol::Class(c) => {
                    classes.insert(&c.source, (leaf, c));
                }
                EmittedSymbol::Enum(e) => {
                    enums.insert(&e.source, (leaf, e));
                }
                _ => {}
            }
        }
    }

    let mut out = String::new();
    out.push_str(
        "# pyright: reportOptionalCall=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportAttributeAccessIssue=false, reportRedeclaration=false, reportGeneralTypeIssues=false, reportOptionalSubscript=false, reportCallIssue=false, reportIndexIssue=false, reportReturnType=false, reportAssignmentType=false, reportOperatorIssue=false, reportOptionalIterable=false, reportPossiblyUnboundVariable=false\n\
         # Untyped by design (tables bound when the library loads); the rules above\n\
         # would only flag that, under the SDK tests' pyright settings.\n\
         from __future__ import annotations\n\n\
         # Program metadata for the Format v7 flat handles-only native runtime.\n\
         # Type ids and function ids belong to one build of the library, so they\n\
         # are bound at load time (`_bind_classes`).\n\n\
         import importlib\n\n\
         # Per function: True once the library is loaded, its tables are bound\n\
         # and the library can run it (the runtime sets it).\n_OK = []\n",
    );
    writeln!(out, "{SDK_PACKAGE} = __name__.rpartition(\".\")[0]\n").unwrap();

    // Functions.
    out.push_str(
        "# Supported functions, by `describe` name; the index is the generated id.\nFUNCS = (\n",
    );
    for (_, dname, _) in &ctx.functions {
        writeln!(out, "    {},", py_string(dname)).unwrap();
    }
    out.push_str(")\nFUNC_ARITY = (");
    for (_, _, n) in &ctx.functions {
        write!(out, "{n}, ").unwrap();
    }
    out.push_str(")\n_OK.extend([False] * len(FUNCS))\n\n");

    // Why the others are not available.
    out.push_str("# FQN -> why the native library cannot run it.\nWHY = {\n");
    for (fqn, reason) in plan.unsupported() {
        if ctx.local.get(fqn).copied().unwrap_or(false) || ctx.exported.contains(fqn) {
            writeln!(out, "    {}: {},", py_string(fqn), py_string(reason)).unwrap();
        }
    }
    out.push_str("}\n\n");

    // Generic functions instantiated at runtime via `baml_lib_instantiate`.
    out.push_str(
        "# FQN -> `describe` name of a generic function the library instantiates.\nGENERIC = {\n",
    );
    for (fqn, dname) in &plan.generic {
        writeln!(out, "    {}: {},", py_string(fqn), py_string(dname)).unwrap();
    }
    out.push_str("}\n\n");

    // Every class and enum of the SDK, for handle binding, exceptions, and types.
    out.push_str(
        "# `describe` name -> (module, attribute, BAML name) of every class and enum.\nNAMES = {\n",
    );
    let mut all: Vec<(String, String, String, String)> = Vec::new();
    for (name, (leaf, c)) in &classes {
        all.push((
            describe_name(name),
            module_path_expression(leaf),
            c.py_name.clone(),
            name.to_string(),
        ));
    }
    for (name, (leaf, e)) in &enums {
        all.push((
            describe_name(name),
            module_path_expression(leaf),
            e.py_name.clone(),
            name.to_string(),
        ));
    }
    for name in interface_tokens {
        let leaf = names.route(name);
        let py_name = names.symbol(name).into_owned();
        let dname = describe_name(name);
        if !all.iter().any(|(existing, ..)| existing == &dname) {
            all.push((
                dname,
                module_path_expression(&leaf),
                py_name,
                name.to_string(),
            ));
        }
    }
    for (d, attr) in [
        ("baml.media.Image", "BamlImage"),
        ("baml.media.Audio", "BamlAudio"),
        ("baml.media.Video", "BamlVideo"),
        ("baml.media.Pdf", "BamlPdf"),
    ] {
        if !all.iter().any(|(existing, ..)| existing == d) {
            all.push((
                d.to_string(),
                format!("f\"{{{SDK_PACKAGE}}}._baml_native\""),
                attr.to_string(),
                d.to_string(),
            ));
        }
    }
    all.sort();
    for (d, module, attr, fqn) in &all {
        writeln!(
            out,
            "    {}: ({module}, {}, {}),",
            py_string(d),
            py_string(attr),
            py_string(fqn)
        )
        .unwrap();
    }
    out.push_str("}\n\n");

    // Function type parameter names (for keyword-arg calls on returned FnRef closures).
    // Prefer signatures with named parameters over anonymous `(None, ...)` ones.
    out.push_str(
        "# Function type key -> parameter names tuple (for keyword-arg calls on FnRef).\nFN_PARAM_NAMES = {\n",
    );
    let mut fn_param_map: BTreeMap<String, Vec<Option<String>>> = BTreeMap::new();
    for sig in &ctx.fn_specs {
        let key = NTy::Function(Box::new(sig.clone())).key(plan);
        let names: Vec<Option<String>> = sig.params.iter().map(|(n, _)| n.clone()).collect();
        let replace = match fn_param_map.get(&key) {
            None => true,
            Some(prev) => prev.iter().all(Option::is_none) && names.iter().any(Option::is_some),
        };
        if replace {
            fn_param_map.insert(key, names);
        }
    }
    for (key, names) in &fn_param_map {
        let pnames = py_tuple_items(names.iter().map(|n| match n {
            Some(name) => py_string(name),
            None => "None".to_string(),
        }));
        writeln!(out, "    {}: ({pnames}),", py_string(key)).unwrap();
    }
    out.push_str("}\n\n");

    // Per-function return closure parameter names (avoids structural key collisions).
    out.push_str(
        "# Exported function describe name -> returned closure parameter names.\nFN_RETURN_PARAM_NAMES = {\n",
    );
    for func in plan.functions.values().flatten() {
        let mut ret = &func.ret;
        while let NTy::Optional(inner) = ret {
            ret = inner;
        }
        if let NTy::Function(sig) = ret
            && sig.params.iter().any(|(n, _)| n.is_some())
        {
            let pnames = py_tuple_items(sig.params.iter().map(|(n, _)| match n {
                Some(name) => py_string(name),
                None => "None".to_string(),
            }));
            writeln!(out, "    {}: ({pnames}),", py_string(&func.describe_name)).unwrap();
        }
    }
    out.push_str("}\n\n");

    // Function type optional parameter flags (parallel to FN_PARAM_NAMES).
    out.push_str(
        "# Function type key -> optional flags tuple (for optional callback parameters).\nFN_PARAM_OPTIONAL = {\n",
    );
    let mut seen_opt_keys: HashSet<String> = HashSet::new();
    for sig in &ctx.fn_specs {
        if !sig.optional.iter().any(|&b| b) {
            continue;
        }
        let key = NTy::Function(Box::new(sig.clone())).key(plan);
        if !seen_opt_keys.insert(key.clone()) {
            continue;
        }
        let flags = py_tuple_items(
            sig.optional
                .iter()
                .map(|&b| if b { "True" } else { "False" }.to_string()),
        );
        writeln!(out, "    {}: ({flags}),", py_string(&key)).unwrap();
    }
    out.push_str("}\n\n");

    out.push_str("REF_CLASSES = {}\n\n");

    // _bind_classes: checks class/enum shapes and registers single-type
    // `BamlRef` classes and enum member tuples on `_State`.
    out.push_str("def _bind_classes(st, by_name):\n");
    out.push_str("    m = importlib.import_module\n");
    for c in &plan.classes {
        if !c.args.is_empty() {
            continue;
        }
        let Some((leaf, pc)) = classes.get(&c.name) else {
            continue;
        };
        let qn = describe_name(&c.name);
        let fields: Vec<String> = c.fields.iter().map(|(n, _)| py_string(n)).collect();
        let mod_expr = module_path_expression(leaf);
        writeln!(
            out,
            "    _cls = getattr(m({mod_expr}), {})\n    t = st.check_class(by_name, {}, ({}))\n    if t is not None:\n        st.class_qn[_cls] = {}\n        REF_CLASSES[{}] = _cls",
            py_string(&pc.py_name),
            py_string(&qn),
            py_tuple_items(fields.iter().cloned()),
            py_string(&qn),
            py_string(&qn),
        )
        .unwrap();
    }
    for e in &plan.enums {
        let Some((leaf, pe)) = enums.get(&e.name) else {
            continue;
        };
        let qn = describe_name(&e.name);
        let variants: Vec<String> = e.variants.iter().map(|v| py_string(v)).collect();
        let mod_expr = module_path_expression(leaf);
        writeln!(
            out,
            "    _en = getattr(m({mod_expr}), {})\n    st.class_qn[_en] = {}\n    t = st.check_enum(by_name, {}, ({}))\n    if t is not None:\n        st.enum_vals[t] = tuple(_en)",
            py_string(&pe.py_name),
            py_string(&qn),
            py_string(&qn),
            py_tuple_items(variants.iter().cloned()),
        )
        .unwrap();
    }
    for h in &plan.handles {
        let Some((leaf, pc)) = classes.get(h) else {
            continue;
        };
        let qn = describe_name(h);
        let mod_expr = module_path_expression(leaf);
        writeln!(
            out,
            "    _h = getattr(m({mod_expr}), {})\n    st.class_qn[_h] = {}",
            py_string(&pc.py_name),
            py_string(&qn),
        )
        .unwrap();
    }
    out.push_str("    return None\n\n");

    let shapes = plan.shapes_json(|fqn| {
        ctx.function_index
            .get(fqn)
            .map(|&i| ctx.functions[i].1.clone())
    });
    let shapes = augment_shapes_with_interfaces(&shapes, projected);
    writeln!(out, "SHAPES = {}", py_string(&shapes)).unwrap();
    out
}

/// Converts a `Ty` to its `describe`-compatible JSON descriptor, mapping
/// `tparam_map` entries to `{"kind": "erased", "type_param": i}` and
/// `self_param` / `"Self"` (when `self_param` is `Some`) to
/// `{"kind": "erased", "self": true}`.
pub(crate) fn ty_to_desc_json(
    ty: &Ty,
    tparam_map: &HashMap<&str, usize>,
    self_param: Option<&str>,
    pool: &SymbolPool,
) -> Json {
    let mut visited_aliases = HashSet::new();
    ty_to_desc_json_inner(ty, tparam_map, self_param, pool, &mut visited_aliases)
}

fn ty_to_desc_json_inner(
    ty: &Ty,
    tparam_map: &HashMap<&str, usize>,
    self_param: Option<&str>,
    pool: &SymbolPool,
    visited_aliases: &mut HashSet<Name>,
) -> Json {
    match ty {
        Ty::Null => json!({"kind": "null"}),
        Ty::Bool => json!({"kind": "bool"}),
        Ty::Int => json!({"kind": "int"}),
        Ty::Bigint => json!({"kind": "bigint"}),
        Ty::Float => json!({"kind": "float"}),
        Ty::String => json!({"kind": "string"}),
        Ty::Uint8Array => json!({"kind": "bytes"}),
        Ty::Never => json!({"kind": "never"}),
        Ty::Type => json!({"kind": "type"}),
        Ty::Unknown | Ty::AssociatedTypeProjection { .. } | Ty::Resource | Ty::PromptAst => {
            json!({"kind": "unknown"})
        }
        Ty::TypeVar(p) => {
            let name = p.as_str();
            if let Some(&idx) = tparam_map.get(name) {
                json!({"kind": "erased", "type_param": idx})
            } else if self_param.is_some_and(|sp| sp == name || name == "Self") {
                json!({"kind": "erased", "self": true})
            } else {
                json!({"kind": "unknown"})
            }
        }
        Ty::Literal(lit, ..) => match lit {
            Literal::Int(v) => json!({"kind": "literal", "value": v}),
            Literal::Bigint(v) => json!({"kind": "literal", "value": v, "bigint": true}),
            Literal::Float(v) => {
                json!({"kind": "literal", "value": v.parse::<f64>().unwrap_or(0.0)})
            }
            Literal::String(v) => json!({"kind": "literal", "value": v}),
            Literal::Bool(v) => json!({"kind": "literal", "value": v}),
        },
        Ty::Media(kind) => match kind {
            MediaKind::Image => json!({"kind": "class", "qualified_name": "baml.media.Image"}),
            MediaKind::Audio => json!({"kind": "class", "qualified_name": "baml.media.Audio"}),
            MediaKind::Video => json!({"kind": "class", "qualified_name": "baml.media.Video"}),
            MediaKind::Pdf => json!({"kind": "class", "qualified_name": "baml.media.Pdf"}),
            MediaKind::Generic => json!({"kind": "unknown"}),
        },
        Ty::List(inner) => json!({
            "kind": "list",
            "of": ty_to_desc_json_inner(inner, tparam_map, self_param, pool, visited_aliases),
        }),
        Ty::Map { key, value } => json!({
            "kind": "map",
            "key": ty_to_desc_json_inner(key, tparam_map, self_param, pool, visited_aliases),
            "value": ty_to_desc_json_inner(value, tparam_map, self_param, pool, visited_aliases),
        }),
        Ty::Tuple(items) => json!({
            "kind": "tuple",
            "items": items
                .iter()
                .map(|t| ty_to_desc_json_inner(t, tparam_map, self_param, pool, visited_aliases))
                .collect::<Vec<_>>(),
        }),
        Ty::Union(items) => {
            let has_null = items.iter().any(|t| matches!(t, Ty::Null));
            let non_null: Vec<Json> = items
                .iter()
                .filter(|t| !matches!(t, Ty::Null))
                .map(|t| ty_to_desc_json_inner(t, tparam_map, self_param, pool, visited_aliases))
                .collect();
            if non_null.is_empty() {
                if has_null {
                    json!({"kind": "null"})
                } else {
                    json!({"kind": "never"})
                }
            } else {
                let core = if non_null.len() == 1 {
                    non_null.into_iter().next().unwrap()
                } else {
                    json!({"kind": "union", "members": non_null})
                };
                if has_null {
                    json!({"kind": "optional", "of": core})
                } else {
                    core
                }
            }
        }
        Ty::Class(name, args) => {
            if matches!(
                pool.get(name),
                Some(Symbol::Class(c)) if c.crossing == ClassCrossing::HostValue
            ) {
                return json!({"kind": "host_value"});
            }
            let mut obj = json!({"kind": "class", "qualified_name": describe_name(name)});
            if !args.is_empty() {
                obj["args"] = Json::Array(
                    args.iter()
                        .map(|t| {
                            ty_to_desc_json_inner(t, tparam_map, self_param, pool, visited_aliases)
                        })
                        .collect(),
                );
            }
            obj
        }
        Ty::Enum(name) => json!({"kind": "enum", "qualified_name": describe_name(name)}),
        Ty::EnumVariant(name, variant) => {
            let mut obj = json!({"kind": "enum", "qualified_name": describe_name(name)});
            if let Some(Symbol::Enum(e)) = pool.get(name)
                && let Some(idx) = e
                    .variants
                    .iter()
                    .position(|ev| ev.name.as_str() == variant.as_str())
            {
                obj["variant"] = json!(idx);
            }
            obj
        }
        Ty::Interface(name, args, assoc) => {
            let mut obj = json!({"kind": "interface", "qualified_name": describe_name(name)});
            if !args.is_empty() {
                obj["args"] = Json::Array(
                    args.iter()
                        .map(|t| {
                            ty_to_desc_json_inner(t, tparam_map, self_param, pool, visited_aliases)
                        })
                        .collect(),
                );
            }
            if !assoc.is_empty() {
                obj["associated_types"] = Json::Array(
                    assoc
                        .iter()
                        .map(|(k, v)| {
                            json!([
                                k.as_str(),
                                ty_to_desc_json_inner(
                                    v,
                                    tparam_map,
                                    self_param,
                                    pool,
                                    visited_aliases
                                )
                            ])
                        })
                        .collect(),
                );
            }
            obj
        }
        Ty::Future(ok, err) => json!({
            "kind": "future",
            "of": ty_to_desc_json_inner(ok, tparam_map, self_param, pool, visited_aliases),
            "throws": ty_to_desc_json_inner(err, tparam_map, self_param, pool, visited_aliases),
        }),
        Ty::Function {
            params,
            ret,
            throws,
        } => json!({
            "kind": "function",
            "params": params
                .iter()
                .map(|p| {
                    ty_to_desc_json_inner(&p.ty, tparam_map, self_param, pool, visited_aliases)
                })
                .collect::<Vec<_>>(),
            "returns": ty_to_desc_json_inner(ret, tparam_map, self_param, pool, visited_aliases),
            "throws": ty_to_desc_json_inner(throws, tparam_map, self_param, pool, visited_aliases),
        }),
        Ty::TypeAlias(name) => {
            if let Some(Symbol::TypeAlias(ta)) = pool.get(name)
                && !ta.recursive
                && visited_aliases.insert(name.clone())
            {
                let expanded = ty_to_desc_json_inner(
                    &ta.resolves_to,
                    tparam_map,
                    self_param,
                    pool,
                    visited_aliases,
                );
                visited_aliases.remove(name);
                return expanded;
            }
            json!({"kind": "alias", "qualified_name": describe_name(name)})
        }
    }
}

/// Renders a `serde_json::Value` as a valid Python literal expression.
pub(crate) fn json_to_py_literal(val: &Json) -> String {
    match val {
        Json::Null => "None".to_string(),
        Json::Bool(true) => "True".to_string(),
        Json::Bool(false) => "False".to_string(),
        Json::Number(n) => n.to_string(),
        Json::String(s) => py_string(s),
        Json::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(json_to_py_literal)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Json::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", py_string(k), json_to_py_literal(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Adds compact `impls` and `iface_requires` tables to `SHAPES` JSON so the
/// native runtime can resolve a concrete receiver's implemented-interface type
/// arguments (including non-generic classes, reordered/mapped generic params,
/// specialized patterns, and transitive `requires` chains).
fn augment_shapes_with_interfaces(shapes_json: &str, projected: &SymbolPool) -> String {
    let mut interfaces: Vec<&baml_sdkgen_types::Interface> = projected
        .values()
        .filter_map(|sym| match sym {
            Symbol::Interface(iface) => Some(iface),
            _ => None,
        })
        .collect();
    interfaces.sort_by_key(|iface| describe_name(&iface.name));

    let mut impls: BTreeMap<String, Vec<Json>> = BTreeMap::new();
    let mut iface_requires: BTreeMap<String, Vec<Json>> = BTreeMap::new();

    for iface in interfaces {
        let iface_qn = describe_name(&iface.name);
        for imp in &iface.implementations {
            let Ty::Class(class_name, class_args) = &imp.for_ty else {
                continue;
            };
            let class_qn = describe_name(class_name);
            let tparam_map: HashMap<&str, usize> = imp
                .generic_params
                .iter()
                .enumerate()
                .map(|(i, p)| (p.as_str(), i))
                .collect();
            let mut self_subst = BTreeMap::new();
            self_subst.insert(iface.self_param.as_str().to_string(), imp.for_ty.clone());
            self_subst
                .entry("Self".to_string())
                .or_insert_with(|| imp.for_ty.clone());
            let for_args_json: Vec<Json> = class_args
                .iter()
                .map(|a| ty_to_desc_json(a, &tparam_map, None, projected))
                .collect();
            let iface_args_json: Vec<Json> = imp
                .interface_args
                .iter()
                .map(|a| {
                    let substituted = crate::substitute_ty(a, &self_subst);
                    ty_to_desc_json(&substituted, &tparam_map, None, projected)
                })
                .collect();
            let entry = json!([iface_qn, for_args_json, iface_args_json]);
            let list = impls.entry(class_qn).or_default();
            if !list.contains(&entry) {
                list.push(entry);
            }
        }
        if !iface.requires.is_empty() {
            let tparam_map: HashMap<&str, usize> = iface
                .generic_params
                .iter()
                .enumerate()
                .map(|(i, p)| (p.as_str(), i))
                .collect();
            let self_param = Some(iface.self_param.as_str());
            let reqs: Vec<Json> = iface
                .requires
                .iter()
                .map(|req| {
                    let req_qn = describe_name(&req.name);
                    let req_args_json: Vec<Json> = req
                        .args
                        .iter()
                        .map(|a| ty_to_desc_json(a, &tparam_map, self_param, projected))
                        .collect();
                    json!([req_qn, req_args_json])
                })
                .collect();
            iface_requires.insert(iface_qn, reqs);
        }
    }

    let mut root: Json =
        serde_json::from_str(shapes_json).expect("shapes_json should always be valid JSON");
    if let Some(obj) = root.as_object_mut() {
        obj.insert("impls".to_string(), json!(impls));
        obj.insert("iface_requires".to_string(), json!(iface_requires));
    }
    root.to_string()
}

/// `a, b, ` (the items of a Python tuple, a one-item tuple included).
fn py_tuple_items(items: impl Iterator<Item = String>) -> String {
    let mut out = String::new();
    for item in items {
        out.push_str(&item);
        out.push_str(", ");
    }
    out
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;
    use baml_sdkgen_types::{
        Class, ClassCrossing, ClassProperty, Function, FunctionArgument, FunctionArgumentDefault,
        NamingConvention, Origin, Symbol, Ty,
    };

    use super::*;

    fn name(ns: &[&str], n: &str) -> Name {
        Name::new(
            BaseName::new("user"),
            ns.iter().map(|s| BaseName::new(*s)).collect(),
            BaseName::new(n),
        )
    }

    fn origin(span: u32) -> Origin {
        Origin {
            source_file_path: "main.baml".into(),
            span_start: span,
        }
    }

    fn arg(n: &str, ty: Ty, default: Option<FunctionArgumentDefault>) -> FunctionArgument {
        FunctionArgument {
            name: BaseName::new(n),
            docstring: None,
            ty,
            default,
        }
    }

    fn func(n: &str, args: Vec<FunctionArgument>, ret: Ty, span: u32) -> Symbol {
        Symbol::Function(Function {
            explicit_name: None,
            name: BaseName::new(n),
            generic_params: vec![],
            docstring: None,
            arguments: args,
            return_type: ret,
            throws: None,
            watchers: vec![],
            origin: origin(span),
        })
    }

    fn person() -> Symbol {
        let prop = |n: &str, ty: Ty| ClassProperty {
            explicit_name: None,
            name: BaseName::new(n),
            docstring: None,
            ty,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
        };
        Symbol::Class(Class {
            explicit_name: None,
            constructible: true,
            name: name(&[], "Person"),
            generic_params: vec![],
            docstring: None,
            properties: vec![
                prop("name", Ty::String),
                prop("age", Ty::Int),
                prop("nick", Ty::Union(vec![Ty::String, Ty::Null].into())),
            ],
            crossing: ClassCrossing::Fields,
            json_omit_nulls: false,
            static_methods: vec![],
            instance_methods: vec![],
            origin: origin(0),
        })
    }

    fn person_ty() -> Ty {
        Ty::Class(name(&[], "Person"), Box::new([]))
    }

    fn pool() -> SymbolPool {
        let mut pool = SymbolPool::new();
        pool.insert(name(&[], "Person"), person());
        pool.insert(
            name(&[], "birthday"),
            func(
                "birthday",
                vec![arg("p", person_ty(), None)],
                person_ty(),
                10,
            ),
        );
        pool.insert(
            name(&[], "pick"),
            func(
                "pick",
                vec![
                    arg("x", Ty::Union(vec![Ty::Int, Ty::String].into()), None),
                    arg("opt", Ty::Int, Some(FunctionArgumentDefault::Null)),
                ],
                Ty::Union(vec![Ty::Int, Ty::String].into()),
                20,
            ),
        );
        pool.insert(
            name(&[], "Extract"),
            func(
                "Extract",
                vec![arg("text", Ty::String, None), arg("shape", Ty::Type, None)],
                Ty::String,
                30,
            ),
        );
        pool
    }

    fn generate(pool: &SymbolPool) -> crate::GeneratedPythonSdk {
        crate::generate_native(
            pool,
            &[],
            NamingConvention::PreserveCase,
            crate::ClientMode::Async,
        )
    }

    fn file<'a>(sdk: &'a crate::GeneratedPythonSdk, path: &str) -> &'a str {
        sdk.files
            .get(std::path::Path::new(path))
            .unwrap_or_else(|| panic!("no {path}"))
    }

    #[test]
    fn supported_function_gets_a_body_that_calls_the_library() {
        let sdk = generate(&pool());
        let root = file(&sdk, "__init__.py");
        assert!(!root.contains("birthday_sync"), "{root}");
        assert!(root.contains(
            "_baml_f_birthday = _baml_rt.function_spec(0, \"user.birthday\", (\"p\", ), (False, ), \"async\")\nasync def birthday(p=_baml_UNSET, *, _baml=None, **_baml_extra):\n    if _baml_extra: _baml_rt.unknown_arguments(\"user.birthday\", _baml_extra)\n    return await _baml_f_birthday((p, ), _baml)\n"
        ), "{root}");
        // Defaulted parameters are keyword-only and omitted as UNSET.
        assert!(root.contains(
            "async def pick(x=_baml_UNSET, *, opt=_baml_UNSET, _baml=None, **_baml_extra):"
        ));
        assert!(root.contains("from . import _baml_native as _baml_rt\n"));
        // No engine, no bytecode, no type map.
        assert!(!root.contains("BamlRuntime"));
        assert!(
            !sdk.files
                .contains_key(std::path::Path::new("_inlinedbaml.py"))
        );
        assert!(!sdk.files.contains_key(std::path::Path::new("_typemap.py")));
        assert!(
            sdk.files
                .contains_key(std::path::Path::new("_baml_native.py"))
        );
    }

    #[test]
    fn codecs_file_emits_flat_v7_metadata_without_composite_codecs() {
        let sdk = generate(&pool());
        let codecs = file(&sdk, "_baml_codecs.py");
        // Format v7 metadata is present.
        assert!(
            codecs
                .contains("FUNCS = (\n    \"birthday\",\n    \"pick\",\n)\nFUNC_ARITY = (1, 2, )"),
            "{codecs}"
        );
        assert!(codecs.contains("REF_CLASSES = {}"), "{codecs}");
        assert!(
            codecs.contains("REF_CLASSES[\"Person\"] = _cls"),
            "{codecs}"
        );
        assert!(codecs.contains("SHAPES = "), "{codecs}");
        // Composite wire codecs are gone!
        for forbidden in [
            "def e_Person",
            "def d_Person",
            "def e_union_",
            "def d_union_",
            "SD_CLASS",
            "SD_ENUM",
            "e_any",
            "d_any",
        ] {
            assert!(!codecs.contains(forbidden), "{forbidden}:\n{codecs}");
        }
    }

    #[test]
    fn names_the_generated_code_uses_are_reserved() {
        let mut pool = pool();
        pool.insert(
            name(&[], "init_native"),
            func(
                "init_native",
                vec![arg("_baml_c", Ty::Int, None), arg("_c", Ty::Int, None)],
                Ty::Int,
                40,
            ),
        );
        let sdk = generate(&pool);
        let root = file(&sdk, "__init__.py");
        assert!(
            root.contains("async def init_native_(_baml_c_=_baml_UNSET, _c=_baml_UNSET, *, _baml=None, **_baml_extra):"),
            "{root}"
        );
        assert!(root.contains("from ._baml_native import init as init_native\n"));
        assert!(file(&sdk, "__init__.pyi").contains("def init_native(path: str | None = None"));
    }

    #[test]
    fn bridge3_root_exports_are_reserved_for_root_symbols_and_namespaces() {
        let mut pool = pool();
        let list_ref_name = name(&[], "ListRef");
        pool.insert(
            list_ref_name.clone(),
            Symbol::Class(Class {
                explicit_name: None,
                constructible: true,
                name: list_ref_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![ClassProperty {
                    explicit_name: None,
                    name: BaseName::new("count"),
                    docstring: None,
                    ty: Ty::Int,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                }],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(45),
            }),
        );
        let list_ref_ty = Ty::Class(list_ref_name, Box::new([]));
        pool.insert(
            name(&[], "echo_list_ref"),
            func(
                "echo_list_ref",
                vec![arg("value", list_ref_ty.clone(), None)],
                list_ref_ty,
                50,
            ),
        );
        pool.insert(
            name(&["abi_info"], "ping"),
            func("ping", vec![], Ty::Int, 55),
        );

        let sdk = generate(&pool);
        let root = file(&sdk, "__init__.py");
        let stub = file(&sdk, "__init__.pyi");
        let codecs = file(&sdk, "_baml_codecs.py");

        // Runtime Bridge3 exports stay intact at the root.
        assert!(root.contains("    ListRef as ListRef,\n"), "{root}");
        assert!(root.contains("    abi_info as abi_info,\n"), "{root}");
        assert!(stub.contains("ListRef as ListRef"), "{stub}");
        assert!(stub.contains("abi_info as abi_info"), "{stub}");

        // User class `ListRef` is cleanly disambiguated to `ListRef_` across
        // `.py`, `.pyi`, and `_baml_codecs.py` while keeping wire name `"ListRef"`.
        assert!(root.contains("class ListRef_(_baml_rt.BamlRef):"), "{root}");
        assert!(root.contains("    _baml_qn = \"ListRef\""), "{root}");
        assert!(!root.contains("class ListRef("), "{root}");
        assert!(stub.contains("class ListRef_(_BamlRef):"), "{stub}");
        assert!(!stub.contains("class ListRef("), "{stub}");
        assert!(
            stub.contains(
                "async def echo_list_ref(value: ListRef_, *, _baml: _BamlOptions | None = None) -> ListRef_: ..."
            ),
            "{stub}"
        );
        assert!(
            codecs.contains("\"ListRef_\"") && codecs.contains("REF_CLASSES[\"ListRef\"] = _cls"),
            "{codecs}"
        );

        // Root namespace `abi_info` is disambiguated to `abi_info_`.
        assert!(
            sdk.files
                .contains_key(std::path::Path::new("abi_info_/__init__.py")),
            "expected disambiguated namespace package abi_info_/__init__.py"
        );
        assert!(
            !sdk.files
                .contains_key(std::path::Path::new("abi_info/__init__.py")),
            "root namespace `abi_info` must not collide with runtime export"
        );
        assert!(
            sdk.renames.iter().any(|r| r.fqn == "user.ListRef"
                && r.generated == "ListRef_"
                && r.reason == crate::IdentifierRenameReason::Collision),
            "{:?}",
            sdk.renames
        );
    }

    #[test]
    fn unsupported_function_keeps_a_raising_binding_and_is_reported() {
        let sdk = generate(&pool());
        let root = file(&sdk, "__init__.py");
        assert!(root.contains("Extract      = _define_function(\"user.Extract\""));
        assert!(!root.contains("Extract_sync"), "{root}");
        assert!(root.contains("from ._baml_native import define_function as _define_function"));
        assert!(
            sdk.skipped
                .iter()
                .any(|s| s.fqn == "user.Extract" && s.local && s.reason.contains("`type` values")),
            "{:?}",
            sdk.skipped
        );
        let codecs = file(&sdk, "_baml_codecs.py");
        assert!(codecs.contains(
            "    \"user.Extract\": \"parameter `shape`: `type` values need handles, not supported natively yet\",\n"
        ));
    }

    #[test]
    fn default_back_end_is_untouched() {
        let files = crate::to_source_code(&pool(), &[], NamingConvention::PreserveCase);
        assert!(!files.contains_key(std::path::Path::new("_baml_native.py")));
        assert!(!files.contains_key(std::path::Path::new("_baml_codecs.py")));
        let root = &files[std::path::Path::new("__init__.py")];
        assert!(root.contains("birthday      = _define_function(\"user.birthday\""));
        assert!(!root.contains("birthday_sync"), "{root}");
        assert!(root.contains("from baml_bridge import BamlRuntime, set_type_map"));
    }

    #[test]
    fn native_files_import_local_runtime_directly_without_baml_bridge() {
        let sdk = generate(&pool());
        for (path, content) in &sdk.files {
            if path.as_path() == std::path::Path::new("_baml_native.py") {
                continue;
            }
            assert!(
                !content.contains("from baml_bridge"),
                "{} still imports baml_bridge:\n{content}",
                path.display()
            );
        }
        assert!(file(&sdk, "experimental/__init__.py").contains("from .._baml_native import"));
        assert!(file(&sdk, "_invocation_types.pyi").contains("from ._baml_native import"));
    }

    #[test]
    fn parameter_named_like_call_spec_does_not_shadow_binding() {
        let mut pool = pool();
        pool.insert(
            name(&[], "foo"),
            func("foo", vec![arg("_baml_f_foo", Ty::Int, None)], Ty::Int, 40),
        );
        let sdk = generate(&pool);
        let root = file(&sdk, "__init__.py");
        assert!(
            root.contains("_baml_f_foo_ = _baml_rt.function_spec("),
            "{root}"
        );
        assert!(
            root.contains(
                "async def foo(_baml_f_foo=_baml_UNSET, *, _baml=None, **_baml_extra):\n    if _baml_extra: _baml_rt.unknown_arguments(\"user.foo\", _baml_extra)\n    return await _baml_f_foo_((_baml_f_foo, ), _baml)"
            ),
            "{root}"
        );
    }

    #[test]
    fn interface_views_allocate_distinct_names_reserve_upcast_and_allocate_view_methods() {
        use baml_sdkgen_types::{Implementation, ImplementationMethod, Interface, MethodAccess};

        let mut pool = SymbolPool::new();
        let cls_name = name(&[], "C");
        let cls_ty = Ty::Class(cls_name.clone(), Box::new([]));
        let make_method = |mname: &str, args: Vec<FunctionArgument>| Function {
            explicit_name: None,
            name: BaseName::new(mname),
            generic_params: vec![],
            docstring: None,
            arguments: args,
            return_type: Ty::Int,
            throws: None,
            watchers: vec![],
            origin: origin(20),
        };
        pool.insert(
            cls_name.clone(),
            Symbol::Class(Class {
                explicit_name: None,
                constructible: true,
                name: cls_name,
                generic_params: vec![],
                docstring: None,
                properties: vec![],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![make_method("upcast", vec![])],
                origin: origin(10),
            }),
        );
        for ns in ["a", "b"] {
            let iface_name = name(&[ns], "Animal");
            let impl_methods = vec![
                ImplementationMethod {
                    function: make_method("f", vec![arg("_baml", Ty::Int, None)]),
                    is_instance: true,
                    default: false,
                    access: MethodAccess::ViewAmbiguous,
                },
                ImplementationMethod {
                    function: make_method("f_sync", vec![]),
                    is_instance: true,
                    default: false,
                    access: MethodAccess::ViewAmbiguous,
                },
            ];
            pool.insert(
                iface_name.clone(),
                Symbol::Interface(Interface {
                    name: iface_name,
                    generic_params: vec![],
                    associated_types: vec![],
                    self_param: BaseName::new("Self"),
                    requires: vec![],
                    fields: vec![],
                    methods: vec![],
                    implementations: vec![Implementation {
                        for_ty: cls_ty.clone(),
                        generic_params: vec![],
                        interface_args: vec![],
                        associated_types: vec![],
                        methods: impl_methods,
                    }],
                    origin: origin(30),
                }),
            );
        }
        let sdk = generate(&pool);
        let root = file(&sdk, "__init__.py");
        let stub = file(&sdk, "__init__.pyi");
        assert!(root.contains("class _CAsAAnimal(_baml_rt.View):"), "{root}");
        assert!(root.contains("class _CAsBAnimal(_baml_rt.View):"), "{root}");
        assert!(
            root.contains("(\"user.a.Animal\", ()): _CAsAAnimal,"),
            "{root}"
        );
        assert!(
            root.contains("(\"user.b.Animal\", ()): _CAsBAnimal,"),
            "{root}"
        );
        assert!(root.contains("    upcast_ = "), "{root}");
        assert!(!root.contains("upcast__sync"), "{root}");
        assert!(root.contains("    def upcast(self, interface):"), "{root}");
        assert!(root.contains("    f = _baml_rt.on_target("), "{root}");
        assert!(root.contains("    f_sync = _baml_rt.on_target("), "{root}");
        assert!(!root.contains("f_sync_sync"), "{root}");
        assert!(
            stub.contains("async def f(self, _baml_: int, *, _baml: _BamlOptions | None = None)"),
            "{stub}"
        );
    }

    #[test]
    fn sync_client_mode_emits_unsuffixed_sync_bindings() {
        let sdk = crate::generate_native(
            &pool(),
            &[],
            NamingConvention::PreserveCase,
            crate::ClientMode::Sync,
        );
        let root = file(&sdk, "__init__.py");
        let stub = file(&sdk, "__init__.pyi");
        let exp = file(&sdk, "experimental/__init__.py");
        let exp_stub = file(&sdk, "experimental/__init__.pyi");
        assert!(root.contains(
            "_baml_f_birthday = _baml_rt.function_spec(0, \"user.birthday\", (\"p\", ), (False, ))\ndef birthday(p=_baml_UNSET, *, _baml=None, **_baml_extra):\n    if _baml_extra: _baml_rt.unknown_arguments(\"user.birthday\", _baml_extra)\n    return _baml_f_birthday((p, ), _baml)\n"
        ), "{root}");
        assert!(!root.contains("async def birthday"), "{root}");
        assert!(!root.contains("birthday_sync"), "{root}");
        assert!(
            stub.contains("\ndef birthday(") && !stub.contains("\nasync def birthday("),
            "{stub}"
        );
        assert!(exp.contains("invoke_sync as invoke"), "{exp}");
        assert!(
            exp_stub.contains("\ndef invoke(") && !exp_stub.contains("async def invoke("),
            "{exp_stub}"
        );
    }

    #[test]
    fn native_sdk_emits_single_baml_ref_class_with_zero_pydantic_or_ref_companions() {
        let mut pool = pool();
        pool.insert(
            name(&[], "containers"),
            func(
                "containers",
                vec![
                    arg("tags", Ty::List(Box::new(Ty::String)), None),
                    arg(
                        "roster",
                        Ty::Map {
                            key: Box::new(Ty::String),
                            value: Box::new(Ty::Union(vec![person_ty(), Ty::Null].into())),
                        },
                        None,
                    ),
                    arg("pair", Ty::Tuple(vec![Ty::Int, Ty::String].into()), None),
                    arg("raw", Ty::Uint8Array, None),
                    arg("big", Ty::Bigint, None),
                ],
                Ty::Future(Box::new(person_ty()), Box::new(Ty::Never)),
                50,
            ),
        );
        let sdk = generate(&pool);

        // Zero pydantic dependency anywhere in the generated native SDK!
        for (path, content) in &sdk.files {
            if path.as_path() == std::path::Path::new("_baml_native.py") {
                continue;
            }
            assert!(
                !content.contains("import pydantic") && !content.contains("BaseModel"),
                "{} still references pydantic/BaseModel:\n{content}",
                path.display()
            );
            if path.extension().and_then(|e| e.to_str()) == Some("py") {
                assert!(
                    !content.contains("import typing_extensions"),
                    "{} still imports typing_extensions at runtime:\n{content}",
                    path.display()
                );
            }
        }

        let root = file(&sdk, "__init__.py");
        assert!(root.contains("class Person(_baml_rt.BamlRef):"), "{root}");
        assert!(root.contains("    _baml_qn = \"Person\""), "{root}");
        assert!(
            root.contains("    def __new__(cls, name, age, nick=None):"),
            "{root}"
        );
        assert!(
            root.contains("    @property\n    def name(self):"),
            "{root}"
        );
        assert!(!root.contains("PersonRef"), "{root}");
        assert!(!root.contains("StringRef"), "{root}");
        assert!(!root.contains("BytesRef"), "{root}");
        assert!(!root.contains("BigIntRef"), "{root}");
        assert!(!root.contains("from_py"), "{root}");
        assert!(!root.contains("to_py"), "{root}");

        let stub = file(&sdk, "__init__.pyi");
        assert!(stub.contains("class Person(_BamlRef):"), "{stub}");
        assert!(
            stub.contains("    def __init__(self, name: str, age: int, nick: typing.Optional[str] = None) -> None: ..."),
            "{stub}"
        );
        assert!(
            stub.contains("    def downgrade(self) -> _WeakRef[Person]: ..."),
            "{stub}"
        );
        assert!(
            stub.contains("    def release(self) -> None: ..."),
            "{stub}"
        );
        assert!(
            stub.contains("    @property\n    def name(self) -> str: ..."),
            "{stub}"
        );
        assert!(
            stub.contains("    @name.setter\n    def name(self, value: str) -> None: ..."),
            "{stub}"
        );
        assert!(
            stub.contains(
                "async def birthday(p: Person, *, _baml: _BamlOptions | None = None) -> Person: ..."
            ),
            "{stub}"
        );
        assert!(
            stub.contains("async def containers(tags: _ListRef[str], roster: _MapRef[str, typing.Optional[Person]], pair: _TupleRef[int, str], raw: bytes, big: int, *, _baml: _BamlOptions | None = None) -> _FutureRef[Person]: ..."),
            "{stub}"
        );
        assert!(!stub.contains("PersonRef"), "{stub}");
        assert!(!stub.contains("StringRef"), "{stub}");
        assert!(!stub.contains("BytesRef"), "{stub}");
        assert!(!stub.contains("BigIntRef"), "{stub}");
        assert!(!stub.contains("from_py"), "{stub}");
        assert!(!stub.contains("to_py"), "{stub}");
    }

    fn realized_ty_to_expected_json(
        ty: &baml_type::RealizedTy<baml_type::realized_wire::WireHead>,
    ) -> serde_json::Value {
        use baml_type::{Freshness, FunctionParamMode, Literal, RealizedTy};
        use serde_json::json;

        let head_json = |h: &baml_type::realized_wire::WireHead| {
            json!({
                "type_tag": h.type_tag,
                "describe_type_id": h.describe_type_id,
                "qualified_name": h.qualified_name,
            })
        };

        match ty {
            RealizedTy::Int => json!({"kind": "int"}),
            RealizedTy::Bigint => json!({"kind": "bigint"}),
            RealizedTy::Float => json!({"kind": "float"}),
            RealizedTy::String => json!({"kind": "string"}),
            RealizedTy::Bool => json!({"kind": "bool"}),
            RealizedTy::Null => json!({"kind": "null"}),
            RealizedTy::Uint8Array => json!({"kind": "uint8_array"}),
            RealizedTy::Literal(lit, freshness) => {
                let freshness_str = match freshness {
                    Freshness::Regular => "regular",
                    Freshness::Fresh => "fresh",
                };
                match lit {
                    Literal::Int(v) => json!({
                        "kind": "literal",
                        "literal_kind": "int",
                        "value": v,
                        "freshness": freshness_str,
                    }),
                    Literal::Bigint(v) => json!({
                        "kind": "literal",
                        "literal_kind": "bigint",
                        "value_str": v.to_string(),
                        "freshness": freshness_str,
                    }),
                    Literal::Float(v) => json!({
                        "kind": "literal",
                        "literal_kind": "float",
                        "value": v,
                        "freshness": freshness_str,
                    }),
                    Literal::String(v) => json!({
                        "kind": "literal",
                        "literal_kind": "string",
                        "value": v,
                        "freshness": freshness_str,
                    }),
                    Literal::Bool(v) => json!({
                        "kind": "literal",
                        "literal_kind": "bool",
                        "value": v,
                        "freshness": freshness_str,
                    }),
                }
            }
            RealizedTy::Class(head, args) => json!({
                "kind": "class",
                "head": head_json(head),
                "type_args": args.iter().map(realized_ty_to_expected_json).collect::<Vec<_>>(),
            }),
            RealizedTy::Interface(head, generics, assoc) => json!({
                "kind": "interface",
                "head": head_json(head),
                "generics": generics.iter().map(realized_ty_to_expected_json).collect::<Vec<_>>(),
                "associated_types": assoc.iter().map(|(n, t)| json!({
                    "name": n.to_string(),
                    "ty": realized_ty_to_expected_json(t),
                })).collect::<Vec<_>>(),
            }),
            RealizedTy::Enum(head) => json!({
                "kind": "enum",
                "head": head_json(head),
            }),
            RealizedTy::EnumVariant(head, variant) => json!({
                "kind": "enum_variant",
                "head": head_json(head),
                "variant": variant.to_string(),
            }),
            RealizedTy::List(elem) => json!({
                "kind": "list",
                "element": realized_ty_to_expected_json(elem),
            }),
            RealizedTy::Map { key, value } => json!({
                "kind": "map",
                "key": realized_ty_to_expected_json(key),
                "value": realized_ty_to_expected_json(value),
            }),
            RealizedTy::Union(members) => json!({
                "kind": "union",
                "members": members.iter().map(realized_ty_to_expected_json).collect::<Vec<_>>(),
            }),
            RealizedTy::Function {
                params,
                ret,
                throws,
            } => json!({
                "kind": "function",
                "params": params.iter().map(|p| json!({
                    "name": p.name.as_ref().map(ToString::to_string),
                    "ty": realized_ty_to_expected_json(&p.ty),
                    "mode": match p.mode {
                        FunctionParamMode::Required => "required",
                        FunctionParamMode::Optional => "optional",
                    },
                })).collect::<Vec<_>>(),
                "ret": realized_ty_to_expected_json(ret),
                "throws": realized_ty_to_expected_json(throws),
            }),
            RealizedTy::Future(val, throws) => json!({
                "kind": "future",
                "value": realized_ty_to_expected_json(val),
                "throws": realized_ty_to_expected_json(throws),
            }),
            RealizedTy::Type => json!({"kind": "type"}),
            RealizedTy::Resource => json!({"kind": "resource"}),
            RealizedTy::PromptAst => json!({"kind": "prompt_ast"}),
            RealizedTy::TypeAlias(head) => json!({
                "kind": "type_alias",
                "head": head_json(head),
            }),
            RealizedTy::Unknown => json!({"kind": "unknown"}),
            RealizedTy::Never => json!({"kind": "never"}),
            RealizedTy::Tuple(elems) => json!({
                "kind": "tuple",
                "elements": elems.iter().map(realized_ty_to_expected_json).collect::<Vec<_>>(),
            }),
        }
    }

    #[test]
    fn decode_realized_ty_matches_all_golden_fixtures_in_python() {
        use std::{
            io::Write as _,
            process::{Command, Stdio},
        };

        let mut fixtures = baml_type::realized_wire::golden_fixtures();
        // Extra edge cases: i64::MIN / i64::MAX literals and describe_type_id = Some(0).
        fixtures.push((
            "literal_i64_min",
            baml_type::RealizedTy::Literal(
                baml_type::Literal::Int(i64::MIN),
                baml_type::Freshness::Regular,
            ),
        ));
        fixtures.push((
            "literal_i64_max",
            baml_type::RealizedTy::Literal(
                baml_type::Literal::Int(i64::MAX),
                baml_type::Freshness::Fresh,
            ),
        ));
        fixtures.push((
            "class_describe_id_zero",
            baml_type::RealizedTy::Class(
                baml_type::realized_wire::WireHead::new(0, Some(0), "user.Zero"),
                Box::new([]),
            ),
        ));

        let payload: Vec<serde_json::Value> = fixtures
            .iter()
            .map(|(label, ty)| {
                let raw = baml_type::realized_wire::encode_realized_ty(ty);
                let mut hex = String::with_capacity(raw.len() * 2);
                for b in &raw {
                    let _ = write!(hex, "{b:02x}");
                }
                serde_json::json!({
                    "label": label,
                    "hex": hex,
                    "expected": realized_ty_to_expected_json(ty),
                })
            })
            .collect();

        let runtime_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("native_runtime.py");

        let py_script = r#"
import importlib.util, json, struct, sys

spec = importlib.util.spec_from_file_location("_baml_native", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

def normalize_expected(node):
    if isinstance(node, dict):
        if node.get("kind") == "literal" and node.get("literal_kind") == "bigint":
            return {
                "kind": "literal",
                "literal_kind": "bigint",
                "value": int(node["value_str"]),
                "freshness": node["freshness"],
            }
        return {k: normalize_expected(v) for k, v in node.items()}
    if isinstance(node, list):
        return [normalize_expected(x) for x in node]
    return node

cases = json.load(sys.stdin)
assert len(cases) >= 27, f"expected >= 27 fixtures, got {len(cases)}"
seen_kinds = set()
for case in cases:
    label = case["label"]
    raw = bytes.fromhex(case["hex"])
    got = mod._decode_realized_ty(raw)
    exp = normalize_expected(case["expected"])
    assert got == exp, f"fixture {label!r} mismatch:\n  got: {got!r}\n  exp: {exp!r}"
    seen_kinds.add(got["kind"])
    desc = mod._realized_ty_to_desc(got)
    assert isinstance(desc, dict) and "kind" in desc, f"bad desc for {label!r}: {desc!r}"

assert len(seen_kinds) == 24, f"expected all 24 RealizedTy variants, saw {len(seen_kinds)}: {sorted(seen_kinds)}"

# Empty bytes for Literal::Bigint decodes to 0.
assert mod._decode_realized_ty(bytes([8, 1, 0, 0, 0, 0, 1])) == {
    "kind": "literal",
    "literal_kind": "bigint",
    "value": 0,
    "freshness": "regular",
}

# Depth limit: MAX_WIRE_DEPTH (100) succeeds, 101 and deep payloads fail cleanly.
at_limit = bytes([13] * 99 + [0])
decoded_at_limit = mod._decode_realized_ty(at_limit)
assert decoded_at_limit["kind"] == "list"
for bad_label, bad_bytes in [
    ("over_limit", bytes([13] * 100 + [0])),
    ("very_deep", bytes([13] * 5000 + [0])),
    ("empty", b""),
    ("trailing_bytes", b"\x00\x00"),
    ("unknown_discriminant", b"\x07"),
    ("truncated_list", b"\x0d"),
    ("bad_freshness", b"\x08\x00" + struct.pack("<q", 1) + b"\x63"),
    ("bad_param_mode", bytes([16, 1, 0, 0, 0, 0, 0, 42, 5, 28])),
    ("bad_head_option", bytes([11]) + struct.pack("<Q", 1) + bytes([2, 0, 0, 0, 0])),
    ("bad_param_option", bytes([16, 1, 0, 0, 0, 2, 0, 0, 5, 28])),
    ("bad_literal_tag", bytes([8, 9, 1])),
    ("bad_bool_byte", bytes([8, 4, 2, 1])),
    ("huge_union_len", bytes([15, 0xFF, 0xFF, 0xFF, 0xFF])),
    ("invalid_utf8", bytes([11]) + struct.pack("<Q", 1) + bytes([0, 2, 0, 0, 0, 0xFF, 0xFE])),
]:
    try:
        mod._decode_realized_ty(bad_bytes)
    except ValueError:
        pass
    else:
        raise AssertionError(f"expected ValueError for malformed input {bad_label!r}")

# Spot-check `_realized_ty_to_desc` translations
assert mod._realized_ty_to_desc({"kind": "uint8_array"}) == {"kind": "bytes"}
assert mod._realized_ty_to_desc({
    "kind": "union",
    "members": [{"kind": "int"}, {"kind": "null"}],
}) == {"kind": "optional", "of": {"kind": "int"}}
assert mod._realized_ty_to_desc({
    "kind": "list",
    "element": {
        "kind": "union",
        "members": [
            {"kind": "int"},
            {"kind": "literal", "literal_kind": "string", "value": "foo", "freshness": "regular"},
        ],
    },
}) == {
    "kind": "list",
    "of": {"kind": "union", "members": [{"kind": "int"}, {"kind": "literal", "value": "foo"}]},
}
print("GOLDEN_REALIZED_TY_DECODE_OK")
"#;

        let py = std::env::var("BAML_NATIVE_E2E_PYTHON").unwrap_or_else(|_| "python3".to_string());
        let mut child = Command::new(py)
            .arg("-c")
            .arg(py_script)
            .arg(&runtime_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn python3");
        {
            let stdin = child.stdin.as_mut().expect("stdin");
            stdin
                .write_all(serde_json::to_string(&payload).unwrap().as_bytes())
                .expect("write fixtures JSON");
        }
        let output = child.wait_with_output().expect("wait python3");
        assert!(
            output.status.success(),
            "Python RealizedTy golden fixture test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("GOLDEN_REALIZED_TY_DECODE_OK"),
            "missing success marker"
        );
    }

    #[test]
    fn future_return_imports_inner_ok_type_across_leaves() {
        let mut p = SymbolPool::new();
        let widget_name = name(&["models"], "Widget");
        let err_name = name(&["errs"], "Boom");
        p.insert(
            widget_name.clone(),
            Symbol::Class(Class {
                name: widget_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![ClassProperty {
                    name: BaseName::new("id"),
                    docstring: None,
                    ty: Ty::Int,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    explicit_name: None,
                }],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(0),
                constructible: true,
                explicit_name: None,
            }),
        );
        p.insert(
            err_name.clone(),
            Symbol::Class(Class {
                name: err_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(1),
                constructible: true,
                explicit_name: None,
            }),
        );
        p.insert(
            name(&["api"], "fetch"),
            func(
                "fetch",
                vec![],
                Ty::Future(
                    Box::new(Ty::Class(widget_name, Box::new([]))),
                    Box::new(Ty::Class(err_name, Box::new([]))),
                ),
                2,
            ),
        );

        let files = crate::generate_native(
            &p,
            &[],
            NamingConvention::PreserveCase,
            baml_sdkgen_types::ClientMode::Sync,
        )
        .files;
        let api_pyi = &files[&std::path::PathBuf::from("api/__init__.pyi")];
        assert!(
            api_pyi.contains("from .. import models"),
            "expected Future ok-type leaf import in api/__init__.pyi:\n{api_pyi}"
        );
        assert!(
            api_pyi.contains("_FutureRef[models.Widget]"),
            "expected _FutureRef[models.Widget] in api/__init__.pyi:\n{api_pyi}"
        );
        assert!(
            !api_pyi.contains("from .. import errs"),
            "err type of Future is not rendered in Python and should not be imported:\n{api_pyi}"
        );
    }

    #[test]
    fn view_fields_substitute_direct_and_inherited_interface_type_args() {
        use baml_sdkgen_types::{
            Implementation, ImplementationMethod, Interface, InterfaceMethod, InterfaceRequirement,
            MethodAccess, ParamTy,
        };

        let mut p = SymbolPool::new();
        let tag_name = name(&["models"], "Tag");
        p.insert(
            tag_name.clone(),
            Symbol::Class(Class {
                name: tag_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(0),
                constructible: true,
                explicit_name: None,
            }),
        );

        let parent_name = name(&[], "Parent");
        let cell_name = name(&[], "Cell");
        let fixed_child_name = name(&[], "FixedChild");
        let int_cell_name = name(&[], "IntCell");
        let pair_name = name(&[], "Pair");
        let box_name = name(&[], "Holder");

        let prop = |n: &str, ty: Ty| ClassProperty {
            name: BaseName::new(n),
            docstring: None,
            ty,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
            explicit_name: None,
        };
        let tv = |i: u32, n: &str| Ty::TypeVar(ParamTy::new(i, BaseName::new(n)));

        p.insert(
            int_cell_name.clone(),
            Symbol::Class(Class {
                name: int_cell_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![prop("value", Ty::Int), prop("parent_val", Ty::Int)],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(1),
                constructible: true,
                explicit_name: None,
            }),
        );
        p.insert(
            pair_name.clone(),
            Symbol::Class(Class {
                name: pair_name.clone(),
                generic_params: vec![BaseName::new("A"), BaseName::new("B")],
                docstring: None,
                properties: vec![prop("a", tv(0, "A")), prop("b", tv(1, "B"))],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(2),
                constructible: true,
                explicit_name: None,
            }),
        );
        p.insert(
            box_name.clone(),
            Symbol::Class(Class {
                name: box_name.clone(),
                generic_params: vec![BaseName::new("X")],
                docstring: None,
                properties: vec![prop("own", tv(0, "X"))],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(3),
                constructible: true,
                explicit_name: None,
            }),
        );

        let get_fn = |ret: Ty| Function {
            name: BaseName::new("get"),
            generic_params: vec![],
            docstring: None,
            arguments: vec![],
            return_type: ret,
            throws: None,
            watchers: vec![],
            origin: origin(10),
            explicit_name: None,
        };

        p.insert(
            parent_name.clone(),
            Symbol::Interface(Interface {
                name: parent_name.clone(),
                generic_params: vec![BaseName::new("U")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![prop("parent_val", tv(0, "U"))],
                methods: vec![],
                implementations: vec![],
                origin: origin(4),
            }),
        );
        p.insert(
            cell_name.clone(),
            Symbol::Interface(Interface {
                name: cell_name,
                generic_params: vec![BaseName::new("T")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name.clone(),
                    args: vec![tv(0, "T")],
                }],
                fields: vec![prop("value", tv(0, "T"))],
                methods: vec![InterfaceMethod {
                    function: get_fn(tv(0, "T")),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![
                    Implementation {
                        for_ty: Ty::Class(int_cell_name, Box::new([])),
                        generic_params: vec![],
                        interface_args: vec![Ty::Int],
                        associated_types: vec![],
                        methods: vec![ImplementationMethod {
                            function: get_fn(Ty::Int),
                            is_instance: true,
                            default: false,
                            access: MethodAccess::Plain,
                        }],
                    },
                    Implementation {
                        for_ty: Ty::Class(pair_name, Box::new([tv(0, "A"), tv(1, "B")])),
                        generic_params: vec![BaseName::new("A"), BaseName::new("B")],
                        interface_args: vec![tv(1, "B")],
                        associated_types: vec![],
                        methods: vec![ImplementationMethod {
                            function: get_fn(tv(1, "B")),
                            is_instance: true,
                            default: false,
                            access: MethodAccess::Plain,
                        }],
                    },
                ],
                origin: origin(5),
            }),
        );
        p.insert(
            fixed_child_name.clone(),
            Symbol::Interface(Interface {
                name: fixed_child_name,
                generic_params: vec![BaseName::new("T")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name,
                    args: vec![Ty::Class(tag_name, Box::new([]))],
                }],
                fields: vec![prop("own", tv(0, "T"))],
                methods: vec![InterfaceMethod {
                    function: get_fn(tv(0, "T")),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![Implementation {
                    for_ty: Ty::Class(box_name, Box::new([tv(0, "X")])),
                    generic_params: vec![BaseName::new("X")],
                    interface_args: vec![tv(0, "X")],
                    associated_types: vec![],
                    methods: vec![ImplementationMethod {
                        function: get_fn(tv(0, "X")),
                        is_instance: true,
                        default: false,
                        access: MethodAccess::Plain,
                    }],
                }],
                origin: origin(6),
            }),
        );

        let files = crate::generate_native(
            &p,
            &[],
            NamingConvention::PreserveCase,
            baml_sdkgen_types::ClientMode::Sync,
        )
        .files;
        let root_pyi = &files[&std::path::PathBuf::from("__init__.pyi")];

        // IntCell view: T -> int, U -> int (no undeclared T/U).
        let int_view_start = root_pyi
            .find("class _IntCellAs")
            .expect("IntCell view in __init__.pyi");
        let int_view =
            &root_pyi[int_view_start..int_view_start + 300.min(root_pyi.len() - int_view_start)];
        assert!(
            int_view.contains("    value: int\n") && int_view.contains("    parent_val: int\n"),
            "IntCell view fields should substitute to int:\n{int_view}"
        );
        assert!(
            !int_view.contains("value: T") && !int_view.contains("parent_val: U"),
            "IntCell view fields must not leak uninstantiated TypeVars:\n{int_view}"
        );

        // Pair<A, B> view for Cell<B>: value: B, parent_val: B.
        let pair_view_start = root_pyi
            .find("class _PairAs")
            .expect("Pair view in __init__.pyi");
        let pair_view =
            &root_pyi[pair_view_start..pair_view_start + 300.min(root_pyi.len() - pair_view_start)];
        assert!(
            pair_view.contains("    value: B\n") && pair_view.contains("    parent_val: B\n"),
            "Pair view fields should substitute to B:\n{pair_view}"
        );

        // Holder<X> view for FixedChild<X> requires Parent<models.Tag>: own: X, parent_val: models.Tag,
        // and `from . import models` must be imported!
        let holder_view_start = root_pyi
            .find("class _HolderAs")
            .expect("Holder view in __init__.pyi");
        let holder_view = &root_pyi
            [holder_view_start..holder_view_start + 300.min(root_pyi.len() - holder_view_start)];
        assert!(
            holder_view.contains("    own: X\n")
                && holder_view.contains("    parent_val: models.Tag\n"),
            "Holder view fields should substitute inherited requires arg:\n{holder_view}"
        );
        assert!(
            root_pyi.contains("from . import models"),
            "Holder view substituted field type should pull in `models` import:\n{root_pyi}"
        );
    }

    #[test]
    fn interface_requires_substitutes_type_args_in_stub_and_virtual_method() {
        use baml_sdkgen_types::{Interface, InterfaceMethod, InterfaceRequirement, ParamTy};

        let mut p = SymbolPool::new();
        let tv = |i: u32, n: &str| Ty::TypeVar(ParamTy::new(i, BaseName::new(n)));
        let prop = |n: &str, ty: Ty| ClassProperty {
            name: BaseName::new(n),
            docstring: None,
            ty,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
            explicit_name: None,
        };

        let parent_name = name(&[], "Parent");
        let child_name = name(&[], "Child");
        let str_child_name = name(&[], "StrChild");

        p.insert(
            parent_name.clone(),
            Symbol::Interface(Interface {
                name: parent_name.clone(),
                generic_params: vec![BaseName::new("U"), BaseName::new("V")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![prop("p_field", tv(0, "U"))],
                methods: vec![InterfaceMethod {
                    function: Function {
                        name: BaseName::new("peek"),
                        generic_params: vec![],
                        docstring: None,
                        arguments: vec![arg("x", tv(0, "U"), None)],
                        return_type: tv(1, "V"),
                        throws: None,
                        watchers: vec![],
                        origin: origin(1),
                        explicit_name: None,
                    },
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![],
                origin: origin(0),
            }),
        );
        p.insert(
            child_name.clone(),
            Symbol::Interface(Interface {
                name: child_name,
                generic_params: vec![BaseName::new("T")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name.clone(),
                    args: vec![Ty::String, tv(0, "T")],
                }],
                fields: vec![prop("c_field", tv(0, "T"))],
                methods: vec![InterfaceMethod {
                    function: Function {
                        name: BaseName::new("own"),
                        generic_params: vec![],
                        docstring: None,
                        arguments: vec![],
                        return_type: tv(0, "T"),
                        throws: None,
                        watchers: vec![],
                        origin: origin(3),
                        explicit_name: None,
                    },
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![],
                origin: origin(2),
            }),
        );
        p.insert(
            str_child_name.clone(),
            Symbol::Interface(Interface {
                name: str_child_name,
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name,
                    args: vec![Ty::String, Ty::Int],
                }],
                fields: vec![],
                methods: vec![],
                implementations: vec![],
                origin: origin(4),
            }),
        );

        let files = crate::generate_native(
            &p,
            &[],
            NamingConvention::PreserveCase,
            baml_sdkgen_types::ClientMode::Sync,
        )
        .files;
        let root_pyi = &files[&std::path::PathBuf::from("__init__.pyi")];
        let root_py = &files[&std::path::PathBuf::from("__init__.py")];

        // Child<T> requires Parent<string, T>: stub substitutes U -> str, V -> _Child_T.
        assert!(
            root_pyi.contains("    p_field: str\n")
                && root_pyi.contains(
                    "    def peek(self, x: str, *, _baml: _BamlOptions | None = None) -> _Child_T: ...\n"
                ),
            "Child stub should substitute Parent's type args:\n{root_pyi}"
        );
        assert!(
            !root_pyi.contains("_Child__U") && !root_pyi.contains("_Child__V"),
            "Child stub must not invent stray TypeVars for substituted Parent params:\n{root_pyi}"
        );
        // StrChild requires Parent<string, int>: stub substitutes U -> str, V -> int.
        assert!(
            root_pyi.contains(
                "    def peek(self, x: str, *, _baml: _BamlOptions | None = None) -> int: ...\n"
            ),
            "StrChild stub should substitute Parent<string, int>:\n{root_pyi}"
        );

        // Runtime virtual_method carries owner_type_params, def_arg_tmpls, and owner_qn.
        assert!(
            root_py.contains(
                r#"    peek = _baml_rt.virtual_method("<dyn Parent>.peek", "sync", ["self", "x"], [], ["U", "V"], "peek", ["T"], [{"kind": "string"}, {"kind": "erased", "type_param": 0}], "Child")"#
            ),
            "Child.peek should pass substituted def_arg_tmpls to virtual_method:\n{root_py}"
        );
        assert!(
            root_py.contains(
                r#"    peek = _baml_rt.virtual_method("<dyn Parent>.peek", "sync", ["self", "x"], [], ["U", "V"], "peek", [], [{"kind": "string"}, {"kind": "int"}], "StrChild")"#
            ),
            "StrChild.peek should pass fixed def_arg_tmpls to virtual_method:\n{root_py}"
        );
    }

    #[test]
    fn native_interface_tokens_transitive_closure_follows_fields_and_methods() {
        use baml_sdkgen_types::{Interface, InterfaceMethod, InterfaceRequirement};

        let dep_name = |n: &str| Name::new(BaseName::new("dep"), vec![], BaseName::new(n));
        let empty_iface = |n: Name, span: u32| {
            Symbol::Interface(Interface {
                name: n,
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![],
                methods: vec![],
                implementations: vec![],
                origin: origin(span),
            })
        };

        let field_iface = dep_name("FieldIface");
        let param_iface = dep_name("ParamIface");
        let ret_iface = dep_name("RetIface");
        let future_err_iface = dep_name("FutureErrIface");
        let throws_iface = dep_name("ThrowsIface");
        let req_iface = dep_name("ReqIface");
        let req_arg_iface = dep_name("ReqArgIface");

        let mut p = SymbolPool::new();
        for (i, n) in [
            &field_iface,
            &param_iface,
            &ret_iface,
            &future_err_iface,
            &throws_iface,
            &req_arg_iface,
        ]
        .into_iter()
        .enumerate()
        {
            p.insert(
                n.clone(),
                empty_iface(n.clone(), u32::try_from(i).unwrap_or(u32::MAX)),
            );
        }
        p.insert(
            req_iface.clone(),
            Symbol::Interface(Interface {
                name: req_iface.clone(),
                generic_params: vec![BaseName::new("T")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![],
                methods: vec![],
                implementations: vec![],
                origin: origin(10),
            }),
        );
        p.insert(
            name(&[], "Root"),
            Symbol::Interface(Interface {
                name: name(&[], "Root"),
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: req_iface,
                    args: vec![Ty::Interface(req_arg_iface, Box::new([]), Box::new([]))],
                }],
                fields: vec![ClassProperty {
                    name: BaseName::new("items"),
                    docstring: None,
                    ty: Ty::List(Box::new(Ty::Interface(
                        field_iface,
                        Box::new([]),
                        Box::new([]),
                    ))),
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    explicit_name: None,
                }],
                methods: vec![InterfaceMethod {
                    function: Function {
                        name: BaseName::new("work"),
                        generic_params: vec![],
                        docstring: None,
                        arguments: vec![arg(
                            "m",
                            Ty::Map {
                                key: Box::new(Ty::String),
                                value: Box::new(Ty::Interface(
                                    param_iface,
                                    Box::new([]),
                                    Box::new([]),
                                )),
                            },
                            None,
                        )],
                        return_type: Ty::Future(
                            Box::new(Ty::Interface(ret_iface, Box::new([]), Box::new([]))),
                            Box::new(Ty::Interface(future_err_iface, Box::new([]), Box::new([]))),
                        ),
                        throws: Some(Ty::Interface(throws_iface, Box::new([]), Box::new([]))),
                        watchers: vec![],
                        origin: origin(12),
                        explicit_name: None,
                    },
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![],
                origin: origin(11),
            }),
        );

        let files = crate::generate_native(
            &p,
            &[],
            NamingConvention::PreserveCase,
            baml_sdkgen_types::ClientMode::Sync,
        )
        .files;
        let dep_py = &files[&std::path::PathBuf::from("vendor/dep/__init__.py")];
        let dep_pyi = &files[&std::path::PathBuf::from("vendor/dep/__init__.pyi")];
        for iface in [
            "FieldIface",
            "ParamIface",
            "RetIface",
            "FutureErrIface",
            "ThrowsIface",
            "ReqIface",
            "ReqArgIface",
        ] {
            assert!(
                dep_py.contains(&format!("class {iface}(_baml_rt.BamlInterface):")),
                "expected `{iface}` in dep/__init__.py:\n{dep_py}"
            );
            assert!(
                dep_pyi.contains(&format!("class {iface}(")),
                "expected `{iface}` in dep/__init__.pyi:\n{dep_pyi}"
            );
        }
    }

    #[test]
    fn shapes_json_includes_impls_and_iface_requires() {
        use baml_sdkgen_types::{Implementation, Interface, InterfaceRequirement, ParamTy};

        let tv = |i: u32, n: &str| Ty::TypeVar(ParamTy::new(i, BaseName::new(n)));
        let mut p = SymbolPool::new();
        let pair_name = name(&[], "Pair");
        let int_box_name = name(&[], "IntBox");
        let parent_name = name(&[], "Parent");
        let child_name = name(&[], "Child");

        p.insert(
            pair_name.clone(),
            Symbol::Class(Class {
                name: pair_name.clone(),
                generic_params: vec![BaseName::new("A"), BaseName::new("B")],
                docstring: None,
                properties: vec![],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(0),
                constructible: true,
                explicit_name: None,
            }),
        );
        p.insert(
            int_box_name.clone(),
            Symbol::Class(Class {
                name: int_box_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(1),
                constructible: true,
                explicit_name: None,
            }),
        );
        p.insert(
            parent_name.clone(),
            Symbol::Interface(Interface {
                name: parent_name.clone(),
                generic_params: vec![BaseName::new("U"), BaseName::new("V")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![],
                methods: vec![],
                implementations: vec![],
                origin: origin(2),
            }),
        );
        p.insert(
            child_name.clone(),
            Symbol::Interface(Interface {
                name: child_name,
                generic_params: vec![BaseName::new("T")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name,
                    args: vec![Ty::String, tv(0, "T")],
                }],
                fields: vec![],
                methods: vec![],
                implementations: vec![
                    Implementation {
                        for_ty: Ty::Class(pair_name, Box::new([tv(0, "A"), tv(1, "B")])),
                        generic_params: vec![BaseName::new("A"), BaseName::new("B")],
                        interface_args: vec![tv(1, "B")],
                        associated_types: vec![],
                        methods: vec![],
                    },
                    Implementation {
                        for_ty: Ty::Class(int_box_name, Box::new([])),
                        generic_params: vec![],
                        interface_args: vec![Ty::Int],
                        associated_types: vec![],
                        methods: vec![],
                    },
                ],
                origin: origin(3),
            }),
        );

        let files = crate::generate_native(
            &p,
            &[],
            NamingConvention::PreserveCase,
            baml_sdkgen_types::ClientMode::Sync,
        )
        .files;
        let codecs = &files[&std::path::PathBuf::from("_baml_codecs.py")];
        let shapes_line = codecs
            .lines()
            .find(|l| l.starts_with("SHAPES = "))
            .expect("SHAPES line in _baml_codecs.py");
        let shapes_str: String =
            serde_json::from_str(&shapes_line["SHAPES = ".len()..]).expect("SHAPES string literal");
        let shapes: Json = serde_json::from_str(&shapes_str).expect("SHAPES JSON");

        assert_eq!(
            shapes["impls"]["Pair"],
            json!([[
                "Child",
                [{"kind": "erased", "type_param": 0}, {"kind": "erased", "type_param": 1}],
                [{"kind": "erased", "type_param": 1}]
            ]])
        );
        assert_eq!(
            shapes["impls"]["IntBox"],
            json!([["Child", [], [{"kind": "int"}]]])
        );
        assert_eq!(
            shapes["iface_requires"]["Child"],
            json!([["Parent", [{"kind": "string"}, {"kind": "erased", "type_param": 0}]]])
        );
    }

    #[test]
    fn native_runtime_interface_resolution_and_exact_narrowing_in_python() {
        use std::process::Command;

        let runtime_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("native_runtime.py");

        let py_script = r#"
import importlib.util, sys

spec = importlib.util.spec_from_file_location("_baml_native", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

# Build a lightweight _State without loading a native .so.
st = object.__new__(mod._State)
st.types = [
    {"id": 0, "name": "Box", "qualified_name": "Box", "kind": "class", "type_params": 1, "fields": []},
    {"id": 1, "name": "Pair", "qualified_name": "Pair", "kind": "class", "type_params": 2, "fields": []},
    {"id": 2, "name": "IntBox", "qualified_name": "IntBox", "kind": "class", "type_params": 0, "fields": []},
    {"id": 3, "name": "Mapped", "qualified_name": "Mapped", "kind": "class", "type_params": 1, "fields": []},
    {"id": 4, "name": "HiddenPair", "qualified_name": "HiddenPair", "kind": "class", "type_params": 2, "fields": []},
    {"id": 5, "name": "Named", "qualified_name": "Named", "kind": "interface", "fields": []},
    {"id": 6, "name": "OtherIface", "qualified_name": "OtherIface", "kind": "interface", "fields": []},
    {
        "id": 7, "name": "Container", "qualified_name": "Container", "kind": "interface", "type_params": 1,
        "fields": [{"name": "value", "type": {"kind": "erased", "type_param": 0}}],
    },
    {
        "id": 8, "name": "Parent", "qualified_name": "Parent", "kind": "interface", "type_params": 2,
        "fields": [
            {"name": "p_first", "type": {"kind": "erased", "type_param": 0}},
            {"name": "p_second", "type": {"kind": "erased", "type_param": 1}},
        ],
    },
    {"id": 9, "name": "Child", "qualified_name": "Child", "kind": "interface", "type_params": 1, "fields": []},
    {"id": 10, "name": "StrChild", "qualified_name": "StrChild", "kind": "interface", "fields": []},
]
st.type_by_name = {t["qualified_name"]: t for t in st.types}
st.class_qn = {}
st.describe = {
    "types": st.types,
    "functions": [
        # Unlisted/dynamic class HiddenPair<A, B> implements Container<B> discovered via describe.functions
        {
            "id": 100,
            "name": "<HiddenPair<A, B> as Container<B>>.peek",
            "class": 4,
            "method_of": 4,
            "interface": {
                "kind": "interface",
                "id": 7,
                "name": "Container",
                "args": [{"kind": "erased", "type_param": 1}],
            },
            "params": [
                {
                    "name": "self",
                    "type": {
                        "kind": "class",
                        "id": 4,
                        "name": "HiddenPair",
                        "args": [
                            {"kind": "erased", "type_param": 0},
                            {"kind": "erased", "type_param": 1},
                        ],
                    },
                }
            ],
            "returns": {"kind": "erased", "type_param": 1},
        },
    ],
}
shapes = {
    "impls": {
        "Pair": [
            [
                "Container",
                [{"kind": "erased", "type_param": 0}, {"kind": "erased", "type_param": 1}],
                [{"kind": "erased", "type_param": 1}],
            ],
        ],
        "IntBox": [
            ["Container", [], [{"kind": "int"}]],
            ["StrChild", [], []],
        ],
        "Mapped": [
            ["Container", [{"kind": "erased", "type_param": 0}], [{"kind": "int"}]],
        ],
        "Box": [
            ["Container", [{"kind": "erased", "type_param": 0}], [{"kind": "erased", "type_param": 0}]],
            ["Container", [{"kind": "int"}], [{"kind": "string"}]],
            ["Child", [{"kind": "erased", "type_param": 0}], [{"kind": "erased", "type_param": 0}]],
        ],
    },
    "iface_requires": {
        "Child": [["Parent", [{"kind": "string"}, {"kind": "erased", "type_param": 0}]]],
        "StrChild": [["Parent", [{"kind": "string"}, {"kind": "int"}]]],
    },
}
st._load_interface_metadata(shapes)

class Box(mod.BamlRef):
    _baml_qn = "Box"
    _baml_type_id = 0

class Pair(mod.BamlRef):
    _baml_qn = "Pair"
    _baml_type_id = 1

class IntBox(mod.BamlRef):
    _baml_qn = "IntBox"
    _baml_type_id = 2

class Mapped(mod.BamlRef):
    _baml_qn = "Mapped"
    _baml_type_id = 3

class Named(mod.BamlInterface):
    _baml_qn = "Named"
    _baml_type_id = 5

class OtherIface(mod.BamlInterface):
    _baml_qn = "OtherIface"
    _baml_type_id = 6

class Container(mod.BamlInterface):
    _baml_qn = "Container"
    _baml_type_id = 7

class Parent(mod.BamlInterface):
    _baml_qn = "Parent"
    _baml_type_id = 8

class Child(mod.BamlInterface):
    _baml_qn = "Child"
    _baml_type_id = 9

class StrChild(mod.BamlInterface):
    _baml_qn = "StrChild"
    _baml_type_id = 10

for cls in (Box, Pair, IntBox, Mapped, Named, OtherIface, Container, Parent, Child, StrChild):
    st.class_qn[cls] = cls._baml_qn

def make_ref(cls, desc_ty, type_args=()):
    obj = object.__new__(cls)
    object.__setattr__(obj, "_baml_state", st)
    object.__setattr__(obj, "_baml_hid", 1)
    object.__setattr__(obj, "_baml_ref", None)
    object.__setattr__(obj, "_baml_fin", None)
    object.__setattr__(obj, "_baml_released", False)
    object.__setattr__(obj, "_baml_realized_ty", None)
    object.__setattr__(obj, "_baml_type_args", tuple(type_args))
    object.__setattr__(obj, "_baml_rtid", 0xFFFFFFFF)
    object.__setattr__(obj, "_baml_desc_ty", desc_ty)
    object.__setattr__(obj, "_baml_inst_kind", mod._HANDLE_KIND_INSTANCE)
    object.__setattr__(obj, "_baml_inst_tid", cls._baml_type_id)
    return obj

box_int = make_ref(Box, {"kind": "class", "id": 0, "qualified_name": "Box", "args": [{"kind": "int"}]}, ({"kind": "int"},))
box_bool = make_ref(Box, {"kind": "class", "id": 0, "qualified_name": "Box", "args": [{"kind": "bool"}]}, ({"kind": "bool"},))
box_named = make_ref(
    Box,
    {"kind": "class", "id": 0, "qualified_name": "Box", "args": [{"kind": "interface", "id": 5, "qualified_name": "Named"}]},
    ({"kind": "interface", "id": 5, "qualified_name": "Named"},),
)
box_container_int = make_ref(
    Box,
    {"kind": "class", "id": 0, "qualified_name": "Box", "args": [{"kind": "interface", "id": 7, "qualified_name": "Container", "args": [{"kind": "int"}]}]},
    ({"kind": "interface", "id": 7, "qualified_name": "Container", "args": [{"kind": "int"}]},),
)
pair_str_int = make_ref(
    Pair,
    {"kind": "class", "id": 1, "qualified_name": "Pair", "args": [{"kind": "string"}, {"kind": "int"}]},
    ({"kind": "string"}, {"kind": "int"}),
)
int_box = make_ref(IntBox, {"kind": "class", "id": 2, "qualified_name": "IntBox"}, ())
mapped_str = make_ref(
    Mapped,
    {"kind": "class", "id": 3, "qualified_name": "Mapped", "args": [{"kind": "string"}]},
    ({"kind": "string"},),
)
hidden_pair = make_ref(
    Container,
    {"kind": "class", "id": 4, "qualified_name": "HiddenPair", "args": [{"kind": "string"}, {"kind": "int"}]},
    ({"kind": "int"},),
)

# --- Finding #7: exact invariant narrowing ---
assert isinstance(box_int, Box[int]) is True
assert isinstance(box_int, Box[Named]) is False
assert box_int.as_concrete(Box[Named]) is None
assert isinstance(box_named, Box[Named]) is True
assert isinstance(box_named, Box[OtherIface]) is False
assert box_named.as_concrete(Box[OtherIface]) is None
assert isinstance(box_container_int, Box[Container[int]]) is True
assert isinstance(box_container_int, Box[Container[str]]) is False

# --- Findings #6/#8/#9: st.resolve_iface_args ---
assert st.resolve_iface_args(pair_str_int, "Container") == [{"kind": "int"}]
assert st.resolve_iface_args(int_box, "Container") == [{"kind": "int"}]
assert st.resolve_iface_args(mapped_str, "Container") == [{"kind": "int"}]
# Specialized Box<int> -> Container<string> beats generic Box<T> -> Container<T>
assert st.resolve_iface_args(box_int, "Container") == [{"kind": "string"}]
assert st.resolve_iface_args(box_bool, "Container") == [{"kind": "bool"}]
# Transitive requires: Box<int> -> Child<int> -> Parent<string, int>
assert st.resolve_iface_args(box_int, "Parent") == [{"kind": "string"}, {"kind": "int"}]
# Non-generic transitive requires: IntBox -> StrChild -> Parent<string, int>
assert st.resolve_iface_args(int_box, "Parent") == [{"kind": "string"}, {"kind": "int"}]
# Unlisted class from describe.functions fallback
assert st.resolve_iface_args(hidden_pair, "Container") == [{"kind": "int"}]

# --- Finding #6: _infer on interface parameter ---
tmpl_container_t = {"kind": "interface", "id": 7, "name": "Container", "args": [{"kind": "erased", "type_param": 0}]}
obs = [[]]
mod._infer(st, tmpl_container_t, pair_str_int, obs, False)
assert mod._resolve_obs(obs[0], None) == {"kind": "int"}, obs

obs = [[]]
mod._infer(st, tmpl_container_t, int_box, obs, False)
assert mod._resolve_obs(obs[0], None) == {"kind": "int"}, obs

# Nested list<Container<T>> with ListRef[Pair[str, int]]
list_ref = object.__new__(mod.ListRef)
object.__setattr__(list_ref, "_elem_t", pair_str_int._baml_desc_ty)
obs = [[]]
mod._infer(st, {"kind": "list", "of": tmpl_container_t}, list_ref, obs, False)
assert mod._resolve_obs(obs[0], None) == {"kind": "int"}, obs

# --- Finding #4 & #8: virtual_method & _GenericCall._type_args ---
parent_peek_entry = {
    "id": 200,
    "name": "<dyn Parent>.peek",
    "type_param_names": ["U", "V"],
    "params": [{"name": "self", "type": {"kind": "interface", "id": 8, "name": "Parent"}}],
}
container_peek_entry = {
    "id": 201,
    "name": "<dyn Container>.peek",
    "type_param_names": ["T"],
    "params": [{"name": "self", "type": {"kind": "interface", "id": 7, "name": "Container"}}],
}

# Child<T> requires Parent<string, T>: Child[int].peek(obj) binds U=string, V=int
child_peek = mod.virtual_method(
    "<dyn Parent>.peek", "sync", ["self"], [], ["U", "V"], "peek",
    ["T"], [{"kind": "string"}, {"kind": "erased", "type_param": 0}], "Child",
)
assert child_peek._call._type_args(st, parent_peek_entry, {"self": box_int}, None, None, iface_args=(int,)) == [
    {"kind": "string"},
    {"kind": "int"},
]
# Unsubscripted Child.peek(box_int) also binds U=string, V=int
assert child_peek._call._type_args(st, parent_peek_entry, {"self": box_int}, None, None) == [
    {"kind": "string"},
    {"kind": "int"},
]
# Arity mismatch on Child[int, str].peek(...) raises TypeError
try:
    child_peek._bind_iface_args((int, str))(box_int)
except TypeError:
    pass
else:
    raise AssertionError("expected TypeError for Child[int, str].peek arity mismatch")

# StrChild requires Parent<string, int>: StrChild.peek(int_box) binds U=string, V=int
str_child_peek = mod.virtual_method(
    "<dyn Parent>.peek", "sync", ["self"], [], ["U", "V"], "peek",
    [], [{"kind": "string"}, {"kind": "int"}], "StrChild",
)
assert str_child_peek._call._type_args(st, parent_peek_entry, {"self": int_box}, None, None) == [
    {"kind": "string"},
    {"kind": "int"},
]

# Unspecialized Container.peek(pair_str_int) binds T=int (NOT str!)
container_peek = mod.virtual_method("<dyn Container>.peek", "sync", ["self"], [], ["T"], "peek")
assert container_peek._call._type_args(st, container_peek_entry, {"self": pair_str_int}, None, None) == [
    {"kind": "int"},
]
# Unspecialized Container.peek(int_box) binds T=int
assert container_peek._call._type_args(st, container_peek_entry, {"self": int_box}, None, None) == [
    {"kind": "int"},
]

# --- Finding #9: _iface_field_desc uses resolved interface type args ---
assert pair_str_int._iface_field_desc("Container", "value") == (7, 0, {"kind": "int"})
assert int_box._iface_field_desc("Container", "value") == (7, 0, {"kind": "int"})
assert mapped_str._iface_field_desc("Container", "value") == (7, 0, {"kind": "int"})
assert box_int._iface_field_desc("Parent", "p_first") == (8, 0, {"kind": "string"})
assert box_int._iface_field_desc("Parent", "p_second") == (8, 1, {"kind": "int"})

print("PYTHON_INTERFACE_RUNTIME_TESTS_OK")
"#;

        let py = std::env::var("BAML_NATIVE_E2E_PYTHON").unwrap_or_else(|_| "python3".to_string());
        let output = Command::new(py)
            .arg("-c")
            .arg(py_script)
            .arg(&runtime_path)
            .output()
            .expect("spawn python3");
        assert!(
            output.status.success(),
            "Python interface runtime test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("PYTHON_INTERFACE_RUNTIME_TESTS_OK"),
            "missing success marker"
        );
    }

    #[test]
    fn interface_stub_methods_include_baml_options_and_sanitize_params() {
        use baml_sdkgen_types::{Interface, InterfaceMethod};

        let mut p = SymbolPool::new();
        let iface_name = name(&["ifaces"], "Greeter");
        p.insert(
            iface_name.clone(),
            Symbol::Interface(Interface {
                name: iface_name,
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![],
                methods: vec![
                    InterfaceMethod {
                        function: Function {
                            name: BaseName::new("ping"),
                            generic_params: vec![],
                            docstring: None,
                            arguments: vec![],
                            return_type: Ty::String,
                            throws: None,
                            watchers: vec![],
                            origin: origin(1),
                            explicit_name: None,
                        },
                        is_instance: true,
                        default: false,
                    },
                    InterfaceMethod {
                        function: Function {
                            name: BaseName::new("greet"),
                            generic_params: vec![],
                            docstring: None,
                            arguments: vec![
                                arg("from", Ty::String, None),
                                arg("self", Ty::Int, None),
                                arg("_baml", Ty::Bool, Some(FunctionArgumentDefault::Null)),
                            ],
                            return_type: Ty::String,
                            throws: None,
                            watchers: vec![],
                            origin: origin(2),
                            explicit_name: None,
                        },
                        is_instance: true,
                        default: false,
                    },
                ],
                implementations: vec![],
                origin: origin(0),
            }),
        );

        let sync_files = crate::generate_native(
            &p,
            &[],
            NamingConvention::PreserveCase,
            baml_sdkgen_types::ClientMode::Sync,
        )
        .files;
        let sync_pyi = &sync_files[&std::path::PathBuf::from("ifaces/__init__.pyi")];
        assert_eq!(
            sync_pyi
                .matches("from .._invocation_types import BamlOptions as _BamlOptions")
                .count(),
            1,
            "interface-only leaf should import _BamlOptions exactly once:\n{sync_pyi}"
        );
        assert!(
            sync_pyi
                .contains("    def ping(self, *, _baml: _BamlOptions | None = None) -> str: ...\n"),
            "zero-arg interface method stub should accept _baml:\n{sync_pyi}"
        );
        assert!(
            sync_pyi.contains(
                "    def greet(self, from_: str, self_: int, _baml_: bool = ..., *, _baml: _BamlOptions | None = None) -> str: ...\n"
            ),
            "interface method stub should sanitize keywords/collisions and append _baml:\n{sync_pyi}"
        );

        let async_files = crate::generate_native(
            &p,
            &[],
            NamingConvention::PreserveCase,
            baml_sdkgen_types::ClientMode::Async,
        )
        .files;
        let async_pyi = &async_files[&std::path::PathBuf::from("ifaces/__init__.pyi")];
        assert!(
            async_pyi.contains(
                "    async def ping(self, *, _baml: _BamlOptions | None = None) -> str: ...\n"
            ),
            "async interface method stub should accept _baml:\n{async_pyi}"
        );

        // A leaf that already has a function should not duplicate the _BamlOptions import.
        p.insert(
            name(&["ifaces"], "helper"),
            func("helper", vec![], Ty::Int, 3),
        );
        let mixed_files = crate::generate_native(
            &p,
            &[],
            NamingConvention::PreserveCase,
            baml_sdkgen_types::ClientMode::Sync,
        )
        .files;
        let mixed_pyi = &mixed_files[&std::path::PathBuf::from("ifaces/__init__.pyi")];
        assert_eq!(
            mixed_pyi
                .matches("from .._invocation_types import BamlOptions as _BamlOptions")
                .count(),
            1,
            "mixed leaf must not duplicate _BamlOptions import:\n{mixed_pyi}"
        );
    }

    #[test]
    fn property_field_name_does_not_shadow_property_decorator_on_interfaces_or_views() {
        use std::process::Command;

        use baml_sdkgen_types::{
            Implementation, ImplementationMethod, Interface, InterfaceMethod, MethodAccess,
        };

        let prop = |n: &str, ty: Ty| ClassProperty {
            name: BaseName::new(n),
            docstring: None,
            ty,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
            explicit_name: None,
        };

        let iface_name = name(&[], "HasProp");
        let cls_name = name(&[], "Item");
        let ping_fn = Function {
            name: BaseName::new("ping"),
            generic_params: vec![],
            docstring: None,
            arguments: vec![],
            return_type: Ty::String,
            throws: None,
            watchers: vec![],
            origin: origin(3),
            explicit_name: None,
        };

        let mut p = SymbolPool::new();
        p.insert(
            cls_name.clone(),
            Symbol::Class(Class {
                name: cls_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![prop("property", Ty::String), prop("other", Ty::Int)],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(0),
                constructible: true,
                explicit_name: None,
            }),
        );
        p.insert(
            iface_name.clone(),
            Symbol::Interface(Interface {
                name: iface_name,
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![prop("property", Ty::String), prop("other", Ty::Int)],
                methods: vec![InterfaceMethod {
                    function: ping_fn.clone(),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![Implementation {
                    for_ty: Ty::Class(cls_name, Box::new([])),
                    generic_params: vec![],
                    interface_args: vec![],
                    associated_types: vec![],
                    methods: vec![ImplementationMethod {
                        function: ping_fn,
                        is_instance: true,
                        default: false,
                        access: MethodAccess::ViewAmbiguous,
                    }],
                }],
                origin: origin(1),
            }),
        );

        let files = crate::generate_native(
            &p,
            &[],
            NamingConvention::PreserveCase,
            baml_sdkgen_types::ClientMode::Sync,
        )
        .files;
        let root_py = &files[&std::path::PathBuf::from("__init__.py")];
        assert!(
            root_py.contains("class HasProp(_baml_rt.BamlInterface):")
                && root_py.contains("    @_baml_rt._property\n    def property(self):")
                && root_py.contains("    @_baml_rt._property\n    def other(self):"),
            "interface and view with a `property` field must use @_baml_rt._property:\n{root_py}"
        );
        assert!(
            !root_py.contains("    @property\n"),
            "no bare @property should remain on classes/interfaces/views with a `property` field:\n{root_py}"
        );

        // Execute the generated class/interface/view definitions in Python to verify
        // class creation succeeds (no `TypeError: 'property' object is not callable`).
        let runtime_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("native_runtime.py");
        let py_script = r#"
import importlib.util, sys, types

pkg = types.ModuleType("fake_pkg")
pkg.__path__ = []
sys.modules["fake_pkg"] = pkg
codecs = types.ModuleType("fake_pkg._baml_codecs")
codecs._OK = [False] * 16
sys.modules["fake_pkg._baml_codecs"] = codecs

spec = importlib.util.spec_from_file_location("fake_pkg._baml_native", sys.argv[1])
rt = importlib.util.module_from_spec(spec)
sys.modules["fake_pkg._baml_native"] = rt
spec.loader.exec_module(rt)

src = sys.argv[2]
inv = types.ModuleType("fake_pkg._invocation_types")
inv.BamlOptions = dict
sys.modules["fake_pkg._invocation_types"] = inv
ref = types.ModuleType("fake_pkg.reflect")
sys.modules["fake_pkg.reflect"] = ref
ns = {"__name__": "fake_pkg", "__package__": "fake_pkg"}
exec(compile(src, "<generated>", "exec"), ns)

HasProp = ns["HasProp"]
Item = ns["Item"]
assert isinstance(HasProp.property, property)
assert isinstance(HasProp.other, property)
assert isinstance(Item.property, property)
assert isinstance(Item.other, property)
view_classes = [v for k, v in ns.items() if isinstance(v, type) and issubclass(v, rt.View) and v is not rt.View]
assert len(view_classes) == 1, view_classes
V = view_classes[0]
assert isinstance(V.property, property)
assert isinstance(V.other, property)
print("PROPERTY_SHADOW_TEST_OK")
"#;
        let py = std::env::var("BAML_NATIVE_E2E_PYTHON").unwrap_or_else(|_| "python3".to_string());
        let output = Command::new(py)
            .arg("-c")
            .arg(py_script)
            .arg(&runtime_path)
            .arg(root_py)
            .output()
            .expect("spawn python3");
        assert!(
            output.status.success(),
            "Python property-shadowing test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("PROPERTY_SHADOW_TEST_OK"),
            "missing success marker"
        );
    }

    #[test]
    fn ty_to_desc_json_expands_non_recursive_aliases_and_preserves_recursive() {
        use baml_sdkgen_types::TypeAlias;

        let mut p = SymbolPool::new();
        let str_alias = name(&[], "StrAlias");
        let chain_alias = name(&[], "ListStrAlias");
        let rec_alias = name(&[], "JsonVal");
        let loop_a = name(&[], "LoopA");
        let loop_b = name(&[], "LoopB");

        p.insert(
            str_alias.clone(),
            Symbol::TypeAlias(TypeAlias {
                name: str_alias.clone(),
                resolves_to: Ty::String,
                recursive: false,
                origin: origin(0),
            }),
        );
        p.insert(
            chain_alias.clone(),
            Symbol::TypeAlias(TypeAlias {
                name: chain_alias.clone(),
                resolves_to: Ty::List(Box::new(Ty::TypeAlias(str_alias.clone()))),
                recursive: false,
                origin: origin(1),
            }),
        );
        p.insert(
            rec_alias.clone(),
            Symbol::TypeAlias(TypeAlias {
                name: rec_alias.clone(),
                resolves_to: Ty::Union(
                    vec![
                        Ty::Int,
                        Ty::List(Box::new(Ty::TypeAlias(rec_alias.clone()))),
                    ]
                    .into(),
                ),
                recursive: true,
                origin: origin(2),
            }),
        );
        p.insert(
            loop_a.clone(),
            Symbol::TypeAlias(TypeAlias {
                name: loop_a.clone(),
                resolves_to: Ty::TypeAlias(loop_b.clone()),
                recursive: false,
                origin: origin(3),
            }),
        );
        p.insert(
            loop_b.clone(),
            Symbol::TypeAlias(TypeAlias {
                name: loop_b,
                resolves_to: Ty::TypeAlias(loop_a.clone()),
                recursive: false,
                origin: origin(4),
            }),
        );

        let empty_tp = HashMap::new();
        assert_eq!(
            ty_to_desc_json(&Ty::TypeAlias(str_alias), &empty_tp, None, &p),
            json!({"kind": "string"})
        );
        assert_eq!(
            ty_to_desc_json(&Ty::TypeAlias(chain_alias), &empty_tp, None, &p),
            json!({"kind": "list", "of": {"kind": "string"}})
        );
        assert_eq!(
            ty_to_desc_json(&Ty::TypeAlias(rec_alias), &empty_tp, None, &p),
            json!({"kind": "alias", "qualified_name": "JsonVal"})
        );
        // Cycle guard terminates safely and emits alias descriptor on back-edge.
        assert_eq!(
            ty_to_desc_json(&Ty::TypeAlias(loop_a), &empty_tp, None, &p),
            json!({"kind": "alias", "qualified_name": "LoopA"})
        );
    }

    #[test]
    fn native_runtime_reused_unlisted_handle_honors_interface_in_both_crossing_orders() {
        use std::process::Command;

        let runtime_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("native_runtime.py");

        let py_script = r#"
import gc, importlib.util, json, sys, threading, weakref

spec = importlib.util.spec_from_file_location("_baml_native", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

# Build a lightweight mock native library tracking handle releases, field gets/sets,
# and handle_is_type conformance checks.
released_hids = []
field_store = {}  # (hid, tid, idx) -> str value
conformance = {
    # Concrete unlisted class Secret (rtid=0) implements Named (id=2), OtherIface (id=3),
    # ReleaseIface (id=4), and Container<int> (id=5).
    (0, "Named"): True,
    (0, "OtherIface"): True,
    (0, "ReleaseIface"): True,
    (0, "Container"): True,
    # Registered concrete class Person (rtid=1) implements Named (id=2).
    (1, "Named"): True,
}

class FakeLib:
    def baml_lib_release(self, hid):
        released_hids.append(hid)
        return mod._OK

    def baml_lib_handle_is_type(self, hid, tj, n, out_ptr):
        desc = json.loads(bytes(tj[:n]).decode("utf-8"))
        # Look up rtid via handle table
        rtid = handle_rtids.get(hid, -1)
        qn = desc.get("qualified_name") or (
            st.types[desc["id"]]["qualified_name"]
            if desc.get("id") is not None and desc["id"] < len(st.types)
            else None
        )
        ok = conformance.get((rtid, qn), False)
        if ok and qn == "Container":
            args = desc.get("args") or []
            ok = len(args) == 1 and args[0].get("kind") == "int"
        out_ptr._obj.value = 1 if ok else 0
        return mod._OK

    def baml_lib_field_get(self, hid, tid, idx, buf, cap, out_len_ptr, take_id_ptr):
        val = field_store[(hid, tid, idx)]
        w = bytearray()
        if isinstance(val, int):
            w.append(mod._SLOT_INT)
            w += mod._I64p(val)
        else:
            b = val.encode("utf-8")
            w.append(mod._SLOT_STRING)
            w += mod._U32p(len(b))
            w += b
        buf[: len(w)] = bytes(w)
        out_len_ptr._obj.value = len(w)
        return mod._OK

    def baml_lib_field_set(self, hid, tid, idx, raw, n):
        val, _ = st.decode_slot(bytes(raw[:n]), 0, None)
        field_store[(hid, tid, idx)] = val
        return mod._OK

handle_rtids = {}

st = object.__new__(mod._State)
mod._state = st
st.lib = FakeLib()
st.release = st.lib.baml_lib_release
st.broken = None
st._intern_lock = threading.Lock()
st._intern = weakref.WeakValueDictionary()
st._rt_lock = threading.Lock()
st._is_type_cache = {}
st._realized_types = {
    0: {"kind": "class", "head": {"qualified_name": "Secret", "describe_type_id": 0}, "args": []},
    1: {"kind": "class", "head": {"qualified_name": "Person", "describe_type_id": 1}, "args": []},
}
st._realized_descs = {
    0: {"kind": "class", "id": 0, "qualified_name": "Secret"},
    1: {"kind": "class", "id": 1, "qualified_name": "Person"},
}
st.types = [
    {"id": 0, "name": "Secret", "qualified_name": "Secret", "kind": "class", "fields": []},
    {"id": 1, "name": "Person", "qualified_name": "Person", "kind": "class", "fields": []},
    {
        "id": 2, "name": "Named", "qualified_name": "Named", "kind": "interface",
        "fields": [{"name": "name", "type": {"kind": "string"}}],
    },
    {
        "id": 3, "name": "OtherIface", "qualified_name": "OtherIface", "kind": "interface",
        "fields": [{"name": "tag", "type": {"kind": "string"}}],
    },
    {
        "id": 4, "name": "ReleaseIface", "qualified_name": "ReleaseIface", "kind": "interface",
        "fields": [],
    },
    {
        "id": 5, "name": "Container", "qualified_name": "Container", "kind": "interface", "type_params": 1,
        "fields": [{"name": "item", "type": {"kind": "erased", "type_param": 0}}],
    },
]
st.type_by_name = {t["qualified_name"]: t for t in st.types}
st.describe = {"types": st.types, "functions": []}
st._impls = {}
st._iface_requires = {}

class Person(mod.BamlRef):
    _baml_qn = "Person"
    _baml_type_id = 1

class Named(mod.BamlInterface):
    __baml_interface_fqn__ = "user.Named"
    _baml_qn = "Named"
    _baml_type_id = 2
    __slots__ = ()

    @property
    def name(self):
        return self._iface_field_get("Named", "name")

    @name.setter
    def name(self, value):
        self._iface_field_set("Named", "name", value)

    def label(self):
        return f"label:{self.name}"

class OtherIface(mod.BamlInterface):
    __baml_interface_fqn__ = "user.OtherIface"
    _baml_qn = "OtherIface"
    _baml_type_id = 3
    __slots__ = ()

    @property
    def tag(self):
        return self._iface_field_get("OtherIface", "tag")

    def describe_tag(self):
        return f"tag:{self.tag}"

class ReleaseIface(mod.BamlInterface):
    __baml_interface_fqn__ = "user.ReleaseIface"
    _baml_qn = "ReleaseIface"
    _baml_type_id = 4
    __slots__ = ()

    def release(self):
        return "custom-virtual-release"

class Container(mod.BamlInterface):
    __baml_interface_fqn__ = "user.Container"
    _baml_qn = "Container"
    _baml_type_id = 5
    __slots__ = ()

    @property
    def item(self):
        return self._iface_field_get("Container", "item")

st.ref_class_by_tid = {1: Person}
st.ref_class_by_qn = {"Person": Person}
st._iface_by_tid = {2: Named, 3: OtherIface, 4: ReleaseIface, 5: Container}
st._iface_by_qn = {"Named": Named, "OtherIface": OtherIface, "ReleaseIface": ReleaseIface, "Container": Container}
st.class_qn = {
    Person: "Person",
    Named: "Named",
    OtherIface: "OtherIface",
    ReleaseIface: "ReleaseIface",
    Container: "Container",
}

named_t = {"kind": "interface", "id": 2, "qualified_name": "Named"}
other_t = {"kind": "interface", "id": 3, "qualified_name": "OtherIface"}
release_t = {"kind": "interface", "id": 4, "qualified_name": "ReleaseIface"}
container_int_t = {"kind": "interface", "id": 5, "qualified_name": "Container", "args": [{"kind": "int"}]}
unknown_t = {"kind": "unknown"}

# === Order 1: unknown FIRST, then Named, then OtherIface, then Container[int] (all alive simultaneously) ===
hid1 = 0x101
handle_rtids[hid1] = 0
field_store[(hid1, 2, 0)] = "alice"
field_store[(hid1, 3, 0)] = "vip"
field_store[(hid1, 5, 0)] = 42

raw1 = st.wrap_ref_handle(hid1, mod._HANDLE_KIND_INSTANCE, 0, unknown_t)
assert type(raw1) is mod.BamlRef
assert released_hids == []

v_named1 = st.wrap_ref_handle(hid1, mod._HANDLE_KIND_INSTANCE, 0, named_t)
# Duplicate C ABI refcount was released on intern hit.
assert released_hids == [hid1]
assert v_named1.name == "alice"
assert v_named1.label() == "label:alice"
v_named1.name = "bob"
assert field_store[(hid1, 2, 0)] == "bob"
assert v_named1.name == "bob"
assert isinstance(v_named1, Named)
assert isinstance(v_named1, mod.BamlInterface)
assert isinstance(v_named1, mod.BamlRef)
assert v_named1 == raw1 and raw1 == v_named1
assert hash(v_named1) == hash(raw1)
assert v_named1._baml_hid == raw1._baml_hid == hid1
assert v_named1.as_concrete() is raw1

# Passing the interface view back across the wire works for Named, OtherIface, and unknown.
for target_t in (named_t, other_t, unknown_t):
    with mod._EncodeFrame(st) as frame:
        buf = bytearray()
        st.encode_slot(v_named1, target_t, buf)
        frame.take()
        assert buf[0] == mod._SLOT_HANDLE
        assert mod._U64u(buf, 1)[0] == hid1

# Same handle requested as OtherIface while both raw1 and v_named1 are alive.
v_other1 = st.wrap_ref_handle(hid1, mod._HANDLE_KIND_INSTANCE, 0, other_t)
assert released_hids == [hid1, hid1]
assert v_other1.tag == "vip"
assert v_other1.describe_tag() == "tag:vip"
assert v_other1 == v_named1 and v_other1 == raw1
assert hash(v_other1) == hash(v_named1)

# Generic interface Container[int] on unlisted field-only class resolves item: int via view's iargs.
v_cont1 = st.wrap_ref_handle(hid1, mod._HANDLE_KIND_INSTANCE, 0, container_int_t)
assert isinstance(v_cont1, Container[int])
assert not isinstance(v_cont1, Container[str])
assert v_cont1.item == 42

# Dropping raw1 while views remain alive must NOT release the underlying handle.
released_hids.clear()
del raw1, v_other1, v_cont1
gc.collect()
assert released_hids == []
assert v_named1.name == "bob"

# Dropping the last view releases the canonical owner's handle exactly once.
del v_named1
gc.collect()
assert released_hids == [hid1]

# === Order 2: Named FIRST, then unknown, then OtherIface (all alive simultaneously) ===
released_hids.clear()
hid2 = 0x202
handle_rtids[hid2] = 0
field_store[(hid2, 2, 0)] = "carol"
field_store[(hid2, 3, 0)] = "beta"

v_named2 = st.wrap_ref_handle(hid2, mod._HANDLE_KIND_INSTANCE, 0, named_t)
assert released_hids == []
assert v_named2.name == "carol"
assert v_named2.label() == "label:carol"
assert isinstance(v_named2, Named)

raw2 = st.wrap_ref_handle(hid2, mod._HANDLE_KIND_INSTANCE, 0, unknown_t)
assert released_hids == [hid2]
assert type(raw2) is mod.BamlRef
assert raw2 == v_named2 and v_named2 == raw2
assert hash(raw2) == hash(v_named2)

v_other2 = st.wrap_ref_handle(hid2, mod._HANDLE_KIND_INSTANCE, 0, other_t)
assert v_other2.tag == "beta"
assert v_other2 == v_named2

# Explicit release() on one view releases the canonical owner and marks all wrappers released.
released_hids.clear()
v_named2.release()
assert released_hids == [hid2]
assert raw2._baml_released is True
assert v_other2._baml_released is True
assert not isinstance(v_named2, Named)
try:
    _ = v_other2.tag
except mod.ReleasedHandleError:
    pass
else:
    raise AssertionError("expected ReleasedHandleError after sibling view release()")

# === Interface declaring a BAML method named `release` ===
released_hids.clear()
hid3 = 0x303
handle_rtids[hid3] = 0
v_rel = st.wrap_ref_handle(hid3, mod._HANDLE_KIND_INSTANCE, 0, release_t)
assert v_rel.release() == "custom-virtual-release"
assert released_hids == []
mod.release(v_rel)
assert released_hids == [hid3]
assert v_rel._baml_released is True

# === Registered concrete class keeps strict `a is b` identity across crossing orders ===
released_hids.clear()
hid4 = 0x404
handle_rtids[hid4] = 1
p_unknown = st.wrap_ref_handle(hid4, mod._HANDLE_KIND_INSTANCE, 1, unknown_t)
p_named = st.wrap_ref_handle(hid4, mod._HANDLE_KIND_INSTANCE, 1, named_t)
assert type(p_unknown) is Person
assert p_named is p_unknown
assert released_hids == [hid4]

print("REUSED_HANDLE_INTERFACE_TESTS_OK")
"#;

        let py = std::env::var("BAML_NATIVE_E2E_PYTHON").unwrap_or_else(|_| "python3".to_string());
        let output = Command::new(py)
            .arg("-c")
            .arg(py_script)
            .arg(&runtime_path)
            .output()
            .expect("spawn python3");
        assert!(
            output.status.success(),
            "Python reused-handle interface test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("REUSED_HANDLE_INTERFACE_TESTS_OK"),
            "missing success marker"
        );
    }
}
