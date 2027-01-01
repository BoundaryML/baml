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
    projected: &SymbolPool,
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

    let shapes = ts_shapes_json(plan, projected, |fqn| {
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

/// Serialize a `Ty` as a compact JSON descriptor template (matching `describe`
/// JSON, with `TypeVar` occurrences matching `params[i]` encoded as
/// `{"kind":"erased","type_param":i}`).
///
/// Non-recursive `Ty::TypeAlias` definitions are expanded before serializing
/// because only recursive aliases are present in the native `describe` manifest.
pub(crate) fn ty_desc_template_json(
    ty: &baml_sdkgen_types::Ty,
    params: &[&str],
    projected: &SymbolPool,
) -> String {
    let mut visiting = HashSet::new();
    ty_desc_template_json_inner(ty, params, projected, &mut visiting)
}

fn ty_desc_template_json_inner(
    ty: &baml_sdkgen_types::Ty,
    params: &[&str],
    projected: &SymbolPool,
    visiting: &mut HashSet<Name>,
) -> String {
    use baml_base::{Literal, MediaKind};
    use baml_sdkgen_types::Ty;

    match ty {
        Ty::Int => "{\"kind\":\"int\"}".to_string(),
        Ty::Bigint => "{\"kind\":\"bigint\"}".to_string(),
        Ty::Float => "{\"kind\":\"float\"}".to_string(),
        Ty::String => "{\"kind\":\"string\"}".to_string(),
        Ty::Bool => "{\"kind\":\"bool\"}".to_string(),
        Ty::Null => "{\"kind\":\"null\"}".to_string(),
        Ty::Uint8Array => "{\"kind\":\"bytes\"}".to_string(),
        Ty::Never => "{\"kind\":\"never\"}".to_string(),
        Ty::Type => "{\"kind\":\"type\"}".to_string(),
        Ty::Unknown | Ty::Resource | Ty::PromptAst | Ty::AssociatedTypeProjection { .. } => {
            "{\"kind\":\"unknown\"}".to_string()
        }
        Ty::Media(kind) => match kind {
            MediaKind::Image => {
                "{\"kind\":\"class\",\"qualified_name\":\"baml.media.Image\"}".to_string()
            }
            MediaKind::Audio => {
                "{\"kind\":\"class\",\"qualified_name\":\"baml.media.Audio\"}".to_string()
            }
            MediaKind::Video => {
                "{\"kind\":\"class\",\"qualified_name\":\"baml.media.Video\"}".to_string()
            }
            MediaKind::Pdf => {
                "{\"kind\":\"class\",\"qualified_name\":\"baml.media.Pdf\"}".to_string()
            }
            MediaKind::Generic => format!(
                "{{\"kind\":\"interface\",\"qualified_name\":{}}}",
                json_string(MediaKind::INTERFACE_NAME)
            ),
        },
        Ty::Literal(lit, _) => match lit {
            Literal::Int(v) => format!("{{\"kind\":\"literal\",\"value\":{v}}}"),
            Literal::Bigint(v) => format!(
                "{{\"kind\":\"literal\",\"value\":{},\"bigint\":true}}",
                json_string(&v.to_string())
            ),
            Literal::Float(v) => {
                let n = v.parse::<f64>().unwrap_or(0.0);
                if n.is_finite() {
                    format!("{{\"kind\":\"literal\",\"value\":{n}}}")
                } else {
                    "{\"kind\":\"literal\",\"value\":0}".to_string()
                }
            }
            Literal::String(v) => {
                format!("{{\"kind\":\"literal\",\"value\":{}}}", json_string(v))
            }
            Literal::Bool(v) => format!("{{\"kind\":\"literal\",\"value\":{v}}}"),
        },
        Ty::Class(n, args) => {
            let qn = json_string(&describe_name(n));
            if args.is_empty() {
                format!("{{\"kind\":\"class\",\"qualified_name\":{qn}}}")
            } else {
                let rendered: Vec<String> = args
                    .iter()
                    .map(|a| ty_desc_template_json_inner(a, params, projected, visiting))
                    .collect();
                format!(
                    "{{\"kind\":\"class\",\"qualified_name\":{qn},\"args\":[{}]}}",
                    rendered.join(",")
                )
            }
        }
        Ty::Enum(n) => format!(
            "{{\"kind\":\"enum\",\"qualified_name\":{}}}",
            json_string(&describe_name(n))
        ),
        Ty::EnumVariant(n, variant) => format!(
            "{{\"kind\":\"enum\",\"qualified_name\":{},\"variant\":{}}}",
            json_string(&describe_name(n)),
            json_string(variant.as_str())
        ),
        Ty::Interface(n, args, assoc) => {
            let mut out = format!(
                "{{\"kind\":\"interface\",\"qualified_name\":{}",
                json_string(&describe_name(n))
            );
            if !args.is_empty() {
                let rendered: Vec<String> = args
                    .iter()
                    .map(|a| ty_desc_template_json_inner(a, params, projected, visiting))
                    .collect();
                let _ = write!(out, ",\"args\":[{}]", rendered.join(","));
            }
            if !assoc.is_empty() {
                let mut sorted: Vec<(&str, &Ty)> =
                    assoc.iter().map(|(k, v)| (k.as_str(), v)).collect();
                sorted.sort_by_key(|(k, _)| *k);
                let rendered: Vec<String> = sorted
                    .into_iter()
                    .map(|(k, v)| {
                        format!(
                            "[{},{}]",
                            json_string(k),
                            ty_desc_template_json_inner(v, params, projected, visiting)
                        )
                    })
                    .collect();
                let _ = write!(out, ",\"associated_types\":[{}]", rendered.join(","));
            }
            out.push('}');
            out
        }
        Ty::List(inner) => format!(
            "{{\"kind\":\"list\",\"of\":{}}}",
            ty_desc_template_json_inner(inner, params, projected, visiting)
        ),
        Ty::Map { key, value } => format!(
            "{{\"kind\":\"map\",\"key\":{},\"value\":{}}}",
            ty_desc_template_json_inner(key, params, projected, visiting),
            ty_desc_template_json_inner(value, params, projected, visiting)
        ),
        Ty::Tuple(items) => {
            let rendered: Vec<String> = items
                .iter()
                .map(|x| ty_desc_template_json_inner(x, params, projected, visiting))
                .collect();
            format!("{{\"kind\":\"tuple\",\"items\":[{}]}}", rendered.join(","))
        }
        Ty::Union(items) => {
            let rendered: Vec<String> = items
                .iter()
                .map(|x| ty_desc_template_json_inner(x, params, projected, visiting))
                .collect();
            format!(
                "{{\"kind\":\"union\",\"members\":[{}]}}",
                rendered.join(",")
            )
        }
        Ty::Future(ok, err) => format!(
            "{{\"kind\":\"future\",\"of\":{},\"throws\":{}}}",
            ty_desc_template_json_inner(ok, params, projected, visiting),
            ty_desc_template_json_inner(err, params, projected, visiting)
        ),
        Ty::Function {
            params: fparams,
            ret,
            throws,
        } => {
            let rendered: Vec<String> = fparams
                .iter()
                .map(|p| ty_desc_template_json_inner(&p.ty, params, projected, visiting))
                .collect();
            format!(
                "{{\"kind\":\"function\",\"params\":[{}],\"returns\":{},\"throws\":{}}}",
                rendered.join(","),
                ty_desc_template_json_inner(ret, params, projected, visiting),
                ty_desc_template_json_inner(throws, params, projected, visiting)
            )
        }
        Ty::TypeAlias(n) => {
            if let Some(Symbol::TypeAlias(alias)) = projected.get(n)
                && !alias.recursive
                && visiting.insert(n.clone())
            {
                let expanded =
                    ty_desc_template_json_inner(&alias.resolves_to, params, projected, visiting);
                visiting.remove(n);
                return expanded;
            }
            format!(
                "{{\"kind\":\"alias\",\"qualified_name\":{}}}",
                json_string(&describe_name(n))
            )
        }
        Ty::TypeVar(p) => {
            if let Some(idx) = params.iter().position(|&name| name == p.name().as_str()) {
                format!("{{\"kind\":\"erased\",\"type_param\":{idx}}}")
            } else {
                "{\"kind\":\"unknown\"}".to_string()
            }
        }
    }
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
    projected: &SymbolPool,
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
    let mut sorted_ifaces: Vec<(&Name, &baml_sdkgen_types::Interface)> = projected
        .iter()
        .filter_map(|(n, sym)| match sym {
            Symbol::Interface(iface) => Some((n, iface)),
            _ => None,
        })
        .collect();
    sorted_ifaces.sort_by_key(|(n, _)| *n);

    let mut impls: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut iface_requires: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (iface_name, iface) in sorted_ifaces {
        let iface_qn = describe_name(iface_name);
        if !iface.requires.is_empty() {
            let iface_params: Vec<&str> = iface
                .generic_params
                .iter()
                .map(baml_base::Name::as_str)
                .collect();
            let req_entries = iface_requires.entry(iface_qn.clone()).or_default();
            for req in &iface.requires {
                let req_args: Vec<String> = req
                    .args
                    .iter()
                    .map(|a| ty_desc_template_json(a, &iface_params, projected))
                    .collect();
                let entry = format!(
                    "[{},[{}]]",
                    json_string(&describe_name(&req.name)),
                    req_args.join(",")
                );
                if !req_entries.contains(&entry) {
                    req_entries.push(entry);
                }
            }
        }
        for implementation in &iface.implementations {
            use baml_sdkgen_types::Ty;
            let Some((head_qn, head_args)) = (match &implementation.for_ty {
                Ty::Class(cls, args) => Some((describe_name(cls), args.as_ref().to_vec())),
                Ty::List(elem) => Some(("$list".to_string(), vec![elem.as_ref().clone()])),
                Ty::Map { key, value } => Some((
                    "$map".to_string(),
                    vec![key.as_ref().clone(), value.as_ref().clone()],
                )),
                Ty::Tuple(items) => Some(("$tuple".to_string(), items.as_ref().to_vec())),
                Ty::Future(ok, err) => Some((
                    "$future".to_string(),
                    vec![ok.as_ref().clone(), err.as_ref().clone()],
                )),
                _ => None,
            }) else {
                continue;
            };
            let impl_params: Vec<&str> = implementation
                .generic_params
                .iter()
                .map(baml_base::Name::as_str)
                .collect();
            let class_patterns: Vec<String> = head_args
                .iter()
                .map(|a| ty_desc_template_json(a, &impl_params, projected))
                .collect();
            let iface_args: Vec<String> = implementation
                .interface_args
                .iter()
                .map(|a| ty_desc_template_json(a, &impl_params, projected))
                .collect();
            let entry = format!(
                "[{},[{}],[{}]]",
                json_string(&iface_qn),
                class_patterns.join(","),
                iface_args.join(",")
            );
            let list = impls.entry(head_qn).or_default();
            if !list.contains(&entry) {
                list.push(entry);
            }
        }
    }
    let mut extra = String::new();
    if !impls.is_empty() {
        let entries: Vec<String> = impls
            .into_iter()
            .map(|(head, list)| format!("{}:[{}]", json_string(&head), list.join(",")))
            .collect();
        let _ = write!(extra, ",\"impls\":{{{}}}", entries.join(","));
    }
    if !iface_requires.is_empty() {
        let entries: Vec<String> = iface_requires
            .into_iter()
            .map(|(qn, list)| format!("{}:[{}]", json_string(&qn), list.join(",")))
            .collect();
        let _ = write!(extra, ",\"ifaceRequires\":{{{}}}", entries.join(","));
    }
    format!(
        "{{\"classes\":[{}],\"functions\":[{}]{extra}}}",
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

    fn person_ty() -> Ty {
        Ty::Class(name("Person"), Box::new([]))
    }

    fn pool() -> SymbolPool {
        let prop = |n: &str, ty: Ty| ClassProperty {
            explicit_name: None,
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
                explicit_name: None,
                constructible: true,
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
            explicit_name: None,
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
                explicit_name: None,
                constructible: true,
                name: name("Counter"),
                generic_params: vec![],
                docstring: None,
                properties: vec![ClassProperty {
                    explicit_name: None,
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
                explicit_name: None,
                constructible: true,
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
                explicit_name: None,
                constructible: true,
                name: box_name.clone(),
                generic_params: vec![BaseName::new("T")],
                docstring: None,
                properties: vec![ClassProperty {
                    explicit_name: None,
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
                    explicit_name: None,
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
                    explicit_name: None,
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

    #[test]
    fn interface_requires_substitutes_type_args_in_ts_and_runtime_bindings() {
        use baml_sdkgen_types::{
            Implementation, ImplementationMethod, Interface, InterfaceMethod, InterfaceRequirement,
            MethodAccess, ParamTy,
        };

        let mut pool = SymbolPool::new();
        let parent_name = name("Parent");
        let child_same_name = name("ChildSame");
        let child_const_name = name("ChildConst");
        let child_nongeneric_name = name("ChildNonGeneric");
        let pair_name = name("Pair");
        let int_box_name = name("IntBox");
        let foo_name = name("Foo");

        let u_var = || Ty::TypeVar(ParamTy::new(0, BaseName::new("U")));
        let t_var = || Ty::TypeVar(ParamTy::new(0, BaseName::new("T")));
        let a_var = || Ty::TypeVar(ParamTy::new(0, BaseName::new("A")));
        let b_var = || Ty::TypeVar(ParamTy::new(1, BaseName::new("B")));

        let prop = |n: &str, ty: Ty| ClassProperty {
            name: BaseName::new(n),
            docstring: None,
            ty,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
            explicit_name: None,
        };
        let peek_fn = |ret: Ty| Function {
            name: BaseName::new("peek"),
            generic_params: vec![],
            docstring: None,
            arguments: vec![],
            return_type: ret,
            throws: None,
            watchers: vec![],
            origin: origin(15),
            explicit_name: None,
        };
        let impl_peek = |ret: Ty| ImplementationMethod {
            function: peek_fn(ret),
            is_instance: true,
            default: false,
            access: MethodAccess::ViewOwnMethod,
        };

        pool.insert(
            pair_name.clone(),
            Symbol::Class(Class {
                name: pair_name.clone(),
                generic_params: vec![BaseName::new("A"), BaseName::new("B")],
                docstring: None,
                properties: vec![prop("first", a_var()), prop("item", b_var())],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(1),
                constructible: true,
                explicit_name: None,
            }),
        );
        pool.insert(
            int_box_name.clone(),
            Symbol::Class(Class {
                name: int_box_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![prop("item", Ty::Int)],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(2),
                constructible: true,
                explicit_name: None,
            }),
        );
        pool.insert(
            foo_name.clone(),
            Symbol::Class(Class {
                name: foo_name.clone(),
                generic_params: vec![BaseName::new("T")],
                docstring: None,
                properties: vec![prop("tag", t_var()), prop("item", Ty::String)],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(3),
                constructible: true,
                explicit_name: None,
            }),
        );

        pool.insert(
            parent_name.clone(),
            Symbol::Interface(Interface {
                name: parent_name.clone(),
                generic_params: vec![BaseName::new("U")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![prop("item", u_var())],
                methods: vec![InterfaceMethod {
                    function: peek_fn(u_var()),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![
                    Implementation {
                        for_ty: Ty::Class(pair_name, Box::new([a_var(), b_var()])),
                        generic_params: vec![BaseName::new("A"), BaseName::new("B")],
                        interface_args: vec![b_var()],
                        associated_types: vec![],
                        methods: vec![impl_peek(b_var())],
                    },
                    Implementation {
                        for_ty: Ty::Class(int_box_name, Box::new([])),
                        generic_params: vec![],
                        interface_args: vec![Ty::Int],
                        associated_types: vec![],
                        methods: vec![impl_peek(Ty::Int)],
                    },
                ],
                origin: origin(10),
            }),
        );
        pool.insert(
            child_same_name.clone(),
            Symbol::Interface(Interface {
                name: child_same_name,
                generic_params: vec![BaseName::new("T")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name.clone(),
                    args: vec![t_var()],
                }],
                fields: vec![],
                methods: vec![],
                implementations: vec![],
                origin: origin(20),
            }),
        );
        pool.insert(
            child_const_name.clone(),
            Symbol::Interface(Interface {
                name: child_const_name,
                generic_params: vec![BaseName::new("T")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name.clone(),
                    args: vec![Ty::String],
                }],
                fields: vec![],
                methods: vec![],
                implementations: vec![Implementation {
                    for_ty: Ty::Class(foo_name, Box::new([t_var()])),
                    generic_params: vec![BaseName::new("T")],
                    interface_args: vec![t_var()],
                    associated_types: vec![],
                    methods: vec![impl_peek(Ty::String)],
                }],
                origin: origin(30),
            }),
        );
        pool.insert(
            child_nongeneric_name.clone(),
            Symbol::Interface(Interface {
                name: child_nongeneric_name,
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name,
                    args: vec![Ty::Int],
                }],
                fields: vec![],
                methods: vec![],
                implementations: vec![],
                origin: origin(40),
            }),
        );

        let sdk = generate(&pool);
        let root = file(&sdk, "index.ts");
        let codecs = file(&sdk, "_baml_codecs.ts");

        // Finding #14: ChildSame<T> requires Parent<T> -> TS signature substitutes U -> T,
        // and runtime defineInterface passes `{"kind":"erased","type_param":0}`.
        assert!(
            root.contains(
                "readonly peek: (self: ChildSame<T>, $opts?: { $baml?: BamlOptions | undefined } | undefined) => Promise<T>;"
            ),
            "{root}"
        );
        assert!(
            root.contains(
                "readonly peek: <T>(self: ChildSame<T>, $opts?: { $baml?: BamlOptions | undefined; $types?: { T?: BamlType | BamlTypeToken } | undefined } | undefined) => Promise<T>;"
            ),
            "{root}"
        );
        assert!(
            root.contains(
                "$rt.defineInterface(\"user.ChildSame\", \"ChildSame\", [\"T\"], [[\"peek\", \"<dyn Parent>.peek\", \"async\", [\"self\"], [], [\"U\"], [], [{\"kind\":\"erased\",\"type_param\":0}]]])"
            ),
            "{root}"
        );

        // Finding #14: ChildConst<T> requires Parent<string> -> TS signature substitutes U -> string,
        // and runtime defineInterface passes `{"kind":"string"}` (NOT T!).
        assert!(
            root.contains(
                "readonly peek: (self: ChildConst<T>, $opts?: { $baml?: BamlOptions | undefined } | undefined) => Promise<string>;"
            ),
            "{root}"
        );
        assert!(
            root.contains(
                "$rt.defineInterface(\"user.ChildConst\", \"ChildConst\", [\"T\"], [[\"peek\", \"<dyn Parent>.peek\", \"async\", [\"self\"], [], [\"U\"], [], [{\"kind\":\"string\"}]]])"
            ),
            "{root}"
        );

        // Non-generic ChildNonGeneric requires Parent<int> -> TS signature substitutes U -> number,
        // and runtime defineInterface passes `{"kind":"int"}`.
        assert!(
            root.contains(
                "readonly peek: (self: ChildNonGeneric, $opts?: { $baml?: BamlOptions | undefined } | undefined) => Promise<number>;"
            ),
            "{root}"
        );
        assert!(
            root.contains(
                "$rt.defineInterface(\"user.ChildNonGeneric\", \"ChildNonGeneric\", [], [[\"peek\", \"<dyn Parent>.peek\", \"async\", [\"self\"], [], [\"U\"], [], [{\"kind\":\"int\"}]]])"
            ),
            "{root}"
        );

        // Parity with Python Finding #3: class `upcast` view fields substitute implemented interface args!
        assert!(
            root.contains("upcast(iface: typeof Parent, arg0: \"B\"): { readonly peek: ($opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Promise<B>; item: B;"),
            "{root}"
        );
        assert!(
            root.contains("upcast(iface: typeof Parent, arg0: \"int\"): { readonly peek: ($opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Promise<number>; item: number;"),
            "{root}"
        );
        assert!(
            root.contains("upcast(iface: typeof ChildConst, arg0: \"T\"): { readonly peek: ($opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Promise<string>; item: string;"),
            "{root}"
        );

        // Findings #10 & #13: SHAPES carries compact `impls` and `ifaceRequires` metadata.
        assert!(codecs.contains("\\\"impls\\\":{"), "{codecs}");
        assert!(
            codecs.contains(
                "\\\"Pair\\\":[ [\\\"Parent\\\",[{\\\"kind\\\":\\\"erased\\\",\\\"type_param\\\":0},{\\\"kind\\\":\\\"erased\\\",\\\"type_param\\\":1}],[{\\\"kind\\\":\\\"erased\\\",\\\"type_param\\\":1}]] ]"
            ) || codecs.contains(
                "\\\"Pair\\\":[[\\\"Parent\\\",[{\\\"kind\\\":\\\"erased\\\",\\\"type_param\\\":0},{\\\"kind\\\":\\\"erased\\\",\\\"type_param\\\":1}],[{\\\"kind\\\":\\\"erased\\\",\\\"type_param\\\":1}]]]"
            ),
            "{codecs}"
        );
        assert!(
            codecs.contains("\\\"IntBox\\\":[[\\\"Parent\\\",[],[{\\\"kind\\\":\\\"int\\\"}]]]"),
            "{codecs}"
        );
        assert!(codecs.contains("\\\"ifaceRequires\\\":{"), "{codecs}");
        assert!(
            codecs
                .contains("\\\"ChildConst\\\":[[\\\"Parent\\\",[{\\\"kind\\\":\\\"string\\\"}]]]"),
            "{codecs}"
        );
    }

    #[test]
    fn interface_tokens_closure_includes_interfaces_in_member_types() {
        use baml_sdkgen_types::{Interface, InterfaceMethod, InterfaceRequirement};

        let mut pool = SymbolPool::new();
        let pkg_name = |n: &str| Name::new(BaseName::new("dep"), vec![], BaseName::new(n));
        let field_iface = pkg_name("FieldIface");
        let arg_iface = pkg_name("ArgIface");
        let ret_iface = pkg_name("RetIface");
        let req_parent = pkg_name("ReqParent");
        let req_arg_iface = pkg_name("ReqArgIface");
        let local_iface = name("LocalIface");

        let empty_iface = |n: Name, generic_params: Vec<BaseName>, span: u32| {
            Symbol::Interface(Interface {
                name: n,
                generic_params,
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![],
                methods: vec![],
                implementations: vec![],
                origin: origin(span),
            })
        };

        pool.insert(
            field_iface.clone(),
            empty_iface(field_iface.clone(), vec![], 1),
        );
        pool.insert(arg_iface.clone(), empty_iface(arg_iface.clone(), vec![], 2));
        pool.insert(ret_iface.clone(), empty_iface(ret_iface.clone(), vec![], 3));
        pool.insert(
            req_parent.clone(),
            empty_iface(req_parent.clone(), vec![BaseName::new("T")], 4),
        );
        pool.insert(
            req_arg_iface.clone(),
            empty_iface(req_arg_iface.clone(), vec![], 5),
        );
        pool.insert(
            local_iface.clone(),
            Symbol::Interface(Interface {
                name: local_iface,
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: req_parent,
                    args: vec![Ty::Interface(req_arg_iface, Box::new([]), Box::new([]))],
                }],
                fields: vec![ClassProperty {
                    name: BaseName::new("f"),
                    docstring: None,
                    ty: Ty::Interface(field_iface, Box::new([]), Box::new([])),
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    explicit_name: None,
                }],
                methods: vec![InterfaceMethod {
                    function: Function {
                        name: BaseName::new("transform"),
                        generic_params: vec![],
                        docstring: None,
                        arguments: vec![arg(
                            "x",
                            Ty::Interface(arg_iface, Box::new([]), Box::new([])),
                            None,
                        )],
                        return_type: Ty::Interface(ret_iface, Box::new([]), Box::new([])),
                        throws: None,
                        watchers: vec![],
                        origin: origin(10),
                        explicit_name: None,
                    },
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![],
                origin: origin(10),
            }),
        );

        let sdk = generate(&pool);
        let dep_mod = file(&sdk, "vendor/dep/index.ts");
        for expected in [
            "export interface FieldIface extends _BamlInterfaceHandle",
            "export interface ArgIface extends _BamlInterfaceHandle",
            "export interface RetIface extends _BamlInterfaceHandle",
            "export interface ReqParent<T> extends _BamlInterfaceHandle",
            "export interface ReqArgIface extends _BamlInterfaceHandle",
        ] {
            assert!(
                dep_mod.contains(expected),
                "missing `{expected}` in:\n{dep_mod}"
            );
        }
    }

    #[test]
    fn native_runtime_findings_behavior_in_node() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path();
        std::fs::write(dir.join("package.json"), r#"{"type":"module"}"#).unwrap();
        std::fs::write(dir.join("_baml_rt.ts"), include_str!("native_rt.ts")).unwrap();
        let runtime_ts = include_str!("native_runtime.ts")
            .replace("./_baml_ffi.js", "./_baml_ffi.ts")
            .replace("./_baml_rt.js", "./_baml_rt.ts");
        std::fs::write(dir.join("_baml_native.ts"), runtime_ts).unwrap();

        // Minimal mock FFI module that drives the real State, GenericFn, BamlRef, and defineInterface.
        std::fs::write(
            dir.join("_baml_ffi.ts"),
            r#"
export class OpenFailed extends Error {}
export type NativeLib = any;

export const mockLog: {
  instantiations: Array<{ fid: number; args: any[] }>;
  calls: Array<{ fid: number; args: any[] }>;
  fieldGets: Array<{ hid: bigint; tid: number; idx: number }>;
  fieldSets: Array<{ hid: bigint; tid: number; idx: number; bytes: number[] }>;
} = {
  instantiations: [],
  calls: [],
  fieldGets: [],
  fieldSets: [],
};

const DESCRIBE = {
  format: 7,
  types: [
    { id: 0, kind: "class", name: "Box", qualified_name: "Box", type_params: 1, fields: [{ name: "v", type: { kind: "erased", type_param: 0 } }] },
    { id: 1, kind: "class", name: "Pair", qualified_name: "Pair", type_params: 2, fields: [{ name: "a", type: { kind: "erased", type_param: 0 } }, { name: "b", type: { kind: "erased", type_param: 1 } }] },
    { id: 2, kind: "class", name: "Mapped", qualified_name: "Mapped", type_params: 1, fields: [{ name: "t", type: { kind: "erased", type_param: 0 } }] },
    { id: 3, kind: "class", name: "IntBox", qualified_name: "IntBox", type_params: 0, fields: [{ name: "v", type: { kind: "int" } }] },
    { id: 4, kind: "class", name: "DynamicBox", qualified_name: "DynamicBox", type_params: 0, fields: [{ name: "v", type: { kind: "int" } }] },
    { id: 5, kind: "interface", name: "Named", qualified_name: "Named" },
    { id: 6, kind: "interface", name: "Container", qualified_name: "Container", type_params: 1, fields: [{ name: "value", type: { kind: "erased", type_param: 0 } }] },
    { id: 7, kind: "interface", name: "Parent", qualified_name: "Parent", type_params: 1, fields: [{ name: "item", type: { kind: "erased", type_param: 0 } }] },
    { id: 8, kind: "interface", name: "ChildSame", qualified_name: "ChildSame", type_params: 1 },
    { id: 9, kind: "interface", name: "ChildConst", qualified_name: "ChildConst", type_params: 1 },
    { id: 10, kind: "interface", name: "ChildList", qualified_name: "ChildList", type_params: 1 },
    { id: 11, kind: "interface", name: "Iter", qualified_name: "Iter" },
  ],
  functions: [
    {
      id: 100,
      name: "<dyn Container>.get",
      qualified_name: "<dyn Container>.get",
      params: [{ name: "self", type: { kind: "interface", id: 6, name: "Container", args: [{ kind: "erased", type_param: 0 }] }, has_default: false }],
      returns: { kind: "erased", type_param: 0 },
      throws: { kind: "never" },
      type_params: 1,
      type_param_names: ["T"],
      virtual_interface: { kind: "interface", id: 6, name: "Container" },
      method: "get",
      method_idx: 0,
    },
    {
      id: 101,
      name: "<dyn Parent>.peek",
      qualified_name: "<dyn Parent>.peek",
      params: [{ name: "self", type: { kind: "interface", id: 7, name: "Parent", args: [{ kind: "erased", type_param: 0 }] }, has_default: false }],
      returns: { kind: "erased", type_param: 0 },
      throws: { kind: "never" },
      type_params: 1,
      type_param_names: ["U"],
      virtual_interface: { kind: "interface", id: 7, name: "Parent" },
      method: "peek",
      method_idx: 0,
    },
    // Unlisted DynamicBox implements Container<int> ONLY in describe.functions!
    {
      id: 102,
      name: "<DynamicBox as Container<int>>.get",
      qualified_name: "<DynamicBox as Container<int>>.get",
      params: [{ name: "self", type: { kind: "class", id: 4, name: "DynamicBox" }, has_default: false }],
      returns: { kind: "int" },
      throws: { kind: "never" },
      type_params: 0,
      method_of: 4,
      class: 4,
      method: "get",
      interface: { kind: "interface", id: 6, name: "Container", args: [{ kind: "int" }] },
    },
  ],
};

const DESCRIBE_BYTES = Buffer.from(JSON.stringify(DESCRIBE), "utf8");
const INT_SLOT_42 = Buffer.from([2, 42, 0, 0, 0, 0, 0, 0, 0]);
const STR_SLOT_OK = Buffer.from([4, 2, 0, 0, 0, 111, 107]); // SLOT_STRING, len 2, "ok"

let nextDerived = 1000n;
const derivedInfo = new Map<bigint, { fid: number; args: any[]; retTy: any }>();

export function loadLibrary() {
  return {
    init: () => 0,
    describe: (buf: Buffer | null, _cap: number) => {
      if (buf !== null) DESCRIBE_BYTES.copy(buf);
      return DESCRIBE_BYTES.length;
    },
    interfaceDigest: () => "mock-digest",
    lastError: () => "",
    eventFd: () => -1,
    handleRelease: () => 0,
    instantiate: (fid: number, argsBuf: Buffer, derivedOut: Buffer, outBuf: Buffer, _cap: number, lenOut: Buffer) => {
      const parsed = JSON.parse(argsBuf.toString("utf8"));
      mockLog.instantiations.push({ fid, args: parsed });
      const did = nextDerived++;
      derivedOut.writeBigUInt64LE(did, 0);
      const retTy = parsed[0] ?? { kind: "int" };
      derivedInfo.set(did, { fid, args: parsed, retTy });
      const spec = Buffer.from(
        JSON.stringify({
          params: [{ name: "self", type: { kind: "unknown" }, has_default: false }],
          returns: retTy,
          throws: { kind: "never" },
        }),
        "utf8",
      );
      spec.copy(outBuf);
      lenOut.writeBigUInt64LE(BigInt(spec.length), 0);
      return 0;
    },
    callSync: (_kind: number, fid: number | bigint, _inBuf: Buffer, _inLen: number, _timeoutMs: number, outBuf: Buffer, _cap: number, resBuf: Buffer) => {
      const info = derivedInfo.get(BigInt(fid));
      if (info) mockLog.calls.push({ fid: info.fid, args: info.args });
      const payload = info?.retTy?.kind === "string" ? STR_SLOT_OK : INT_SLOT_42;
      payload.copy(outBuf);
      resBuf.fill(0);
      resBuf.writeUInt32LE(payload.length, 16);
      return 0;
    },
    fieldGet: (hid: bigint, tid: number, idx: number, outBuf: Buffer, _cap: number, lenOut: Buffer, _takeOut: Buffer) => {
      mockLog.fieldGets.push({ hid, tid, idx });
      INT_SLOT_42.copy(outBuf);
      lenOut.writeBigUInt64LE(BigInt(INT_SLOT_42.length), 0);
      return 0;
    },
    fieldSet: (hid: bigint, tid: number, idx: number, bytes: Buffer, len: number) => {
      mockLog.fieldSets.push({ hid, tid, idx, bytes: Array.from(bytes.subarray(0, len)) });
      return 0;
    },
  };
}
"#,
        )
        .unwrap();

        std::fs::write(
            dir.join("verify.ts"),
            r#"
import assert from "node:assert/strict";
import { Reader, SLOT_TYPE, Writer, registry } from "./_baml_rt.ts";
import { mockLog } from "./_baml_ffi.ts";
import {
  BamlRef,
  BamlType,
  REF_HANDLE_TOKEN,
  State,
  defineInterface,
  initNative,
  registerCodecs,
} from "./_baml_native.ts";

(State.prototype as any).watch = () => {};

class Box extends BamlRef {
  static readonly $generic = ["T"];
}
class Pair extends BamlRef {
  static readonly $generic = ["A", "B"];
}
class Mapped extends BamlRef {
  static readonly $generic = ["T"];
}
class IntBox extends BamlRef {}
class DynamicBox extends BamlRef {}

const Named = defineInterface("user.Named", "Named", [], []);
const Container = defineInterface(
  "user.Container",
  "Container",
  ["T"],
  [["get", "<dyn Container>.get", "sync", ["self"], [], ["T"], [], [{ kind: "erased", type_param: 0 }]]],
);
const Parent = defineInterface(
  "user.Parent",
  "Parent",
  ["U"],
  [["peek", "<dyn Parent>.peek", "sync", ["self"], [], ["U"], [], [{ kind: "erased", type_param: 0 }]]],
);
const ChildSame = defineInterface(
  "user.ChildSame",
  "ChildSame",
  ["T"],
  [["peek", "<dyn Parent>.peek", "sync", ["self"], [], ["U"], [], [{ kind: "erased", type_param: 0 }]]],
);
const ChildConst = defineInterface(
  "user.ChildConst",
  "ChildConst",
  ["T"],
  [["peek", "<dyn Parent>.peek", "sync", ["self"], [], ["U"], [], [{ kind: "string" }]]],
);
const ChildNonGeneric = defineInterface(
  "user.ChildNonGeneric",
  "ChildNonGeneric",
  [],
  [["peek", "<dyn Parent>.peek", "sync", ["self"], [], ["U"], [], [{ kind: "int" }]]],
);
const Iter = defineInterface("user.Iter", "Iter", [], []);

registry.names = {
  Box: [() => Box, "user.Box"],
  Pair: [() => Pair, "user.Pair"],
  Mapped: [() => Mapped, "user.Mapped"],
  IntBox: [() => IntBox, "user.IntBox"],
  DynamicBox: [() => DynamicBox, "user.DynamicBox"],
  Named: [() => Named, "user.Named"],
  Container: [() => Container, "user.Container"],
  Parent: [() => Parent, "user.Parent"],
  ChildSame: [() => ChildSame, "user.ChildSame"],
  ChildConst: [() => ChildConst, "user.ChildConst"],
  Iter: [() => Iter, "user.Iter"],
};

const SHAPES = JSON.stringify({
  classes: [],
  functions: [],
  impls: {
    Pair: [["Container", [{ kind: "erased", type_param: 0 }, { kind: "erased", type_param: 1 }], [{ kind: "erased", type_param: 1 }]]],
    Mapped: [["Container", [{ kind: "erased", type_param: 0 }], [{ kind: "int" }]]],
    IntBox: [
      ["Container", [], [{ kind: "int" }]],
      ["ChildList", [], [{ kind: "string" }]],
    ],
    Box: [
      ["Container", [{ kind: "erased", type_param: 0 }], [{ kind: "erased", type_param: 0 }]],
      ["Container", [{ kind: "int" }], [{ kind: "string" }]],
    ],
  },
  ifaceRequires: {
    ChildList: [["Parent", [{ kind: "list", of: { kind: "erased", type_param: 0 } }]]],
  },
});

let st!: State;
registerCodecs({
  FUNCS: [],
  FUNC_ARITY: [],
  WHY: {},
  GENERIC: {},
  SHAPES,
  OK: [],
  REF_CLASSES: {
    Box: () => Box,
    Pair: () => Pair,
    Mapped: () => Mapped,
    IntBox: () => IntBox,
    DynamicBox: () => DynamicBox,
  },
  bindClasses: (state) => {
    st = state;
  },
});

initNative({ path: "mock" });
assert.ok(st, "State captured via bindClasses");

function mkHandle<T extends BamlRef>(cls: any, hid: bigint, tid: number, args?: any[]): T {
  const descTy: any = { kind: "class", id: tid };
  if (args) descTy.args = args;
  return new cls(REF_HANDLE_TOKEN, st, hid, null, descTy, undefined, tid, null) as T;
}

// --- Finding #11: locale-independent lexical sort of associated_types in ckey ---
const iterKey = st.ckey({
  kind: "interface",
  id: 11,
  associated_types: [
    ["a", { kind: "int" }],
    ["B", { kind: "string" }],
    ["_z", { kind: "bool" }],
  ],
});
assert.equal(iterKey, "interface:Iter<B=string,_z=bool,a=int>");

// --- Finding #12: invariant descEqExact & asConcrete narrowing ---
const boxOfInt = mkHandle<Box>(Box, 1n, 0, [{ kind: "int" }]);
const boxOfNamed = mkHandle<Box>(Box, 2n, 0, [{ kind: "interface", id: 5, qualified_name: "Named" }]);
const boxOfContainerInt = mkHandle<Box>(Box, 3n, 0, [
  { kind: "interface", id: 6, qualified_name: "Container", args: [{ kind: "int" }] },
]);
const boxOfIntBox = mkHandle<Box>(Box, 4n, 0, [{ kind: "class", id: 3, qualified_name: "IntBox" }]);

assert.equal(boxOfInt.asConcrete(Box, Named), null, "Box<int>.asConcrete(Box, Named) MUST be null");
assert.equal(boxOfIntBox.asConcrete(Box, Named), null, "Box<IntBox>.asConcrete(Box, Named) MUST be null");
assert.equal(boxOfInt.asConcrete(Box, "unknown"), null, "Box<int>.asConcrete(Box, 'unknown') MUST be null");
assert.equal(boxOfInt.asConcrete(Box, "json"), null, "Box<int>.asConcrete(Box, 'json') MUST be null");
assert.equal(boxOfInt.asConcrete(Box, "int"), boxOfInt);
assert.equal(boxOfNamed.asConcrete(Box, Named), boxOfNamed);
assert.equal(boxOfContainerInt.asConcrete(Box, Container.of("string")), null);
assert.equal(boxOfContainerInt.asConcrete(Box, Container.of("int")), boxOfContainerInt);
assert.equal(
  st.descEqExact(
    { kind: "interface", id: 11, associated_types: [["Item", { kind: "int" }]] },
    { kind: "interface", id: 11, associated_types: [["Item", { kind: "string" }]] },
  ),
  false,
);
assert.equal(
  st.descEqExact(
    { kind: "interface", id: 11, associated_types: [["Item", { kind: "int" }]] },
    { kind: "interface", id: 11, associated_types: [["Item", { kind: "int" }]] },
  ),
  true,
);

// --- Findings #10 & #13: resolveIfaceArgs, GenericFn dynamic dispatch, and _ifaceFieldGet/_ifaceFieldSet ---
const pairStrInt = mkHandle<Pair>(Pair, 10n, 1, [{ kind: "string" }, { kind: "int" }]);
const mappedStr = mkHandle<Mapped>(Mapped, 11n, 2, [{ kind: "string" }]);
const intBox = mkHandle<IntBox>(IntBox, 12n, 3);
const boxOfBool = mkHandle<Box>(Box, 13n, 0, [{ kind: "bool" }]);
const dynamicBox = mkHandle<DynamicBox>(DynamicBox, 14n, 4);

assert.deepEqual(st.resolveIfaceArgs(pairStrInt, "Container"), [{ kind: "int" }]);
assert.deepEqual(st.resolveIfaceArgs(mappedStr, "Container"), [{ kind: "int" }]);
assert.deepEqual(st.resolveIfaceArgs(intBox, "Container"), [{ kind: "int" }]);
// Specificity: Box<int> -> Container<string> beats generic Box<T> -> Container<T>!
assert.deepEqual(st.resolveIfaceArgs(boxOfInt, "Container"), [{ kind: "string" }]);
assert.deepEqual(st.resolveIfaceArgs(boxOfBool, "Container"), [{ kind: "bool" }]);
// Transitive requires: IntBox implements ChildList<string>, ChildList<T> requires Parent<T[]>
assert.deepEqual(st.resolveIfaceArgs(intBox, "Parent"), [{ kind: "list", of: { kind: "string" } }]);
// Fallback to describe.functions implements entry for unlisted DynamicBox
assert.deepEqual(st.resolveIfaceArgs(dynamicBox, "Container"), [{ kind: "int" }]);

// Finding #10: dynamic virtual method instantiation resolves defining interface's args via resolveIfaceArgs
mockLog.instantiations.length = 0;
assert.equal(Container.get(pairStrInt), 42);
assert.deepEqual(mockLog.instantiations.at(-1), { fid: 100, args: [{ kind: "int" }] });
assert.equal(Container.get(mappedStr), 42);
assert.equal(Container.get(intBox), 42);
assert.equal(Container.get(dynamicBox), 42);
assert.equal(Container.get(boxOfInt), "ok");
assert.deepEqual(mockLog.instantiations.at(-1), { fid: 100, args: [{ kind: "string" }] });

// Finding #13: _ifaceFieldGet / _ifaceFieldSet substitute Container's resolved arg `int` (not Pair's `string` or IntBox's empty args!)
assert.equal(pairStrInt._ifaceFieldGet("Container", "value"), 42);
assert.equal(intBox._ifaceFieldGet("Container", "value"), 42);
mockLog.fieldSets.length = 0;
pairStrInt._ifaceFieldSet("Container", "value", 7);
// SLOT_INT = 2 followed by little-endian i64 7
assert.deepEqual(mockLog.fieldSets.at(-1)?.bytes, [2, 7, 0, 0, 0, 0, 0, 0, 0]);
intBox._ifaceFieldSet("Container", "value", 9);
assert.deepEqual(mockLog.fieldSets.at(-1)?.bytes, [2, 9, 0, 0, 0, 0, 0, 0, 0]);
// Passing a string to Pair<string, int>'s Container<int>.value setter MUST reject (proving it substituted B=int, not A=string!)
assert.throws(() => pairStrInt._ifaceFieldSet("Container", "value", "not-an-int"), TypeError);

// --- Finding #14: inherited interface method type-arg mapping in defineInterface ---
mockLog.calls.length = 0;
// Example 1: ChildSame<T> requires Parent<T> -> ChildSame.of("int").peek(recv) maps T -> U = int
assert.equal(ChildSame.of("int").peek(intBox), 42);
assert.deepEqual(mockLog.calls.at(-1), { fid: 101, args: [{ kind: "int" }] });
// Unspecialized ChildSame.peek(recv, { $types: { T: "string" } }) also maps T -> U = string
assert.equal(ChildSame.peek(intBox, { $types: { T: "string" } }), "ok");
assert.deepEqual(mockLog.calls.at(-1), { fid: 101, args: [{ kind: "string" }] });
// Example 2: ChildConst<T> requires Parent<string> -> ChildConst.of("int").peek(recv) binds U = string (NOT int!)
assert.equal(ChildConst.of("int").peek(intBox), "ok");
assert.deepEqual(mockLog.calls.at(-1), { fid: 101, args: [{ kind: "string" }] });
// Non-generic ChildNonGeneric requires Parent<int> -> ChildNonGeneric.peek(recv) binds U = int
assert.equal(ChildNonGeneric.peek(intBox), 42);
assert.deepEqual(mockLog.calls.at(-1), { fid: 101, args: [{ kind: "int" }] });

// --- Round-2 Finding #9: decoded interface SLOT_TYPE values are reusable BamlType tokens ---
function roundTripSlotType(desc: any): { decoded: BamlType; reencodedTyped: any; reencodedUntyped: any } {
  const wIn = new Writer();
  wIn.u8(SLOT_TYPE);
  wIn.str(JSON.stringify(desc));
  const decoded = st.decodeSlot(new Reader(wIn.bytes()), undefined);
  assert.ok(decoded instanceof BamlType, `expected BamlType for ${JSON.stringify(desc)}`);

  const wTyped = new Writer();
  st.encodeSlot(decoded, { kind: "type" }, wTyped);
  const rTyped = new Reader(wTyped.bytes());
  assert.equal(rTyped.u8(), SLOT_TYPE);
  const reencodedTyped = JSON.parse(rTyped.str());

  const wUntyped = new Writer();
  st.encodeSlot(decoded, { kind: "unknown" }, wUntyped);
  const rUntyped = new Reader(wUntyped.bytes());
  assert.equal(rUntyped.u8(), SLOT_TYPE);
  const reencodedUntyped = JSON.parse(rUntyped.str());

  return { decoded, reencodedTyped, reencodedUntyped };
}

// 1. Unparameterized registered interface
{
  const rt = roundTripSlotType({ kind: "interface", id: 5, qualified_name: "Named" });
  assert.deepEqual(rt.reencodedTyped, { kind: "interface", id: 5, qualified_name: "Named" });
  assert.deepEqual(rt.reencodedUntyped, { kind: "interface", id: 5, qualified_name: "Named" });
  assert.equal(boxOfNamed.asConcrete(Box, rt.decoded), boxOfNamed);
}

// 2. Parameterized registered interface (`Container<int>`)
{
  const rt = roundTripSlotType({
    kind: "interface",
    id: 6,
    qualified_name: "Container",
    args: [{ kind: "int" }],
  });
  assert.deepEqual(rt.reencodedTyped, {
    kind: "interface",
    id: 6,
    qualified_name: "Container",
    args: [{ kind: "int" }],
  });
  assert.deepEqual(rt.reencodedUntyped, rt.reencodedTyped);
  assert.equal(boxOfContainerInt.asConcrete(Box, rt.decoded), boxOfContainerInt);
  // Passing decoded BamlType back as a $types arg must succeed without TypeError
  assert.equal(ChildSame.peek(intBox, { $types: { T: rt.decoded } }), 42);
  assert.deepEqual(mockLog.calls.at(-1), {
    fid: 101,
    args: [{ kind: "interface", id: 6, qualified_name: "Container", args: [{ kind: "int" }] }],
  });
}

// 3. Interface with associated_types (`Iter<Item = string>`)
{
  const desc = {
    kind: "interface",
    id: 11,
    qualified_name: "Iter",
    associated_types: [["Item", { kind: "string" }]],
  };
  const rt = roundTripSlotType(desc);
  assert.deepEqual(rt.reencodedTyped, desc);
  assert.deepEqual(rt.reencodedUntyped, desc);
  const boxOfIterStr = mkHandle<Box>(Box, 20n, 0, [desc]);
  assert.equal(boxOfIterStr.asConcrete(Box, rt.decoded), boxOfIterStr);
  assert.equal(
    boxOfIterStr.asConcrete(Box, roundTripSlotType({ ...desc, associated_types: [["Item", { kind: "int" }]] }).decoded),
    null,
  );
}

// 4. Parameterized interface with BOTH args AND associated_types
{
  const desc = {
    kind: "interface",
    id: 6,
    qualified_name: "Container",
    args: [{ kind: "int" }],
    associated_types: [["Item", { kind: "string" }]],
  };
  const rt = roundTripSlotType(desc);
  assert.deepEqual(rt.reencodedTyped, desc);
  assert.deepEqual(rt.reencodedUntyped, desc);
}

// 5. Unregistered interface with args and associated_types
{
  const desc = {
    kind: "interface",
    qualified_name: "dep.Foreign",
    args: [{ kind: "bool" }],
    associated_types: [["Elem", { kind: "int" }]],
  };
  const rt = roundTripSlotType(desc);
  assert.deepEqual(rt.reencodedTyped, desc);
  assert.deepEqual(rt.reencodedUntyped, desc);
}

// 6. Nested parameterized interface inside a list
{
  const desc = {
    kind: "list",
    of: {
      kind: "interface",
      id: 6,
      qualified_name: "Container",
      args: [{ kind: "int" }],
    },
  };
  const rt = roundTripSlotType(desc);
  assert.deepEqual(rt.reencodedTyped, desc);
}

// 7. Generic BamlRef `$types` populated from an interface descriptor is reusable
assert.ok((boxOfContainerInt as any).$types?.T, "Box<Container<int>> should populate $types.T");
assert.equal(boxOfContainerInt.asConcrete(Box, (boxOfContainerInt as any).$types.T), boxOfContainerInt);

console.log("NATIVE_RUNTIME_FINDINGS_OK");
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
            "TS runtime findings test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("NATIVE_RUNTIME_FINDINGS_OK"),
            "missing success marker: {}",
            String::from_utf8_lossy(&out.stdout),
        );
    }

    #[test]
    fn round2_finding8_interface_method_reserved_param_names() {
        use baml_sdkgen_types::{FunctionArgumentDefault, Interface, InterfaceMethod};

        let mut pool = SymbolPool::new();
        let store_name = name("Store");
        pool.insert(
            store_name.clone(),
            Symbol::Interface(Interface {
                name: store_name,
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![],
                methods: vec![InterfaceMethod {
                    function: Function {
                        name: BaseName::new("mutate"),
                        generic_params: vec![],
                        docstring: None,
                        arguments: vec![
                            arg("delete", Ty::Int, None),
                            arg("self", Ty::String, None),
                            arg("$opts", Ty::Bool, None),
                            arg("default", Ty::String, Some(FunctionArgumentDefault::Null)),
                            arg("class", Ty::Int, Some(FunctionArgumentDefault::Null)),
                        ],
                        return_type: Ty::Null,
                        throws: None,
                        watchers: vec![],
                        origin: origin(10),
                        explicit_name: None,
                    },
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![],
                origin: origin(10),
            }),
        );

        let sdk = generate(&pool);
        let root = file(&sdk, "index.ts");

        // Instance interface method: `delete` -> `delete_`, `$opts` -> `$opts_`, optional keywords stay valid property keys.
        assert!(
            root.contains(
                "readonly mutate: (delete_: number, self: string, $opts_: boolean, $opts?: { default?: string | undefined; class?: number | undefined; $baml?: BamlOptions | undefined } | undefined) => Promise<null>;"
            ),
            "{root}"
        );
        // Companion object method (has leading `self: Store`): arg named `self` becomes `self_`, `delete` -> `delete_`, `$opts` -> `$opts_`.
        assert!(
            root.contains(
                "readonly mutate: (self: Store, delete_: number, self_: string, $opts_: boolean, $opts?: { default?: string | undefined; class?: number | undefined; $baml?: BamlOptions | undefined } | undefined) => Promise<null>;"
            ),
            "{root}"
        );
        // Runtime metadata preserves original wire parameter names!
        assert!(
            root.contains(
                "$rt.defineInterface(\"user.Store\", \"Store\", [], [[\"mutate\", \"<dyn Store>.mutate\", \"async\", [\"self\", \"delete\", \"self\", \"$opts\"], [\"default\", \"class\"], [], [], []]])"
            ),
            "{root}"
        );
    }

    #[test]
    fn round2_finding10_generic_class_constructor_requires_types() {
        let mut pool = SymbolPool::new();
        let pair_name = name("Pair");
        let tag_name = name("Tag");
        let plain_name = name("Plain");
        let a_param = baml_sdkgen_types::ParamTy::new(0, BaseName::new("A"));
        let b_param = baml_sdkgen_types::ParamTy::new(1, BaseName::new("B"));

        pool.insert(
            pair_name.clone(),
            Symbol::Class(Class {
                name: pair_name,
                generic_params: vec![BaseName::new("A"), BaseName::new("B")],
                docstring: None,
                properties: vec![
                    ClassProperty {
                        name: BaseName::new("first"),
                        docstring: None,
                        ty: Ty::TypeVar(a_param),
                        json_rename: None,
                        json_flatten: false,
                        json_fallback: false,
                        explicit_name: None,
                    },
                    ClassProperty {
                        name: BaseName::new("second"),
                        docstring: None,
                        ty: Ty::TypeVar(b_param),
                        json_rename: None,
                        json_flatten: false,
                        json_fallback: false,
                        explicit_name: None,
                    },
                ],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(10),
                constructible: true,
                explicit_name: None,
            }),
        );
        pool.insert(
            tag_name.clone(),
            Symbol::Class(Class {
                name: tag_name,
                generic_params: vec![BaseName::new("T")],
                docstring: None,
                properties: vec![],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(20),
                constructible: true,
                explicit_name: None,
            }),
        );
        pool.insert(
            plain_name.clone(),
            Symbol::Class(Class {
                name: plain_name,
                generic_params: vec![],
                docstring: None,
                properties: vec![],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(30),
                constructible: true,
                explicit_name: None,
            }),
        );

        let sdk = generate(&pool);
        let root = file(&sdk, "index.ts");

        // Generic class constructors must require `$types` and every declared type-parameter entry.
        assert!(
            root.contains(
                "  constructor(init: {\n    first: A;\n    second: B;\n    $types: { A: BamlType | BamlTypeToken; B: BamlType | BamlTypeToken };\n  });"
            ),
            "{root}"
        );
        assert!(
            root.contains(
                "  constructor(init: {\n    $types: { T: BamlType | BamlTypeToken };\n  });"
            ),
            "{root}"
        );
        // Non-generic empty class still keeps optional empty init.
        assert!(root.contains("  constructor(init?: {});"), "{root}");
        assert!(!root.contains("$types?:"), "{root}");
    }

    #[test]
    fn round2_finding11_ty_desc_template_expands_non_recursive_aliases() {
        use baml_sdkgen_types::{
            Implementation, ImplementationMethod, Interface, InterfaceMethod, InterfaceRequirement,
            MethodAccess, TypeAlias,
        };

        let mut pool = SymbolPool::new();
        let int_alias_name = name("IntAlias");
        let list_alias_name = name("IntListAlias");
        let rec_alias_name = name("RecVal");
        let wrap_rec_name = name("WrapRec");
        let parent_name = name("Parent");
        let child_nonrec_name = name("ChildNonRec");
        let child_rec_name = name("ChildRec");
        let holder_name = name("Holder");

        let u_var = || Ty::TypeVar(baml_sdkgen_types::ParamTy::new(0, BaseName::new("U")));

        pool.insert(
            int_alias_name.clone(),
            Symbol::TypeAlias(TypeAlias {
                name: int_alias_name.clone(),
                resolves_to: Ty::Int,
                recursive: false,
                origin: origin(1),
            }),
        );
        pool.insert(
            list_alias_name.clone(),
            Symbol::TypeAlias(TypeAlias {
                name: list_alias_name.clone(),
                resolves_to: Ty::List(Box::new(Ty::TypeAlias(int_alias_name.clone()))),
                recursive: false,
                origin: origin(2),
            }),
        );
        pool.insert(
            rec_alias_name.clone(),
            Symbol::TypeAlias(TypeAlias {
                name: rec_alias_name.clone(),
                resolves_to: Ty::Union(Box::new([
                    Ty::Int,
                    Ty::List(Box::new(Ty::TypeAlias(rec_alias_name.clone()))),
                ])),
                recursive: true,
                origin: origin(3),
            }),
        );
        pool.insert(
            wrap_rec_name.clone(),
            Symbol::TypeAlias(TypeAlias {
                name: wrap_rec_name.clone(),
                resolves_to: Ty::TypeAlias(rec_alias_name),
                recursive: false,
                origin: origin(4),
            }),
        );
        pool.insert(
            holder_name.clone(),
            Symbol::Class(Class {
                name: holder_name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![ClassProperty {
                    name: BaseName::new("v"),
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
                origin: origin(5),
                constructible: true,
                explicit_name: None,
            }),
        );

        let peek_fn = |ret: Ty| Function {
            name: BaseName::new("peek"),
            generic_params: vec![],
            docstring: None,
            arguments: vec![],
            return_type: ret,
            throws: None,
            watchers: vec![],
            origin: origin(10),
            explicit_name: None,
        };

        pool.insert(
            parent_name.clone(),
            Symbol::Interface(Interface {
                name: parent_name.clone(),
                generic_params: vec![BaseName::new("U")],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![],
                fields: vec![],
                methods: vec![InterfaceMethod {
                    function: peek_fn(u_var()),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![Implementation {
                    for_ty: Ty::Class(holder_name, Box::new([])),
                    generic_params: vec![],
                    interface_args: vec![Ty::TypeAlias(int_alias_name)],
                    associated_types: vec![],
                    methods: vec![ImplementationMethod {
                        function: peek_fn(Ty::Int),
                        is_instance: true,
                        default: false,
                        access: MethodAccess::ViewOwnMethod,
                    }],
                }],
                origin: origin(10),
            }),
        );
        pool.insert(
            child_nonrec_name.clone(),
            Symbol::Interface(Interface {
                name: child_nonrec_name,
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name.clone(),
                    args: vec![Ty::TypeAlias(list_alias_name)],
                }],
                fields: vec![],
                methods: vec![],
                implementations: vec![],
                origin: origin(20),
            }),
        );
        pool.insert(
            child_rec_name.clone(),
            Symbol::Interface(Interface {
                name: child_rec_name,
                generic_params: vec![],
                associated_types: vec![],
                self_param: BaseName::new("Self"),
                requires: vec![InterfaceRequirement {
                    name: parent_name,
                    args: vec![Ty::TypeAlias(wrap_rec_name)],
                }],
                fields: vec![],
                methods: vec![],
                implementations: vec![],
                origin: origin(30),
            }),
        );

        let sdk = generate(&pool);
        let root = file(&sdk, "index.ts");
        let codecs = file(&sdk, "_baml_codecs.ts");

        // Chained non-recursive aliases (`IntListAlias` -> `IntAlias[]` -> `int[]`) expand in `defArgTemplates`.
        assert!(
            root.contains(
                "$rt.defineInterface(\"user.ChildNonRec\", \"ChildNonRec\", [], [[\"peek\", \"<dyn Parent>.peek\", \"async\", [\"self\"], [], [\"U\"], [], [{\"kind\":\"list\",\"of\":{\"kind\":\"int\"}}]]])"
            ),
            "{root}"
        );
        // Non-recursive wrapper around a recursive alias expands to the recursive alias and preserves it.
        assert!(
            root.contains(
                "$rt.defineInterface(\"user.ChildRec\", \"ChildRec\", [], [[\"peek\", \"<dyn Parent>.peek\", \"async\", [\"self\"], [], [\"U\"], [], [{\"kind\":\"alias\",\"qualified_name\":\"RecVal\"}]]])"
            ),
            "{root}"
        );
        assert!(!root.contains("IntListAlias\"}"), "{root}");
        assert!(!root.contains("WrapRec\"}"), "{root}");

        // SHAPES `ifaceRequires` and `impls` also expand non-recursive aliases and preserve recursive ones.
        assert!(
            codecs.contains(
                "\\\"ChildNonRec\\\":[[\\\"Parent\\\",[{\\\"kind\\\":\\\"list\\\",\\\"of\\\":{\\\"kind\\\":\\\"int\\\"}}]]]"
            ),
            "{codecs}"
        );
        assert!(
            codecs.contains(
                "\\\"ChildRec\\\":[[\\\"Parent\\\",[{\\\"kind\\\":\\\"alias\\\",\\\"qualified_name\\\":\\\"RecVal\\\"}]]]"
            ),
            "{codecs}"
        );
        assert!(
            codecs.contains("\\\"Holder\\\":[[\\\"Parent\\\",[],[{\\\"kind\\\":\\\"int\\\"}]]]"),
            "{codecs}"
        );
        assert!(!codecs.contains("IntAlias\\\""), "{codecs}");
    }
}
