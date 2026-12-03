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
use baml_sdkgen_types::{DTy, NClass, NTy, Name, NativePlan, Symbol, SymbolPool, describe_name};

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
    class_index: HashMap<Name, usize>,
    enum_index: HashMap<Name, usize>,
    /// FQN of every function and method → whether it is the project's own.
    local: HashMap<String, bool>,
    /// Classes whose generated class has instance methods (set up by its
    /// constructor, so decoding must run it).
    with_instance_methods: std::collections::HashSet<Name>,
}

impl NativeCtx {
    pub(crate) fn build(pool: &SymbolPool) -> Self {
        let plan = NativePlan::build(pool);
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
        let mut keys: Vec<&Name> = pool.keys().collect();
        keys.sort();
        for name in keys {
            let fqn = name.to_string();
            if let Ok(f) = plan.function(&fqn) {
                function_index.insert(fqn.clone(), functions.len());
                functions.push((fqn, describe_name(name), f.params.len()));
            }
        }
        let class_index = plan
            .classes
            .iter()
            .enumerate()
            .map(|(i, c)| (c.name.clone(), i))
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

/// Root-module lines of the native back end, in place of the engine start.
pub(crate) fn root_preamble() -> &'static str {
    "import \"./_baml_codecs.js\";\n\
     // The library loads on the first call: from `initNative({ path })` when\n\
     // called first, else from $BAML_NATIVE_LIBRARY, else from\n\
     // `baml_program.<so|dylib|dll>` next to this file.\n\
     export { initNative } from \"./_baml_native.js\";\n"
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
    let mut params: Vec<String> = (0..required).map(|i| format!("a{i}: any")).collect();
    params.push("$opts?: any".to_string());
    let mut args: Vec<String> = (0..required).map(|i| format!("a{i}")).collect();
    for name in &f.param_names[required..] {
        args.push(format!("$opts?.[{}]", ts_string(name)));
    }
    let fqn = ts_string(&f.baml_fqn);
    let args = args.join(", ");
    let params = params.join(", ");
    // Option keys the function does not declare are an error, as on the
    // default back end.
    let keys: Vec<String> = f.param_names[required..]
        .iter()
        .map(|n| ts_string(n))
        .collect();
    let check = format!(
        "$opts && $rt.checkOptions($opts, [{}], {fqn});",
        keys.join(", ")
    );
    Some(match f.mode {
        SyncAsync::Sync => format!(
            "(({params}) => {{ {check} return $c.r{fi}($rt.callSync({fi}, $c.a{fi}({args}), $opts?.$baml, {fqn})); }}) as {sig}"
        ),
        SyncAsync::Async => format!(
            "(async ({params}) => {{ {check} return $c.r{fi}(await $rt.callAsync({fi}, $c.a{fi}({args}), $opts?.$baml, {fqn})); }}) as {sig}"
        ),
    })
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
        "// Encoders and decoders for this program's types, written against the byte\n\
         // format of the native library (`bex2_boundary/README.md`). Type ids,\n\
         // function ids and union member orders belong to one build of the library,\n\
         // so they are looked up when it loads (`bindClasses`, `bindUnions`), never\n\
         // written here.\n\n\
         import { Reader, Writer, badArgument, decAny, encAny, registry, unknownOrder } from \"./_baml_rt.js\";\n\
         import { ensure, registerCodecs, type State } from \"./_baml_native.js\";\n",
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
         /** Set when the library is loaded and the tables below are bound. */\n\
         let bound = false;\n\
         function prefix(tag: number, id: number): Uint8Array {\n  const b = new Uint8Array(5);\n  b[0] = tag;\n  new DataView(b.buffer).setUint32(1, id, true);\n  return b;\n}\n\
         function index(m: Map<unknown, number>, v: unknown, what: string): number {\n  const i = m.get(v);\n  if (i === undefined) throw new TypeError(`${String(v)} is not a variant of ${what}`);\n  return i;\n}\n\
         function listed(p: Uint8Array | null, what: string): Uint8Array {\n  if (p === null) throw new TypeError(`${what} cannot cross self-described: the library does not list it`);\n  return p;\n}\n\
         function tupleOf(t: unknown, n: number): any[] {\n  if (!Array.isArray(t) || t.length !== n) throw new TypeError(`expected a tuple of ${n}`);\n  return t;\n}\n\
         function hasKeys(v: any, keys: string[]): boolean {\n  if (v === null || typeof v !== \"object\" || Object.getPrototypeOf(v) !== Object.prototype) return false;\n  for (const k of keys) if (v[k] === undefined) return false;\n  return true;\n}\n\
         function missing(field: string): never {\n  throw new TypeError(`requires field \\`${field}\\``);\n}\n\
         function plainObject(m: unknown): Record<string, unknown> {\n  if (m === null || typeof m !== \"object\" || Array.isArray(m)) throw new TypeError(\"expected a map (a plain object)\");\n  return m as Record<string, unknown>;\n}\n\n",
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
    out.push_str("];\n\n/** FQN -> why the native library cannot run it. */\nexport const WHY: Readonly<Record<string, string>> = {\n");
    for (fqn, reason) in plan.unsupported() {
        writeln!(out, "  {}: {},", ts_string(fqn), ts_string(reason)).unwrap();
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
    }
    for (i, e) in plan.enums.iter().enumerate() {
        writeln!(out, "let E{i}_V: readonly any[] = []; // {}", e.name).unwrap();
        writeln!(
            out,
            "let E{i}_B = new Map<unknown, number>();\nlet P_e{i}: Uint8Array | null = null;"
        )
        .unwrap();
    }
    out.push_str("\nfunction bindClasses(st: State, byName: Map<string, any>): void {\n  bound = true;\n  let t: number | null;\n");
    for (i, c) in plan.classes.iter().enumerate() {
        let Some((leaf, tc)) = classes.get(&c.name) else {
            continue;
        };
        let qn = ts_string(&describe_name(&c.name));
        let fields: Vec<String> = c.fields.iter().map(|(n, _)| ts_string(n)).collect();
        writeln!(
            out,
            "  C{i} = {}[{}];\n  t = st.checkClass(byName, {qn}, [{}]);\n  if (t !== null) {{\n    P_c{i} = prefix(10, t);\n    registry.sdClass.set(C{i}, [P_c{i}, e_c{i}]);\n    registry.classDec.set(t, d_c{i});\n    registry.classQn.set(C{i}, {qn});\n  }}",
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
    out.push_str("}\n\n");

    let mut g = Gen {
        ctx,
        out: String::new(),
        n: 0,
    };
    for (i, c) in plan.classes.iter().enumerate() {
        g.class_codec(i, c);
    }
    for i in 0..plan.unions.len() {
        g.union_encoder(i);
    }
    let mut occurrences: BTreeMap<usize, Vec<DTy>> = BTreeMap::new();
    for shapes in plan.class_fields.values() {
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
    writeln!(
        g.out,
        "\nconst UNION_OCCURRENCES = {};\nconst U: ((r: Reader) => any)[][] = new Array(UNION_OCCURRENCES);\n\nfunction bindUnions(perms: (number[] | null)[]): void {{",
        plan.union_occurrences
    )
    .unwrap();
    for (id, members) in &occurrences {
        let fns: Vec<String> = (0..members.len()).map(|j| format!("u{id}_{j}")).collect();
        writeln!(
            g.out,
            "  U[{id}] = perms[{id}] === null ? unknownOrder({id}) : perms[{id}]!.map((k) => [{}][k]);",
            fns.join(", ")
        )
        .unwrap();
    }
    g.out.push_str("}\n\n");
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
        "const SITES = {};\nconst SHAPES = {};\n\nregisterCodecs({{ FUNCS, FUNC_ARITY, WHY, SITES, SHAPES, UNION_OCCURRENCES, bindClasses, bindUnions }});",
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
        DTy::Union { id, members } => {
            out.insert(*id, members.clone());
            for m in members {
                collect_occurrences(m, out);
            }
        }
    }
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

    fn class_idx(&self, n: &Name) -> usize {
        self.ctx.class_index[n]
    }

    fn enum_idx(&self, n: &Name) -> usize {
        self.ctx.enum_index[n]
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
        for (n, t) in &c.fields {
            let field = ts_string(n);
            if matches!(t, NTy::Optional(_) | NTy::Null | NTy::Literal(_) | NTy::Any) {
                self.enc(t, &format!("v[{field}]"), 1);
            } else {
                let x = self.var("f");
                self.line(1, &format!("const {x} = v[{field}];"));
                self.line(1, &format!("if ({x} === undefined) missing({field});"));
                self.enc(t, &x, 1);
            }
        }
        self.out.push_str("}\n");
        self.n = 0;
        writeln!(self.out, "function d_c{i}(r: Reader): any {{").unwrap();
        let shapes = self.ctx.plan.class_fields[&c.name].clone();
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
            self.line(1, &format!("return new C{i}({{ {} }});", init.join(", ")));
        } else {
            // Built without the constructor (`Object.assign(this, init)`):
            // the fields are set in declaration order on an object of the
            // class.
            self.line(1, &format!("const o = Object.create(C{i}.prototype);"));
            for ((n, _), v) in c.fields.iter().zip(&vals) {
                self.line(1, &format!("o[{}] = {v};", ts_string(n)));
            }
            self.line(1, "return o;");
        }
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
            NTy::Null | NTy::Literal(_) => {}
            NTy::Class(n) => {
                let i = self.class_idx(n);
                self.line(ind, &format!("e_c{i}({expr}, w);"));
            }
            NTy::Enum(n) => {
                let i = self.enum_idx(n);
                let what = ts_string(&n.to_string());
                self.line(ind, &format!("w.u32(index(E{i}_B, {expr}, {what}));"));
            }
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
                        "if (!Array.isArray({l})) throw new TypeError(\"expected an array\");"
                    ),
                );
                self.line(ind, &format!("w.u32({l}.length);"));
                self.line(ind, &format!("for (const {e} of {l}) {{"));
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
        }
    }

    fn sd(&mut self, t: &NTy, expr: &str, ind: usize) {
        match t {
            NTy::Null => self.line(ind, "w.u8(0);"),
            NTy::Bool => self.line(ind, &format!("w.u8(1); w.bool({expr});")),
            NTy::Int => self.line(ind, &format!("w.u8(2); w.i64({expr});")),
            NTy::Float => self.line(ind, &format!("w.u8(3); w.f64({expr});")),
            NTy::String => self.line(ind, &format!("w.u8(4); w.str({expr});")),
            NTy::Bytes => self.line(ind, &format!("w.u8(5); w.bytesValue({expr});")),
            NTy::Bigint => self.line(ind, &format!("w.u8(6); w.bigint({expr});")),
            NTy::Literal(lit) => {
                let base = match lit {
                    Literal::Int(_) => NTy::Int,
                    Literal::Bigint(_) => NTy::Bigint,
                    Literal::Float(_) => NTy::Float,
                    Literal::String(_) => NTy::String,
                    Literal::Bool(_) => NTy::Bool,
                };
                self.sd(&base, expr, ind);
            }
            NTy::Class(n) => {
                let i = self.class_idx(n);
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
                self.line(ind, &format!("const {l} = {expr} as any[];"));
                self.line(ind, &format!("w.u8(7); w.u32({l}.length);"));
                self.line(ind, &format!("for (const {e} of {l}) {{"));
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
        }
    }

    /// The host-side test that `v` is a value of member shape `t` (see the
    /// Python back end: an exact pass, then a widening one).
    fn test(&self, t: &NTy, exact: bool, v: &str, deep: bool) -> Option<String> {
        Some(match t {
            NTy::Null => format!("({v} === null || {v} === undefined)"),
            NTy::Bool => format!("typeof {v} === \"boolean\""),
            NTy::Int => format!("(typeof {v} === \"number\" && Number.isInteger({v}))"),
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
            NTy::Literal(lit) => format!("{v} === {}", ts_literal(lit)),
            NTy::Bytes => format!("{v} instanceof Uint8Array"),
            NTy::Class(n) => {
                let i = self.class_idx(n);
                if exact {
                    format!("({v} !== null && {v} !== undefined && {v}.constructor === C{i})")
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
                    "({v} !== null && typeof {v} === \"object\" && !Array.isArray({v}) && !({v} instanceof Uint8Array) && Object.getPrototypeOf({v}) === Object.prototype)"
                );
                match self.test(val, exact, &x, false) {
                    Some(t) if deep => {
                        format!("({base} && Object.values({v}).every(({x}: any) => {t}))")
                    }
                    _ => base,
                }
            }
            NTy::Tuple(items) => format!("(Array.isArray({v}) && {v}.length === {})", items.len()),
            NTy::Union(_) => return None,
            NTy::Any => "true".into(),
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
                self.line(1, &format!("if ({test}) {{"));
                self.sd(m, "v", 2);
                self.line(2, "return;");
                self.line(1, "}");
            }
        }
        self.line(
            1,
            &format!(
                "throw new TypeError(`${{String(v)}} is not a member of {}`);",
                keys.join(" | ").replace('`', "'").replace("${", "$ {")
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
                NTy::Bigint => self.bind(ind, "r.bigint()"),
                NTy::Null => "null".into(),
                NTy::Literal(lit) => ts_literal(lit),
                NTy::Class(n) => {
                    let i = self.class_idx(n);
                    let v = self.var("c");
                    self.line(ind, &format!("const {v} = d_c{i}(r);"));
                    v
                }
                NTy::Enum(n) => {
                    let i = self.enum_idx(n);
                    self.bind(ind, &format!("E{i}_V[r.u32()]"))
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
                self.line(ind, &format!("const {v}: Record<string, any> = {{}};"));
                self.line(ind, &format!("for (let {j} = 0; {j} < {c}; {j}++) {{"));
                let kx = self.dec(k, ind + 1);
                let kv = self.var("k");
                self.line(ind + 1, &format!("const {kv} = {kx};"));
                let vx = self.dec(val, ind + 1);
                self.line(ind + 1, &format!("{v}[{kv}] = {vx};"));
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
                self.line(ind, &format!("const {v} = U[{id}][r.u32()](r);"));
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
        // The tables (enum indexes, type ids) are bound when the library
        // loads, and the arguments are encoded before the call loads it.
        self.line(1, "if (!bound) ensure();");
        self.line(1, "const w = W.reset();");
        if !f.params.is_empty() {
            self.line(1, "try {");
            for (i, t) in f.params.iter().enumerate() {
                self.line(2, &format!("if (a{i} === undefined) w.u8(0);"));
                self.line(2, "else {");
                self.line(3, "w.u8(1);");
                self.enc(t, &format!("a{i}"), 3);
                self.line(2, "}");
            }
            self.line(1, "} catch (e) {");
            self.line(2, &format!("throw badArgument({}, e);", ts_string(fqn)));
            self.line(1, "}");
        }
        self.line(1, "return w.bytes();");
        self.out.push_str("}\n");
        self.n = 0;
        let ret = self.ctx.plan.returns[fqn].clone();
        writeln!(self.out, "export function r{fi}(r: Reader): any {{").unwrap();
        let v = self.dec(&ret, 1);
        self.line(1, &format!("return {v};"));
        self.out.push_str("}\n\n");
    }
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
            "export const birthday_sync = ((a0: any, $opts?: any) => { $opts && $rt.checkOptions($opts, [], \"user.birthday\"); return $c.r0($rt.callSync(0, $c.a0(a0), $opts?.$baml, \"user.birthday\")); }) as (p: Person, $opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Person;"
        ), "{root}");
        // Optional arguments come from the options object; undefined omits.
        assert!(root.contains("$c.a1(a0, $opts?.[\"opt\"])"));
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
            "function e_c0(v: any, w: Writer): void { // user.Person\n  const f1 = v[\"name\"];\n  if (f1 === undefined) missing(\"name\");\n  w.str(f1);\n"
        ), "{codecs}");
        assert!(codecs.contains(
            "  const o = Object.create(C0.prototype);\n  o[\"name\"] = v1;\n  o[\"age\"] = v2;\n  o[\"nick\"] = o3;\n  return o;\n"
        ), "{codecs}");
        assert!(codecs.contains("registerCodecs({ FUNCS, FUNC_ARITY, WHY, SITES, SHAPES, UNION_OCCURRENCES, bindClasses, bindUnions });"));
    }

    #[test]
    fn union_is_written_self_described_and_read_per_occurrence() {
        let sdk = generate(&pool());
        let codecs = file(&sdk, "_baml_codecs.ts");
        assert!(codecs.contains(
            "function s_u0(v: any, w: Writer): void { // int | string\n  if ((typeof v === \"number\" && Number.isInteger(v))) {\n    w.u8(2); w.i64(v);\n"
        ), "{codecs}");
        assert!(codecs.contains("const u1 = U[0][r.u32()](r);"));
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
