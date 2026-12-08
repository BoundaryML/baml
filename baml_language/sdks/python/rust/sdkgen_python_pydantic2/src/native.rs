//! The native back end (`backend = "native"`): the SDK calls the program
//! compiled to a shared library (`baml pack --native --shared`) instead of
//! the embedded engine behind `baml_bridge`.
//!
//! Everything that does not depend on how calls are made (classes, enums,
//! aliases, `.pyi` stubs, names, layout) is emitted by the shared code
//! unchanged. This module adds:
//!
//! - `_baml_native.py`: the runtime, the same file for every program
//!   (`native_runtime.py`). It is generated into the package rather than
//!   shipped as a package of its own, so an SDK needs nothing beyond the
//!   standard library and pydantic, and runtime and codecs cannot drift.
//! - `_baml_codecs.py`: one encoder and one decoder per class and enum the
//!   supported functions reach, a self-describing encoder per union, and an
//!   argument encoder and result decoder per function.
//! - a body for each function the library can run, in place of today's
//!   `_define_function(...)` line. Functions it cannot run (LLM functions,
//!   streams, methods, handle types) keep that line, which the native
//!   runtime turns into a function raising `NativeUnavailableError`.
//!
//! Decoded objects are built without validation (BAML checked them): a
//! pydantic model by setting its `__dict__`, the fastest correct way measured
//! (`reports/host-codec-styles.md`: 13.2 µs against 17.7 µs validating and
//! 23.5 µs `model_construct` for the nested profile).

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
};

use baml_base::Literal;
use baml_sdkgen_types::{
    DTy, NFn, NThrows, NTy, Name, NativeCaps, NativePlan, SymbolPool, describe_name,
};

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
    /// Supported free functions, by FQN, to their index in `FUNCS`.
    pub(crate) function_index: BTreeMap<String, usize>,
    /// `(FQN, describe name, parameter count)` in index order.
    functions: Vec<(String, String, usize)>,
    class_index: HashMap<(Name, Vec<NTy>), usize>,
    enum_index: HashMap<Name, usize>,
    /// FQN of every function and method → whether it is the project's own.
    local: HashMap<String, bool>,
    /// The per-type codecs the generated module defines beyond classes and
    /// unions: their names by type key, and those still to be written.
    codecs: RefCell<TypeCodecs>,
}

/// One generated codec per distinct type: every function's parameters and
/// result name these, and so does each union decoder inside a class.
#[derive(Default)]
struct TypeCodecs {
    names: HashMap<(bool, String), String>,
    taken: HashSet<String>,
    pending: Vec<(String, Codec)>,
}

enum Codec {
    Enc(NTy),
    Dec(DTy),
}

/// Names `_baml_codecs.py` imports or defines besides its per-type codecs:
/// a generated codec never takes one (`e_bigint` the codec would hide
/// `e_bigint` the helper it calls).
const CODECS_MODULE_NAMES: &[&str] = &[
    "annotations",
    "importlib",
    "typing",
    "_Enum",
    "_rt",
    "MISMATCH",
    "_UNSET",
    "ArgError",
    "BamlError",
    "as_float",
    "as_int",
    "as_str",
    "bad_argument",
    "bad_value",
    "NOFIELD",
    "check_json",
    "class_arg",
    "d_any",
    "is_int",
    "is_mapping",
    "is_str",
    "missing_field",
    "d_bigint",
    "d_bool",
    "d_bytes",
    "d_float",
    "d_int",
    "d_null",
    "d_str",
    "e_any",
    "e_bigint",
    "literal_decoder",
    "e_int",
    "e_float",
    "e_bool",
    "e_str",
    "e_bytes",
    "_F64p",
    "_F64u",
    "_I64p",
    "_I64u",
    "_U32p",
    "_U32u",
    "_U64p",
    "_U64u",
    "FnSpec",
    "closure",
    "enc_fn",
    "handle_obj",
    "handle_of",
    "HostValue",
    "host_value_bytes",
    "host_value_of",
    "_OK",
    "_new",
    "_osa",
    "_BOOL",
    "FUNCS",
    "FUNC_ARITY",
    "WHY",
    "GENERIC",
    "NAMES",
    "SD_CLASS",
    "SD_ENUM",
    "_bind_classes",
    "SITES",
    "SHAPES",
];

impl NativeCtx {
    pub(crate) fn build(pool: &SymbolPool) -> Self {
        // Python implements everything the library has.
        let plan = NativePlan::build(pool, NativeCaps::ALL);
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
        // Free functions and methods, by FQN (methods as `<class>.<name>`).
        for (fqn, f) in &plan.functions {
            if let Ok(f) = f {
                function_index.insert(fqn.clone(), functions.len());
                functions.push((fqn.clone(), f.describe_name.clone(), f.params.len()));
            }
        }
        let class_index = plan
            .classes
            .iter()
            .enumerate()
            .map(|(i, c)| ((c.name.clone(), c.args.clone()), i))
            .collect();
        let enum_index = plan
            .enums
            .iter()
            .enumerate()
            .map(|(i, e)| (e.name.clone(), i))
            .collect();
        let ctx = Self {
            plan,
            function_index,
            functions,
            class_index,
            enum_index,
            local,
            codecs: RefCell::new(TypeCodecs {
                taken: CODECS_MODULE_NAMES
                    .iter()
                    .map(|n| (*n).to_string())
                    .collect(),
                ..TypeCodecs::default()
            }),
        };
        // Every type at a function boundary, named once, in function order.
        for (fqn, _, _) in &ctx.functions {
            let f = ctx.plan.function(fqn).expect("supported").clone();
            for (_, t) in &f.params {
                ctx.enc_of(t);
            }
            ctx.dec_of(&ctx.plan.returns[fqn]);
        }
        ctx
    }

    /// The generated module's encoder of type `t` (typed form).
    pub(crate) fn enc_of(&self, t: &NTy) -> String {
        match t {
            NTy::Int => "e_int".into(),
            NTy::Float => "e_float".into(),
            NTy::Bool => "e_bool".into(),
            NTy::String => "e_str".into(),
            NTy::Bytes => "e_bytes".into(),
            NTy::Any => "e_any".into(),
            NTy::Class(n, a) => format!("e_c{}", self.class_index[&(n.clone(), a.clone())]),
            NTy::Union(i) => format!("s_u{i}"),
            _ => self.codec_name(
                "e_",
                format!("{t:?}"),
                &t.key(&self.plan),
                Codec::Enc(t.clone()),
            ),
        }
    }

    /// The generated module's decoder of shape `d` (`(value, p)`).
    pub(crate) fn dec_of(&self, d: &DTy) -> String {
        match d {
            DTy::Leaf(NTy::Int) => "d_int".into(),
            DTy::Leaf(NTy::Float) => "d_float".into(),
            DTy::Leaf(NTy::Bool) => "d_bool".into(),
            DTy::Leaf(NTy::String) => "d_str".into(),
            DTy::Leaf(NTy::Bytes) => "d_bytes".into(),
            DTy::Leaf(NTy::Bigint | NTy::BigintLit(_)) => "d_bigint".into(),
            DTy::Leaf(NTy::Null) => "d_null".into(),
            DTy::Leaf(NTy::Any) => "d_any".into(),
            DTy::Leaf(NTy::Class(n, a)) => {
                format!("d_c{}", self.class_index[&(n.clone(), a.clone())])
            }
            _ => self.codec_name("d_", dident(d), &dkey(&self.plan, d), Codec::Dec(d.clone())),
        }
    }

    /// The codec named for a type: `identity` tells types apart (union
    /// members in their order as written, which is part of the type here),
    /// `readable` gives the name.
    fn codec_name(&self, prefix: &str, identity: String, readable: &str, what: Codec) -> String {
        let enc = prefix == "e_";
        let key = identity;
        let mut c = self.codecs.borrow_mut();
        if let Some(n) = c.names.get(&(enc, key.clone())) {
            return n.clone();
        }
        let base = format!("{prefix}{}", type_ident(readable));
        let mut name = base.clone();
        let mut k = 2;
        while c.taken.contains(&name) {
            name = format!("{base}_{k}");
            k += 1;
        }
        c.taken.insert(name.clone());
        c.names.insert((enc, key), name.clone());
        c.pending.push((name.clone(), what));
        name
    }

    fn take_pending(&self) -> Option<(String, Codec)> {
        let mut c = self.codecs.borrow_mut();
        if c.pending.is_empty() {
            None
        } else {
            Some(c.pending.remove(0))
        }
    }

    /// `(fqn, reason)` of each function the native back end leaves to a
    /// raising stub, for the generator's skip report.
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

/// Rewrites the generated tree's imports of the bridge runtime
/// (`from baml_bridge... import X`) to the package's own `_baml_native`
/// module, which defines the same names. `depth` is the number of package
/// directories above the file (0 for the SDK root). Done as one pass over
/// the finished text so the default back end's rendering stays untouched.
pub(crate) fn relocate_runtime_imports(text: &str, depth: usize) -> String {
    let target = format!("from {}_baml_native import", ".".repeat(depth + 1));
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("from baml_bridge")
            && let Some(at) = rest.find(" import")
            && rest[..at]
                .chars()
                .all(|c| c == '.' || c == '_' || c.is_ascii_alphanumeric())
        {
            let indent = &line[..line.len() - trimmed.len()];
            out.push_str(indent);
            out.push_str(&target);
            out.push_str(&rest[at + " import".len()..]);
        } else {
            out.push_str(line);
        }
    }
    out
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
#  (`baml pack --native --shared`). It needs pydantic, and nothing else
#  (cffi, when installed, makes calls faster).
#
# ----------------------------------------------------------------------------

# This file was generated by BAML: please do not edit it. Instead, edit the
# BAML files and re-generate this code using `baml generate`

";

/// Error classes the native runtime adds to today's (`BamlError`,
/// `BamlPanic`), exported next to them from the `baml` package.
const EXTRA_ERRORS: &[&str] = &[
    "BamlCancelledError",
    "BamlTimeoutError",
    "BamlRefusedError",
    "NativeUnavailableError",
];

/// The native back end's additions to the package's public names: the
/// loader in the root stub, and the error classes next to `BamlError` in the
/// `baml` package (code catching them should not import a private module).
pub(crate) fn extend_public_surface(out: &mut HashMap<std::path::PathBuf, String>) {
    use std::path::Path;
    if let Some(pyi) = out.get_mut(Path::new("__init__.pyi")) {
        pyi.push_str(
            "\ndef init_native(path: str | None = None, *, workers: int = 0, max_calls: int = 0) -> object:\n    \"\"\"Loads the program's library (optional: the first call loads it). `path`\n    defaults to $BAML_NATIVE_LIBRARY, else `baml_program.<so|dylib|dll>` next to\n    this package.\"\"\"\n    ...\n",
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
         # (`baml pack --native --shared`). The library loads on the first call:\n\
         # from `init_native(path)` when called first, else from\n\
         # $BAML_NATIVE_LIBRARY, else from `baml_program.<so|dylib|dll>` next to\n\
         # this file.\n",
    );
    out.push_str("from ._baml_native import init as init_native\n\n");
    out.push_str("def get_baml_source_files() -> dict[str, str]:\n");
    out.push_str("    from ._baml_sources import FILES\n");
    out.push_str("    return FILES\n\n");
    out.push_str("from ._invocation_types import BamlOptions as BamlOptions\n");
    out
}

/// The body of a free function the library can run, replacing its
/// `_define_function(...)` line. `None` when it cannot run natively. The
/// names it uses besides the parameters (`_baml_c`, `_baml_rt`,
/// `_baml_UNSET`, `_baml_extra`) are reserved by `PythonNames`, so no
/// parameter can shadow them.
pub(crate) fn render_function(f: &PyFunction, ctx: &NativeCtx) -> Option<String> {
    let fi = *ctx.function_index.get(&f.baml_fqn)?;
    let mut params = Vec::new();
    let mut keyword_only = false;
    for (name, default) in f.param_names.iter().zip(&f.arg_defaults) {
        if default.is_some() && !keyword_only {
            params.push("*".to_string());
            keyword_only = true;
        }
        // Every parameter defaults to UNSET: an omitted required argument
        // reaches the encoder, which raises `InvalidArgument` as today's back
        // end does (its bindings take their arguments generically), instead
        // of Python's own TypeError. The stubs keep them required.
        params.push(format!("{name}=_baml_UNSET"));
    }
    if !keyword_only {
        params.push("*".to_string());
    }
    params.push("_baml=None".to_string());
    // An unknown keyword is a BAML `InvalidArgument`, as on the default back
    // end, not Python's `TypeError`.
    params.push("**_baml_extra".to_string());
    let fqn = py_string(&f.baml_fqn);
    let check = format!(
        "    if _baml_extra: _baml_rt.unknown_arguments({fqn}, _baml_extra)
"
    );
    let spec = function_spec_line(ctx, fi, &f.baml_fqn, matches!(f.mode, SyncAsync::Async));
    let args = if f.param_names.is_empty() {
        "()".to_string()
    } else {
        format!("({}, )", f.param_names.join(", "))
    };
    let var = format!("_baml_f_{}", f.py_name);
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

/// `_baml_rt.function_spec(...)` of function `fi`: its parameters' and
/// result's codecs, by name, from the generated module.
fn function_spec_line(ctx: &NativeCtx, fi: usize, fqn: &str, asynchronous: bool) -> String {
    let (names, encs, defaults, dec) = function_types(ctx, fqn);
    format!(
        "_baml_rt.function_spec({fi}, {}, ({names}), ({encs}), ({defaults}), {dec}{})",
        py_string(fqn),
        if asynchronous { ", \"async\"" } else { "" },
    )
}

/// A function's parameter names, encoders, defaults and result decoder, as
/// Python tuple items (the codecs prefixed with the module).
fn function_types(ctx: &NativeCtx, fqn: &str) -> (String, String, String, String) {
    let f = ctx.plan.function(fqn).expect("supported");
    let names = py_tuple_items(f.params.iter().map(|(n, _)| py_string(n)));
    let encs = py_tuple_items(
        f.params
            .iter()
            .map(|(_, t)| format!("_baml_c.{}", ctx.enc_of(t))),
    );
    let defaults = py_tuple_items(f.defaults.iter().map(|d| {
        if *d {
            "True".to_string()
        } else {
            "False".to_string()
        }
    }));
    let dec = format!("_baml_c.{}", ctx.dec_of(&ctx.plan.returns[fqn]));
    (names, encs, defaults, dec)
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
    let (pnames, encs, defaults, dec) = function_types(ctx, &m.baml_fqn);
    let inner = format!(
        "_baml_rt.method({fi}, \"{mode}\", {fqn}, ({names}), {npos}, {inst}, {name}, ({pnames}), ({encs}), ({defaults}), {dec})",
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
        "from {dots} import _baml_codecs as _baml_c, _baml_native as _baml_rt\nfrom {dots}_baml_native import UNSET as _baml_UNSET\n"
    )
}

/// Renders `_baml_codecs.py`.
pub(crate) fn render_codecs(
    ctx: &NativeCtx,
    bodies: &BTreeMap<LeafPath, LeafBody>,
    names: &PythonNames,
) -> String {
    let plan = &ctx.plan;
    // Where each class and enum lives, and its Python field names.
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
        "# pyright: reportOptionalCall=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportAttributeAccessIssue=false, reportRedeclaration=false, reportGeneralTypeIssues=false, reportOptionalSubscript=false, reportCallIssue=false, reportIndexIssue=false, reportReturnType=false, reportAssignmentType=false, reportOperatorIssue=false, reportOptionalIterable=false\n\
         # Untyped by design (tables bound when the library loads); the rules above\n\
         # would only flag that, under the SDK tests' pyright settings.\n\
         from __future__ import annotations\n\n\
         # Encoders and decoders for this program's types, written against the\n\
         # byte format of the native library (`bex2_boundary/README.md`). Type ids,\n\
         # function ids and union member orders belong to one build of the library,\n\
         # so they are looked up when it loads (`_bind_*`), never written here.\n\n\
         import importlib\n\
         import typing\n\
         from enum import Enum as _Enum\n\n\
         from . import _baml_native as _rt\n\
         from ._baml_native import (\n    MISMATCH, UNSET as _UNSET, ArgError, BamlError, as_float, as_int, as_str, bad_argument, bad_value,\n    NOFIELD, check_json, class_arg, d_any, is_int, is_mapping, is_str, missing_field,\n    d_bigint, d_bool, d_bytes, d_float, d_int, d_null, d_str, e_any, e_bigint, literal_decoder,
    e_int, e_float, e_bool, e_str, e_bytes,\n    _F64p, _F64u, _I64p, _I64u, _U32p, _U32u, _U64p, _U64u,\n    FnSpec, closure, enc_fn, handle_obj, handle_of, HostValue, host_value_bytes, host_value_of,\n)\n\n\
         # Per function: True once the library is loaded, its tables are bound\n\
         # and the library can run it (the runtime sets it).\n_OK = []\n\n\
         _new = object.__new__\n_osa = object.__setattr__\n_BOOL = {True: b\"\\x01\", False: b\"\\x00\"}\n",
    );
    writeln!(out, "{SDK_PACKAGE} = __name__.rpartition(\".\")[0]").unwrap();
    out.push('\n');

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

    // Why the others are not available (their `_define_function(...)` lines
    // raise with this reason).
    out.push_str("# FQN -> why the native library cannot run it.\nWHY = {\n");
    // Other packages' functions all have the same reason, which the runtime
    // gives without a table.
    for (fqn, reason) in plan.unsupported() {
        if ctx.local.get(fqn).copied().unwrap_or(false) {
            writeln!(out, "    {}: {},", py_string(fqn), py_string(reason)).unwrap();
        }
    }
    out.push_str("}\n\n");
    // Generic functions the library runs once instantiated: their `describe`
    // names (`_define_function` binds them through `baml_lib_instantiate`).
    out.push_str(
        "# FQN -> `describe` name of a generic function the library instantiates.\nGENERIC = {\n",
    );
    for (fqn, dname) in &plan.generic {
        writeln!(out, "    {}: {},", py_string(fqn), py_string(dname)).unwrap();
    }
    out.push_str("}\n\n");

    // Every class and enum of the SDK, for self-described values.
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
    let _ = names;

    // Host classes and enums, bound when the library loads.
    let mut binds = String::new();
    for (i, c) in plan.classes.iter().enumerate() {
        writeln!(out, "C{i} = None  # {}", c.name).unwrap();
        if !c.args.is_empty() {
            writeln!(out, "O{i} = None").unwrap();
        }
    }
    for (i, e) in plan.enums.iter().enumerate() {
        writeln!(out, "E{i} = None  # {}", e.name).unwrap();
        writeln!(out, "E{i}_B = {{}}\nE{i}_V = ()\nP_e{i} = None").unwrap();
    }
    for i in 0..plan.classes.len() {
        writeln!(out, "P_c{i} = None").unwrap();
    }
    for (i, h) in plan.handles.iter().enumerate() {
        writeln!(out, "H{i} = None  # {h}\nP_h{i} = None").unwrap();
    }
    out.push_str("SD_CLASS = {}\nSD_ENUM = {}\n\n");

    // _bind_classes
    out.push_str("def _bind_classes(st, by_name):\n");
    let mut globals: Vec<String> = Vec::new();
    for i in 0..plan.classes.len() {
        globals.push(format!("C{i}"));
        globals.push(format!("P_c{i}"));
        if !plan.classes[i].args.is_empty() {
            globals.push(format!("O{i}"));
        }
    }
    for i in 0..plan.enums.len() {
        globals.extend([
            format!("E{i}"),
            format!("E{i}_B"),
            format!("E{i}_V"),
            format!("P_e{i}"),
        ]);
    }
    for i in 0..plan.handles.len() {
        globals.extend([format!("H{i}"), format!("P_h{i}")]);
    }
    for chunk in globals.chunks(8) {
        writeln!(out, "    global {}", chunk.join(", ")).unwrap();
    }
    out.push_str("    m = importlib.import_module\n");
    for (i, c) in plan.classes.iter().enumerate() {
        let Some((leaf, pc)) = classes.get(&c.name) else {
            continue;
        };
        writeln!(
            out,
            "    C{i} = getattr(m({}), {})",
            module_path_expression(leaf),
            py_string(&pc.py_name)
        )
        .unwrap();
        let fields: Vec<String> = c.fields.iter().map(|(n, _)| py_string(n)).collect();
        writeln!(
            out,
            "    t = st.check_class(by_name, {}, ({}))",
            py_string(&describe_name(&c.name)),
            py_tuple_items(fields.iter().cloned())
        )
        .unwrap();
        // An instance of a generic class is not registered for the
        // self-describing form: one type id stands for every instantiation.
        if c.args.is_empty() {
            writeln!(
                out,
                "    if t is not None:\n        P_c{i} = b\"\\x0a\" + _U32p(t)\n        SD_CLASS[C{i}] = (P_c{i}, e_c{i})\n        st.class_dec[t] = d_c{i}\n        st.class_qn[C{i}] = {}",
                py_string(&describe_name(&c.name))
            )
            .unwrap();
        }
        let _ = &mut binds;
    }
    for (i, e) in plan.enums.iter().enumerate() {
        let Some((leaf, pe)) = enums.get(&e.name) else {
            continue;
        };
        writeln!(
            out,
            "    E{i} = getattr(m({}), {})",
            module_path_expression(leaf),
            py_string(&pe.py_name)
        )
        .unwrap();
        // Variants in declaration order: the generated enum lists them so.
        writeln!(out, "    E{i}_V = tuple(E{i})").unwrap();
        writeln!(
            out,
            "    E{i}_B = {{v: _U32p(k) for k, v in enumerate(E{i}_V)}}"
        )
        .unwrap();
        let variants: Vec<String> = e.variants.iter().map(|v| py_string(v)).collect();
        writeln!(
            out,
            "    t = st.check_enum(by_name, {}, ({}))",
            py_string(&describe_name(&e.name)),
            py_tuple_items(variants.iter().cloned())
        )
        .unwrap();
        writeln!(
            out,
            "    if t is not None:\n        P_e{i} = b\"\\x0b\" + _U32p(t)\n        SD_ENUM[E{i}] = (P_e{i}, E{i}_B)\n        st.enum_vals[t] = E{i}_V"
        )
        .unwrap();
        // Variants that differ: typed positions are disabled, but a value
        // through `unknown` still crosses, by its variant name.
        writeln!(
            out,
            "    else:\n        sd = st.enum_by_variant_name(by_name, {}, E{i}_V, ({}))\n        if sd is not None:\n            SD_ENUM[E{i}] = sd",
            py_string(&describe_name(&e.name)),
            py_tuple_items(variants.iter().cloned())
        )
        .unwrap();
    }
    for (i, h) in plan.handles.iter().enumerate() {
        let Some((leaf, pc)) = classes.get(h) else {
            continue;
        };
        writeln!(
            out,
            "    H{i} = getattr(m({}), {})",
            module_path_expression(leaf),
            py_string(&pc.py_name)
        )
        .unwrap();
        // Self-described (through `unknown`, a function type's arguments
        // and results, a thrown value): tag 10, its type id, then the
        // handle; decoded by type id like any class.
        writeln!(
            out,
            "    t = by_name.get({})\n    if t is not None and t.get(\"kind\") == \"opaque\":\n        P_h{i} = b\"\\x0a\" + _U32p(t[\"id\"])\n        SD_CLASS[H{i}] = (P_h{i}, e_h{i})\n        st.class_dec[t[\"id\"]] = d_h{i}",
            py_string(&describe_name(h))
        )
        .unwrap();
    }
    // An instance of a generic class is the parametrized class
    // (`GenericBox[int]`), as today's back end returns it; bound after the
    // classes, enums and handles its arguments name.
    for (i, c) in plan.classes.iter().enumerate() {
        if c.args.is_empty() || !classes.contains_key(&c.name) {
            continue;
        }
        // The unparametrized class: an instance of any parametrization of it
        // (`Wrapper[List[int]]` for `Wrapper[list[int]]`) is accepted, its
        // fields checked against the arguments.
        writeln!(out, "    O{i} = C{i}").unwrap();
        let args: Option<Vec<String>> = c.args.iter().map(|a| py_type_expr(plan, a)).collect();
        if let Some(args) = args {
            writeln!(
                out,
                "    try:\n        C{i} = C{i}[{}]\n    except TypeError:\n        pass",
                args.join(", ")
            )
            .unwrap();
        }
    }
    out.push_str("    return None\n\n");

    // Every function type a supported function takes or returns whole, with
    // every site of it (describe name, parameter index or -1 for the result):
    // the runtime binds it to the describe type at the first site the
    // library exports, where union members are in the order the library
    // indexes them (a key sorts them).
    let mut fn_specs: Vec<NFn> = Vec::new();
    let mut fn_sites: Vec<Vec<(String, Option<usize>)>> = Vec::new();
    for (fqn, dname, _) in &ctx.functions {
        let f = plan.function(fqn).expect("supported");
        let positions = f
            .params
            .iter()
            .enumerate()
            .map(|(i, (_, t))| (Some(i), t))
            .chain([(None, &f.ret)]);
        for (pos, t) in positions {
            if let NTy::Function(sig) = t {
                match fn_specs.iter().position(|s| s == &**sig) {
                    Some(k) => fn_sites[k].push((dname.clone(), pos)),
                    None => {
                        fn_specs.push((**sig).clone());
                        fn_sites.push(vec![(dname.clone(), pos)]);
                    }
                }
            }
        }
    }

    let mut g = Gen {
        ctx,
        classes: &classes,
        out: String::new(),
        n: 0,
        fn_specs: &fn_specs,
        fn_sites: &fn_sites,
    };

    // Class codecs.
    for (i, c) in plan.classes.iter().enumerate() {
        g.class_codec(i, c);
    }
    // Opaque classes: the handle, in the typed form.
    for i in 0..plan.handles.len() {
        writeln!(
            g.out,
            "def e_h{i}(v, w):\n    w += _U64p(handle_of(v, H{i}))\n\ndef d_h{i}(b, p):\n    return handle_obj(H{i}, _U64u(b, p)[0]), p + 8\n"
        )
        .unwrap();
    }
    // Union encoders (self-describing: function types' values, `unknown`).
    for i in 0..plan.unions.len() {
        g.union_encoder(i);
    }
    // Function types: how a host function's result and thrown value are
    // written, and a function value's arguments.
    for (k, sig) in fn_specs.iter().enumerate() {
        g.fn_spec(k, sig);
    }

    // Per-type codecs: every type at a function boundary (and every union
    // a decoder meets), one encoder or decoder each, shared by every use.
    // A union's member numbers are fixed here, in its order as written;
    // the runtime checks the library's order against `SITES` when it loads.
    while let Some((name, what)) = ctx.take_pending() {
        match what {
            Codec::Enc(t) => g.type_encoder(&name, &t),
            Codec::Dec(d) => g.type_decoder(&name, &d),
        }
    }

    let sites = plan.sites_json(|fqn| {
        ctx.function_index
            .get(fqn)
            .map(|&i| ctx.functions[i].1.clone())
    });
    let shapes = plan.shapes_json(|fqn| {
        ctx.function_index
            .get(fqn)
            .map(|&i| ctx.functions[i].1.clone())
    });
    out.push_str(&g.out);
    writeln!(out, "SITES = {}", py_string(&sites)).unwrap();
    writeln!(out, "SHAPES = {}", py_string(&shapes)).unwrap();
    out
}

/// The key of a decoding shape: `NTy::key` for a leaf; a union with its
/// members in order (the order is part of the type on this side) and
/// whether it admits null.
fn dkey(plan: &NativePlan, d: &DTy) -> String {
    match d {
        DTy::Leaf(t) => t.key(plan),
        DTy::Opt(t) => format!("opt({})", dkey(plan, t)),
        DTy::List(t) => format!("list({})", dkey(plan, t)),
        DTy::Map(k, v) => format!("map({},{})", dkey(plan, k), dkey(plan, v)),
        DTy::Tuple(items) => format!(
            "tuple({})",
            items
                .iter()
                .map(|t| dkey(plan, t))
                .collect::<Vec<_>>()
                .join(",")
        ),
        DTy::Union {
            nullable, members, ..
        } => format!(
            "{}union({})",
            if *nullable { "opt_" } else { "" },
            members
                .iter()
                .map(|t| dkey(plan, t))
                .collect::<Vec<_>>()
                .join("|")
        ),
    }
}

/// What tells two decoding shapes apart: union members in order (not the
/// occurrence id), leaves by their full shape.
fn dident(d: &DTy) -> String {
    match d {
        DTy::Leaf(t) => format!("{t:?}"),
        DTy::Opt(t) => format!("opt({})", dident(t)),
        DTy::List(t) => format!("list({})", dident(t)),
        DTy::Map(k, v) => format!("map({},{})", dident(k), dident(v)),
        DTy::Tuple(items) => format!(
            "tuple({})",
            items.iter().map(dident).collect::<Vec<_>>().join(",")
        ),
        DTy::Union {
            nullable, members, ..
        } => format!(
            "{}union({})",
            if *nullable { "opt_" } else { "" },
            members.iter().map(dident).collect::<Vec<_>>().join("|")
        ),
    }
}

/// A type key as identifier characters (`list(class:Person)` →
/// `list_Person`).
fn type_ident(key: &str) -> String {
    let key = key.replace("class:", "").replace("enum:", "");
    let mut out = String::new();
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        out.push('x');
    }
    out
}

#[allow(dead_code)]
fn collect_occurrences(d: &DTy, out: &mut BTreeMap<usize, Vec<DTy>>) {
    match d {
        DTy::Leaf(_) => {}
        DTy::Opt(t) | DTy::List(t) => collect_occurrences(t, out),
        DTy::Map(k, v) => {
            collect_occurrences(k, out);
            collect_occurrences(v, out);
        }
        DTy::Tuple(items) => {
            for t in items {
                collect_occurrences(t, out);
            }
        }
        DTy::Union { id, members, .. } => {
            out.insert(*id, members.clone());
            for m in members {
                collect_occurrences(m, out);
            }
        }
    }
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

fn py_literal(lit: &Literal) -> String {
    match lit {
        Literal::Int(v) => v.to_string(),
        Literal::Bigint(v) => v.to_string(),
        Literal::Float(v) => v.clone(),
        Literal::String(v) => py_string(v),
        Literal::Bool(true) => "True".into(),
        Literal::Bool(false) => "False".into(),
    }
}

struct Gen<'a> {
    ctx: &'a NativeCtx,
    classes: &'a HashMap<&'a Name, (&'a LeafPath, &'a crate::emit::class::PyClass)>,
    out: String,
    /// Counter for local variable names within one function.
    n: usize,
    /// Function types whole parameters and results have (`F{k}`).
    fn_specs: &'a [NFn],
    /// One site of each (describe name, parameter index or -1).
    fn_sites: &'a [Vec<(String, Option<usize>)>],
}

impl Gen<'_> {
    fn var(&mut self, prefix: &str) -> String {
        self.n += 1;
        format!("{prefix}{}", self.n)
    }

    fn line(&mut self, indent: usize, text: &str) {
        for _ in 0..indent {
            self.out.push_str("    ");
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    /// The codec of class `n` with type arguments `args` (empty when the
    /// class is not generic).
    fn class_idx(&self, n: &Name, args: &[NTy]) -> usize {
        self.ctx.class_index[&(n.clone(), args.to_vec())]
    }

    fn enum_idx(&self, n: &Name) -> usize {
        self.ctx.enum_index[n]
    }

    /// The `E{i}_B` values (u32 index bytes) of the variants `vals` of enum
    /// `n`, as a Python tuple of bytes literals.
    fn enum_lit_bytes(&self, n: &Name, vals: &[String]) -> String {
        let variants = &self.ctx.plan.enums[self.enum_idx(n)].variants;
        let items: Vec<String> = vals
            .iter()
            .filter_map(|v| variants.iter().position(|x| x == v))
            .map(|k| {
                let b = u32::try_from(k).unwrap_or(u32::MAX).to_le_bytes();
                format!(
                    "b\"\\x{:02x}\\x{:02x}\\x{:02x}\\x{:02x}\"",
                    b[0], b[1], b[2], b[3]
                )
            })
            .collect();
        format!("({},)", items.join(", "))
    }

    fn class_codec(&mut self, i: usize, c: &baml_sdkgen_types::NClass) {
        let host: Vec<String> = match self.classes.get(&c.name) {
            Some((_, pc)) => {
                let by_wire: HashMap<&str, &str> = pc
                    .properties()
                    .iter()
                    .map(|p| (p.wire_name.as_str(), p.name.as_str()))
                    .collect();
                c.fields
                    .iter()
                    .map(|(n, _)| by_wire.get(n.as_str()).copied().unwrap_or(n).to_string())
                    .collect()
            }
            None => c.fields.iter().map(|(n, _)| n.clone()).collect(),
        };
        // Encoder.
        self.n = 0;
        writeln!(self.out, "def e_c{i}(v, w):  # {}", c.name).unwrap();
        // An instance (or a subclass), or a dict validated into the class,
        // as today; an unrelated object with the right attributes is not.
        if c.args.is_empty() {
            self.line(
                1,
                &format!("if type(v) is not C{i}: v = class_arg(C{i}, v)"),
            );
        } else {
            self.line(
                1,
                &format!("if not isinstance(v, O{i}): v = class_arg(C{i}, v)"),
            );
        }
        let before = self.out.len();
        for ((wire, t), h) in c.fields.iter().zip(&host) {
            // A missing field is the SDK's refusal (an ArgError), as today,
            // not an AttributeError.
            let f = self.var("f");
            self.line(1, &format!("{f} = getattr(v, {}, NOFIELD)", py_string(h)));
            self.line(
                1,
                &format!("if {f} is NOFIELD: missing_field({})", py_string(wire)),
            );
            self.enc(t, &f, 1);
        }
        let _ = before;
        self.out.push('\n');
        // Decoder.
        self.n = 0;
        writeln!(
            self.out,
            "FS_c{i} = frozenset(({}))",
            py_tuple_items(host.iter().map(|h| py_string(h)))
        )
        .unwrap();
        writeln!(self.out, "def d_c{i}(b, p):").unwrap();
        let shapes = self.ctx.plan.class_fields[i].clone();
        let mut vals = Vec::new();
        for d in &shapes {
            vals.push(self.dec(d, 1));
        }
        self.line(1, &format!("o = _new(C{i})"));
        let dict: Vec<String> = host
            .iter()
            .zip(&vals)
            .map(|(h, v)| format!("{}: {v}", py_string(h)))
            .collect();
        self.line(
            1,
            &format!("_osa(o, \"__dict__\", {{{}}})", dict.join(", ")),
        );
        self.line(
            1,
            &format!(
                "_osa(o, \"__pydantic_fields_set__\", set(FS_c{i})); _osa(o, \"__pydantic_extra__\", None); _osa(o, \"__pydantic_private__\", None)"
            ),
        );
        self.line(1, "return o, p");
        self.out.push('\n');
    }

    /// Statements writing `expr` (of shape `t`) in the typed form to `w`.
    fn enc(&mut self, t: &NTy, expr: &str, ind: usize) {
        match t {
            // Each value is checked as today's back end checks it: exact
            // types and their subclasses, except `bool` and enum members (an
            // `IntEnum` is not an int, a str-enum member is not a str); an int
            // in the i64 range; a float or an int a double holds exactly;
            // bytes or bytearray.
            NTy::Int => {
                let x = self.var("x");
                self.line(ind, &format!("{x} = {expr}"));
                self.line(ind, &format!("if type({x}) is not int: {x} = as_int({x})"));
                self.line(
                    ind,
                    &format!(
                        "if not -9223372036854775808 <= {x} <= 9223372036854775807: bad_value(\"int\", {x})"
                    ),
                );
                self.line(ind, &format!("w += _I64p({x})"));
            }
            NTy::Float => {
                let x = self.var("x");
                self.line(ind, &format!("{x} = {expr}"));
                self.line(
                    ind,
                    &format!("if type({x}) is not float: {x} = as_float({x})"),
                );
                self.line(ind, &format!("w += _F64p({x})"));
            }
            NTy::Bool => {
                let x = self.var("x");
                self.line(ind, &format!("{x} = {expr}"));
                self.line(
                    ind,
                    &format!("if type({x}) is not bool: bad_value(\"bool\", {x})"),
                );
                self.line(ind, &format!("w.append(1 if {x} else 0)"));
            }
            NTy::String => {
                let x = self.var("x");
                let s = self.var("s");
                self.line(ind, &format!("{x} = {expr}"));
                self.line(ind, &format!("if type({x}) is not str: {x} = as_str({x})"));
                self.line(
                    ind,
                    &format!("{s} = {x}.encode(); w += _U32p(len({s})); w += {s}"),
                );
            }
            NTy::Bytes => {
                let x = self.var("x");
                self.line(ind, &format!("{x} = {expr}"));
                self.line(
                    ind,
                    &format!(
                        "if not isinstance({x}, (bytes, bytearray)): bad_value(\"bytes\", {x})"
                    ),
                );
                self.line(ind, &format!("w += _U32p(len({x})); w += {x}"));
            }
            NTy::Bigint => {
                let x = self.var("x");
                self.line(ind, &format!("{x} = {expr}"));
                self.line(ind, &format!("if type({x}) is not int: {x} = as_int({x})"));
                self.line(ind, &format!("e_bigint({x}, w)"));
            }
            // The library reads any bigint here: the literal is checked on
            // this side, as today's back end does.
            NTy::BigintLit(vals) => {
                self.line(
                    ind,
                    &format!(
                        "if type({expr}) is not int or {expr} not in ({},): raise ArgError(f\"expected {}, got {{{expr}!r}}\")",
                        vals.join(", "),
                        vals.join(" or ")
                    ),
                );
                self.line(ind, &format!("e_bigint({expr}, w)"));
            }
            // No bytes: the library takes the value from the type, so a host
            // value that is not that value must be refused here.
            NTy::Null => self.line(
                ind,
                &format!(
                    "if {expr} is not None: raise ArgError(f\"expected None, got {{{expr}!r}}\")"
                ),
            ),
            NTy::Literal(lit) => {
                let x = self.var("q");
                self.line(ind, &format!("{x} = {expr}"));
                let lit_s = py_literal(lit);
                // `True == 1`: the type is compared too.
                let test = match lit {
                    Literal::Bool(_) => format!("{x} is not {lit_s}"),
                    Literal::Int(_) | Literal::Bigint(_) => {
                        format!("(type({x}) is not int and not is_int({x})) or {x} != {lit_s}")
                    }
                    Literal::String(_) => {
                        format!("(type({x}) is not str and not is_str({x})) or {x} != {lit_s}")
                    }
                    Literal::Float(_) => format!("type({x}) is not float or {x} != {lit_s}"),
                };
                self.line(
                    ind,
                    &format!(
                        "if {test}: raise ArgError(f\"expected {}, got {{{x}!r}}\")",
                        lit_s
                            .replace('"', "'")
                            .replace('{', "{{")
                            .replace('}', "}}")
                    ),
                );
            }
            NTy::Class(n, targs) => {
                let i = self.class_idx(n, targs);
                self.line(ind, &format!("e_c{i}({expr}, w)"));
            }
            NTy::Enum(n) => {
                let i = self.enum_idx(n);
                let x = self.var("b");
                // A member of another enum (or any str-enum member) compares
                // equal to its value: the class is checked first, as today.
                self.line(
                    ind,
                    &format!(
                        "if type({expr}) is not E{i} and isinstance({expr}, _Enum): bad_value({}, {expr})",
                        py_string(&format!("a {}", n.name()))
                    ),
                );
                self.line(ind, &format!("{x} = E{i}_B.get({expr})"));
                self.line(
                    ind,
                    &format!(
                        "if {x} is None: bad_value({}, {expr})",
                        py_string(&format!("a {}", n.name()))
                    ),
                );
                self.line(ind, &format!("w += {x}"));
            }
            // A variant as a type: the library reads any variant, the host
            // checks it.
            NTy::EnumLit(n, vals) => {
                let i = self.enum_idx(n);
                let x = self.var("b");
                let allowed = self.enum_lit_bytes(n, vals);
                let want = vals
                    .iter()
                    .map(|v| format!("{}.{v}", n.name()))
                    .collect::<Vec<_>>()
                    .join(" or ");
                // A member of another enum (or any str-enum member) compares
                // equal to its value: the class is checked first, as today.
                self.line(
                    ind,
                    &format!(
                        "if type({expr}) is not E{i} and isinstance({expr}, _Enum): bad_value({}, {expr})",
                        py_string(&format!("a {}", n.name()))
                    ),
                );
                self.line(ind, &format!("{x} = E{i}_B.get({expr})"));
                self.line(
                    ind,
                    &format!(
                        "if {x} not in {allowed}: bad_value({}, {expr})",
                        py_string(&want)
                    ),
                );
                self.line(ind, &format!("w += {x}"));
            }
            NTy::Optional(inner) => {
                let x = self.var("o");
                self.line(ind, &format!("{x} = {expr}"));
                self.line(ind, &format!("if {x} is None:"));
                self.line(ind + 1, "w.append(0)");
                self.line(ind, "else:");
                self.line(ind + 1, "w.append(1)");
                self.enc(inner, &x, ind + 1);
            }
            NTy::List(inner) => {
                let l = self.var("l");
                let e = self.var("e");
                self.line(ind, &format!("{l} = {expr}"));
                self.list_check(&l, ind);
                self.line(ind, &format!("w += _U32p(len({l}))"));
                self.line(ind, &format!("for {e} in {l}:"));
                self.enc_or_pass(inner, &e, ind + 1);
            }
            NTy::Map(k, v) => {
                let m = self.var("m");
                let kk = self.var("k");
                let vv = self.var("x");
                self.line(ind, &format!("{m} = {expr}"));
                self.map_check(&m, ind);
                self.line(ind, &format!("w += _U32p(len({m}))"));
                self.line(ind, &format!("for {kk}, {vv} in {m}.items():"));
                let before = self.out.len();
                self.enc(k, &kk, ind + 1);
                self.enc(v, &vv, ind + 1);
                if self.out.len() == before {
                    self.line(ind + 1, "pass");
                }
            }
            NTy::Tuple(items) => {
                let tv = self.var("t");
                self.line(ind, &format!("{tv} = {expr}"));
                self.tuple_check(&tv, items.len(), ind);
                for (j, it) in items.iter().enumerate() {
                    self.enc(it, &format!("{tv}[{j}]"), ind);
                }
            }
            NTy::Union(i) => self.line(ind, &format!("s_u{i}({expr}, w)")),
            NTy::Any => self.line(ind, &format!("e_any({expr}, w)")),
            NTy::Handle(n) => {
                let i = self.handle_idx(n);
                self.line(ind, &format!("w += _U64p(handle_of({expr}, H{i}))"));
            }
            NTy::Function(sig) => {
                let k = self.fn_idx(sig);
                self.line(ind, &format!("enc_fn({expr}, w, F{k})"));
            }
            // Tag 17 and the token, in typed positions too.
            NTy::HostValue => self.line(ind, &format!("w += host_value_bytes({expr})")),
        }
    }

    fn handle_idx(&self, n: &Name) -> usize {
        self.ctx
            .plan
            .handles
            .iter()
            .position(|h| h == n)
            .expect("a handle class of the plan")
    }

    fn fn_idx(&self, sig: &NFn) -> usize {
        self.fn_specs
            .iter()
            .position(|s| s == sig)
            .expect("a function type of the plan")
    }

    /// `F{k}`: a function type's writers. A host function's result and
    /// thrown value, and a function value's arguments, are self-describing.
    fn fn_spec(&mut self, k: usize, sig: &NFn) {
        self.n = 0;
        writeln!(self.out, "def fr{k}(v, w):").unwrap();
        self.sd(&sig.ret, "v", 1);
        self.out.push('\n');
        let throws = match &sig.throws {
            NThrows::Undeclared => "None".to_string(),
            NThrows::Never => "False".to_string(),
            NThrows::Ty(t) => {
                self.n = 0;
                writeln!(self.out, "def ft{k}(v, w):").unwrap();
                self.sd(t, "v", 1);
                self.out.push('\n');
                format!("ft{k}")
            }
        };
        self.n = 0;
        writeln!(self.out, "def fa{k}(xs, w):").unwrap();
        self.line(1, &format!("w += _U32p({})", sig.params.len()));
        for (j, (_, t)) in sig.params.iter().enumerate() {
            self.sd(t, &format!("xs[{j}]"), 1);
        }
        self.out.push('\n');
        let names: Vec<String> = sig
            .params
            .iter()
            .map(|(n, _)| n.as_deref().map_or_else(|| "None".to_string(), py_string))
            .collect();
        let sites: Vec<String> = self.fn_sites[k]
            .iter()
            .map(|(site, pos)| {
                let pos = pos.map_or_else(|| "-1".to_string(), |i| i.to_string());
                format!("({}, {pos})", py_string(site))
            })
            .collect();
        writeln!(
            self.out,
            "F{k} = FnSpec(({}), fr{k}, {throws}, fa{k}, {}, ({}))\n",
            py_tuple_items(names.into_iter()),
            py_string(&NTy::Function(Box::new(sig.clone())).key(&self.ctx.plan)),
            py_tuple_items(sites.into_iter()),
        )
        .unwrap();
    }

    /// A tuple, or a list, of `n` items (as today's back end takes them).
    fn tuple_check(&mut self, tv: &str, n: usize, ind: usize) {
        self.line(
            ind,
            &format!(
                "if not isinstance({tv}, (tuple, list)) or len({tv}) != {n}: bad_value(\"a tuple of {n}\", {tv})"
            ),
        );
    }

    /// A list, or a tuple (a string, a set, a dict or bytes is refused).
    fn list_check(&mut self, l: &str, ind: usize) {
        self.line(
            ind,
            &format!("if not isinstance({l}, (list, tuple)): bad_value(\"a list\", {l})"),
        );
    }

    fn map_check(&mut self, m: &str, ind: usize) {
        self.line(
            ind,
            &format!("if not isinstance({m}, dict): bad_value(\"a dict\", {m})"),
        );
    }

    fn enc_or_pass(&mut self, t: &NTy, expr: &str, ind: usize) {
        let before = self.out.len();
        self.enc(t, expr, ind);
        if self.out.len() == before {
            self.line(ind, "pass");
        }
    }

    /// Statements writing `expr` in the self-describing form, given that
    /// its value has shape `t`.
    fn sd(&mut self, t: &NTy, expr: &str, ind: usize) {
        // The type tag, then the typed write with its checks: a value inside
        // a union member gets exactly the checks of a typed position (a
        // `null` position refuses anything but None, a bool refuses 1).
        match t {
            NTy::Null => {
                self.enc(t, expr, ind);
                self.line(ind, "w.append(0)");
            }
            NTy::Bool => {
                self.line(ind, "w.append(1)");
                self.enc(t, expr, ind);
            }
            NTy::Int => {
                self.line(ind, "w.append(2)");
                self.enc(t, expr, ind);
            }
            NTy::Float => {
                self.line(ind, "w.append(3)");
                self.enc(t, expr, ind);
            }
            NTy::String => {
                self.line(ind, "w.append(4)");
                self.enc(t, expr, ind);
            }
            NTy::Bytes => {
                self.line(ind, "w.append(5)");
                self.enc(t, expr, ind);
            }
            NTy::Bigint | NTy::BigintLit(_) => {
                self.line(ind, "w.append(6)");
                self.enc(t, expr, ind);
            }
            NTy::Literal(lit) => {
                // The literal check writes nothing; then the value as its base.
                let x = self.var("v");
                self.line(ind, &format!("{x} = {expr}"));
                self.enc(t, &x, ind);
                let base = match lit {
                    Literal::Int(_) => NTy::Int,
                    Literal::Bigint(_) => NTy::Bigint,
                    Literal::Float(_) => NTy::Float,
                    Literal::String(_) => NTy::String,
                    Literal::Bool(_) => NTy::Bool,
                };
                self.sd(&base, &x, ind);
            }
            NTy::Class(n, targs) => {
                let i = self.class_idx(n, targs);
                self.line(ind, &format!("w += P_c{i}; e_c{i}({expr}, w)"));
            }
            NTy::Enum(n) | NTy::EnumLit(n, _) => {
                let i = self.enum_idx(n);
                self.line(ind, &format!("w += P_e{i}"));
                self.enc(t, expr, ind);
            }
            NTy::Optional(inner) => {
                let x = self.var("o");
                self.line(ind, &format!("{x} = {expr}"));
                self.line(ind, &format!("if {x} is None:"));
                self.line(ind + 1, "w.append(0)");
                self.line(ind, "else:");
                self.sd(inner, &x, ind + 1);
            }
            NTy::List(inner) => {
                let l = self.var("l");
                let e = self.var("e");
                self.line(ind, &format!("{l} = {expr}"));
                self.list_check(&l, ind);
                self.line(ind, &format!("w.append(7); w += _U32p(len({l}))"));
                self.line(ind, &format!("for {e} in {l}:"));
                self.sd(inner, &e, ind + 1);
            }
            NTy::Map(k, v) => {
                let m = self.var("m");
                let kk = self.var("k");
                let vv = self.var("x");
                self.line(ind, &format!("{m} = {expr}"));
                self.map_check(&m, ind);
                self.line(ind, &format!("w.append(8); w += _U32p(len({m}))"));
                self.line(ind, &format!("for {kk}, {vv} in {m}.items():"));
                self.sd(k, &kk, ind + 1);
                self.sd(v, &vv, ind + 1);
            }
            NTy::Tuple(items) => {
                let tv = self.var("t");
                self.line(ind, &format!("{tv} = {expr}"));
                self.tuple_check(&tv, items.len(), ind);
                self.line(ind, &format!("w.append(9); w += _U32p({})", items.len()));
                for (j, it) in items.iter().enumerate() {
                    self.sd(it, &format!("{tv}[{j}]"), ind);
                }
            }
            NTy::Union(i) => self.line(ind, &format!("s_u{i}({expr}, w)")),
            NTy::Any => self.line(ind, &format!("e_any({expr}, w)")),
            NTy::Handle(n) => {
                let i = self.handle_idx(n);
                self.line(
                    ind,
                    &format!("w += P_h{i}; w += _U64p(handle_of({expr}, H{i}))"),
                );
            }
            // Function types are only whole parameters and results: never
            // self-described.
            NTy::Function(_) => self.line(ind, "raise ArgError(\"a function cannot cross here\")"),
            NTy::HostValue => self.line(ind, &format!("w += host_value_bytes({expr})")),
        }
    }

    /// The host-side test that `v` is a value of member shape `t`.
    /// `exact`: the first pass, which only accepts a value of exactly that
    /// type; the second pass widens (an `int` for a `float`, a subclass, a
    /// plain string for an enum). `deep`: look at the elements of a list or
    /// map, for unions with two members of the same container kind.
    fn test(&self, t: &NTy, exact: bool, v: &str, deep: bool) -> Option<String> {
        Some(match t {
            NTy::Null => format!("{v} is None"),
            NTy::Bool => format!("type({v}) is bool"),
            // Exact types, as today's back end: `bool` and `IntEnum` are not
            // ints, a str-enum member is not a str.
            NTy::Int | NTy::Bigint => format!("(type({v}) is int or is_int({v}))"),
            NTy::Float => {
                if exact {
                    format!("type({v}) is float")
                } else {
                    // An int (written as a float only when a double holds it).
                    format!("(type({v}) is int or isinstance({v}, float))")
                }
            }
            NTy::String => format!("(type({v}) is str or is_str({v}))"),
            NTy::Literal(lit) => {
                let base = match lit {
                    Literal::Int(_) | Literal::Bigint(_) => {
                        format!("(type({v}) is int or is_int({v}))")
                    }
                    Literal::Float(_) => format!("type({v}) is float"),
                    Literal::String(_) => format!("(type({v}) is str or is_str({v}))"),
                    Literal::Bool(_) => format!("type({v}) is bool"),
                };
                format!("{base} and {v} == {}", py_literal(lit))
            }
            NTy::BigintLit(vals) => format!("type({v}) is int and {v} in ({},)", vals.join(", ")),
            NTy::Bytes => format!("isinstance({v}, (bytes, bytearray))"),
            NTy::Class(n, targs) => {
                let i = self.class_idx(n, targs);
                // An instance of a generic class is of a parametrized
                // subclass (`Box[int]`), never exactly `Box`.
                if exact && targs.is_empty() {
                    format!("type({v}) is C{i}")
                } else {
                    // A subclass, or a dict validated into the class (as today).
                    format!("(isinstance({v}, C{i}) or is_mapping({v}))")
                }
            }
            NTy::Enum(n) => {
                let i = self.enum_idx(n);
                if exact {
                    format!("type({v}) is E{i}")
                } else {
                    format!("is_str({v}) and {v} in E{i}_B")
                }
            }
            NTy::EnumLit(n, vals) => {
                let i = self.enum_idx(n);
                let allowed = self.enum_lit_bytes(n, vals);
                if exact {
                    format!("type({v}) is E{i} and E{i}_B[{v}] in {allowed}")
                } else {
                    format!("is_str({v}) and E{i}_B.get({v}) in {allowed}")
                }
            }
            NTy::Optional(inner) => {
                let inner = self.test(inner, exact, v, deep)?;
                format!("{v} is None or ({inner})")
            }
            NTy::List(inner) => {
                let x = format!("{v}_");
                match self.test(inner, exact, &x, false) {
                    // The exact pass takes a list only (a tuple is first a
                    // tuple member's, as today); the widening pass a tuple too.
                    Some(t) if deep => {
                        let kinds = if exact { "list" } else { "(list, tuple)" };
                        format!("isinstance({v}, {kinds}) and all({t} for {x} in {v})")
                    }
                    _ if exact => format!("isinstance({v}, list)"),
                    _ => format!("isinstance({v}, (list, tuple))"),
                }
            }
            NTy::Map(_, val) => {
                let x = format!("{v}_");
                match self.test(val, exact, &x, false) {
                    Some(t) if deep => {
                        format!("isinstance({v}, dict) and all({t} for {x} in {v}.values())")
                    }
                    _ => format!("isinstance({v}, dict)"),
                }
            }
            NTy::Tuple(items) => {
                let kinds = if exact { "tuple" } else { "(tuple, list)" };
                format!("isinstance({v}, {kinds}) and len({v}) == {}", items.len())
            }
            NTy::Union(_) | NTy::Function(_) => return None,
            NTy::Any => "True".into(),
            NTy::Handle(n) => format!("isinstance({v}, H{})", self.handle_idx(n)),
            NTy::HostValue => format!("isinstance({v}, HostValue)"),
        })
    }

    fn union_encoder(&mut self, i: usize) {
        let members = self.ctx.plan.unions[i].members.clone();
        self.n = 0;
        let keys: Vec<String> = members.iter().map(|m| m.key(&self.ctx.plan)).collect();
        writeln!(self.out, "def s_u{i}(v, w):  # {}", keys.join(" | ")).unwrap();
        if self.ctx.plan.unions[i].json {
            // `baml.json.json`: json kinds only, string keys, no NaN or
            // infinity, as today's back end checks.
            self.line(1, "check_json(v)");
        }
        self.line(1, "p0 = len(w)");
        // A member that fails after registering a host function, pinning a
        // handle or sending a host value rolls back to here too.
        self.line(1, "m0 = _rt._mark()");
        self.line(1, "first = None");
        let lists = members.iter().filter(|m| matches!(m, NTy::List(_))).count();
        let maps = members.iter().filter(|m| matches!(m, NTy::Map(..))).count();
        for exact in [true, false] {
            for m in &members {
                if matches!(m, NTy::Any) && exact {
                    continue;
                }
                let deep = match m {
                    NTy::List(_) => lists > 1,
                    NTy::Map(..) => maps > 1,
                    _ => false,
                };
                let Some(test) = self.test(m, exact, "v", deep) else {
                    continue;
                };
                // The test looks at the outer shape; a member whose contents
                // do not fit raises while it is written, and the next member
                // is tried from the same position (a list against a tuple, a
                // map against a class): the first member the value fits, as
                // today's back end picks it.
                self.line(1, &format!("if {test}:"));
                self.line(2, "try:");
                self.sd(m, "v", 3);
                self.line(3, "return");
                self.line(2, "except MISMATCH as e:");
                self.line(3, "if isinstance(e, UnicodeError): raise");
                self.line(3, "del w[p0:]");
                self.line(3, "_rt._rollback(m0)");
                self.line(3, "if first is None: first = e");
            }
        }
        let labels: Vec<String> = members.iter().map(|m| m.label(&self.ctx.plan)).collect();
        self.line(
            1,
            &format!(
                "raise ArgError(f\"{{type(v).__name__}} is not a member of {}\" + (\"\" if first is None else f\": {{first}}\"))",
                labels
                    .join(" | ")
                    .replace('"', "'")
                    .replace('{', "{{")
                    .replace('}', "}}")
            ),
        );
        self.out.push('\n');
    }

    /// Statements reading a value of shape `d` at `b[p:]`, advancing `p`;
    /// returns the expression holding the value.
    fn dec(&mut self, shape: &DTy, ind: usize) -> String {
        match shape {
            DTy::Leaf(leaf) => {
                match leaf {
                    NTy::Int => {
                        let v = self.var("i");
                        self.line(ind, &format!("{v} = _I64u(b, p)[0]; p += 8"));
                        v
                    }
                    NTy::Float => {
                        let v = self.var("f");
                        self.line(ind, &format!("{v} = _F64u(b, p)[0]; p += 8"));
                        v
                    }
                    NTy::Bool => {
                        let v = self.var("z");
                        self.line(ind, &format!("{v} = b[p] != 0; p += 1"));
                        v
                    }
                    NTy::String => {
                        let v = self.var("s");
                        self.line(
                        ind,
                        &format!("n = _U32u(b, p)[0]; q = p + 4 + n; {v} = b[p + 4:q].decode(); p = q"),
                    );
                        v
                    }
                    NTy::Bytes => {
                        let v = self.var("y");
                        self.line(
                            ind,
                            &format!("n = _U32u(b, p)[0]; q = p + 4 + n; {v} = b[p + 4:q]; p = q"),
                        );
                        v
                    }
                    NTy::Bigint | NTy::BigintLit(_) => {
                        let v = self.var("g");
                        self.line(ind, &format!("{v}, p = d_bigint(b, p)"));
                        v
                    }
                    NTy::Null => "None".into(),
                    NTy::Literal(lit) => py_literal(lit),
                    NTy::Class(n, targs) => {
                        let i = self.class_idx(n, targs);
                        let v = self.var("c");
                        self.line(ind, &format!("{v}, p = d_c{i}(b, p)"));
                        v
                    }
                    NTy::Enum(n) | NTy::EnumLit(n, _) => {
                        let i = self.enum_idx(n);
                        let v = self.var("n");
                        self.line(ind, &format!("{v} = E{i}_V[_U32u(b, p)[0]]; p += 4"));
                        v
                    }
                    NTy::Any => {
                        let v = self.var("a");
                        self.line(ind, &format!("{v}, p = d_any(b, p)"));
                        v
                    }
                    NTy::Handle(n) => {
                        let i = self.handle_idx(n);
                        let v = self.var("h");
                        self.line(
                            ind,
                            &format!("{v} = handle_obj(H{i}, _U64u(b, p)[0]); p += 8"),
                        );
                        v
                    }
                    NTy::HostValue => {
                        let v = self.var("hv");
                        self.line(
                            ind,
                            &format!("{v} = host_value_of(_U64u(b, p + 1)[0]); p += 9"),
                        );
                        v
                    }
                    NTy::Function(sig) => {
                        let k = self.fn_idx(sig);
                        let v = self.var("fv");
                        self.line(ind, &format!("{v} = closure(F{k}, _U64u(b, p)[0]); p += 8"));
                        v
                    }
                    // Containers and unions are never leaves.
                    _ => {
                        let v = self.var("a");
                        self.line(ind, &format!("{v}, p = d_any(b, p)"));
                        v
                    }
                }
            }
            DTy::Opt(inner) => {
                let v = self.var("o");
                self.line(ind, "if b[p]:");
                self.line(ind + 1, "p += 1");
                let x = self.dec(inner, ind + 1);
                self.line(ind + 1, &format!("{v} = {x}"));
                self.line(ind, "else:");
                self.line(ind + 1, &format!("p += 1; {v} = None"));
                v
            }
            DTy::List(inner) => {
                let v = self.var("l");
                let c = self.var("c");
                let ap = self.var("ap");
                self.line(
                    ind,
                    &format!("{c} = _U32u(b, p)[0]; p += 4; {v} = []; {ap} = {v}.append"),
                );
                self.line(ind, &format!("for _ in range({c}):"));
                let x = self.dec(inner, ind + 1);
                self.line(ind + 1, &format!("{ap}({x})"));
                v
            }
            DTy::Map(k, val) => {
                let v = self.var("m");
                let c = self.var("c");
                self.line(ind, &format!("{c} = _U32u(b, p)[0]; p += 4; {v} = {{}}"));
                self.line(ind, &format!("for _ in range({c}):"));
                let kx = self.dec(k, ind + 1);
                let vx = self.dec(val, ind + 1);
                self.line(ind + 1, &format!("{v}[{kx}] = {vx}"));
                v
            }
            DTy::Tuple(items) => {
                let xs: Vec<String> = items.iter().map(|t| self.dec(t, ind)).collect();
                let v = self.var("t");
                self.line(ind, &format!("{v} = ({},)", xs.join(", ")));
                v
            }
            DTy::Union { .. } => {
                let f = self.ctx.dec_of(shape);
                let v = self.var("u");
                self.line(ind, &format!("{v}, p = {f}(b, p)"));
                v
            }
        }
    }

    /// A generated encoder of type `t`: the typed form, straight-line.
    fn type_encoder(&mut self, name: &str, t: &NTy) {
        self.n = 0;
        writeln!(self.out, "def {name}(v, w):  # {}", t.key(&self.ctx.plan)).unwrap();
        let before = self.out.len();
        self.enc(t, "v", 1);
        if self.out.len() == before {
            self.line(1, "pass");
        }
        self.out.push('\n');
    }

    /// A generated decoder of shape `d`; a union reads its member number
    /// (fixed at generation) and decodes that member.
    fn type_decoder(&mut self, name: &str, d: &DTy) {
        self.n = 0;
        writeln!(self.out, "def {name}(b, p):  # {}", dkey(&self.ctx.plan, d)).unwrap();
        if let DTy::Union {
            nullable, members, ..
        } = d
        {
            if *nullable {
                self.line(1, "if not b[p]:");
                self.line(2, "return None, p + 1");
                self.line(1, "p += 1");
            }
            self.line(1, "i = _U32u(b, p)[0]; p += 4");
            for (j, m) in members.iter().enumerate() {
                self.line(1, &format!("if i == {j}:"));
                let v = self.dec(m, 2);
                self.line(2, &format!("return {v}, p"));
            }
            self.line(
                1,
                "raise ValueError(f\"union member {i} is not one of the SDK's\")",
            );
        } else {
            let v = self.dec(d, 1);
            self.line(1, &format!("return {v}, p"));
        }
        self.out.push('\n');
    }
}

/// The Python type a type argument stands for, as the generated classes
/// are parametrized (`int`, `str`, `list[int]`, `C3` for a bound class),
/// or `None` when there is no plain one (the class then stays
/// unparametrized).
fn py_type_expr(plan: &NativePlan, t: &NTy) -> Option<String> {
    Some(match t {
        NTy::Int | NTy::Bigint => "int".into(),
        NTy::Float => "float".into(),
        NTy::String => "str".into(),
        NTy::Bool => "bool".into(),
        NTy::Bytes => "bytes".into(),
        NTy::Null => "type(None)".into(),
        NTy::Class(n, a) => format!("C{}", plan.class_index(n, a)?),
        NTy::Enum(n) => format!("E{}", plan.enums.iter().position(|e| &e.name == n)?),
        NTy::Handle(n) => format!("H{}", plan.handles.iter().position(|h| h == n)?),
        NTy::List(t) => format!("list[{}]", py_type_expr(plan, t)?),
        NTy::Map(k, v) => format!(
            "dict[{}, {}]",
            py_type_expr(plan, k)?,
            py_type_expr(plan, v)?
        ),
        NTy::Optional(t) => format!("typing.Optional[{}]", py_type_expr(plan, t)?),
        NTy::Tuple(items) => format!(
            "tuple[{}]",
            items
                .iter()
                .map(|t| py_type_expr(plan, t))
                .collect::<Option<Vec<_>>>()?
                .join(", ")
        ),
        _ => return None,
    })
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

    fn arg(
        n: &str,
        ty: Ty,
        default: Option<FunctionArgumentDefault>,
        injected: bool,
    ) -> FunctionArgument {
        FunctionArgument {
            name: BaseName::new(n),
            docstring: None,
            ty,
            default,
            injected,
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
                vec![arg("p", person_ty(), None, false)],
                person_ty(),
                10,
            ),
        );
        pool.insert(
            name(&[], "pick"),
            func(
                "pick",
                vec![
                    arg(
                        "x",
                        Ty::Union(vec![Ty::Int, Ty::String].into()),
                        None,
                        false,
                    ),
                    arg("opt", Ty::Int, Some(FunctionArgumentDefault::Null), false),
                ],
                Ty::Union(vec![Ty::Int, Ty::String].into()),
                20,
            ),
        );
        pool.insert(
            name(&[], "Extract"),
            func(
                "Extract",
                vec![
                    arg("text", Ty::String, None, false),
                    arg("on_event", Ty::Unknown, None, true),
                ],
                Ty::String,
                30,
            ),
        );
        pool
    }

    fn generate(pool: &SymbolPool) -> crate::GeneratedPythonSdk {
        crate::generate_native(pool, &[], NamingConvention::PreserveCase)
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
        // The stub names its types; one runtime routine does the rest.
        assert!(root.contains(
            "_baml_f_birthday_sync = _baml_rt.function_spec(0, \"user.birthday\", (\"p\", ), (_baml_c.e_c0, ), (False, ), _baml_c.d_c0)\ndef birthday_sync(p=_baml_UNSET, *, _baml=None, **_baml_extra):\n    if _baml_extra: _baml_rt.unknown_arguments(\"user.birthday\", _baml_extra)\n    return _baml_f_birthday_sync((p, ), _baml)\n"
        ), "{root}");
        assert!(root.contains(
            "_baml_f_birthday = _baml_rt.function_spec(0, \"user.birthday\", (\"p\", ), (_baml_c.e_c0, ), (False, ), _baml_c.d_c0, \"async\")\nasync def birthday(p=_baml_UNSET, *, _baml=None, **_baml_extra):\n    if _baml_extra: _baml_rt.unknown_arguments(\"user.birthday\", _baml_extra)\n    return await _baml_f_birthday((p, ), _baml)\n"
        ), "{root}");
        // Defaulted parameters are keyword-only and omitted as UNSET.
        assert!(root.contains(
            "def pick_sync(x=_baml_UNSET, *, opt=_baml_UNSET, _baml=None, **_baml_extra):"
        ));
        assert!(root.contains("from . import _baml_codecs as _baml_c, _baml_native as _baml_rt\n"));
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
    fn class_codec_is_straight_line() {
        let sdk = generate(&pool());
        let codecs = file(&sdk, "_baml_codecs.py");
        // An instance or a dict, then each field checked as today does.
        assert!(codecs.contains(
            "def e_c0(v, w):  # user.Person\n    if type(v) is not C0: v = class_arg(C0, v)\n    f1 = getattr(v, \"name\", NOFIELD)\n    if f1 is NOFIELD: missing_field(\"name\")\n"
        ), "{codecs}");
        assert!(
            codecs.contains("if type(x2) is not str: x2 = as_str(x2)\n"),
            "{codecs}"
        );
        assert!(codecs.contains(
            "    f4 = getattr(v, \"age\", NOFIELD)\n    if f4 is NOFIELD: missing_field(\"age\")\n    x5 = f4\n    if type(x5) is not int: x5 = as_int(x5)\n"
        ), "{codecs}");
        // Decoding builds the model without validation.
        assert!(codecs.contains("    o = _new(C0)\n    _osa(o, \"__dict__\", {\"name\": s1, \"age\": i2, \"nick\": o3})\n"));
        // The functions the library can run, by `describe` name.
        assert!(
            codecs
                .contains("FUNCS = (\n    \"birthday\",\n    \"pick\",\n)\nFUNC_ARITY = (1, 2, )")
        );
    }

    #[test]
    fn union_is_written_self_described_and_read_per_occurrence() {
        let sdk = generate(&pool());
        let codecs = file(&sdk, "_baml_codecs.py");
        // Members in order; one whose contents do not fit is rolled back.
        assert!(codecs.contains(
            "def s_u0(v, w):  # int | string\n    p0 = len(w)\n    m0 = _rt._mark()\n    first = None\n    if (type(v) is int or is_int(v)):\n        try:\n            w.append(2)\n"
        ), "{codecs}");
        assert!(codecs.contains("        except MISMATCH as e:\n            if isinstance(e, UnicodeError): raise\n            del w[p0:]\n            _rt._rollback(m0)\n"), "{codecs}");
        // The result union has its own decoder, member numbers fixed here
        // in the order written; the runtime checks the library's order.
        assert!(codecs.contains("def d_union_int_string(b, p):  # union(int|string)\n    i = _U32u(b, p)[0]; p += 4\n    if i == 0:\n"), "{codecs}");
        assert!(!codecs.contains("UD["), "{codecs}");
        assert!(codecs.contains("SITES = \"[[[\\\"r\\\",\\\"pick\\\"],[\\\"u\\\",0,false,[\\\"int\\\",\\\"string\\\"],[0,0]]]]\""), "{codecs}");
    }

    #[test]
    fn names_the_generated_code_uses_are_reserved() {
        let mut pool = pool();
        pool.insert(
            name(&[], "init_native"),
            func(
                "init_native",
                vec![
                    arg("_baml_c", Ty::Int, None, false),
                    arg("_c", Ty::Int, None, false),
                ],
                Ty::Int,
                40,
            ),
        );
        let sdk = generate(&pool);
        let root = file(&sdk, "__init__.py");
        assert!(
            root.contains("def init_native__sync(_baml_c_=_baml_UNSET, _c=_baml_UNSET, *, _baml=None, **_baml_extra):"),
            "{root}"
        );
        assert!(root.contains("from ._baml_native import init as init_native\n"));
        assert!(file(&sdk, "__init__.pyi").contains("def init_native(path: str | None = None"));
    }

    #[test]
    fn llm_function_keeps_a_raising_binding_and_is_reported() {
        let sdk = generate(&pool());
        let root = file(&sdk, "__init__.py");
        assert!(root.contains("Extract_sync = _define_function(\"user.Extract\""));
        assert!(root.contains("from ._baml_native import define_function as _define_function"));
        assert!(
            sdk.skipped
                .iter()
                .any(|s| s.fqn == "user.Extract" && s.local && s.reason.contains("LLM")),
            "{:?}",
            sdk.skipped
        );
        let codecs = file(&sdk, "_baml_codecs.py");
        assert!(
            codecs
                .contains("    \"user.Extract\": \"LLM functions do not compile natively yet\",\n")
        );
    }

    #[test]
    fn default_back_end_is_untouched() {
        let files =
            crate::to_source_code_with_bytecode(&pool(), b"", NamingConvention::PreserveCase);
        assert!(!files.contains_key(std::path::Path::new("_baml_native.py")));
        assert!(!files.contains_key(std::path::Path::new("_baml_codecs.py")));
        let root = &files[std::path::Path::new("__init__.py")];
        assert!(root.contains("birthday_sync = _define_function(\"user.birthday\""));
        assert!(root.contains("from baml_bridge import BamlRuntime, set_type_map"));
    }

    #[test]
    fn bridge_imports_move_to_the_package_runtime() {
        let text = "from baml_bridge import (\n    BamlPyHandle as _BamlPyHandle,\n)\nfrom baml_bridge.baml_py import BamlImage as Image\n    from baml_bridge._execution_context import current_context\nimport typing\n";
        assert_eq!(
            relocate_runtime_imports(text, 2),
            "from ..._baml_native import (\n    BamlPyHandle as _BamlPyHandle,\n)\nfrom ..._baml_native import BamlImage as Image\n    from ..._baml_native import current_context\nimport typing\n"
        );
    }
}
