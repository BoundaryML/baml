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

const BRIDGE3_ROOT_EXPORTS: &[&str] = &[
    "abi_info",
    "BamlRef",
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
    _names: &PythonNames,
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
}
