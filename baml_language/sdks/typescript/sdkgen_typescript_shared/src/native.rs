//! The native back end (`backend = "native"`, Node only, Format v7 flat
//! handles-only wire protocol): the SDK calls the program compiled to a shared
//! library (`baml pack --native --shared`) through its `baml_lib_*` C functions
//! with koffi.
//!
//! Classes (`export class Foo extends _BamlRef`), enums, aliases, names, and
//! layout come from the shared code. This module adds:
//!
//! - `_baml_rt.ts` (errors, flat slot tags, byte writer/reader, registry),
//!   `_baml_ffi.ts` (koffi bindings for `baml_lib_*`), and `_baml_native.ts`
//!   (loading, unified flat slot encoder/decoder, live handle proxies,
//!   event pump, cancellation).
//! - `_baml_codecs.ts`: lightweight function call tables (`FUNCS`,
//!   `FUNC_ARITY`, `WHY`, `GENERIC`, `SHAPES`), class/enum/ref metadata
//!   (`registry.names`, `REF_CLASSES`, `registry.classMethods`, `bindClasses`),
//!   and `call_<fn>` / `call_<fn>_async` bindings via `functionSpec`. No
//!   composite value wire codecs are generated.
//! - a body for each function the library can run, in place of
//!   `defineFunction(...)`.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
};

use baml_sdkgen_types::{NThrows, NTy, Name, NativePlan, Symbol, SymbolPool, describe_name};

use crate::{
    emit::{
        EmittedSymbol,
        class::TypeScriptClass,
        enum_::TypeScriptEnum,
        function::{SyncAsync, TypeScriptFunction},
    },
    leaf::LeafBody,
    routing::LeafPath,
    ts_string,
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
    /// Classes whose generated class has instance methods (set up by its
    /// constructor, so handle/snapshot construction must run `new`).
    with_instance_methods: HashSet<Name>,
    /// Per supported function: its call binding base name (`call_<name>`).
    call_names: Vec<String>,
    /// Module-level identifiers already taken in `_baml_codecs.ts`.
    taken_names: HashSet<String>,
}

const CALL_KINDS: &[&str] = &["@", "@_async"];

/// JavaScript reserved words and globals avoided by generated module identifiers.
const JS_RESERVED_AND_GLOBALS: &[&str] = &[
    "arguments",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "eval",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "async",
    "of",
    "get",
    "set",
    "undefined",
    "NaN",
    "Infinity",
    "globalThis",
    "Object",
    "Array",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "Number",
    "String",
    "Boolean",
    "BigInt",
    "Symbol",
    "Error",
    "TypeError",
    "RangeError",
    "JSON",
    "Math",
    "Date",
    "Promise",
    "Reflect",
    "Proxy",
    "Uint8Array",
    "DataView",
    "ArrayBuffer",
    "Buffer",
    "process",
    "console",
    "require",
    "module",
    "exports",
    "any",
    "unknown",
    "never",
    "number",
    "string",
    "boolean",
    "bigint",
    "object",
    "symbol",
    "type",
    "readonly",
    "keyof",
    "declare",
    "namespace",
];

/// Fixed module-level names defined or imported by `_baml_codecs.ts`.
const CODECS_MODULE_NAMES: &[&str] = &[
    "registry",
    "registerCodecs",
    "State",
    "functionSpec",
    "OK",
    "FUNCS",
    "FUNC_ARITY",
    "WHY",
    "GENERIC",
    "REF_CLASSES",
    "SHAPES",
    "bindClasses",
];

impl NativeCtx {
    pub(crate) fn build(pool: &SymbolPool, exported: &[baml_sdkgen_types::ExportedMethod]) -> Self {
        let plan =
            NativePlan::build_with_exports(pool, baml_sdkgen_types::NativeCaps::ALL, exported);
        let mut functions = Vec::new();
        let mut function_index = BTreeMap::new();
        let mut local = HashMap::new();
        let mut with_instance_methods = HashSet::new();
        for (name, symbol) in pool {
            local.insert(name.to_string(), name.is_local());
            if let Symbol::Class(c) = symbol {
                if !c.instance_methods.is_empty() {
                    with_instance_methods.insert(name.clone());
                }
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
        for (fqn, f) in &plan.functions {
            if let Ok(f) = f {
                function_index.insert(fqn.clone(), functions.len());
                functions.push((fqn.clone(), f.describe_name.clone(), f.params.len()));
            }
        }
        let mut taken_names: HashSet<String> = CODECS_MODULE_NAMES
            .iter()
            .chain(JS_RESERVED_AND_GLOBALS)
            .map(|n| (*n).to_string())
            .collect();
        let call_names = functions
            .iter()
            .map(|(_, dname, _)| {
                take(
                    &mut taken_names,
                    &[format!("call_{}", ident_part(dname))],
                    CALL_KINDS,
                )
            })
            .collect();
        Self {
            plan,
            function_index,
            functions,
            local,
            exported: exported_fqns,
            with_instance_methods,
            call_names,
            taken_names,
        }
    }

    /// `(fqn, local, reason)` of each function left to a throwing binding.
    pub(crate) fn unsupported(&self) -> Vec<(String, bool, String)> {
        self.plan
            .skipped()
            .map(|(f, r)| {
                let local = self.local.get(f).copied().unwrap_or(false);
                (f.to_string(), local, r.to_string())
            })
            .collect()
    }
}

/// The relative prefix from a file `depth` directories below the SDK root
/// back to the root (`./`, `../`, ...).
fn root_prefix(depth: usize) -> String {
    if depth == 0 {
        "./".to_string()
    } else {
        "../".repeat(depth)
    }
}

/// The banner of a native-back-end file.
pub(crate) const BANNER: &str = "\
/* eslint-disable */
// prettier-ignore
// ----------------------------------------------------------------------------
//
//  Welcome to Baml! This SDK calls the program compiled to a shared library
//  (`baml build --shared`) and needs one package:
//
//  $ npm install koffi
//
// ----------------------------------------------------------------------------
// This file was generated by BAML: please do not edit it. Instead, edit the
// BAML files and re-generate this code using: baml bridge build

";

/// The loader and the error classes the root re-exports, in place of the
/// engine start.
pub(crate) fn root_preamble(taken: &std::collections::BTreeSet<String>) -> String {
    let loader = free_name("initNative", taken);
    let export = if loader == "initNative" {
        "export { initNative } from \"./_baml_native.js\";\n".to_string()
    } else {
        format!("export {{ initNative as {loader} }} from \"./_baml_native.js\";\n")
    };
    let mut out = format!(
        "import \"./_baml_codecs.js\";\n\
         // The library loads on the first call: from `{loader}({{ path }})` when\n\
         // called first, else from $BAML_NATIVE_LIBRARY, else from\n\
         // `baml_program.<so|dylib|dll>` next to this file.\n",
    );
    out.push_str(&export);
    let errors: Vec<&str> = ROOT_ERRORS
        .iter()
        .copied()
        .filter(|n| !taken.contains(*n))
        .collect();
    if !errors.is_empty() {
        let _ = writeln!(
            out,
            "export {{ {} }} from \"./_baml_native.js\";",
            errors.join(", ")
        );
    }
    let types: Vec<&str> = ROOT_TYPES
        .iter()
        .copied()
        .filter(|n| !taken.contains(*n))
        .collect();
    if !types.is_empty() {
        let _ = writeln!(
            out,
            "export type {{ {} }} from \"./_baml_native.js\";",
            types.join(", ")
        );
    }
    out
}

/// Type-only re-exports from `_baml_native.ts` at the SDK root.
const ROOT_TYPES: &[&str] = &[
    "RealizedTy",
    "RealizedNominalHead",
    "RealizedLiteralValue",
    "RealizedFreshness",
    "RealizedFunctionParamMode",
    "RealizedFunctionParam",
    "RealizedAssociatedTypeBinding",
];

/// The error classes and Bridge3 handle types the root re-exports.
const ROOT_ERRORS: &[&str] = &[
    "BamlError",
    "BamlPanic",
    "BamlCancelledError",
    "BamlTimeoutError",
    "BamlAbortError",
    "BamlInvalidArgumentError",
    "BamlClientError",
    "BamlRefusedError",
    "ReleasedHandleError",
    "TypeMismatchError",
    "FieldNotFoundError",
    "NativeUnavailableError",
    "BamlType",
    "BamlImage",
    "BamlAudio",
    "BamlVideo",
    "BamlPdf",
    "abiInfo",
    "BamlRef",
    "BamlWeakRef",
    "ListRef",
    "MapRef",
    "TupleRef",
    "FutureRef",
];

/// Renames a root function whose name the native root exports itself
/// (`initNative`), so the export stays the documented loader.
pub(crate) fn reserve_root_names(body: &mut LeafBody, kids: &std::collections::BTreeSet<String>) {
    if !body.leaf.segments.is_empty() {
        return;
    }
    let mut taken = bound_names(body, kids);
    for (sym, _) in &mut body.symbols {
        if let EmittedSymbol::Function(f) = sym
            && f.name == "initNative"
        {
            let mut name = "initNative_".to_string();
            while taken.contains(&name) {
                name.push('_');
            }
            taken.insert(name.clone());
            f.name = name;
        }
    }
}

/// Every name a leaf binds at module scope: its symbols and its child namespaces.
pub(crate) fn bound_names(
    body: &LeafBody,
    kids: &std::collections::BTreeSet<String>,
) -> std::collections::BTreeSet<String> {
    let mut out = body.local_names();
    out.extend(kids.iter().cloned());
    out
}

/// `base`, or `base` with `_` appended until no bound name takes it.
fn free_name(base: &str, taken: &std::collections::BTreeSet<String>) -> String {
    let mut name = base.to_string();
    while taken.contains(&name) {
        name.push('_');
    }
    name
}

/// Imports a leaf with native function bodies needs.
pub(crate) fn leaf_imports(depth: usize) -> String {
    let p = root_prefix(depth);
    format!(
        "import * as $c from \"{p}_baml_codecs.js\";\nimport * as $rt from \"{p}_baml_native.js\";\n"
    )
}

/// The right-hand side of a function binding the library can run, in place
/// of `defineFunction(...)`; `sig` is the binding's surface type. `None`
/// when it cannot run natively.
pub(crate) fn render_function(
    f: &TypeScriptFunction,
    sig: &str,
    ctx: &NativeCtx,
) -> Option<String> {
    let fi = *ctx.function_index.get(&f.baml_fqn)?;
    let required = f.arg_defaults.iter().take_while(|d| d.is_none()).count();
    Some(native_body(
        &ctx.call_names[fi],
        &f.baml_fqn,
        f.mode,
        &f.param_names[..required],
        &f.param_names[required..],
        false,
        sig,
    ))
}

/// The right-hand side of a method binding the library can run.
pub(crate) fn render_method(
    m: &crate::emit::method::TypeScriptMethodBinding,
    sig: &str,
    ctx: &NativeCtx,
) -> Option<String> {
    let fi = *ctx.function_index.get(&m.baml_fqn)?;
    let optional = m.optional_names();
    let required: Vec<String> = m.required_args.iter().map(|a| a.name.clone()).collect();
    Some(native_body(
        &ctx.call_names[fi],
        &m.baml_fqn,
        m.mode,
        &required,
        &optional,
        matches!(m.kind, crate::emit::method::MethodKind::Instance),
        sig,
    ))
}

fn native_body(
    call: &str,
    baml_fqn: &str,
    mode: SyncAsync,
    required: &[String],
    optional: &[String],
    receiver: bool,
    sig: &str,
) -> String {
    let required_refs: Vec<&str> = required.iter().map(String::as_str).collect();
    let required = crate::leaf::safe_required_param_names(&required_refs, true);
    let mut params: Vec<String> = required.clone();
    params.push("$opts".to_string());
    let mut args: Vec<String> = Vec::new();
    if receiver {
        args.push("this".to_string());
    }
    args.extend(required.iter().cloned());
    for name in optional {
        args.push(format!("$rt.own($opts, {})", ts_string(name)));
    }
    let fqn = ts_string(baml_fqn);
    let args = if args.len() > 2 {
        format!("[{}]", args.join(", "))
    } else {
        args.join(", ")
    };
    let sep = if args.is_empty() { "" } else { ", " };
    let params = params.join(", ");
    let keys: Vec<String> = optional.iter().map(|n| ts_string(n)).collect();
    let ctl = format!("$rt.controls($opts, [{}], {fqn})", keys.join(", "));
    let (spec, kw) = match mode {
        SyncAsync::Sync => (format!("$c.{call}"), ""),
        SyncAsync::Async => (format!("$c.{call}_async"), "async "),
    };
    if optional.is_empty() {
        format!("({kw}({params}) => {spec}({args}{sep}{ctl})) as {sig}")
    } else {
        format!(
            "({kw}({params}) => {{ const $b = {ctl}; return {spec}({args}{sep}$b); }}) as {sig}"
        )
    }
}

/// Renders `_baml_codecs.ts` (Format v7 metadata + `functionSpec` call tables,
/// with zero generated composite wire codecs).
pub(crate) fn render_codecs(
    ctx: &NativeCtx,
    bodies: &BTreeMap<LeafPath, LeafBody>,
    interface_tokens: &std::collections::BTreeSet<Name>,
) -> String {
    let plan = &ctx.plan;
    let mut classes: HashMap<&Name, (&LeafPath, &TypeScriptClass)> = HashMap::new();
    let mut enums: HashMap<&Name, (&LeafPath, &TypeScriptEnum)> = HashMap::new();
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
    let iface_leaves: Vec<(Name, LeafPath)> = interface_tokens
        .iter()
        .map(|n| (n.clone(), crate::routing::route(n)))
        .collect();
    let mut modules: BTreeMap<LeafPath, String> = BTreeMap::new();
    let mut leaves: Vec<LeafPath> = classes
        .values()
        .map(|(l, _)| (*l).clone())
        .chain(enums.values().map(|(l, _)| (*l).clone()))
        .chain(iface_leaves.iter().map(|(_, l)| l.clone()))
        .collect();
    leaves.sort();
    leaves.dedup();
    let mut taken = ctx.taken_names.clone();
    for leaf in leaves {
        let base = if leaf.segments.is_empty() {
            "mod_root".to_string()
        } else {
            format!("mod_{}", ident_part(&leaf.segments.join("_")))
        };
        modules.insert(leaf, take(&mut taken, &[base], &["@"]));
    }
    let module_of = |leaf: &LeafPath| modules[leaf].clone();

    let mut out = String::new();
    out.push_str(
        "// @ts-nocheck: generated metadata and call tables for the Format v7 flat\n\
         // handles-only native wire protocol.\n\n\
         import { registry } from \"./_baml_rt.js\";\n\
         import { registerCodecs, type State, functionSpec, BamlImage, BamlAudio, BamlVideo, BamlPdf } from \"./_baml_native.js\";\n",
    );
    for (leaf, alias) in &modules {
        let spec = if leaf.segments.is_empty() {
            "./index.js".to_string()
        } else {
            format!("./{}/index.js", leaf.segments.join("/"))
        };
        writeln!(out, "import * as {alias} from \"{spec}\";").unwrap();
    }
    out.push_str(
        "\n/** Per function: true once the library is loaded, its tables are bound and\n\
          * the library can run it (the runtime sets it). */\n\
         const OK: boolean[] = [];\n\n",
    );

    // Functions.
    out.push_str("/** Supported functions, by `describe` name; the index is the generated id. */\nexport const FUNCS: readonly string[] = [\n");
    for (_, dname, _) in &ctx.functions {
        writeln!(out, "  {},", ts_string(dname)).unwrap();
    }
    out.push_str("];\nexport const FUNC_ARITY: readonly number[] = [");
    out.push_str(
        &ctx.functions
            .iter()
            .map(|(_, _, n)| n.to_string())
            .collect::<Vec<_>>()
            .join(", "),
    );
    out.push_str("];\nfor (let i = 0; i < FUNCS.length; i++) OK.push(false);\n\n/** FQN -> why the native library cannot run it. */\nexport const WHY: Readonly<Record<string, string>> = {\n");
    for (fqn, reason) in plan.unsupported() {
        if ctx.local.get(fqn).copied().unwrap_or(false) || ctx.exported.contains(fqn) {
            writeln!(out, "  {}: {},", ts_string(fqn), ts_string(reason)).unwrap();
        }
    }
    out.push_str("};\n\n");
    out.push_str("/** FQN -> `describe` name of a generic function the library instantiates. */\nexport const GENERIC: Readonly<Record<string, string>> = {\n");
    for (fqn, dname) in &plan.generic {
        writeln!(out, "  {}: {},", ts_string(fqn), ts_string(dname)).unwrap();
    }
    out.push_str("};\n\n");

    // Every class and enum of the SDK, for token resolution (`descOfToken`) and enums.
    let mut names: Vec<(String, String, String)> = Vec::new();
    for (name, (leaf, c)) in &classes {
        names.push((
            describe_name(name),
            format!("{}[{}]", module_of(leaf), ts_string(&c.name)),
            name.to_string(),
        ));
    }
    for (name, (leaf, e)) in &enums {
        names.push((
            describe_name(name),
            format!("{}[{}]", module_of(leaf), ts_string(&e.name)),
            name.to_string(),
        ));
    }
    for (name, leaf) in &iface_leaves {
        let dname = describe_name(name);
        if !names.iter().any(|(existing, ..)| existing == &dname) {
            names.push((
                dname,
                format!("{}[{}]", module_of(leaf), ts_string(name.name().as_str())),
                name.to_string(),
            ));
        }
    }
    for (d, ctor) in [
        ("baml.media.Image", "BamlImage"),
        ("baml.media.Audio", "BamlAudio"),
        ("baml.media.Video", "BamlVideo"),
        ("baml.media.Pdf", "BamlPdf"),
    ] {
        if !names.iter().any(|(existing, ..)| existing == d) {
            names.push((d.to_string(), ctor.to_string(), d.to_string()));
        }
    }
    names.sort();
    out.push_str("registry.names = {\n");
    for (d, getter, fqn) in &names {
        writeln!(
            out,
            "  {}: [() => (({getter}) as any), {}],",
            ts_string(d),
            ts_string(fqn)
        )
        .unwrap();
    }
    out.push_str("};\n\n");

    // Bridge3 handle classes (`export class Foo extends _BamlRef`) for all `Fields` classes.
    let mut ref_classes: Vec<(String, String)> = classes
        .iter()
        .filter(|(_, (_, c))| {
            c.crossing == baml_sdkgen_types::ClassCrossing::Fields
                && !matches!(
                    c.source.to_string().as_str(),
                    "baml.media.Image"
                        | "baml.media.Audio"
                        | "baml.media.Pdf"
                        | "baml.media.Video"
                        | "ai.stream.Stream"
                        | "ai.FunctionSpec"
                        | "ai.Prompt"
                        | "reflect.Type"
                )
        })
        .map(|(name, (leaf, c))| {
            (
                describe_name(name),
                format!("{}[{}]", module_of(leaf), ts_string(&c.name)),
            )
        })
        .collect();
    ref_classes.sort();
    out.push_str("const REF_CLASSES: Record<string, () => any> = {\n");
    for (d, getter) in &ref_classes {
        writeln!(out, "  {}: () => (({getter}) as any),", ts_string(d)).unwrap();
    }
    out.push_str("};\n\n");

    // Generated own instance-method field names for non-opaque classes.
    let mut class_methods: Vec<(String, Vec<String>)> = classes
        .iter()
        .filter(|(_, (_, c))| {
            !c.instance_methods.is_empty()
                && !matches!(
                    c.crossing,
                    baml_sdkgen_types::ClassCrossing::Opaque
                        | baml_sdkgen_types::ClassCrossing::HostValue
                        | baml_sdkgen_types::ClassCrossing::Media(_)
                        | baml_sdkgen_types::ClassCrossing::Stream
                )
        })
        .map(|(name, (_, c))| {
            let mut mnames: Vec<String> =
                c.instance_methods.iter().map(|m| m.name.clone()).collect();
            mnames.sort();
            mnames.dedup();
            (describe_name(name), mnames)
        })
        .collect();
    class_methods.sort();
    out.push_str("registry.classMethods = {\n");
    for (d, mnames) in &class_methods {
        let list: Vec<String> = mnames.iter().map(|m| ts_string(m)).collect();
        writeln!(out, "  {}: [{}],", ts_string(d), list.join(", ")).unwrap();
    }
    out.push_str("};\n\n");

    // Function types with optional parameters: canonical key -> [[name, optional], ...].
    let mut fn_layouts: BTreeMap<String, Vec<(Option<String>, bool)>> = BTreeMap::new();
    #[allow(clippy::items_after_statements)]
    fn collect_ts_fn_layouts(
        plan: &NativePlan,
        ty: &NTy,
        out: &mut BTreeMap<String, Vec<(Option<String>, bool)>>,
        seen_unions: &mut HashSet<usize>,
    ) {
        match ty {
            NTy::Function(sig) => {
                if sig.optional.iter().any(|&b| b) {
                    let key = NTy::Function(sig.clone()).key(plan);
                    out.entry(key).or_insert_with(|| {
                        sig.params
                            .iter()
                            .enumerate()
                            .map(|(i, (n, _))| {
                                (n.clone(), sig.optional.get(i).copied().unwrap_or(false))
                            })
                            .collect()
                    });
                }
                for (_, p) in &sig.params {
                    collect_ts_fn_layouts(plan, p, out, seen_unions);
                }
                collect_ts_fn_layouts(plan, &sig.ret, out, seen_unions);
                if let baml_sdkgen_types::NThrows::Ty(t) = &sig.throws {
                    collect_ts_fn_layouts(plan, t, out, seen_unions);
                }
            }
            NTy::Optional(a) | NTy::List(a) => collect_ts_fn_layouts(plan, a, out, seen_unions),
            NTy::Map(k, v) => {
                collect_ts_fn_layouts(plan, k, out, seen_unions);
                collect_ts_fn_layouts(plan, v, out, seen_unions);
            }
            NTy::Tuple(xs) | NTy::Class(_, xs) => {
                for x in xs {
                    collect_ts_fn_layouts(plan, x, out, seen_unions);
                }
            }
            NTy::Interface(_, args, assoc) => {
                for x in args {
                    collect_ts_fn_layouts(plan, x, out, seen_unions);
                }
                for (_, x) in assoc {
                    collect_ts_fn_layouts(plan, x, out, seen_unions);
                }
            }
            NTy::Union(i) if seen_unions.insert(*i) => {
                for m in &plan.unions[*i].members {
                    collect_ts_fn_layouts(plan, m, out, seen_unions);
                }
            }
            NTy::Future(v, e) => {
                collect_ts_fn_layouts(plan, v, out, seen_unions);
                if let baml_sdkgen_types::NThrows::Ty(t) = e.as_ref() {
                    collect_ts_fn_layouts(plan, t, out, seen_unions);
                }
            }
            _ => {}
        }
    }
    let mut seen_unions = HashSet::new();
    for f in plan.functions.values().flatten() {
        for (_, pty) in &f.params {
            collect_ts_fn_layouts(plan, pty, &mut fn_layouts, &mut seen_unions);
        }
        collect_ts_fn_layouts(plan, &f.ret, &mut fn_layouts, &mut seen_unions);
    }
    if !fn_layouts.is_empty() {
        out.push_str("registry.fnParamLayout = {\n");
        for (key, params) in &fn_layouts {
            let entries: Vec<String> = params
                .iter()
                .enumerate()
                .map(|(i, (name, opt))| {
                    let pname = name
                        .as_deref()
                        .map(ts_string)
                        .unwrap_or_else(|| ts_string(&format!("arg{i}")));
                    format!("[{pname}, {}]", if *opt { "true" } else { "false" })
                })
                .collect();
            writeln!(out, "  {}: [{}],", ts_string(key), entries.join(", ")).unwrap();
        }
        out.push_str("};\n\n");
    }

    // Library link-time compatibility checks and opaque/enum/class bindings.
    out.push_str(
        "function bindClasses(st: State, byName: Map<string, any>): void {\n  let t: number | null;\n  let d: any;\n  let cls: any;\n",
    );
    for h in &plan.handles {
        let Some((leaf, tc)) = classes.get(h) else {
            continue;
        };
        writeln!(
            out,
            "  cls = {}[{}];\n  d = byName.get({});\n  if (d !== undefined && d.kind === \"opaque\") {{\n    registry.handleClass.set(d.id, cls);\n    registry.handleTid.set(cls, d.id);\n  }}",
            module_of(leaf),
            ts_string(&tc.name),
            ts_string(&describe_name(h)),
        )
        .unwrap();
        if ctx.with_instance_methods.contains(h) {
            writeln!(out, "  registry.handleWithMethods.add(cls);").unwrap();
        }
    }
    for c in &plan.classes {
        let Some((leaf, tc)) = classes.get(&c.name) else {
            continue;
        };
        let qn = ts_string(&describe_name(&c.name));
        let fields: Vec<String> = c.fields.iter().map(|(n, _)| ts_string(n)).collect();
        let (check_args, register) = if c.args.is_empty() {
            (
                String::new(),
                format!("\n  if (t !== null) registry.classQn.set(cls, {qn});"),
            )
        } else {
            let arg_keys: Vec<String> = c
                .args
                .iter()
                .map(|a| ts_string(&ts_shape_key(a, plan)))
                .collect();
            let field_keys: Vec<String> = c
                .fields
                .iter()
                .map(|(_, t)| ts_string(&ts_shape_key(t, plan)))
                .collect();
            (
                format!(", [{}], [{}]", arg_keys.join(", "), field_keys.join(", ")),
                String::new(),
            )
        };
        writeln!(
            out,
            "  cls = {}[{}];\n  t = st.checkClass(byName, {qn}, [{}]{check_args});{register}",
            module_of(leaf),
            ts_string(&tc.name),
            fields.join(", ")
        )
        .unwrap();
    }
    for e in &plan.enums {
        let Some((leaf, te)) = enums.get(&e.name) else {
            continue;
        };
        let qn = ts_string(&describe_name(&e.name));
        let variants: Vec<String> = e.variants.iter().map(|v| ts_string(v)).collect();
        writeln!(
            out,
            "  t = st.checkEnum(byName, {qn}, [{}]);\n  if (t !== null) registry.enumVals.set(t, Object.values({}[{}]));",
            variants.join(", "),
            module_of(leaf),
            ts_string(&te.name),
        )
        .unwrap();
    }
    out.push_str("}\n\n");

    // Per-function flat call bindings (sync and async).
    for (fi, (fqn, _, _)) in ctx.functions.iter().enumerate() {
        let f = plan.function(fqn).expect("supported");
        let me = &ctx.call_names[fi];
        let pnames: Vec<String> = f.params.iter().map(|(n, _)| ts_string(n)).collect();
        let args = format!("{fi}, {}, [{}]", ts_string(fqn), pnames.join(", "));
        writeln!(
            out,
            "export const {me} = functionSpec({args});\nexport const {me}_async = functionSpec({args}, \"async\");"
        )
        .unwrap();
    }

    let shapes = ts_shapes_json(plan, |fqn| {
        ctx.function_index
            .get(fqn)
            .map(|&i| ctx.functions[i].1.clone())
    });
    writeln!(
        out,
        "\nconst SHAPES = {};\n\nregisterCodecs({{ FUNCS, FUNC_ARITY, WHY, GENERIC, SHAPES, OK, REF_CLASSES, bindClasses }});",
        ts_string(&shapes)
    )
    .unwrap();
    out
}

/// RFC 8259 JSON string literal for `SHAPES`.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_str_array<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let parts: Vec<String> = items.into_iter().map(json_string).collect();
    format!("[{}]", parts.join(","))
}

/// Structural key matching `State.ckey()` in `native_runtime.ts`.
fn ts_shape_key(t: &NTy, plan: &NativePlan) -> String {
    match t {
        NTy::Class(n, args) => {
            if args.is_empty() {
                format!("class:{}", describe_name(n))
            } else {
                let rendered: Vec<String> = args.iter().map(|a| ts_shape_key(a, plan)).collect();
                format!("class:{}<{}>", describe_name(n), rendered.join(","))
            }
        }
        NTy::Optional(inner) => {
            let inner = ts_shape_key(inner, plan);
            if inner == "null" || inner.starts_with("opt(") {
                inner
            } else {
                format!("opt({inner})")
            }
        }
        NTy::List(inner) => format!("list({})", ts_shape_key(inner, plan)),
        NTy::Map(k, v) => format!("map({},{})", ts_shape_key(k, plan), ts_shape_key(v, plan)),
        NTy::Tuple(items) => format!(
            "tuple({})",
            items
                .iter()
                .map(|x| ts_shape_key(x, plan))
                .collect::<Vec<_>>()
                .join(",")
        ),
        NTy::Union(i) => {
            let mut members: Vec<String> = plan.unions[*i]
                .members
                .iter()
                .map(|m| ts_shape_key(m, plan))
                .collect();
            members.sort();
            members.dedup();
            format!("union({})", members.join("|"))
        }
        NTy::Function(f) => format!(
            "fn({})->{}!{}",
            f.params
                .iter()
                .map(|(_, ty)| ts_shape_key(ty, plan))
                .collect::<Vec<_>>()
                .join(","),
            ts_shape_key(&f.ret, plan),
            match &f.throws {
                NThrows::Undeclared => "unknown".to_string(),
                NThrows::Never => "null".to_string(),
                NThrows::Ty(ty) => ts_shape_key(ty, plan),
            }
        ),
        NTy::Future(ok, throws) => format!(
            "future({})!{}",
            ts_shape_key(ok, plan),
            match throws.as_ref() {
                NThrows::Undeclared => "unknown".to_string(),
                NThrows::Never => "null".to_string(),
                NThrows::Ty(ty) => ts_shape_key(ty, plan),
            }
        ),
        NTy::Interface(n, args, assoc) => {
            if args.is_empty() && assoc.is_empty() {
                format!("interface:{}", describe_name(n))
            } else {
                let mut parts: Vec<String> = args.iter().map(|a| ts_shape_key(a, plan)).collect();
                let mut sorted_assoc: Vec<(&str, &NTy)> =
                    assoc.iter().map(|(k, v)| (k.as_str(), v)).collect();
                sorted_assoc.sort_by_key(|(k, _)| *k);
                for (k, v) in sorted_assoc {
                    parts.push(format!("{k}={}", ts_shape_key(v, plan)));
                }
                format!("interface:{}<{}>", describe_name(n), parts.join(","))
            }
        }
        other => other.key(plan),
    }
}

fn ts_reach_from(
    plan: &NativePlan,
    t: &NTy,
    out: &mut std::collections::BTreeSet<String>,
    seen: &mut HashSet<(Name, Vec<NTy>)>,
) {
    match t {
        NTy::Class(n, args) => {
            for a in args {
                ts_reach_from(plan, a, out, seen);
            }
            out.insert(describe_name(n));
            if seen.insert((n.clone(), args.clone()))
                && let Some(c) = plan.class(n, args)
            {
                for (_, f) in &c.fields {
                    ts_reach_from(plan, f, out, seen);
                }
            }
        }
        NTy::Enum(n) | NTy::EnumLit(n, _) | NTy::Handle(n) => {
            out.insert(describe_name(n));
        }
        NTy::Optional(inner) | NTy::List(inner) => ts_reach_from(plan, inner, out, seen),
        NTy::Map(k, v) => {
            ts_reach_from(plan, k, out, seen);
            ts_reach_from(plan, v, out, seen);
        }
        NTy::Tuple(items) => {
            for item in items {
                ts_reach_from(plan, item, out, seen);
            }
        }
        NTy::Union(i) => {
            for m in &plan.unions[*i].members {
                ts_reach_from(plan, m, out, seen);
            }
        }
        NTy::Function(f) => {
            for (_, ty) in &f.params {
                ts_reach_from(plan, ty, out, seen);
            }
            ts_reach_from(plan, &f.ret, out, seen);
            if let NThrows::Ty(ty) = &f.throws {
                ts_reach_from(plan, ty, out, seen);
            }
        }
        _ => {}
    }
}

/// JSON shape table checked against `describe` when the library loads.
fn ts_shapes_json(
    plan: &NativePlan,
    function_describe_name: impl Fn(&str) -> Option<String>,
) -> String {
    let classes: Vec<String> = plan
        .classes
        .iter()
        .filter(|c| c.args.is_empty())
        .map(|c| {
            let keys: Vec<String> = c
                .fields
                .iter()
                .map(|(_, t)| ts_shape_key(t, plan))
                .collect();
            format!(
                "[{},{}]",
                json_string(&describe_name(&c.name)),
                json_str_array(keys.iter().map(String::as_str)),
            )
        })
        .collect();
    let functions: Vec<String> = plan
        .functions
        .iter()
        .filter_map(|(fqn, f)| {
            let f = f.as_ref().ok()?;
            let dname = function_describe_name(fqn)?;
            let mut reach = std::collections::BTreeSet::new();
            let mut seen = HashSet::new();
            for (_, t) in &f.params {
                ts_reach_from(plan, t, &mut reach, &mut seen);
            }
            ts_reach_from(plan, &f.ret, &mut reach, &mut seen);
            let pnames: Vec<&str> = f.params.iter().map(|(n, _)| n.as_str()).collect();
            let pkeys: Vec<String> = f
                .params
                .iter()
                .map(|(_, t)| ts_shape_key(t, plan))
                .collect();
            Some(format!(
                "[{},{},{},{},{}]",
                json_string(&dname),
                json_str_array(pnames),
                json_str_array(pkeys.iter().map(String::as_str)),
                json_string(&ts_shape_key(&f.ret, plan)),
                json_str_array(reach.iter().map(String::as_str)),
            ))
        })
        .collect();
    format!(
        "{{\"classes\":[{}],\"functions\":[{}]}}",
        classes.join(","),
        functions.join(","),
    )
}

/// `x` as identifier characters: ASCII letters, digits and single underscores.
fn ident_part(x: &str) -> String {
    let mut out = String::new();
    for ch in x.chars() {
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

/// Picks the first base from `candidates` whose expanded names are all free.
fn take(taken: &mut HashSet<String>, candidates: &[String], kinds: &[&str]) -> String {
    let make = |base: &str| -> Vec<String> { kinds.iter().map(|k| k.replace('@', base)).collect() };
    let free = |base: &str, taken: &HashSet<String>| make(base).iter().all(|n| !taken.contains(n));
    let last = candidates.last().expect("a candidate");
    let base = candidates
        .iter()
        .find(|b| free(b, taken))
        .cloned()
        .unwrap_or_else(|| {
            let mut k = 2;
            loop {
                let b = format!("{last}_{k}");
                if free(&b, taken) {
                    break b;
                }
                k += 1;
            }
        });
    taken.extend(make(&base));
    base
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;
    use baml_sdkgen_types::{
        Class, ClassCrossing, ClassProperty, Function, FunctionArgument, FunctionArgumentDefault,
        NamingConvention, Origin, Ty,
    };

    use super::*;

    fn name(n: &str) -> Name {
        Name::new(BaseName::new("user"), vec![], BaseName::new(n))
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

    fn person_ty() -> Ty {
        Ty::Class(name("Person"), Box::new([]))
    }

    fn pool() -> SymbolPool {
        let prop = |n: &str, ty: Ty| ClassProperty {
            name: BaseName::new(n),
            docstring: None,
            ty,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
        };
        let mut pool = SymbolPool::new();
        pool.insert(
            name("Person"),
            Symbol::Class(Class {
                name: name("Person"),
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
            }),
        );
        pool.insert(
            name("birthday"),
            func(
                "birthday",
                vec![arg("p", person_ty(), None)],
                person_ty(),
                10,
            ),
        );
        pool.insert(
            name("pick"),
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
            name("Extract"),
            func(
                "Extract",
                vec![arg("text", Ty::String, None), arg("shape", Ty::Type, None)],
                Ty::String,
                30,
            ),
        );
        pool
    }

    fn generate(pool: &SymbolPool) -> crate::GeneratedTypeScriptSdk {
        crate::sdkgen_typescript::generate_native(
            pool,
            NamingConvention::PreserveCase,
            crate::ClientMode::Async,
        )
    }

    fn file<'a>(sdk: &'a crate::GeneratedTypeScriptSdk, path: &str) -> &'a str {
        sdk.files
            .get(std::path::Path::new(path))
            .unwrap_or_else(|| panic!("no {path}"))
    }

    #[test]
    fn supported_function_gets_a_body_that_calls_the_library() {
        let sdk = generate(&pool());
        let root = file(&sdk, "index.ts");
        assert!(
            root.contains("export class Person extends _BamlRef {"),
            "{root}"
        );
        assert!(!root.contains("PersonRef"), "{root}");
        assert!(!root.contains("fromJs"), "{root}");
        assert!(!root.contains("toJs"), "{root}");
        assert!(root.contains(
            "export const birthday = (async (p, $opts) => $c.call_birthday_async(p, $rt.controls($opts, [], \"user.birthday\"))) as (p: Person, $opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Promise<Person>;"
        ), "{root}");
        assert!(!root.contains("birthday_sync"), "{root}");
        assert!(root.contains("const $b = $rt.controls($opts, [\"opt\"], \"user.pick\"); return $c.call_pick_async(x, $rt.own($opts, \"opt\"), $b);"), "{root}");
        let codecs = file(&sdk, "_baml_codecs.ts");
        assert!(codecs.contains(
            "export const call_birthday = functionSpec(0, \"user.birthday\", [\"p\"]);\nexport const call_birthday_async = functionSpec(0, \"user.birthday\", [\"p\"], \"async\");"
        ), "{codecs}");
        assert!(root.contains("import * as $c from \"./_baml_codecs.js\";\nimport * as $rt from \"./_baml_native.js\";\n"));
        assert!(root.contains("export { initNative } from \"./_baml_native.js\";"));
        assert!(!root.contains("initializeRuntimeFromBlob"));
        assert!(
            !sdk.files
                .contains_key(std::path::Path::new("_inlinedbaml.ts"))
        );
        assert!(sdk.files.contains_key(std::path::Path::new("_baml_ffi.ts")));
    }

    #[test]
    fn format_v7_codecs_emit_metadata_without_composite_wire_codecs() {
        let sdk = generate(&pool());
        let codecs = file(&sdk, "_baml_codecs.ts");
        assert!(
            codecs.contains("\"Person\": () => ((mod_root[\"Person\"]) as any),"),
            "{codecs}"
        );
        assert!(
            codecs
                .contains("\"Person\": [() => ((mod_root[\"Person\"]) as any), \"user.Person\"],"),
            "{codecs}"
        );
        assert!(
            codecs.contains(
                "registerCodecs({ FUNCS, FUNC_ARITY, WHY, GENERIC, SHAPES, OK, REF_CLASSES, bindClasses });"
            ),
            "{codecs}"
        );
        // No generated composite class or union wire codecs.
        for bad in [
            "PersonRef",
            "function e_Person",
            "function d_Person",
            "function e_union_",
            "function d_union_",
            "encAny",
            "decAny",
            "registry.sdClass",
            "registry.classDec",
        ] {
            assert!(!codecs.contains(bad), "unexpected {bad} in:\n{codecs}");
        }
        // Runtime uses Format v7 single-type handle-only architecture.
        let rt = file(&sdk, "_baml_native.ts");
        assert!(rt.contains("const FORMAT = 7;"));
        assert!(rt.contains("const HANDLE_KIND_TUPLE = 6;"));
        for bad in [
            "TARGET_RETURN_HANDLE",
            "encodeMixed",
            "decodeTypedRef",
            "StringRef",
            "BytesRef",
            "BigIntRef",
            "snapshotHandle",
            "fromJs",
            "toJs",
            "releaseTemps",
            "narrowUnionMember",
            "typeKeyOf",
        ] {
            assert!(!rt.contains(bad), "unexpected {bad} in _baml_native.ts");
        }
        assert!(rt.contains("export function decodeRealizedTy("));
        assert!(!rt.contains("decodeRealizedTyPb"));
        assert!(rt.contains("export function realizedTyToDesc("));
        let ffi = file(&sdk, "_baml_ffi.ts");
        assert!(ffi.contains("baml_lib_handle_type"));
        assert!(ffi.contains("baml_lib_realized_type"));
        for bad in [
            "baml_lib_snapshot",
            "baml_lib_instance_fields",
            "baml_lib_tuple_elements",
            "baml_lib_string_alloc",
            "baml_lib_string_len",
            "baml_lib_string_read_utf8",
            "baml_lib_bytes_alloc",
            "baml_lib_bytes_len",
            "baml_lib_bytes_read_at",
            "baml_lib_bytes_write_at",
            "baml_lib_bigint_from_words",
            "baml_lib_bigint_to_words",
        ] {
            assert!(!ffi.contains(bad), "unexpected {bad} in _baml_ffi.ts");
        }
    }

    #[test]
    fn stub_parameters_are_the_baml_names() {
        let mut pool = pool();
        pool.insert(
            name("pad"),
            func(
                "pad",
                vec![arg("default", Ty::Int, None), arg("width", Ty::Int, None)],
                Ty::Int,
                40,
            ),
        );
        let sdk = generate(&pool);
        let root = file(&sdk, "index.ts");
        assert!(
            root.contains("export const pad = (async (default_, width, $opts) => $c.call_pad_async(default_, width, $rt.controls($opts, [], \"user.pad\"))) as (default_: number, width: number"),
            "{root}"
        );
        assert!(!root.contains("pad_sync"), "{root}");
    }

    #[test]
    fn unsupported_function_keeps_a_throwing_binding_and_is_reported() {
        let sdk = generate(&pool());
        let root = file(&sdk, "index.ts");
        assert!(root.contains("export const Extract = defineFunction(\"user.Extract\""));
        assert!(!root.contains("Extract_sync"), "{root}");
        assert!(
            root.contains("import { defineFunction, type BamlType } from \"./_baml_native.js\";")
        );
        assert!(
            sdk.skipped
                .iter()
                .any(|s| s.fqn == "user.Extract" && s.local)
        );
    }

    fn calls_pool() -> SymbolPool {
        let mut pool = pool();
        let counter = || Ty::Class(name("Counter"), Box::new([]));
        let tok = || Ty::Class(name("Tok"), Box::new([]));
        let method = |n: &str, args: Vec<FunctionArgument>, ret: Ty| Function {
            name: BaseName::new(n),
            generic_params: vec![],
            docstring: None,
            arguments: args,
            return_type: ret,
            throws: None,
            watchers: vec![],
            origin: origin(50),
        };
        pool.insert(
            name("Counter"),
            Symbol::Class(Class {
                name: name("Counter"),
                generic_params: vec![],
                docstring: None,
                properties: vec![ClassProperty {
                    name: BaseName::new("n"),
                    docstring: None,
                    ty: Ty::Int,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                }],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![method("zero", vec![], counter())],
                instance_methods: vec![method("bump", vec![arg("by", Ty::Int, None)], counter())],
                origin: origin(40),
            }),
        );
        pool.insert(
            name("Tok"),
            Symbol::Class(Class {
                name: name("Tok"),
                generic_params: vec![],
                docstring: None,
                properties: vec![],
                crossing: ClassCrossing::Opaque,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(60),
            }),
        );
        let callback = Ty::Function {
            params: vec![
                baml_sdkgen_types::CallableParam::required(None, tok()),
                baml_sdkgen_types::CallableParam::required(None, Ty::Int),
            ]
            .into(),
            ret: Box::new(Ty::Int),
            throws: Box::new(Ty::Never),
        };
        pool.insert(name("make_tok"), func("make_tok", vec![], tok(), 70));
        pool.insert(
            name("apply"),
            func(
                "apply",
                vec![arg("f", callback.clone(), None), arg("x", Ty::Int, None)],
                Ty::Int,
                80,
            ),
        );
        pool.insert(name("make_fn"), func("make_fn", vec![], callback, 90));
        pool.insert(
            name("lt"),
            func(
                "lt",
                vec![arg(
                    "x",
                    Ty::Union(
                        vec![
                            Ty::List(Box::new(Ty::Int)),
                            Ty::Tuple(vec![Ty::Int, Ty::Int].into()),
                        ]
                        .into(),
                    ),
                    None,
                )],
                Ty::Int,
                100,
            ),
        );
        pool
    }

    #[test]
    fn methods_get_bodies_that_call_the_library() {
        let sdk = generate(&calls_pool());
        let root = file(&sdk, "index.ts");
        assert!(
            root.contains("  static zero = (async ($opts) => $c.call_Counter_zero_async($rt.controls($opts, [], \"user.Counter.zero\")))"),
            "{root}"
        );
        assert!(!root.contains("zero_sync"), "{root}");
        assert!(!root.contains("bump_sync"), "{root}");
        assert!(
            root.contains("bump = (async (by, $opts) => $c.call_Counter_bump_async("),
            "{root}"
        );
        assert!(root.contains("_async(this, by, $rt.controls("), "{root}");
        assert!(
            !root.contains("defineInstanceFunction(\"user.Counter.bump\""),
            "{root}"
        );
    }

    #[test]
    fn opaque_handles_and_call_bindings_are_registered() {
        let sdk = generate(&calls_pool());
        let codecs = file(&sdk, "_baml_codecs.ts");
        assert!(
            codecs.contains("registry.handleClass.set(d.id, cls);"),
            "{codecs}"
        );
        assert!(
            codecs.contains("registry.handleTid.set(cls, d.id);"),
            "{codecs}"
        );
        assert!(
            codecs.contains("export const call_apply_async = functionSpec("),
            "{codecs}"
        );
        assert!(
            codecs.contains("export const call_make_fn_async = functionSpec("),
            "{codecs}"
        );
        assert!(!codecs.contains("fnSpec("), "{codecs}");
    }

    #[test]
    fn native_files_import_local_runtime_directly_without_bridge_package() {
        let sdk = generate(&pool());
        for (path, content) in &sdk.files {
            if path.as_path() == std::path::Path::new("_baml_native.ts") {
                continue;
            }
            assert!(
                !content.contains("from \"@boundaryml/baml-bridge\""),
                "{} still imports @boundaryml/baml-bridge:\n{content}",
                path.display()
            );
        }
        assert!(file(&sdk, "index.ts").contains("from \"./_baml_native.js\""));
        assert!(file(&sdk, "experimental.ts").contains("from \"./_baml_native.js\""));
    }

    #[test]
    fn native_body_allocates_unique_param_names_for_reserved_collisions() {
        let mut pool = pool();
        pool.insert(
            name("collide"),
            func(
                "collide",
                vec![
                    arg("default", Ty::Int, None),
                    arg("default_", Ty::Int, None),
                ],
                Ty::Int,
                40,
            ),
        );
        let sdk = generate(&pool);
        let root = file(&sdk, "index.ts");
        assert!(
            root.contains(
                "(default_, default__, $opts) => $c.call_collide_async(default_, default__, "
            ),
            "{root}"
        );
    }

    #[test]
    fn generic_class_args_appear_in_shapes_and_static_types_option() {
        let mut pool = SymbolPool::new();
        let box_name = name("GenericBox");
        let t_param = baml_sdkgen_types::ParamTy::new(0, BaseName::new("T"));
        let u_param = baml_sdkgen_types::ParamTy::new(1, BaseName::new("U"));
        pool.insert(
            box_name.clone(),
            Symbol::Class(Class {
                name: box_name.clone(),
                generic_params: vec![BaseName::new("T")],
                docstring: None,
                properties: vec![ClassProperty {
                    name: BaseName::new("value"),
                    docstring: None,
                    ty: Ty::TypeVar(t_param.clone()),
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                }],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![Function {
                    name: BaseName::new("static_echo"),
                    generic_params: vec![],
                    docstring: None,
                    arguments: vec![arg("x", Ty::TypeVar(t_param.clone()), None)],
                    return_type: Ty::TypeVar(t_param.clone()),
                    throws: None,
                    watchers: vec![],
                    origin: origin(20),
                }],
                instance_methods: vec![Function {
                    name: BaseName::new("inst_pair"),
                    generic_params: vec![BaseName::new("U")],
                    docstring: None,
                    arguments: vec![arg("other", Ty::TypeVar(u_param.clone()), None)],
                    return_type: Ty::Tuple(vec![Ty::TypeVar(t_param), Ty::TypeVar(u_param)].into()),
                    throws: None,
                    watchers: vec![],
                    origin: origin(25),
                }],
                origin: origin(10),
            }),
        );
        pool.insert(
            name("make_int_box"),
            func(
                "make_int_box",
                vec![],
                Ty::Class(box_name, Box::new([Ty::Int])),
                30,
            ),
        );
        let sdk = generate(&pool);
        let root = file(&sdk, "index.ts");
        let codecs = file(&sdk, "_baml_codecs.ts");
        assert!(
            root.contains("static static_echo = defineFunction(")
                && root.contains("$types?: { T?: BamlType | BamlTypeToken }"),
            "{root}"
        );
        assert!(!root.contains("static_echo_sync"), "{root}");
        assert!(
            root.contains("$types?: { U?: BamlType | BamlTypeToken }"),
            "{root}"
        );
        assert!(
            codecs.contains("\"GenericBox\": [\"inst_pair\"],"),
            "{codecs}"
        );
        assert!(codecs.contains("class:GenericBox<int>"), "{codecs}");
    }

    #[test]
    fn indistinguishable_primitive_projection_patterns_fall_back_to_unknown() {
        use baml_sdkgen_types::{AssociatedType, Implementation, Interface, InterfaceBound};

        let mut pool = SymbolPool::new();
        let iface_name = name("Source");
        let t_param = baml_sdkgen_types::ParamTy::new(0, BaseName::new("T"));
        pool.insert(
            iface_name.clone(),
            Symbol::Interface(Interface {
                name: iface_name.clone(),
                generic_params: vec![],
                associated_types: vec![AssociatedType {
                    name: BaseName::new("Item"),
                    bound: None,
                    default: None,
                }],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![],
                methods: vec![],
                implementations: vec![
                    Implementation {
                        for_ty: Ty::Int,
                        generic_params: vec![],
                        interface_args: vec![],
                        associated_types: vec![(BaseName::new("Item"), Ty::String)],
                        methods: vec![],
                    },
                    Implementation {
                        for_ty: Ty::Float,
                        generic_params: vec![],
                        interface_args: vec![],
                        associated_types: vec![(BaseName::new("Item"), Ty::Bool)],
                        methods: vec![],
                    },
                ],
                origin: origin(10),
            }),
        );
        pool.insert(
            name("read_item"),
            func(
                "read_item",
                vec![arg("src", Ty::TypeVar(t_param.clone()), None)],
                Ty::AssociatedTypeProjection {
                    base: Box::new(Ty::TypeVar(t_param)),
                    interface: Box::new(InterfaceBound {
                        name: iface_name,
                        generics: Box::new([]),
                        associated_types: Box::new([]),
                    }),
                    member: BaseName::new("Item"),
                },
                20,
            ),
        );
        let sdk = generate(&pool);
        let root = file(&sdk, "index.ts");
        assert!(
            !root.contains("T extends number ?"),
            "int and float collide in TS and must fall back to unknown:\n{root}"
        );
        assert!(root.contains("=> Promise<unknown>;"), "{root}");
    }

    #[test]
    fn sync_client_mode_emits_unsuffixed_sync_bindings() {
        let sdk = crate::sdkgen_typescript::generate_native(
            &pool(),
            NamingConvention::PreserveCase,
            crate::ClientMode::Sync,
        );
        let root = file(&sdk, "index.ts");
        let exp = file(&sdk, "experimental.ts");
        assert!(
            root.contains(
                "export const birthday = ((p, $opts) => $c.call_birthday(p, $rt.controls($opts, [], \"user.birthday\"))) as (p: Person, $opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Person;"
            ),
            "{root}"
        );
        assert!(!root.contains("birthday_sync"), "{root}");
        assert!(!root.contains("call_birthday_async"), "{root}");
        assert!(exp.contains("_invokeSync"), "{exp}");
        assert!(exp.contains("=> unknown;"), "{exp}");
        assert!(!exp.contains("=> Promise<unknown>;"), "{exp}");
    }

    #[test]
    fn native_callback_type_alias_accepts_plain_host_callbacks_and_exposes_call_sync_on_return() {
        let mut pool = SymbolPool::new();
        let transform_name = name("Transform");
        let fn_ty = Ty::Function {
            params: vec![baml_sdkgen_types::CallableParam::required(
                Some(BaseName::new("x")),
                Ty::Int,
            )]
            .into(),
            ret: Box::new(Ty::Int),
            throws: Box::new(Ty::Never),
        };
        pool.insert(
            transform_name.clone(),
            Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                name: transform_name.clone(),
                resolves_to: fn_ty,
                recursive: false,
                origin: origin(10),
            }),
        );
        let transform_ty = Ty::TypeAlias(transform_name);
        pool.insert(
            name("apply"),
            func(
                "apply",
                vec![arg("f", transform_ty.clone(), None)],
                transform_ty,
                20,
            ),
        );

        let sdk = generate(&pool);
        let root = file(&sdk, "index.ts");

        // The exported alias preserves the returned BAML closure shape with `.callSync`.
        assert!(
            root.contains(
                "export type Transform = (((x: number, $opts?: { $baml?: import(\"./_invocation.js\").BamlOptions | null | undefined } | undefined) => Promise<number>) & { callSync(x: number, $opts?: { $baml?: import(\"./_invocation.js\").BamlOptions | null | undefined } | undefined): number });"
            ),
            "{root}"
        );
        // The input parameter expands to accept plain host callbacks `(x: number) => number | Promise<number>`,
        // while the return type remains `Promise<Transform>` (with `.callSync`).
        assert!(
            root.contains(
                "as (f: (x: number) => number | Promise<number>, $opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Promise<Transform>;"
            ),
            "{root}"
        );
    }

    fn realized_head_to_json(head: &baml_type::realized_wire::WireHead) -> serde_json::Value {
        serde_json::json!({
            "typeTag": head.type_tag.to_string(),
            "describeTypeId": head.describe_type_id,
            "qualifiedName": head.qualified_name,
        })
    }

    fn realized_ty_to_json(
        ty: &baml_type::RealizedTy<baml_type::realized_wire::WireHead>,
    ) -> serde_json::Value {
        use baml_type::{Freshness, FunctionParamMode, Literal, RealizedTy};
        match ty {
            RealizedTy::Int => serde_json::json!({ "kind": "int" }),
            RealizedTy::Bigint => serde_json::json!({ "kind": "bigint" }),
            RealizedTy::Float => serde_json::json!({ "kind": "float" }),
            RealizedTy::String => serde_json::json!({ "kind": "string" }),
            RealizedTy::Bool => serde_json::json!({ "kind": "bool" }),
            RealizedTy::Null => serde_json::json!({ "kind": "null" }),
            RealizedTy::Uint8Array => serde_json::json!({ "kind": "uint8array" }),
            RealizedTy::Literal(lit, freshness) => {
                let lit_json = match lit {
                    Literal::Int(v) => serde_json::json!({ "kind": "int", "value": v.to_string() }),
                    Literal::Bigint(v) => {
                        serde_json::json!({ "kind": "bigint", "value": v.to_string() })
                    }
                    Literal::Float(v) => serde_json::json!({ "kind": "float", "value": v }),
                    Literal::String(v) => serde_json::json!({ "kind": "string", "value": v }),
                    Literal::Bool(v) => serde_json::json!({ "kind": "bool", "value": v }),
                };
                let fresh = match freshness {
                    Freshness::Regular => "regular",
                    Freshness::Fresh => "fresh",
                };
                serde_json::json!({
                    "kind": "literal",
                    "literal": lit_json,
                    "freshness": fresh,
                })
            }
            RealizedTy::Class(head, args) => serde_json::json!({
                "kind": "class",
                "head": realized_head_to_json(head),
                "typeArgs": args.iter().map(realized_ty_to_json).collect::<Vec<_>>(),
            }),
            RealizedTy::Interface(head, generics, assoc) => serde_json::json!({
                "kind": "interface",
                "head": realized_head_to_json(head),
                "generics": generics.iter().map(realized_ty_to_json).collect::<Vec<_>>(),
                "associatedTypes": assoc.iter().map(|(n, t)| serde_json::json!({
                    "name": n.as_str(),
                    "ty": realized_ty_to_json(t),
                })).collect::<Vec<_>>(),
            }),
            RealizedTy::Enum(head) => serde_json::json!({
                "kind": "enum",
                "head": realized_head_to_json(head),
            }),
            RealizedTy::EnumVariant(head, variant) => serde_json::json!({
                "kind": "enum_variant",
                "head": realized_head_to_json(head),
                "variant": variant.as_str(),
            }),
            RealizedTy::List(elem) => serde_json::json!({
                "kind": "list",
                "elem": realized_ty_to_json(elem),
            }),
            RealizedTy::Map { key, value } => serde_json::json!({
                "kind": "map",
                "key": realized_ty_to_json(key),
                "value": realized_ty_to_json(value),
            }),
            RealizedTy::Union(members) => serde_json::json!({
                "kind": "union",
                "members": members.iter().map(realized_ty_to_json).collect::<Vec<_>>(),
            }),
            RealizedTy::Function {
                params,
                ret,
                throws,
            } => serde_json::json!({
                "kind": "function",
                "params": params.iter().map(|p| serde_json::json!({
                    "name": p.name.as_ref().map(baml_type::Name::as_str),
                    "ty": realized_ty_to_json(&p.ty),
                    "mode": match p.mode {
                        FunctionParamMode::Required => "required",
                        FunctionParamMode::Optional => "optional",
                    },
                })).collect::<Vec<_>>(),
                "ret": realized_ty_to_json(ret),
                "throws": realized_ty_to_json(throws),
            }),
            RealizedTy::Future(val, throws) => serde_json::json!({
                "kind": "future",
                "value": realized_ty_to_json(val),
                "throws": realized_ty_to_json(throws),
            }),
            RealizedTy::Type => serde_json::json!({ "kind": "type" }),
            RealizedTy::Resource => serde_json::json!({ "kind": "resource" }),
            RealizedTy::PromptAst => serde_json::json!({ "kind": "prompt_ast" }),
            RealizedTy::TypeAlias(head) => serde_json::json!({
                "kind": "type_alias",
                "head": realized_head_to_json(head),
            }),
            RealizedTy::Unknown => serde_json::json!({ "kind": "unknown" }),
            RealizedTy::Never => serde_json::json!({ "kind": "never" }),
            RealizedTy::Tuple(elems) => serde_json::json!({
                "kind": "tuple",
                "elements": elems.iter().map(realized_ty_to_json).collect::<Vec<_>>(),
            }),
        }
    }

    #[test]
    fn decode_realized_ty_matches_golden_fixtures() {
        use baml_type::{
            Freshness, Literal, Name, RealizedFunctionParamTy, RealizedTy,
            realized_wire::{WireHead, encode_realized_ty, golden_fixtures},
        };
        use num_bigint::BigInt;

        let mut fixtures: Vec<(String, RealizedTy<WireHead>)> = golden_fixtures()
            .into_iter()
            .map(|(label, ty)| (label.to_string(), ty))
            .collect();

        // Extra edge cases: extreme i64 literals, 512-bit BigInt, deeply nested compositions.
        fixtures.push((
            "literal_i64_min".to_string(),
            RealizedTy::Literal(Literal::Int(i64::MIN), Freshness::Regular),
        ));
        fixtures.push((
            "literal_i64_max".to_string(),
            RealizedTy::Literal(Literal::Int(i64::MAX), Freshness::Fresh),
        ));
        fixtures.push((
            "literal_bigint_512bit_neg".to_string(),
            RealizedTy::Literal(
                Literal::Bigint(-(BigInt::from(1u8) << 512u32) + BigInt::from(1)),
                Freshness::Fresh,
            ),
        ));
        fixtures.push((
            "deeply_nested".to_string(),
            RealizedTy::Future(
                Box::new(RealizedTy::Map {
                    key: Box::new(RealizedTy::EnumVariant(
                        WireHead::new(10, Some(0), "user.Key"),
                        Name::new("Primary"),
                    )),
                    value: Box::new(RealizedTy::Tuple(Box::new([
                        RealizedTy::Function {
                            params: Box::new([
                                RealizedFunctionParamTy::required(None, RealizedTy::Int),
                                RealizedFunctionParamTy::optional(
                                    Some(Name::new("")),
                                    RealizedTy::Interface(
                                        WireHead::new(20, Some(2), "user.Handler"),
                                        Box::new([RealizedTy::List(Box::new(RealizedTy::Class(
                                            WireHead::new(30, None, ""),
                                            Box::new([RealizedTy::TypeAlias(WireHead::new(
                                                40,
                                                Some(3),
                                                "user.Rec",
                                            ))]),
                                        )))]),
                                        Box::new([(
                                            Name::new("Out"),
                                            RealizedTy::Union(Box::new([
                                                RealizedTy::Literal(
                                                    Literal::Bool(false),
                                                    Freshness::Fresh,
                                                ),
                                                RealizedTy::Type,
                                                RealizedTy::Resource,
                                                RealizedTy::PromptAst,
                                                RealizedTy::Unknown,
                                            ])),
                                        )]),
                                    ),
                                ),
                            ]),
                            ret: Box::new(RealizedTy::Uint8Array),
                            throws: Box::new(RealizedTy::Bigint),
                        },
                        RealizedTy::Float,
                    ]))),
                }),
                Box::new(RealizedTy::Never),
            ),
        ));

        let payload: Vec<serde_json::Value> = fixtures
            .iter()
            .map(|(label, ty)| {
                let bytes = encode_realized_ty(ty);
                let hex = bytes
                    .iter()
                    .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
                        let _ = write!(s, "{b:02x}");
                        s
                    });
                serde_json::json!({
                    "label": label,
                    "hex": hex,
                    "expected": realized_ty_to_json(ty),
                })
            })
            .collect();

        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path();
        std::fs::write(dir.join("package.json"), r#"{"type":"module"}"#).unwrap();
        std::fs::write(dir.join("_baml_rt.ts"), include_str!("native_rt.ts")).unwrap();
        std::fs::write(dir.join("_baml_ffi.ts"), include_str!("native_ffi.ts")).unwrap();
        let runtime_ts = include_str!("native_runtime.ts")
            .replace("./_baml_ffi.js", "./_baml_ffi.ts")
            .replace("./_baml_rt.js", "./_baml_rt.ts");
        std::fs::write(dir.join("_baml_native.ts"), runtime_ts).unwrap();
        std::fs::write(
            dir.join("fixtures.json"),
            serde_json::to_string(&payload).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.join("verify.ts"),
            r#"
import assert from "node:assert/strict";
import * as fs from "node:fs";
import { decodeRealizedTy, realizedTyToDesc } from "./_baml_native.ts";

function normalize(v: unknown): unknown {
  if (typeof v === "bigint") return v.toString();
  if (Array.isArray(v)) return v.map(normalize);
  if (v !== null && typeof v === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, val] of Object.entries(v)) out[k] = normalize(val);
    return out;
  }
  return v;
}

const fixtures = JSON.parse(fs.readFileSync(new URL("./fixtures.json", import.meta.url), "utf8"));
assert.ok(fixtures.length >= 28);
const seenKinds = new Set<string>();
for (const fx of fixtures) {
  const bytes = Uint8Array.from(Buffer.from(fx.hex, "hex"));
  const decoded = decodeRealizedTy(bytes);
  seenKinds.add(decoded.kind);
  assert.deepEqual(normalize(decoded), fx.expected, `fixture ${fx.label} mismatch`);
  // Verify non-zero byteOffset subarray decoding matches.
  const padded = new Uint8Array(bytes.length + 5);
  padded.set(bytes, 3);
  assert.deepEqual(
    normalize(decodeRealizedTy(padded.subarray(3, 3 + bytes.length))),
    fx.expected,
    `fixture ${fx.label} subarray mismatch`,
  );
  const desc = realizedTyToDesc(decoded);
  assert.ok(desc && typeof desc.kind === "string", `fixture ${fx.label} failed realizedTyToDesc`);
}
assert.equal(seenKinds.size, 24, `expected all 24 RealizedTy variants, got ${seenKinds.size}`);

// Verify malformed inputs fail cleanly.
assert.throws(() => decodeRealizedTy(new Uint8Array(0)), /unexpected EOF/);
assert.throws(() => decodeRealizedTy(new Uint8Array([7])), /unknown RealizedTy discriminant/);
assert.throws(() => decodeRealizedTy(new Uint8Array([0, 0])), /trailing 1 bytes/);
assert.throws(() => decodeRealizedTy(new Uint8Array([13])), /unexpected EOF/);
assert.throws(() => decodeRealizedTy(new Uint8Array([15, 0xff, 0xff, 0xff, 0xff])), /unexpected EOF/);
assert.throws(() => decodeRealizedTy(new Uint8Array([8, 99])), /invalid Literal discriminant/);
assert.throws(() => decodeRealizedTy(new Uint8Array([8, 4, 2, 0])), /invalid bool byte/);
assert.throws(() => decodeRealizedTy(new Uint8Array([8, 4, 1, 99])), /invalid Freshness discriminant/);
assert.throws(
  () => decodeRealizedTy(new Uint8Array([11, 1, 0, 0, 0, 0, 0, 0, 0, 2])),
  /invalid Option tag/,
);
assert.throws(
  () => decodeRealizedTy(new Uint8Array([11, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0xff, 0xfe])),
  TypeError,
);
assert.throws(
  () => decodeRealizedTy(new Uint8Array([16, 1, 0, 0, 0, 0, 0, 42, 5, 28])),
  /invalid FunctionParamMode discriminant/,
);

// Verify MAX_WIRE_DEPTH = 100 enforcement.
const atLimit = new Uint8Array(100);
atLimit.fill(13, 0, 99);
atLimit[99] = 0;
assert.equal(decodeRealizedTy(atLimit).kind, "list");

const overLimit = new Uint8Array(101);
overLimit.fill(13, 0, 100);
overLimit[100] = 0;
assert.throws(() => decodeRealizedTy(overLimit), /maximum supported depth 100/);

console.log("GOLDEN_REALIZED_TY_OK");
"#,
        )
        .unwrap();

        let out = std::process::Command::new("node")
            .current_dir(dir)
            .args(["--experimental-transform-types", "verify.ts"])
            .output()
            .expect("spawn node");
        assert!(
            out.status.success(),
            "TS decodeRealizedTy golden test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("GOLDEN_REALIZED_TY_OK"),
            "missing success marker: {}",
            String::from_utf8_lossy(&out.stdout),
        );
    }
}
