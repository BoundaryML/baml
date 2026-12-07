//! The native back end (`backend = "native"`, Node only): the SDK calls the
//! program compiled to a shared library (`baml pack --native --shared`)
//! through its C functions, with koffi, instead of the bridge runtime.
//!
//! Classes, enums, aliases, names and layout come from the shared code
//! unchanged. This module adds:
//!
//! - `_baml_rt.ts` (errors, byte writer and reader, the self-describing
//!   form), `_baml_ffi.ts` (the C functions behind one small interface, so
//!   another FFI can be added later) and `_baml_native.ts` (loading, calls,
//!   the event pump, cancellation, statuses to errors). The same files for
//!   every program, generated into the package rather than published as a
//!   package of their own: koffi is the only dependency, and runtime and
//!   codecs cannot drift apart.
//! - `_baml_codecs.ts`: one encoder and one decoder per class and enum the
//!   supported functions reach, a self-describing encoder per union, and an
//!   argument encoder and result decoder per function.
//! - a body for each function the library can run, in place of today's
//!   `defineFunction(...)`. The others keep that call, which the native
//!   runtime turns into a function throwing `NativeUnavailableError`.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
};

use baml_base::Literal;
use baml_sdkgen_types::{
    DTy, NClass, NFn, NThrows, NTy, Name, NativePlan, Symbol, SymbolPool, describe_name,
};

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
    /// Supported free functions, by FQN, to their index in `FUNCS`.
    pub(crate) function_index: BTreeMap<String, usize>,
    /// `(FQN, describe name, parameter count)` in index order.
    functions: Vec<(String, String, usize)>,
    class_index: HashMap<(Name, Vec<NTy>), usize>,
    enum_index: HashMap<Name, usize>,
    /// FQN of every function and method → whether it is the project's own.
    local: HashMap<String, bool>,
    /// Classes whose generated class has instance methods (set up by its
    /// constructor, so decoding must run it).
    with_instance_methods: std::collections::HashSet<Name>,
}

impl NativeCtx {
    pub(crate) fn build(pool: &SymbolPool) -> Self {
        // TypeScript implements everything the library has. Python does too;
        // the switch is per generator, so each says what its runtime handles.
        let plan = NativePlan::build(pool, baml_sdkgen_types::NativeCaps::ALL);
        let mut functions = Vec::new();
        let mut function_index = BTreeMap::new();
        let mut local = HashMap::new();
        let mut with_instance_methods = std::collections::HashSet::new();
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
        Self {
            plan,
            function_index,
            functions,
            class_index,
            enum_index,
            local,
            with_instance_methods,
        }
    }

    /// `(fqn, local, reason)` of each function left to a throwing binding.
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

/// The relative prefix from a file `depth` directories below the SDK root
/// back to the root (`./`, `../`, ...).
fn root_prefix(depth: usize) -> String {
    if depth == 0 {
        "./".to_string()
    } else {
        "../".repeat(depth)
    }
}

/// Rewrites the module specifier of every import from the bridge runtime
/// (`from "<runtime package>"`) to the package's own `_baml_native.js`,
/// which exports the same names. One pass over the finished text, so the
/// default back end's rendering stays untouched.
pub(crate) fn relocate_runtime_imports(text: &str, runtime_package: &str, depth: usize) -> String {
    let target = format!("{}_baml_native.js", root_prefix(depth));
    text.replace(
        &format!("from \"{runtime_package}\";"),
        &format!("from \"{target}\";"),
    )
    .replace(
        &format!("from '{runtime_package}';"),
        &format!("from \"{target}\";"),
    )
}

/// The banner of a native-back-end file.
pub(crate) const BANNER: &str = "\
/* eslint-disable */
// prettier-ignore
// ----------------------------------------------------------------------------
//
//  Welcome to Baml! This SDK calls the program compiled to a shared library
//  (`baml pack --native --shared`) and needs one package:
//
//  $ npm install koffi
//
// ----------------------------------------------------------------------------
// This file was generated by BAML: please do not edit it. Instead, edit the
// BAML files and re-generate this code using: baml-cli generate

";

/// The loader and the error classes the root re-exports, in place of the
/// engine start. The error classes are exported where the root does not
/// declare the name itself; `initNative` is reserved (a root function of that
/// name is renamed, see [`reserve_root_names`]).
pub(crate) fn root_preamble(taken: &std::collections::BTreeSet<String>) -> String {
    // A class, enum or alias the program names `initNative` keeps its name
    // (renaming a type would break every reference to it); the loader takes
    // the first free name instead.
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
    out
}

/// The error classes the root re-exports (today's SDK users import them from
/// the bridge package, which a native SDK does not have).
const ROOT_ERRORS: &[&str] = &[
    "BamlError",
    "BamlPanic",
    "BamlCancelledError",
    "BamlTimeoutError",
    "BamlAbortError",
    "BamlInvalidArgumentError",
    "BamlClientError",
    "BamlRefusedError",
    "NativeUnavailableError",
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
            // Free means neither the name nor its `_sync` twin is bound.
            let mut name = "initNative_".to_string();
            while taken.contains(&name) || taken.contains(&format!("{name}_sync")) {
                name.push('_');
            }
            taken.insert(format!("{name}_sync"));
            taken.insert(name.clone());
            f.name = name;
        }
    }
}

/// Every name a leaf binds at module scope: its symbols, each function's
/// `_sync` twin, and its child namespaces.
pub(crate) fn bound_names(
    body: &LeafBody,
    kids: &std::collections::BTreeSet<String>,
) -> std::collections::BTreeSet<String> {
    let mut out = body.local_names();
    for (sym, _) in &body.symbols {
        if let EmittedSymbol::Function(f) = sym {
            out.insert(format!("{}_sync", f.name));
        }
    }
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
        fi,
        &f.baml_fqn,
        f.mode,
        required,
        &f.param_names[required..],
        false,
        sig,
    ))
}

/// The right-hand side of a method binding the library can run, in place of
/// `defineFunction(...)` (static) or `defineInstanceFunction(...).bind(this)`
/// (instance: the class-field arrow function reads `this`, the receiver).
pub(crate) fn render_method(
    m: &crate::emit::method::TypeScriptMethodBinding,
    sig: &str,
    ctx: &NativeCtx,
) -> Option<String> {
    let fi = *ctx.function_index.get(&m.baml_fqn)?;
    let optional = m.optional_names();
    Some(native_body(
        fi,
        &m.baml_fqn,
        m.mode,
        m.required_args.len(),
        &optional,
        matches!(m.kind, crate::emit::method::MethodKind::Instance),
        sig,
    ))
}

fn native_body(
    fi: usize,
    baml_fqn: &str,
    mode: SyncAsync,
    required: usize,
    optional: &[String],
    receiver: bool,
    sig: &str,
) -> String {
    let mut params: Vec<String> = (0..required).map(|i| format!("a{i}: any")).collect();
    params.push("$opts?: any".to_string());
    let mut args: Vec<String> = Vec::new();
    if receiver {
        args.push("this".to_string());
    }
    args.extend((0..required).map(|i| format!("a{i}")));
    // Own properties only: an option named `toString` must not read the
    // inherited function.
    for name in optional {
        args.push(format!("$rt.own($opts, {})", ts_string(name)));
    }
    let fqn = ts_string(baml_fqn);
    let args = args.join(", ");
    let params = params.join(", ");
    // Option keys the function does not declare are an error, as on the
    // default back end.
    let keys: Vec<String> = optional.iter().map(|n| ts_string(n)).collect();
    // The options and their `$baml` controls are read and checked before the
    // arguments are encoded: once the bytes are written, no user code (a
    // getter that calls BAML) may run before they reach the library.
    let ctl = format!(
        "const $b = $rt.controls($opts, [{}], {fqn});",
        keys.join(", ")
    );
    match mode {
        SyncAsync::Sync => format!(
            "(({params}) => {{ {ctl} return $rt.callSyncDecode({fi}, $c.a{fi}({args}), $b, {fqn}, $c.r{fi}); }}) as {sig}"
        ),
        SyncAsync::Async => format!(
            "(async ({params}) => {{ {ctl} return await $rt.callAsync({fi}, $c.a{fi}({args}), $b, {fqn}, $c.r{fi}); }}) as {sig}"
        ),
    }
}

/// Renders `_baml_codecs.ts`.
pub(crate) fn render_codecs(ctx: &NativeCtx, bodies: &BTreeMap<LeafPath, LeafBody>) -> String {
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
    // One namespace import per leaf that holds a class or enum.
    let mut modules: BTreeMap<&LeafPath, String> = BTreeMap::new();
    let mut leaves: Vec<&LeafPath> = classes
        .values()
        .map(|(l, _)| *l)
        .chain(enums.values().map(|(l, _)| *l))
        .collect();
    leaves.sort();
    leaves.dedup();
    for leaf in leaves {
        let n = modules.len();
        modules.insert(leaf, format!("M{n}"));
    }
    let module_of = |leaf: &LeafPath| modules[leaf].clone();

    let mut out = String::new();
    out.push_str(
        "// @ts-nocheck: generated codecs, checked by the generator's tests; this\n\
         // keeps a project's stricter tsconfig flags from failing on them.\n\
         // Encoders and decoders for this program's types, written against the byte\n\
         // format of the native library (`bex2_boundary/README.md`). Type ids,\n\
         // function ids and union member orders belong to one build of the library,\n\
         // so they are looked up when it loads (`bindClasses`, `bindUnions`), never\n\
         // written here.\n\n\
         import { ArgError, Reader, Writer, badArgument, checkJson, decAny, describeValue, encAny, own, registry, beginArgs, abortArgs } from \"./_baml_rt.js\";\n\
         import { prepare, registerCodecs, type State, fnSpec, encFn, closure, handleObj, handleOf, hostValueBytes, hostValueOf, HostValue } from \"./_baml_native.js\";\n",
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
        "\nconst W = new Writer();\n\
         /** Per function: true once the library is loaded, its tables are bound and\n\
          * the library can run it (the runtime sets it). */\n\
         const OK: boolean[] = [];\n\
         /** Encoders running (a getter on an argument can call another function):\n\
          * a nested one gets a writer of its own. */\n\
         let writing = 0;\n\
         function prefix(tag: number, id: number): Uint8Array {\n  const b = new Uint8Array(5);\n  b[0] = tag;\n  new DataView(b.buffer).setUint32(1, id, true);\n  return b;\n}\n\
         function index(m: Map<unknown, number>, v: unknown, what: string): number {\n  const i = m.get(v);\n  if (i === undefined) throw new ArgError(`${describeValue(v)} is not a variant of ${what}`);\n  return i;\n}\n\
         function listed(p: Uint8Array | null, what: string): Uint8Array {\n  if (p === null) throw new ArgError(`${what} cannot cross self-described: the library does not list it`);\n  return p;\n}\n\
         function tupleOf(t: unknown, n: number): any[] {\n  if (!Array.isArray(t) || t.length !== n) throw new ArgError(`expected a tuple of ${n}`);\n  return t;\n}\n\
         function hasKeys(v: any, keys: string[]): boolean {\n  if (v === null || typeof v !== \"object\") return false;\n  const proto = Object.getPrototypeOf(v);\n  if (proto !== Object.prototype && proto !== null) return false;\n  for (const k of keys) if (own(v, k) === undefined) return false;\n  return true;\n}\n\
         function objectOf(v: unknown, what: string): any {\n  if (v === null || typeof v !== \"object\") throw new ArgError(`expected ${what}, got ${v === null ? \"null\" : typeof v}`);\n  return v;\n}\n\
         function onlyKeys(v: any, keys: string[], what: string): void {\n  const proto = Object.getPrototypeOf(v);\n  if (proto !== Object.prototype && proto !== null) throw new ArgError(`expected a ${what}, got ${describeValue(v)}`);\n  for (const k of Object.keys(v)) if (!keys.includes(k)) throw new ArgError(`${what} has no field \\`${k}\\``);\n}\n\
         function missing(field: string): never {\n  throw new ArgError(`requires field \\`${field}\\``);\n}\n\
         function plainObject(m: unknown): Record<string, unknown> {\n  const proto = m !== null && typeof m === \"object\" ? Object.getPrototypeOf(m) : undefined;\n  if (proto !== Object.prototype && proto !== null) throw new ArgError(\"expected a map (a plain object; a Map is not accepted)\");\n  return m as Record<string, unknown>;\n}\n\
         function setKey(m: Record<string, unknown>, k: string, v: unknown): void {\n  if (k === \"__proto__\") Object.defineProperty(m, k, { value: v, enumerable: true, writable: true, configurable: true });\n  else m[k] = v;\n}\n\n",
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
    out.push_str("];\nfor (let i = 0; i < FUNCS.length; i++) OK.push(false);\n\n/** FQN -> why the native library cannot run it (other packages' functions all\n * have the same reason, which the runtime gives without a table). */\nexport const WHY: Readonly<Record<string, string>> = {\n");
    for (fqn, reason) in plan.unsupported() {
        if ctx.local.get(fqn).copied().unwrap_or(false) {
            writeln!(out, "  {}: {},", ts_string(fqn), ts_string(reason)).unwrap();
        }
    }
    out.push_str("};\n\n");
    // Generic functions the library runs once instantiated: their `describe`
    // names (`defineFunction` binds them through `baml_lib_instantiate`).
    out.push_str("/** FQN -> `describe` name of a generic function the library instantiates. */\nexport const GENERIC: Readonly<Record<string, string>> = {\n");
    for (fqn, dname) in &plan.generic {
        writeln!(out, "  {}: {},", ts_string(fqn), ts_string(dname)).unwrap();
    }
    out.push_str("};\n\n");

    // Every class and enum of the SDK, for self-described values.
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

    // Host classes and enums, bound when the library loads.
    for (i, c) in plan.classes.iter().enumerate() {
        writeln!(out, "let C{i}: any = null; // {}", c.name).unwrap();
        writeln!(out, "let P_c{i}: Uint8Array | null = null;").unwrap();
        if !c.args.is_empty() {
            writeln!(out, "let T_c{i}: any = undefined;").unwrap();
        }
    }
    for (i, e) in plan.enums.iter().enumerate() {
        writeln!(out, "let E{i}_V: readonly any[] = []; // {}", e.name).unwrap();
        writeln!(
            out,
            "let E{i}_B = new Map<unknown, number>();\nlet P_e{i}: Uint8Array | null = null;"
        )
        .unwrap();
    }
    for (i, h) in plan.handles.iter().enumerate() {
        writeln!(
            out,
            "let H{i}: any = null; // {h}\nlet P_h{i}: Uint8Array | null = null;"
        )
        .unwrap();
    }
    out.push_str("\nfunction bindClasses(st: State, byName: Map<string, any>): void {\n  let t: number | null;\n  let d: any;\n");
    // Classes whose values are handles: the host class, and (when the library
    // lists it as opaque) the tag 10 prefix of the self-describing form.
    for (i, h) in plan.handles.iter().enumerate() {
        let Some((leaf, tc)) = classes.get(h) else {
            continue;
        };
        writeln!(
            out,
            "  H{i} = {}[{}];\n  d = byName.get({});\n  if (d !== undefined && d.kind === \"opaque\") {{\n    P_h{i} = prefix(10, d.id);\n    registry.handleClass.set(d.id, H{i});\n    registry.handleTid.set(H{i}, d.id);\n  }}",
            module_of(leaf),
            ts_string(&tc.name),
            ts_string(&describe_name(h)),
        )
        .unwrap();
        if ctx.with_instance_methods.contains(h) {
            writeln!(out, "  registry.handleWithMethods.add(H{i});").unwrap();
        }
        // A class with a private field crosses as a handle: its declared
        // fields are not given by the library, and reading one says so.
        if !tc.properties.is_empty() {
            let names: Vec<String> = tc.properties.iter().map(|p| ts_string(&p.name)).collect();
            writeln!(
                out,
                "  registry.handleFields.set(H{i}, [{}]);",
                names.join(", ")
            )
            .unwrap();
        }
    }
    for (i, c) in plan.classes.iter().enumerate() {
        let Some((leaf, tc)) = classes.get(&c.name) else {
            continue;
        };
        let qn = ts_string(&describe_name(&c.name));
        let fields: Vec<String> = c.fields.iter().map(|(n, _)| ts_string(n)).collect();
        // An instance of a generic class is not registered for the
        // self-describing form: one type id stands for every instantiation.
        let register = if c.args.is_empty() {
            format!(
                "\n  if (t !== null) {{\n    P_c{i} = prefix(10, t);\n    registry.sdClass.set(C{i}, [P_c{i}, e_c{i}]);\n    registry.classDec.set(t, d_c{i});\n    registry.classQn.set(C{i}, {qn});\n  }}"
            )
        } else {
            String::new()
        };
        writeln!(
            out,
            "  C{i} = {}[{}];\n  t = st.checkClass(byName, {qn}, [{}]);{register}",
            module_of(leaf),
            ts_string(&tc.name),
            fields.join(", ")
        )
        .unwrap();
    }
    for (i, e) in plan.enums.iter().enumerate() {
        let Some((leaf, te)) = enums.get(&e.name) else {
            continue;
        };
        let qn = ts_string(&describe_name(&e.name));
        let variants: Vec<String> = e.variants.iter().map(|v| ts_string(v)).collect();
        writeln!(
            out,
            "  E{i}_V = Object.values({}[{}]);\n  E{i}_B = new Map(E{i}_V.map((v, k) => [v, k]));\n  t = st.checkEnum(byName, {qn}, [{}]);\n  if (t !== null) {{\n    P_e{i} = prefix(11, t);\n    registry.enumVals.set(t, E{i}_V);\n  }}",
            module_of(leaf),
            ts_string(&te.name),
            variants.join(", ")
        )
        .unwrap();
    }
    // An instance of a generic class carries its type arguments as today's
    // back end gives them (`$types`, non-enumerable), bound once here.
    for (i, c) in plan.classes.iter().enumerate() {
        if c.args.is_empty() {
            continue;
        }
        let tokens: Option<Vec<String>> = c.args.iter().map(|a| ts_type_token(plan, a)).collect();
        if let Some(tokens) = tokens {
            let entries: Vec<String> = c
                .params
                .iter()
                .zip(&tokens)
                .map(|(p, t)| format!("{}: {t}", ts_string(p)))
                .collect();
            writeln!(out, "  T_c{i} = {{ {} }};", entries.join(", ")).unwrap();
        }
    }
    out.push_str("}\n\n");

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
        out: String::new(),
        n: 0,
        fn_specs: &fn_specs,
        fn_sites: &fn_sites,
    };
    for (i, c) in plan.classes.iter().enumerate() {
        g.class_codec(i, c);
    }
    for i in 0..plan.unions.len() {
        g.union_encoder(i);
    }
    // Function types: how a host function's result and thrown value are
    // written, and a function value's arguments (all self-describing).
    for (k, sig) in fn_specs.iter().enumerate() {
        g.fn_spec(k, sig);
    }
    let mut occurrences: BTreeMap<usize, Vec<DTy>> = BTreeMap::new();
    for shapes in &plan.class_fields {
        for d in shapes {
            collect_occurrences(d, &mut occurrences);
        }
    }
    for d in plan.returns.values() {
        collect_occurrences(d, &mut occurrences);
    }
    for (id, members) in &occurrences {
        for (j, m) in members.iter().enumerate() {
            g.n = 0;
            writeln!(g.out, "function u{id}_{j}(r: Reader): any {{").unwrap();
            let v = g.dec(m, 1);
            writeln!(g.out, "  return {v};\n}}").unwrap();
        }
    }
    // The runtime builds `UD[id]` from `describe` when the library loads: it
    // reads the library's layout of the union and hands each leaf to the
    // matching member's decoder here.
    writeln!(
        g.out,
        "\nconst UNION_OCCURRENCES = {};\nconst UD: ((r: Reader) => any)[] = new Array(UNION_OCCURRENCES).fill(null);\nconst MEMBERS: ((r: Reader) => any)[][] = [",
        plan.union_occurrences
    )
    .unwrap();
    for (id, members) in &occurrences {
        let fns: Vec<String> = (0..members.len()).map(|j| format!("u{id}_{j}")).collect();
        writeln!(g.out, "  [{}], // {id}", fns.join(", ")).unwrap();
    }
    g.out.push_str("];\n\n");
    for (fi, (fqn, _, _)) in ctx.functions.iter().enumerate() {
        g.function_codec(fi, fqn);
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
    writeln!(
        out,
        "const SITES = {};\nconst SHAPES = {};\n\nregisterCodecs({{ FUNCS, FUNC_ARITY, WHY, GENERIC, SITES, SHAPES, OK, UD, MEMBERS, bindClasses }});",
        ts_string(&sites),
        ts_string(&shapes)
    )
    .unwrap();
    out
}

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

/// `v` is one of the bigint literals `vals` (decimal).
fn bigint_lit_test(v: &str, vals: &[String]) -> String {
    vals.iter()
        .map(|n| format!("{v} === {n}n"))
        .collect::<Vec<_>>()
        .join(" || ")
}

fn ts_literal(lit: &Literal) -> String {
    match lit {
        Literal::Int(v) => v.to_string(),
        Literal::Bigint(v) => format!("{v}n"),
        Literal::Float(v) => v.clone(),
        Literal::String(v) => ts_string(v),
        Literal::Bool(b) => b.to_string(),
    }
}

struct Gen<'a> {
    ctx: &'a NativeCtx,
    out: String,
    n: usize,
    /// Function types whole parameters and results have (`F{k}`).
    fn_specs: &'a [NFn],
    /// Every site of each (describe name, parameter index or -1).
    fn_sites: &'a [Vec<(String, Option<usize>)>],
}

impl Gen<'_> {
    fn var(&mut self, prefix: &str) -> String {
        self.n += 1;
        format!("{prefix}{}", self.n)
    }

    fn line(&mut self, indent: usize, text: &str) {
        for _ in 0..indent {
            self.out.push_str("  ");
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

    /// The SDK's indexes of the variants `vals` of enum `n`, as a JS array.
    fn enum_lit_indexes(&self, n: &Name, vals: &[String]) -> String {
        let variants = &self.ctx.plan.enums[self.enum_idx(n)].variants;
        let ix: Vec<String> = vals
            .iter()
            .filter_map(|v| variants.iter().position(|x| x == v))
            .map(|k| k.to_string())
            .collect();
        format!("[{}]", ix.join(", "))
    }

    /// Writes the index of an enum variant `expr` that must be one of `vals`
    /// (the library reads any variant: the host checks it).
    fn enum_lit_write(&mut self, n: &Name, vals: &[String], expr: &str, ind: usize) {
        let i = self.enum_idx(n);
        let what = ts_string(&n.to_string());
        let allowed = self.enum_lit_indexes(n, vals);
        let want = ts_string(&format!(
            "expected {}",
            vals.iter()
                .map(|v| format!("{}.{v}", n.name()))
                .collect::<Vec<_>>()
                .join(" or ")
        ));
        let k = self.var("k");
        self.line(ind, &format!("const {k} = index(E{i}_B, {expr}, {what});"));
        self.line(
            ind,
            &format!("if (!{allowed}.includes({k})) throw new ArgError({want});"),
        );
        self.line(ind, &format!("w.u32({k});"));
    }

    fn bind(&mut self, ind: usize, expr: &str) -> String {
        let v = self.var("v");
        self.line(ind, &format!("const {v} = {expr};"));
        v
    }

    fn class_codec(&mut self, i: usize, c: &NClass) {
        self.n = 0;
        writeln!(
            self.out,
            "function e_c{i}(v: any, w: Writer): void {{ // {}",
            c.name
        )
        .unwrap();
        if !c.fields.is_empty() {
            self.line(
                1,
                &format!(
                    "objectOf(v, {});",
                    ts_string(&format!("a {}", c.name.name()))
                ),
            );
            // A plain object stands for the class only with the class's
            // fields: another key is refused, as today.
            let keys: Vec<String> = c.fields.iter().map(|(n, _)| ts_string(n)).collect();
            self.line(
                1,
                &format!(
                    "if (!(v instanceof C{i})) onlyKeys(v, [{}], {});",
                    keys.join(", "),
                    ts_string(c.name.name())
                ),
            );
        }
        for (n, t) in &c.fields {
            let field = ts_string(n);
            if matches!(t, NTy::Optional(_) | NTy::Null | NTy::Literal(_) | NTy::Any) {
                self.enc(t, &format!("own(v, {field})"), 1);
            } else {
                let x = self.var("f");
                self.line(1, &format!("const {x} = own(v, {field});"));
                self.line(1, &format!("if ({x} === undefined) missing({field});"));
                self.enc(t, &x, 1);
            }
        }
        self.out.push_str("}\n");
        self.n = 0;
        writeln!(self.out, "function d_c{i}(r: Reader): any {{").unwrap();
        let shapes = self.ctx.plan.class_fields[i].clone();
        let mut vals = Vec::new();
        for d in &shapes {
            vals.push(self.dec(d, 1));
        }
        if self.ctx.with_instance_methods.contains(&c.name) {
            // Instance methods are fields the constructor sets up.
            let init: Vec<String> = c
                .fields
                .iter()
                .zip(&vals)
                .map(|((n, _), v)| format!("{}: {v}", ts_string(n)))
                .collect();
            self.line(
                1,
                &format!("const o = new C{i}({{ {} }});", init.join(", ")),
            );
        } else {
            // Built without the constructor (`Object.assign(this, init)`):
            // the fields are set in declaration order on an object of the
            // class.
            self.line(1, &format!("const o = Object.create(C{i}.prototype);"));
            for ((n, _), v) in c.fields.iter().zip(&vals) {
                self.line(1, &format!("o[{}] = {v};", ts_string(n)));
            }
        }
        if !c.args.is_empty() {
            self.line(
                1,
                &format!("if (T_c{i} !== undefined) Object.defineProperty(o, \"$types\", {{ value: T_c{i}, enumerable: false, writable: true, configurable: true }});"),
            );
        }
        self.line(1, "return o;");
        self.out.push_str("}\n\n");
    }

    fn enc(&mut self, t: &NTy, expr: &str, ind: usize) {
        match t {
            NTy::Int => self.line(ind, &format!("w.i64({expr});")),
            NTy::Float => self.line(ind, &format!("w.f64({expr});")),
            NTy::Bool => self.line(ind, &format!("w.bool({expr});")),
            NTy::String => self.line(ind, &format!("w.str({expr});")),
            NTy::Bytes => self.line(ind, &format!("w.bytesValue({expr});")),
            NTy::Bigint => self.line(ind, &format!("w.bigint({expr});")),
            // The library reads any bigint here: the literal is checked on
            // this side, as today's back end does.
            NTy::BigintLit(vals) => {
                let x = self.var("b");
                let test = bigint_lit_test(&x, vals);
                let lits: Vec<String> = vals.iter().map(|v| format!("{v}n")).collect();
                self.line(ind, &format!("const {x} = {expr};"));
                self.line(
                    ind,
                    &format!(
                        "if (!({test})) throw new ArgError({});",
                        ts_string(&format!("expected {}", lits.join(" or ")))
                    ),
                );
                self.line(ind, &format!("w.bigint({x});"));
            }
            // No bytes: the library takes the value from the type, so a host
            // value that is not that value must be refused here.
            NTy::Null => self.line(
                ind,
                &format!("if ({expr} !== null && {expr} !== undefined) throw new ArgError(\"expected null\");"),
            ),
            NTy::Literal(lit) => {
                // An int literal takes the bigint of its value too, as `int`.
                let test = match lit {
                    Literal::Int(n) => format!("{expr} !== {n} && {expr} !== {n}n"),
                    _ => format!("{expr} !== {}", ts_literal(lit)),
                };
                let lit = ts_literal(lit);
                self.line(
                    ind,
                    &format!("if ({test}) throw new ArgError({});", ts_string(&format!("expected {lit}"))),
                );
            }
            NTy::Class(n, targs) => {
                let i = self.class_idx(n, targs);
                self.line(ind, &format!("e_c{i}({expr}, w);"));
            }
            NTy::Enum(n) => {
                let i = self.enum_idx(n);
                let what = ts_string(&n.to_string());
                self.line(ind, &format!("w.u32(index(E{i}_B, {expr}, {what}));"));
            }
            NTy::EnumLit(n, vals) => self.enum_lit_write(n, vals, expr, ind),
            NTy::Optional(inner) => {
                let x = self.var("o");
                self.line(ind, &format!("const {x} = {expr};"));
                self.line(
                    ind,
                    &format!("if ({x} === null || {x} === undefined) w.u8(0);"),
                );
                self.line(ind, "else {");
                self.line(ind + 1, "w.u8(1);");
                self.enc(inner, &x, ind + 1);
                self.line(ind, "}");
            }
            NTy::List(inner) => {
                let l = self.var("l");
                let e = self.var("e");
                self.line(ind, &format!("const {l} = {expr};"));
                self.line(
                    ind,
                    &format!(
                        "if (!Array.isArray({l})) throw new ArgError(\"expected an array\");"
                    ),
                );
                // By index: an iterator could yield another count than
                // `length` says (and would run user code).
                let count = self.var("n");
                let idx = self.var("j");
                self.line(ind, &format!("const {count} = {l}.length;"));
                self.line(ind, &format!("w.u32({count});"));
                self.line(ind, &format!("for (let {idx} = 0; {idx} < {count}; {idx}++) {{"));
                self.line(ind + 1, &format!("const {e} = {l}[{idx}];"));
                self.enc(inner, &e, ind + 1);
                self.line(ind, "}");
            }
            NTy::Map(k, v) => {
                let m = self.var("m");
                let kk = self.var("k");
                self.line(ind, &format!("const {m} = plainObject({expr});"));
                let keys = self.var("ks");
                self.line(ind, &format!("const {keys} = Object.keys({m});"));
                self.line(ind, &format!("w.u32({keys}.length);"));
                self.line(ind, &format!("for (const {kk} of {keys}) {{"));
                // Object keys are strings; an int-keyed map converts back.
                let key_expr = match **k {
                    NTy::Int | NTy::Float => format!("Number({kk})"),
                    _ => kk.clone(),
                };
                self.enc(k, &key_expr, ind + 1);
                self.enc(v, &format!("{m}[{kk}]"), ind + 1);
                self.line(ind, "}");
            }
            NTy::Tuple(items) => {
                let tv = self.var("t");
                self.line(
                    ind,
                    &format!("const {tv} = tupleOf({expr}, {});", items.len()),
                );
                for (j, it) in items.iter().enumerate() {
                    self.enc(it, &format!("{tv}[{j}]"), ind);
                }
            }
            NTy::Union(i) => self.line(ind, &format!("s_u{i}({expr}, w);")),
            NTy::Any => self.line(ind, &format!("encAny({expr}, w);")),
            NTy::Handle(n) => {
                let i = self.handle_idx(n);
                self.line(
                    ind,
                    &format!("w.u64(handleOf({expr}, H{i}, {}));", ts_string(n.name())),
                );
            }
            NTy::Function(sig) => {
                let k = self.fn_idx(sig);
                self.line(ind, &format!("encFn({expr}, w, F{k});"));
            }
            // Tag 17 and the token, in typed positions too.
            NTy::HostValue => self.line(ind, &format!("hostValueBytes({expr}, w);")),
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
        writeln!(self.out, "function fr{k}(v: any, w: Writer): void {{").unwrap();
        self.sd(&sig.ret, "v", 1);
        self.out.push_str("}\n");
        let throws = match &sig.throws {
            NThrows::Undeclared => "null".to_string(),
            NThrows::Never => "false".to_string(),
            NThrows::Ty(t) => {
                self.n = 0;
                writeln!(self.out, "function ft{k}(v: any, w: Writer): void {{").unwrap();
                self.sd(t, "v", 1);
                self.out.push_str("}\n");
                format!("ft{k}")
            }
        };
        self.n = 0;
        writeln!(self.out, "function fa{k}(xs: any[], w: Writer): void {{").unwrap();
        self.line(1, &format!("w.u32({});", sig.params.len()));
        for (j, (_, t)) in sig.params.iter().enumerate() {
            self.sd(t, &format!("xs[{j}]"), 1);
        }
        self.out.push_str("}\n");
        let names: Vec<String> = sig
            .params
            .iter()
            .enumerate()
            .map(|(j, (n, _))| ts_string(n.as_deref().unwrap_or(&format!("arg{j}"))))
            .collect();
        let sites: Vec<String> = self.fn_sites[k]
            .iter()
            .map(|(site, pos)| {
                let pos = pos.map_or_else(|| "-1".to_string(), |i| i.to_string());
                format!("[{}, {pos}]", ts_string(site))
            })
            .collect();
        writeln!(
            self.out,
            "const F{k} = fnSpec([{}], fr{k}, {throws}, fa{k}, {}, [{}]);\n",
            names.join(", "),
            ts_string(&NTy::Function(Box::new(sig.clone())).key(&self.ctx.plan)),
            sites.join(", "),
        )
        .unwrap();
    }

    fn sd(&mut self, t: &NTy, expr: &str, ind: usize) {
        match t {
            // The library takes no value here: anything but null must be
            // refused, or it would be replaced by null.
            NTy::Null => {
                self.line(
                    ind,
                    &format!("if ({expr} !== null && {expr} !== undefined) throw new ArgError(\"expected null\");"),
                );
                self.line(ind, "w.u8(0);");
            }
            NTy::Bool => self.line(ind, &format!("w.u8(1); w.bool({expr});")),
            NTy::Int => self.line(ind, &format!("w.u8(2); w.i64({expr});")),
            NTy::Float => self.line(ind, &format!("w.u8(3); w.f64({expr});")),
            NTy::String => self.line(ind, &format!("w.u8(4); w.str({expr});")),
            NTy::Bytes => self.line(ind, &format!("w.u8(5); w.bytesValue({expr});")),
            NTy::Bigint => self.line(ind, &format!("w.u8(6); w.bigint({expr});")),
            // Elements inside a union member are reached without a member
            // test, and the library does not check bool or bigint literals:
            // the value is checked here, as the typed encoder does.
            NTy::BigintLit(vals) => {
                let x = self.var("b");
                self.line(ind, &format!("const {x} = {expr};"));
                let lits: Vec<String> = vals.iter().map(|v| format!("{v}n")).collect();
                self.line(
                    ind,
                    &format!(
                        "if (!({})) throw new ArgError({});",
                        bigint_lit_test(&x, vals),
                        ts_string(&format!("expected {}", lits.join(" or ")))
                    ),
                );
                self.line(ind, &format!("w.u8(6); w.bigint({x});"));
            }
            NTy::Literal(lit) => {
                let x = self.var("q");
                self.line(ind, &format!("const {x} = {expr};"));
                let test = match lit {
                    Literal::Int(n) => format!("{x} === {n} || {x} === {n}n"),
                    _ => format!("{x} === {}", ts_literal(lit)),
                };
                self.line(
                    ind,
                    &format!(
                        "if (!({test})) throw new ArgError({});",
                        ts_string(&format!("expected {}", ts_literal(lit)))
                    ),
                );
                let expr = x.as_str();
                let base = match lit {
                    Literal::Int(_) => NTy::Int,
                    Literal::Bigint(_) => NTy::Bigint,
                    Literal::Float(_) => NTy::Float,
                    Literal::String(_) => NTy::String,
                    Literal::Bool(_) => NTy::Bool,
                };
                self.sd(&base, expr, ind);
            }
            NTy::Class(n, targs) => {
                let i = self.class_idx(n, targs);
                let what = ts_string(&n.to_string());
                self.line(
                    ind,
                    &format!("w.raw(listed(P_c{i}, {what})); e_c{i}({expr}, w);"),
                );
            }
            NTy::Enum(n) => {
                let i = self.enum_idx(n);
                let what = ts_string(&n.to_string());
                self.line(
                    ind,
                    &format!(
                        "w.raw(listed(P_e{i}, {what})); w.u32(index(E{i}_B, {expr}, {what}));"
                    ),
                );
            }
            NTy::EnumLit(n, vals) => {
                let i = self.enum_idx(n);
                let what = ts_string(&n.to_string());
                self.line(ind, &format!("w.raw(listed(P_e{i}, {what}));"));
                self.enum_lit_write(n, vals, expr, ind);
            }
            NTy::Optional(inner) => {
                let x = self.var("o");
                self.line(ind, &format!("const {x} = {expr};"));
                self.line(
                    ind,
                    &format!("if ({x} === null || {x} === undefined) w.u8(0);"),
                );
                self.line(ind, "else {");
                self.sd(inner, &x, ind + 1);
                self.line(ind, "}");
            }
            NTy::List(inner) => {
                let l = self.var("l");
                let e = self.var("e");
                self.line(ind, &format!("const {l} = {expr};"));
                self.line(
                    ind,
                    &format!("if (!Array.isArray({l})) throw new ArgError(\"expected an array\");"),
                );
                let count = self.var("n");
                let idx = self.var("j");
                self.line(ind, &format!("const {count} = {l}.length;"));
                self.line(ind, &format!("w.u8(7); w.u32({count});"));
                self.line(
                    ind,
                    &format!("for (let {idx} = 0; {idx} < {count}; {idx}++) {{"),
                );
                self.line(ind + 1, &format!("const {e} = {l}[{idx}];"));
                self.sd(inner, &e, ind + 1);
                self.line(ind, "}");
            }
            NTy::Map(k, v) => {
                let m = self.var("m");
                let kk = self.var("k");
                self.line(ind, &format!("const {m} = plainObject({expr});"));
                let keys = self.var("ks");
                self.line(ind, &format!("const {keys} = Object.keys({m});"));
                self.line(ind, &format!("w.u8(8); w.u32({keys}.length);"));
                self.line(ind, &format!("for (const {kk} of {keys}) {{"));
                let key_expr = match **k {
                    NTy::Int | NTy::Float => format!("Number({kk})"),
                    _ => kk.clone(),
                };
                self.sd(k, &key_expr, ind + 1);
                self.sd(v, &format!("{m}[{kk}]"), ind + 1);
                self.line(ind, "}");
            }
            NTy::Tuple(items) => {
                let tv = self.var("t");
                self.line(
                    ind,
                    &format!("const {tv} = tupleOf({expr}, {});", items.len()),
                );
                self.line(ind, &format!("w.u8(9); w.u32({});", items.len()));
                for (j, it) in items.iter().enumerate() {
                    self.sd(it, &format!("{tv}[{j}]"), ind);
                }
            }
            NTy::Union(i) => self.line(ind, &format!("s_u{i}({expr}, w);")),
            NTy::Any => self.line(ind, &format!("encAny({expr}, w);")),
            NTy::Handle(n) => {
                let i = self.handle_idx(n);
                let what = ts_string(n.name());
                self.line(
                    ind,
                    &format!(
                        "w.raw(listed(P_h{i}, {what})); w.u64(handleOf({expr}, H{i}, {what}));"
                    ),
                );
            }
            // Function types are only whole parameters and results: never
            // self-described.
            NTy::Function(_) => {
                self.line(ind, "throw new ArgError(\"a function cannot cross here\");");
            }
            NTy::HostValue => self.line(ind, &format!("hostValueBytes({expr}, w);")),
        }
    }

    /// The host-side test that `v` is a value of member shape `t` (see the
    /// Python back end: an exact pass, then a widening one).
    fn test(&self, t: &NTy, exact: bool, v: &str, deep: bool) -> Option<String> {
        Some(match t {
            NTy::Null => format!("({v} === null || {v} === undefined)"),
            NTy::Bool => format!("typeof {v} === \"boolean\""),
            // A bigint in the i64 range is an int too (the widening pass), as
            // today's SDK takes it for `int` in any position.
            NTy::Int => {
                if exact {
                    format!("(typeof {v} === \"number\" && Number.isInteger({v}))")
                } else {
                    format!(
                        "((typeof {v} === \"number\" && Number.isInteger({v})) || (typeof {v} === \"bigint\" && {v} >= -(2n ** 63n) && {v} < 2n ** 63n))"
                    )
                }
            }
            NTy::Float => {
                if exact {
                    format!("(typeof {v} === \"number\" && !Number.isInteger({v}))")
                } else {
                    format!("typeof {v} === \"number\"")
                }
            }
            NTy::Bigint => {
                if exact {
                    format!("typeof {v} === \"bigint\"")
                } else {
                    format!(
                        "(typeof {v} === \"bigint\" || (typeof {v} === \"number\" && Number.isInteger({v})))"
                    )
                }
            }
            NTy::String => format!("typeof {v} === \"string\""),
            NTy::Literal(Literal::Int(n)) if !exact => format!("({v} === {n} || {v} === {n}n)"),
            NTy::Literal(lit) => format!("{v} === {}", ts_literal(lit)),
            NTy::BigintLit(vals) => format!("({})", bigint_lit_test(v, vals)),
            NTy::Bytes => format!("{v} instanceof Uint8Array"),
            NTy::Class(n, targs) => {
                let i = self.class_idx(n, targs);
                if exact {
                    // The prototype decides, never an own `constructor`.
                    format!("{v} instanceof C{i}")
                } else {
                    // A plain object literal stands for a class (as on the
                    // default back end) when it has every required field.
                    let required: Vec<String> = self.ctx.plan.classes[i]
                        .fields
                        .iter()
                        .filter(|(_, t)| !matches!(t, NTy::Optional(_) | NTy::Null))
                        .map(|(f, _)| ts_string(f))
                        .collect();
                    format!(
                        "({v} instanceof C{i} || hasKeys({v}, [{}]))",
                        required.join(", ")
                    )
                }
            }
            NTy::Enum(n) => {
                let i = self.enum_idx(n);
                format!("E{i}_B.has({v})")
            }
            NTy::EnumLit(n, vals) => {
                let i = self.enum_idx(n);
                format!(
                    "{}.includes(E{i}_B.get({v}))",
                    self.enum_lit_indexes(n, vals)
                )
            }
            NTy::Optional(inner) => {
                let inner = self.test(inner, exact, v, deep)?;
                format!("({v} === null || {v} === undefined || {inner})")
            }
            NTy::List(inner) => {
                let x = format!("{v}_");
                match self.test(inner, exact, &x, false) {
                    Some(t) if deep => {
                        format!("(Array.isArray({v}) && {v}.every(({x}: any) => {t}))")
                    }
                    _ => format!("Array.isArray({v})"),
                }
            }
            NTy::Map(_, val) => {
                let x = format!("{v}_");
                let base = format!(
                    // A plain object, with or without a prototype (decoded
                    // maps have none).
                    "({v} !== null && typeof {v} === \"object\" && !Array.isArray({v}) && !({v} instanceof Uint8Array) && (Object.getPrototypeOf({v}) === Object.prototype || Object.getPrototypeOf({v}) === null))"
                );
                match self.test(val, exact, &x, false) {
                    Some(t) if deep => {
                        format!("({base} && Object.values({v}).every(({x}: any) => {t}))")
                    }
                    _ => base,
                }
            }
            NTy::Tuple(items) => format!("(Array.isArray({v}) && {v}.length === {})", items.len()),
            NTy::Union(_) | NTy::Function(_) => return None,
            NTy::Any => "true".into(),
            NTy::Handle(n) => format!("{v} instanceof H{}", self.handle_idx(n)),
            NTy::HostValue => format!("{v} instanceof HostValue"),
        })
    }

    fn union_encoder(&mut self, i: usize) {
        let members = self.ctx.plan.unions[i].members.clone();
        self.n = 0;
        let keys: Vec<String> = members.iter().map(|m| m.key(&self.ctx.plan)).collect();
        writeln!(
            self.out,
            "function s_u{i}(v: any, w: Writer): void {{ // {}",
            keys.join(" | ")
        )
        .unwrap();
        if self.ctx.plan.unions[i].json {
            // `baml.json.json`: json kinds only, string keys, no NaN or
            // infinity, as today's back end checks.
            self.line(1, "checkJson(v);");
        }
        self.line(1, "const p0 = w.p;");
        self.line(1, "let first: Error | null = null;");
        let lists = members.iter().filter(|m| matches!(m, NTy::List(_))).count();
        let maps = members.iter().filter(|m| matches!(m, NTy::Map(..))).count();
        // Today's JavaScript SDK lets a tuple member take an array before a
        // list member does (`bridge_encode`: JavaScript has no tuples): so
        // tuple members are tried first, and written with tag 9, which tells
        // the library it is the tuple.
        let order: Vec<&NTy> = members
            .iter()
            .filter(|m| matches!(m, NTy::Tuple(_)))
            .chain(members.iter().filter(|m| !matches!(m, NTy::Tuple(_))))
            .collect();
        for exact in [true, false] {
            for m in order.iter().copied() {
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
                // do not fit throws while it is written, and the next member
                // is tried from the same position (a list against a tuple, a
                // map against a class), as today's SDK picks the first member
                // the value fits.
                self.line(1, &format!("if ({test}) {{"));
                self.line(2, "try {");
                self.sd(m, "v", 3);
                self.line(3, "return;");
                self.line(2, "} catch (e) {");
                self.line(3, "if (!(e instanceof ArgError)) throw e;");
                self.line(3, "w.p = p0;");
                self.line(3, "if (first === null) first = e;");
                self.line(2, "}");
                self.line(1, "}");
            }
        }
        self.line(
            1,
            &format!(
                "throw new ArgError(`${{describeValue(v)}} is not a member of {}${{first === null ? \"\" : `: ${{first.message}}`}}`);",
                members
                    .iter()
                    .map(|m| m.label(&self.ctx.plan))
                    .collect::<Vec<_>>()
                    .join(" | ")
                    .replace('`', "'")
                    .replace("${", "$ {")
            ),
        );
        self.out.push_str("}\n\n");
    }

    fn dec(&mut self, shape: &DTy, ind: usize) -> String {
        match shape {
            // Every read binds a local at once, so bytes are read in order
            // whatever the caller does with the expression.
            DTy::Leaf(leaf) => match leaf {
                NTy::Int => self.bind(ind, "r.i64()"),
                NTy::Float => self.bind(ind, "r.f64()"),
                NTy::Bool => self.bind(ind, "r.bool()"),
                NTy::String => self.bind(ind, "r.str()"),
                NTy::Bytes => self.bind(ind, "r.bytesValue()"),
                NTy::Bigint | NTy::BigintLit(_) => self.bind(ind, "r.bigint()"),
                NTy::Null => "null".into(),
                NTy::Literal(lit) => ts_literal(lit),
                NTy::Class(n, targs) => {
                    let i = self.class_idx(n, targs);
                    let v = self.var("c");
                    self.line(ind, &format!("const {v} = d_c{i}(r);"));
                    v
                }
                NTy::Enum(n) | NTy::EnumLit(n, _) => {
                    let i = self.enum_idx(n);
                    self.bind(ind, &format!("E{i}_V[r.u32()]"))
                }
                NTy::Handle(n) => {
                    let i = self.handle_idx(n);
                    self.bind(ind, &format!("handleObj(H{i}, r.u64())"))
                }
                NTy::HostValue => self.bind(ind, "hostValueOf(r)"),
                NTy::Function(sig) => {
                    let k = self.fn_idx(sig);
                    self.bind(ind, &format!("closure(F{k}, r.u64())"))
                }
                _ => {
                    let v = self.var("a");
                    self.line(ind, &format!("const {v} = decAny(r);"));
                    v
                }
            },
            DTy::Opt(inner) => {
                let v = self.var("o");
                self.line(ind, &format!("let {v}: any = null;"));
                self.line(ind, "if (r.u8() !== 0) {");
                let x = self.dec(inner, ind + 1);
                self.line(ind + 1, &format!("{v} = {x};"));
                self.line(ind, "}");
                v
            }
            DTy::List(inner) => {
                let v = self.var("l");
                let c = self.var("n");
                let j = self.var("i");
                self.line(ind, &format!("const {c} = r.u32();"));
                self.line(ind, &format!("const {v}: any[] = new Array({c});"));
                self.line(ind, &format!("for (let {j} = 0; {j} < {c}; {j}++) {{"));
                let x = self.dec(inner, ind + 1);
                self.line(ind + 1, &format!("{v}[{j}] = {x};"));
                self.line(ind, "}");
                v
            }
            DTy::Map(k, val) => {
                let v = self.var("m");
                let c = self.var("n");
                let j = self.var("i");
                self.line(ind, &format!("const {c} = r.u32();"));
                // No prototype, as today's SDK: `m["constructor"]` is undefined.
                self.line(
                    ind,
                    &format!("const {v}: Record<string, any> = Object.create(null);"),
                );
                self.line(ind, &format!("for (let {j} = 0; {j} < {c}; {j}++) {{"));
                let kx = self.dec(k, ind + 1);
                let kv = self.var("k");
                self.line(ind + 1, &format!("const {kv} = {kx};"));
                let vx = self.dec(val, ind + 1);
                self.line(ind + 1, &format!("setKey({v}, String({kv}), {vx});"));
                self.line(ind, "}");
                v
            }
            DTy::Tuple(items) => {
                let mut xs = Vec::new();
                for t in items {
                    let x = self.dec(t, ind);
                    let tmp = self.var("x");
                    self.line(ind, &format!("const {tmp} = {x};"));
                    xs.push(tmp);
                }
                format!("[{}]", xs.join(", "))
            }
            DTy::Union { id, .. } => {
                let v = self.var("u");
                self.line(ind, &format!("const {v} = UD[{id}]!(r);"));
                v
            }
        }
    }

    fn function_codec(&mut self, fi: usize, fqn: &str) {
        let f = self.ctx.plan.function(fqn).expect("supported").clone();
        self.n = 0;
        let args: Vec<String> = (0..f.params.len()).map(|i| format!("a{i}: any")).collect();
        writeln!(
            self.out,
            "export function a{fi}({}): Uint8Array {{ // {fqn}",
            args.join(", ")
        )
        .unwrap();
        // Load the library and bind the tables before the first encode, and
        // say a function is not available before reading its arguments.
        self.line(
            1,
            &format!("if (!OK[{fi}]) prepare({fi}, {});", ts_string(fqn)),
        );
        self.line(1, "const w = writing++ === 0 ? W.reset() : new Writer(64);");
        // Host functions and handles the arguments send are collected for
        // the call (a frame of their own: a getter can start another call).
        self.line(1, "beginArgs();");
        self.line(1, "try {");
        for (i, ((_, t), defaulted)) in f.params.iter().zip(&f.defaults).enumerate() {
            if *defaulted {
                // `undefined` omits a defaulted argument: its default applies.
                self.line(2, &format!("if (a{i} === undefined) w.u8(0);"));
            } else if matches!(t, NTy::Optional(_) | NTy::Any) {
                // `undefined` for an optional or `unknown` parameter is
                // `null`, as today (both write a present null as `1, 0`).
                self.line(
                    2,
                    &format!("if (a{i} === undefined) {{ w.u8(1); w.u8(0); }}"),
                );
            } else if matches!(t, NTy::Null) {
                self.line(2, &format!("if (a{i} === undefined) w.u8(1);"));
            } else {
                self.line(2, &format!("if (a{i} === undefined) w.u8(0);"));
            }
            self.line(2, "else {");
            self.line(3, "w.u8(1);");
            self.enc(t, &format!("a{i}"), 3);
            self.line(2, "}");
        }
        self.line(2, "return w.bytes();");
        self.line(1, "} catch (e) {");
        self.line(2, "abortArgs();");
        self.line(2, &format!("throw badArgument({}, e);", ts_string(fqn)));
        self.line(1, "} finally {");
        self.line(2, "writing--;");
        self.line(1, "}");

        self.out.push_str("}\n");
        self.n = 0;
        let ret = self.ctx.plan.returns[fqn].clone();
        writeln!(self.out, "export function r{fi}(r: Reader): any {{").unwrap();
        let v = self.dec(&ret, 1);
        self.line(1, &format!("return {v};"));
        self.out.push_str("}\n\n");
    }
}

/// Today's type token of a type argument (`"int"`, `{ tuple: [...] }`, a
/// class), as a generic instance's `$types` holds it; `None` when there is
/// none (the instance then has no `$types`).
fn ts_type_token(plan: &NativePlan, t: &NTy) -> Option<String> {
    Some(match t {
        NTy::Int => "\"int\"".into(),
        NTy::Float => "\"float\"".into(),
        NTy::String => "\"string\"".into(),
        NTy::Bool => "\"bool\"".into(),
        NTy::Null => "\"null\"".into(),
        NTy::Bytes => "\"bytes\"".into(),
        NTy::Bigint => "BigInt".into(),
        NTy::Class(n, a) if a.is_empty() => format!("C{}", plan.class_index(n, a)?),
        NTy::Class(n, a) => format!(
            "{{ class: C{}, args: [{}] }}",
            plan.class_index(n, &[])
                .or_else(|| plan.class_index(n, a))?,
            a.iter()
                .map(|t| ts_type_token(plan, t))
                .collect::<Option<Vec<_>>>()?
                .join(", ")
        ),
        NTy::List(t) => format!("{{ list: {} }}", ts_type_token(plan, t)?),
        NTy::Map(k, v) => format!(
            "{{ map: [{}, {}] }}",
            ts_type_token(plan, k)?,
            ts_type_token(plan, v)?
        ),
        NTy::Optional(t) => format!("{{ optional: {} }}", ts_type_token(plan, t)?),
        NTy::Tuple(items) => format!(
            "{{ tuple: [{}] }}",
            items
                .iter()
                .map(|t| ts_type_token(plan, t))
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
                vec![arg("p", person_ty(), None, false)],
                person_ty(),
                10,
            ),
        );
        pool.insert(
            name("pick"),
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
            name("Extract"),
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

    fn generate(pool: &SymbolPool) -> crate::GeneratedTypeScriptSdk {
        crate::sdkgen_typescript::generate_native(pool, NamingConvention::PreserveCase)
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
        assert!(root.contains(
            "export const birthday_sync = ((a0: any, $opts?: any) => { const $b = $rt.controls($opts, [], \"user.birthday\"); return $rt.callSyncDecode(0, $c.a0(a0), $b, \"user.birthday\", $c.r0); }) as (p: Person, $opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Person;"
        ), "{root}");
        // Optional arguments come from the options object; undefined omits.
        assert!(root.contains("$c.a1(a0, $rt.own($opts, \"opt\"))"));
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
    fn class_codec_is_straight_line_and_skips_the_constructor() {
        let sdk = generate(&pool());
        let codecs = file(&sdk, "_baml_codecs.ts");
        assert!(codecs.contains(
            "function e_c0(v: any, w: Writer): void { // user.Person\n  objectOf(v, \"a Person\");\n  if (!(v instanceof C0)) onlyKeys(v, [\"name\", \"age\", \"nick\"], \"Person\");\n  const f1 = own(v, \"name\");\n  if (f1 === undefined) missing(\"name\");\n  w.str(f1);\n"
        ), "{codecs}");
        assert!(codecs.contains(
            "  const o = Object.create(C0.prototype);\n  o[\"name\"] = v1;\n  o[\"age\"] = v2;\n  o[\"nick\"] = o3;\n  return o;\n"
        ), "{codecs}");
        assert!(codecs.contains("registerCodecs({ FUNCS, FUNC_ARITY, WHY, GENERIC, SITES, SHAPES, OK, UD, MEMBERS, bindClasses });"));
    }

    #[test]
    fn union_is_written_self_described_and_read_per_occurrence() {
        let sdk = generate(&pool());
        let codecs = file(&sdk, "_baml_codecs.ts");
        // Members in order; one whose contents do not fit is rolled back.
        assert!(codecs.contains(
            "function s_u0(v: any, w: Writer): void { // int | string\n  const p0 = w.p;\n  let first: Error | null = null;\n  if ((typeof v === \"number\" && Number.isInteger(v))) {\n    try {\n      w.u8(2); w.i64(v);\n"
        ), "{codecs}");
        assert!(codecs.contains("      w.p = p0;\n"), "{codecs}");
        assert!(codecs.contains("const u1 = UD[0]!(r);"));
    }

    #[test]
    fn llm_function_keeps_a_throwing_binding_and_is_reported() {
        let sdk = generate(&pool());
        let root = file(&sdk, "index.ts");
        assert!(root.contains("export const Extract_sync = defineFunction(\"user.Extract\""));
        assert!(root.contains("import { defineFunction } from \"./_baml_native.js\";"));
        assert!(
            sdk.skipped
                .iter()
                .any(|s| s.fqn == "user.Extract" && s.local)
        );
    }

    /// A pool with what the capabilities make available: a class with a
    /// static and an instance method, an opaque class, a function taking a
    /// callback over it, one returning a function value, and a union of a
    /// list and a tuple.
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
                instance_methods: vec![method(
                    "bump",
                    vec![arg("by", Ty::Int, None, false)],
                    counter(),
                )],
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
                vec![
                    arg("f", callback.clone(), None, false),
                    arg("x", Ty::Int, None, false),
                ],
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
                    false,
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
        // A static method: a class field with a body.
        assert!(
            root.contains("  static zero_sync = (($opts?: any) => { const $b = $rt.controls($opts, [], \"user.Counter.zero\"); return $rt.callSyncDecode("),
            "{root}"
        );
        // An instance method sends `this` as `self`.
        assert!(
            root.contains("  bump_sync = ((a0: any, $opts?: any) => {"),
            "{root}"
        );
        assert!(
            root.contains("(this, a0), $b, \"user.Counter.bump\""),
            "{root}"
        );
        // Async: the runtime decodes (a late result of a call given up too).
        assert!(root.contains("return await $rt.callAsync("), "{root}");
        assert!(
            !root.contains("defineInstanceFunction(\"user.Counter.bump\""),
            "{root}"
        );
    }

    #[test]
    fn handles_function_types_and_unions_have_codecs() {
        let sdk = generate(&calls_pool());
        let codecs = file(&sdk, "_baml_codecs.ts");
        // An opaque class's value is a handle owned by an object of its class.
        assert!(codecs.contains("handleObj(H0, r.u64())"), "{codecs}");
        assert!(
            codecs.contains("registry.handleClass.set(d.id, H0);"),
            "{codecs}"
        );
        // A callback over it: a JS function or a function value, with the
        // function type's writers (the handle is self-described: tag 10).
        assert!(codecs.contains("encFn(a0, w, F0);"), "{codecs}");
        assert!(codecs.contains("const F0 = fnSpec([\"arg0\", \"arg1\"], fr0, false, fa0, \"fn(class:Tok,int)->int!null\", [[\"apply\", 0], [\"make_fn\", -1]]);"), "{codecs}");
        assert!(codecs.contains("closure(F0, r.u64())"), "{codecs}");
        // A tuple member takes an array before a list member (today's JS rule).
        let lt = &codecs[codecs
            .find("// list(int) | tuple(int,int)")
            .expect("lt union")..];
        let tuple = lt.find("v.length === 2").expect("tuple test");
        let list = lt.find("Array.isArray(v)) {").expect("list test");
        assert!(tuple < list, "{lt}");
    }

    #[test]
    fn default_back_end_is_untouched() {
        let files =
            crate::sdkgen_typescript::to_source_code(&pool(), b"", NamingConvention::PreserveCase);
        assert!(!files.contains_key(std::path::Path::new("_baml_native.ts")));
        let root = &files[std::path::Path::new("index.ts")];
        assert!(root.contains("export const birthday_sync = defineFunction(\"user.birthday\""));
        assert!(root.contains("from \"@boundaryml/baml-bridge\";"));
    }

    #[test]
    fn bridge_imports_move_to_the_package_runtime() {
        let text = "import { defineFunction } from \"@boundaryml/baml-bridge\";\nexport { X } from '@boundaryml/baml-bridge';\n";
        assert_eq!(
            relocate_runtime_imports(text, "@boundaryml/baml-bridge", 2),
            "import { defineFunction } from \"../../_baml_native.js\";\nexport { X } from \"../../_baml_native.js\";\n"
        );
    }
}
