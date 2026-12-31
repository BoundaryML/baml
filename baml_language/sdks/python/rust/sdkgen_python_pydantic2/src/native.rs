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

use baml_sdkgen_types::{NFn, NTy, Name, NativeCaps, NativePlan, SymbolPool, describe_name};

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
    writeln!(out, "SHAPES = {}", py_string(&shapes)).unwrap();
    out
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
            name: BaseName::new(n),
            docstring: None,
            ty,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
        };
        Symbol::Class(Class {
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
                name: list_ref_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![ClassProperty {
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
}
