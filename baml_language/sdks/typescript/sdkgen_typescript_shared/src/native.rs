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
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
};

use baml_base::Literal;
use baml_sdkgen_types::{
    NClass, NFn, NThrows, NTy, Name, NativePlan, Symbol, SymbolPool, describe_name,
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
    /// FQNs of the methods of interface implementations (any package): the
    /// runtime gives their own reason when one cannot run.
    exported: std::collections::HashSet<String>,
    /// Classes whose generated class has instance methods (set up by its
    /// constructor, so decoding must run it).
    with_instance_methods: std::collections::HashSet<Name>,
    /// Every function type a supported function takes or returns whole,
    /// and every site of it (describe name, parameter index or `None` for
    /// the result).
    fn_specs: Vec<NFn>,
    fn_sites: Vec<Vec<(String, Option<usize>)>>,
    /// What the generated module calls each class, enum, handle class,
    /// union, function type and function.
    names: Names,
    /// The per-type codecs the generated module defines beyond classes,
    /// handles and unions: their names by type, and those still to be
    /// written. Also every module-level name taken so far.
    codecs: RefCell<TypeCodecs>,
}

/// Readable names, from the BAML names (the rules of the Python back end).
/// A class `Person` of the project is `Person` (the host class, bound at
/// load), `Person_tag` (its self-describing prefix), `e_Person` /
/// `d_Person` (its codecs), and `Person_types` for an instance of a generic
/// class (`Box_int`); an enum `Color` is `Color_variants`, `Color_index`,
/// `Color_tag`; a handle class `Counter`, `Counter_tag`, `e_Counter`,
/// `d_Counter`; a union encoder names its members (`e_union_int_string`), a
/// function type its signature (`fn_int_to_string`), a function's call its
/// BAML name (`call_birthday`, `call_Counter_bump`). The conflict rule: an
/// item of another package, or whose short name another one shares, takes
/// its qualified name (`baml_errors_HostCallable`); a name already taken (a
/// fixed name of the module, a JavaScript keyword or global, an earlier
/// item) moves to the next candidate (the qualified name, then the one with
/// its package), and a number is appended only when no name is left.
#[derive(Default)]
struct Names {
    /// Per class of the plan (an instance of a generic class included).
    class: Vec<String>,
    enums: Vec<String>,
    handle: Vec<String>,
    /// Per union of the plan: its self-describing encoder.
    union: Vec<String>,
    /// Per function type: the base of its `fnSpec` and writers.
    func: Vec<String>,
    /// Per supported function: its call (`functionSpec`).
    call: Vec<String>,
}

/// The names one class, enum, handle class, function type or function
/// defines, `@` standing for its base.
const CLASS_KINDS: &[&str] = &["@", "@_tag", "e_@", "d_@", "@_types"];
const ENUM_KINDS: &[&str] = &["@_variants", "@_index", "@_tag"];
const HANDLE_KINDS: &[&str] = &["@", "@_tag", "e_@", "d_@"];
const FN_KINDS: &[&str] = &["@", "@_result", "@_throws", "@_args"];
const CALL_KINDS: &[&str] = &["@", "@_async"];

/// JavaScript's reserved words and the globals the generated code (or a
/// reader) relies on: neither a module-level name nor a temporary takes
/// one.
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

/// The fixed parameters and locals of the generated codecs and of
/// `bindClasses`: a temporary never takes one, nor does a module-level
/// name (`bindClasses` assigns module-level names next to its locals).
const CODEC_LOCALS: &[&str] = &[
    "v", "w", "r", "i", "e", "o", "xs", "first", "start", "t", "d", "st", "byName", "k",
];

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
    Dec(NTy),
}

/// Names `_baml_codecs.ts` imports or defines besides its per-type codecs:
/// a generated codec never takes one.
const CODECS_MODULE_NAMES: &[&str] = &[
    "ArgError",
    "Reader",
    "Writer",
    "badArgument",
    "checkJson",
    "decAny",
    "describeValue",
    "encAny",
    "own",
    "registry",
    "beginArgs",
    "abortArgs",
    "atField",
    "atIndex",
    "atEntry",
    "whereText",
    "tupleValue",
    "e_int",
    "e_float",
    "e_bool",
    "e_str",
    "e_bytes",
    "e_bigint",
    "d_int",
    "d_float",
    "d_bool",
    "d_str",
    "d_bytes",
    "d_bigint",
    "d_null",
    "prepare",
    "registerCodecs",
    "State",
    "fnSpec",
    "encFn",
    "closure",
    "handleObj",
    "handleOf",
    "hostValueBytes",
    "hostValueOf",
    "HostValue",
    "functionSpec",
    "OK",
    "prefix",
    "variantIndex",
    "listed",
    "tupleOf",
    "hasKeys",
    "objectOf",
    "onlyKeys",
    "missing",
    "plainObject",
    "setKey",
    "FUNCS",
    "FUNC_ARITY",
    "WHY",
    "GENERIC",
    "SHAPES",
    "bindClasses",
];

/// The function types inside `t` (not `t` itself when `whole`), through
/// containers, unions and class fields.
fn nested_functions(
    plan: &NativePlan,
    t: &NTy,
    whole: bool,
    out: &mut Vec<NFn>,
    seen: &mut std::collections::HashSet<(Name, Vec<NTy>)>,
) {
    match t {
        NTy::Function(sig) => {
            if !whole && !out.contains(sig) {
                out.push((**sig).clone());
            }
        }
        NTy::Optional(inner) | NTy::List(inner) => nested_functions(plan, inner, false, out, seen),
        NTy::Map(k, v) => {
            nested_functions(plan, k, false, out, seen);
            nested_functions(plan, v, false, out, seen);
        }
        NTy::Tuple(items) => {
            for item in items {
                nested_functions(plan, item, false, out, seen);
            }
        }
        NTy::Union(i) => {
            for m in &plan.unions[*i].members {
                nested_functions(plan, m, false, out, seen);
            }
        }
        NTy::Class(n, args) if seen.insert((n.clone(), args.clone())) => {
            if let Some(c) = plan.class(n, args) {
                for (_, f) in &c.fields {
                    nested_functions(plan, f, false, out, seen);
                }
            }
        }
        _ => {}
    }
}

impl NativeCtx {
    pub(crate) fn build(pool: &SymbolPool, exported: &[baml_sdkgen_types::ExportedMethod]) -> Self {
        // TypeScript implements everything the library has. Python does too;
        // the switch is per generator, so each says what its runtime handles.
        let plan =
            NativePlan::build_with_exports(pool, baml_sdkgen_types::NativeCaps::ALL, exported);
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
        // Every function type a supported function takes or returns whole,
        // with every site of it: the runtime binds it to the describe type
        // at the first site the library exports, where union members are in
        // the order the library indexes them (a key sorts them).
        let mut fn_specs: Vec<NFn> = Vec::new();
        let mut fn_sites: Vec<Vec<(String, Option<usize>)>> = Vec::new();
        for (fqn, dname, _) in &functions {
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
        // Function types inside other values (a class field, a list element,
        // an optional): no site of their own; the runtime binds each to the
        // first describe type with its key.
        let mut nested = Vec::new();
        for (fqn, _, _) in &functions {
            let f = plan.function(fqn).expect("supported");
            for t in f.params.iter().map(|(_, t)| t).chain([&f.ret]) {
                nested_functions(
                    &plan,
                    t,
                    true,
                    &mut nested,
                    &mut std::collections::HashSet::new(),
                );
            }
        }
        for c in &plan.classes {
            for (_, f) in &c.fields {
                nested_functions(
                    &plan,
                    f,
                    false,
                    &mut nested,
                    &mut std::collections::HashSet::new(),
                );
            }
        }
        for u in &plan.unions {
            for m in &u.members {
                nested_functions(
                    &plan,
                    m,
                    false,
                    &mut nested,
                    &mut std::collections::HashSet::new(),
                );
            }
        }
        for sig in nested {
            if !fn_specs.contains(&sig) {
                fn_specs.push(sig);
                fn_sites.push(Vec::new());
            }
        }
        let ctx = Self {
            plan,
            function_index,
            functions,
            class_index,
            enum_index,
            local,
            exported: exported_fqns,
            with_instance_methods,
            fn_specs,
            fn_sites,
            names: Names::default(),
            codecs: RefCell::new(TypeCodecs {
                taken: CODECS_MODULE_NAMES
                    .iter()
                    .chain(JS_RESERVED_AND_GLOBALS)
                    .chain(CODEC_LOCALS)
                    .map(|n| (*n).to_string())
                    .collect(),
                ..TypeCodecs::default()
            }),
        };
        let mut ctx = ctx;
        ctx.name_items();
        // Every type at a function boundary, named once, in function order;
        // then every union a decoder meets.
        for (fqn, _, _) in &ctx.functions {
            let f = ctx.plan.function(fqn).expect("supported").clone();
            for (_, t) in &f.params {
                ctx.enc_of(t);
            }
            ctx.dec_of(&f.ret);
        }
        let shapes: Vec<NTy> = ctx
            .plan
            .functions
            .values()
            .filter_map(|r| r.as_ref().ok().map(|f| f.ret.clone()))
            .chain(
                ctx.plan
                    .classes
                    .iter()
                    .flat_map(|c| c.fields.iter().map(|(_, t)| t.clone())),
            )
            .collect();
        let mut seen_unions = HashSet::new();
        for t in &shapes {
            ctx.name_unions(t, &mut seen_unions);
        }
        ctx
    }

    /// Registers the decoder of every union in `t`.
    fn name_unions(&self, t: &NTy, seen: &mut HashSet<usize>) {
        match t {
            NTy::Optional(inner) | NTy::List(inner) => self.name_unions(inner, seen),
            NTy::Map(k, v) => {
                self.name_unions(k, seen);
                self.name_unions(v, seen);
            }
            NTy::Tuple(items) => {
                for item in items {
                    self.name_unions(item, seen);
                }
            }
            NTy::Union(i) => {
                self.dec_of(t);
                if seen.insert(*i) {
                    for m in &self.plan.unions[*i].members {
                        self.name_unions(m, seen);
                    }
                }
            }
            _ => {}
        }
    }

    /// Names each class, enum, handle class, union, function type and
    /// function (see `Names`), in that order: the earlier kinds get the
    /// plainer names.
    fn name_items(&mut self) {
        let plan = &self.plan;
        let mut short: HashMap<String, HashSet<&Name>> = HashMap::new();
        for n in plan
            .classes
            .iter()
            .map(|c| &c.name)
            .chain(plan.enums.iter().map(|e| &e.name))
            .chain(&plan.handles)
        {
            short.entry(n.name().to_string()).or_default().insert(n);
        }
        // The short name of the project's own item no other item shares,
        // else the qualified one, else the one with its package.
        let candidates = |n: &Name| -> Vec<String> {
            let mut c = Vec::new();
            if n.is_local() && short[&n.name().to_string()].len() == 1 {
                c.push(ident_part(n.name()));
            }
            for q in [describe_name(n), n.render_dotted(false)] {
                let q = ident_part(&q);
                if !c.contains(&q) {
                    c.push(q);
                }
            }
            c
        };
        let mut names = Names {
            class: vec![String::new(); plan.classes.len()],
            ..Names::default()
        };
        let mut taken = std::mem::take(&mut self.codecs.borrow_mut().taken);
        for (i, c) in plan.classes.iter().enumerate() {
            if c.args.is_empty() {
                names.class[i] = take(&mut taken, &candidates(&c.name), CLASS_KINDS);
            }
        }
        names.enums = plan
            .enums
            .iter()
            .map(|e| take(&mut taken, &candidates(&e.name), ENUM_KINDS))
            .collect();
        names.handle = plan
            .handles
            .iter()
            .map(|h| take(&mut taken, &candidates(h), HANDLE_KINDS))
            .collect();
        // An instance of a generic class: the class's name and its
        // arguments (`Box_int`).
        for (i, c) in plan.classes.iter().enumerate() {
            if !c.args.is_empty() {
                let args: Vec<String> = c
                    .args
                    .iter()
                    .map(|a| names.ty_ident(plan, &self.class_index, &self.enum_index, a))
                    .collect();
                let cands: Vec<String> = candidates(&c.name)
                    .into_iter()
                    .map(|b| format!("{b}_{}", args.join("_")))
                    .collect();
                names.class[i] = take(&mut taken, &cands, CLASS_KINDS);
            }
        }
        names.union = (0..plan.unions.len())
            .map(|i| {
                let base = format!(
                    "e_{}",
                    names.ty_ident(plan, &self.class_index, &self.enum_index, &NTy::Union(i))
                );
                take(&mut taken, &[base], &["@"])
            })
            .collect();
        names.func = self
            .fn_specs
            .iter()
            .map(|sig| {
                let id = |t: &NTy| names.ty_ident(plan, &self.class_index, &self.enum_index, t);
                let base = id(&NTy::Function(Box::new(sig.clone())));
                // Two function types with one signature differ in what
                // they throw, or in their parameters' names.
                let throws = match &sig.throws {
                    NThrows::Undeclared => None,
                    NThrows::Never => Some("throws_never".to_string()),
                    NThrows::Ty(t) => Some(format!("throws_{}", id(t))),
                };
                let named: Vec<String> = sig
                    .params
                    .iter()
                    .filter_map(|(n, _)| n.as_deref().map(ident_part))
                    .collect();
                let named = (!named.is_empty()).then(|| format!("named_{}", named.join("_")));
                let mut cands = vec![base.clone()];
                cands.extend(throws.iter().map(|t| format!("{base}_{t}")));
                cands.extend(named.iter().map(|n| format!("{base}_{n}")));
                if let (Some(t), Some(n)) = (&throws, &named) {
                    cands.push(format!("{base}_{t}_{n}"));
                }
                take(&mut taken, &cands, FN_KINDS)
            })
            .collect();
        names.call = self
            .functions
            .iter()
            .map(|(_, dname, _)| {
                take(
                    &mut taken,
                    &[format!("call_{}", ident_part(dname))],
                    CALL_KINDS,
                )
            })
            .collect();
        self.names = names;
        self.codecs.borrow_mut().taken = taken;
    }

    /// The generated module's encoder of type `t` (typed form).
    pub(crate) fn enc_of(&self, t: &NTy) -> String {
        match t {
            NTy::Int => "e_int".into(),
            NTy::Float => "e_float".into(),
            NTy::Bool => "e_bool".into(),
            NTy::String => "e_str".into(),
            NTy::Bytes => "e_bytes".into(),
            NTy::Bigint => "e_bigint".into(),
            NTy::Any => "encAny".into(),
            NTy::Class(n, a) => format!("e_{}", self.class_name(n, a)),
            NTy::Handle(n) => format!("e_{}", self.handle_name(n)),
            NTy::Union(i) => self.names.union[*i].clone(),
            _ => self.codec_name(
                "e_",
                format!("{t:?}"),
                &self.ty_ident(t),
                Codec::Enc(t.clone()),
            ),
        }
    }

    /// The generated module's decoder of shape `t` (`(r) => value`).
    pub(crate) fn dec_of(&self, t: &NTy) -> String {
        match t {
            NTy::Int => "d_int".into(),
            NTy::Float => "d_float".into(),
            NTy::Bool => "d_bool".into(),
            NTy::String => "d_str".into(),
            NTy::Bytes => "d_bytes".into(),
            NTy::Bigint | NTy::BigintLit(_) => "d_bigint".into(),
            NTy::Null => "d_null".into(),
            NTy::Any => "decAny".into(),
            NTy::Class(n, a) => format!("d_{}", self.class_name(n, a)),
            NTy::Handle(n) => format!("d_{}", self.handle_name(n)),
            _ => self.codec_name(
                "d_",
                format!("{t:?}"),
                &self.ty_ident(t),
                Codec::Dec(t.clone()),
            ),
        }
    }

    /// The host class binding of class `n` with arguments `a`.
    fn class_name(&self, n: &Name, a: &[NTy]) -> &str {
        &self.names.class[self.class_index[&(n.clone(), a.to_vec())]]
    }

    fn enum_name(&self, n: &Name) -> &str {
        &self.names.enums[self.enum_index[n]]
    }

    fn handle_name(&self, n: &Name) -> &str {
        let i = self
            .plan
            .handles
            .iter()
            .position(|h| h == n)
            .expect("a handle class of the plan");
        &self.names.handle[i]
    }

    /// The function type `sig`'s base name.
    fn fn_name(&self, sig: &NFn) -> &str {
        let k = self
            .fn_specs
            .iter()
            .position(|s| s == sig)
            .expect("a function type of the plan");
        &self.names.func[k]
    }

    /// Type `t` as identifier characters, from the BAML names in it.
    fn ty_ident(&self, t: &NTy) -> String {
        match t {
            NTy::Function(sig) if self.fn_specs.contains(sig) => self.fn_name(sig).to_string(),
            _ => self
                .names
                .ty_ident(&self.plan, &self.class_index, &self.enum_index, t),
        }
    }

    /// The codec named for a type: `identity` tells types apart (union
    /// members in their order as written, which is part of the type here),
    /// `readable` gives the name.
    fn codec_name(&self, prefix: &str, identity: String, readable: &str, what: Codec) -> String {
        let enc = prefix == "e_";
        let mut c = self.codecs.borrow_mut();
        if let Some(n) = c.names.get(&(enc, identity.clone())) {
            return n.clone();
        }
        let name = take(&mut c.taken, &[format!("{prefix}{readable}")], &["@"]);
        c.names.insert((enc, identity), name.clone());
        c.pending.push((name.clone(), what));
        name
    }

    /// Whether `n` is a module-level name of the generated module.
    fn is_global(&self, n: &str) -> bool {
        self.codecs.borrow().taken.contains(n)
    }

    fn take_pending(&self) -> Option<(String, Codec)> {
        let mut c = self.codecs.borrow_mut();
        if c.pending.is_empty() {
            None
        } else {
            Some(c.pending.remove(0))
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
    "ReleasedHandleError",
    "TypeMismatchError",
    "FieldNotFoundError",
    "BamlCycleError",
    "NativeUnavailableError",
    // Not an error class: today's type token class (`BamlType.from(...)`),
    // which a native SDK's users import from the root (there is no bridge
    // package to import it from).
    "BamlType",
    // Bridge3 live handle surface.
    "abiInfo",
    "BamlRef",
    "InterfaceRef",
    "bamlType",
    "BamlWeakRef",
    "ListRef",
    "MapRef",
    "BytesRef",
    "StringRef",
    "BigIntRef",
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
        &ctx.names.call[fi],
        &f.baml_fqn,
        f.mode,
        &f.param_names[..required],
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
    let required: Vec<String> = m.required_args.iter().map(|a| a.name.clone()).collect();
    Some(native_body(
        &ctx.names.call[fi],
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
    // The parameters are typed by `sig` (an arrow function asserted to a
    // function type takes its parameter types from it). Reuse the signature
    // allocator so reserved words and collisions (e.g. `default` and
    // `default_`) get unique identifiers in both the arrow parameters and
    // forwarded arguments.
    let required_refs: Vec<&str> = required.iter().map(String::as_str).collect();
    let required = crate::leaf::safe_required_param_names(&required_refs, true);
    let mut params: Vec<String> = required.clone();
    params.push("$opts".to_string());
    let mut args: Vec<String> = Vec::new();
    if receiver {
        args.push("this".to_string());
    }
    args.extend(required.iter().cloned());
    // Own properties only: an option named `toString` must not read the
    // inherited function.
    for name in optional {
        args.push(format!("$rt.own($opts, {})", ts_string(name)));
    }
    let fqn = ts_string(baml_fqn);
    // More than two arguments travel as one array (see `functionSpec`).
    let args = if args.len() > 2 {
        format!("[{}]", args.join(", "))
    } else {
        args.join(", ")
    };
    let sep = if args.is_empty() { "" } else { ", " };
    let params = params.join(", ");
    // Option keys the function does not declare are an error, as on the
    // default back end.
    let keys: Vec<String> = optional.iter().map(|n| ts_string(n)).collect();
    // The options and their `$baml` controls are read and checked before the
    // arguments are encoded: once the bytes are written, no user code (a
    // getter that calls BAML) may run before they reach the library.
    let ctl = format!("$rt.controls($opts, [{}], {fqn})", keys.join(", "));
    // An async binding is an async function: a refused option or argument
    // is a rejected promise, as any other failure.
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

/// Renders `_baml_codecs.ts`.
pub(crate) fn render_codecs(
    ctx: &NativeCtx,
    bodies: &BTreeMap<LeafPath, LeafBody>,
    pool: &SymbolPool,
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
    // One namespace import per leaf that holds a class, enum, or emitted interface ref.
    let mut iface_leaves: Vec<(Name, LeafPath, String)> = Vec::new();
    for name in interface_tokens {
        if let Some(baml_sdkgen_types::Symbol::Interface(iface)) = pool.get(name)
            && iface.generic_params.is_empty()
            && iface.associated_types.is_empty()
        {
            iface_leaves.push((
                name.clone(),
                crate::routing::route(name),
                format!("{}Ref", name.name()),
            ));
        }
    }
    let mut modules: BTreeMap<LeafPath, String> = BTreeMap::new();
    let mut leaves: Vec<LeafPath> = classes
        .values()
        .map(|(l, _)| (*l).clone())
        .chain(enums.values().map(|(l, _)| (*l).clone()))
        .chain(iface_leaves.iter().map(|(_, l, _)| l.clone()))
        .collect();
    leaves.sort();
    leaves.dedup();
    // Named after the namespace they hold (`mod_root`, `mod_baml_errors`).
    {
        let mut taken = ctx.codecs.borrow_mut();
        for leaf in leaves {
            let base = if leaf.segments.is_empty() {
                "mod_root".to_string()
            } else {
                format!("mod_{}", ident_part(&leaf.segments.join("_")))
            };
            modules.insert(leaf, take(&mut taken.taken, &[base], &["@"]));
        }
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
         import { ArgError, Reader, Writer, badArgument, checkJson, decAny, describeValue, encAny, own, registry, beginArgs, abortArgs, atField, atIndex, atEntry, whereText, tupleValue, e_int, e_float, e_bool, e_str, e_bytes, e_bigint, d_int, d_float, d_bool, d_str, d_bytes, d_bigint, d_null } from \"./_baml_rt.js\";\n\
         import { prepare, registerCodecs, type State, fnSpec, encFn, closure, handleObj, handleOf, hostValueBytes, hostValueOf, HostValue, FutureRef, functionSpec } from \"./_baml_native.js\";\n",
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
         const OK: boolean[] = [];\n\
         function prefix(tag: number, id: number): Uint8Array {\n  const b = new Uint8Array(5);\n  b[0] = tag;\n  new DataView(b.buffer).setUint32(1, id, true);\n  return b;\n}\n\
         function variantIndex(m: Map<unknown, number>, v: unknown, what: string): number {\n  const i = m.get(v);\n  if (i === undefined) throw new ArgError(`${describeValue(v)} is not a variant of ${what}`);\n  return i;\n}\n\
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
        if ctx.local.get(fqn).copied().unwrap_or(false) || ctx.exported.contains(fqn) {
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

    // Bridge3 *Ref companion classes for all `Fields` classes (concrete & generic)
    // and non-generic interfaces.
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
                )
        })
        .map(|(name, (leaf, c))| {
            (
                describe_name(name),
                format!(
                    "{}[{}]",
                    module_of(leaf),
                    ts_string(&format!("{}Ref", c.name))
                ),
            )
        })
        .collect();
    for (name, leaf, ref_name) in &iface_leaves {
        ref_classes.push((
            describe_name(name),
            format!("{}[{}]", module_of(leaf), ts_string(ref_name)),
        ));
    }
    ref_classes.sort();
    out.push_str("const REF_CLASSES: Record<string, () => any> = {\n");
    for (d, getter) in &ref_classes {
        writeln!(out, "  {}: () => (({getter}) as any),", ts_string(d)).unwrap();
    }
    out.push_str("};\n\n");

    // Generated own instance-method field names for non-opaque classes, so
    // fallback encoding excludes them from layout checks and fallback decoding
    // constructs those classes to initialize bound methods.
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

    // Host classes and enums, bound when the library loads.
    let nm = &ctx.names;
    for (i, c) in plan.classes.iter().enumerate() {
        let me = &nm.class[i];
        writeln!(out, "let {me}: any = null; // {}", c.name).unwrap();
        writeln!(out, "let {me}_tag: Uint8Array | null = null;").unwrap();
        if !c.args.is_empty() {
            writeln!(out, "let {me}_types: any = undefined;").unwrap();
        }
    }
    for (i, e) in plan.enums.iter().enumerate() {
        let me = &nm.enums[i];
        writeln!(out, "let {me}_variants: readonly any[] = []; // {}", e.name).unwrap();
        writeln!(
            out,
            "let {me}_index = new Map<unknown, number>();\nlet {me}_tag: Uint8Array | null = null;"
        )
        .unwrap();
    }
    for (i, h) in plan.handles.iter().enumerate() {
        let me = &nm.handle[i];
        writeln!(
            out,
            "let {me}: any = null; // {h}\nlet {me}_tag: Uint8Array | null = null;"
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
        let me = &nm.handle[i];
        writeln!(
            out,
            "  {me} = {}[{}];\n  d = byName.get({});\n  if (d !== undefined && d.kind === \"opaque\") {{\n    {me}_tag = prefix(10, d.id);\n    registry.handleClass.set(d.id, {me});\n    registry.handleTid.set({me}, d.id);\n  }}",
            module_of(leaf),
            ts_string(&tc.name),
            ts_string(&describe_name(h)),
        )
        .unwrap();
        if ctx.with_instance_methods.contains(h) {
            writeln!(out, "  registry.handleWithMethods.add({me});").unwrap();
        }
    }
    for (i, c) in plan.classes.iter().enumerate() {
        let Some((leaf, tc)) = classes.get(&c.name) else {
            continue;
        };
        let me = &nm.class[i];
        let qn = ts_string(&describe_name(&c.name));
        let fields: Vec<String> = c.fields.iter().map(|(n, _)| ts_string(n)).collect();
        // An instance of a generic class is not registered for the
        // self-describing form: one type id stands for every instantiation.
        // We still verify its substituted field types against the library's
        // generic definition at link time before marking functions usable.
        let (check_args, register) = if c.args.is_empty() {
            (
                String::new(),
                format!(
                    "\n  if (t !== null) {{\n    {me}_tag = prefix(10, t);\n    registry.sdClass.set({me}, [{me}_tag, e_{me}]);\n    registry.classDec.set(t, d_{me});\n    registry.classQn.set({me}, {qn});\n  }}"
                ),
            )
        } else {
            let arg_keys: Vec<String> = c.args.iter().map(|a| ts_string(&a.key(plan))).collect();
            let field_keys: Vec<String> = c
                .fields
                .iter()
                .map(|(_, t)| ts_string(&t.key(plan)))
                .collect();
            (
                format!(", [{}], [{}]", arg_keys.join(", "), field_keys.join(", ")),
                String::new(),
            )
        };
        writeln!(
            out,
            "  {me} = {}[{}];\n  t = st.checkClass(byName, {qn}, [{}]{check_args});{register}",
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
        let me = &nm.enums[i];
        let qn = ts_string(&describe_name(&e.name));
        let variants: Vec<String> = e.variants.iter().map(|v| ts_string(v)).collect();
        writeln!(
            out,
            "  {me}_variants = Object.values({}[{}]);\n  {me}_index = new Map({me}_variants.map((v, k) => [v, k]));\n  t = st.checkEnum(byName, {qn}, [{}]);\n  if (t !== null) {{\n    {me}_tag = prefix(11, t);\n    registry.enumVals.set(t, {me}_variants);\n  }}",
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
        let tokens: Option<Vec<String>> = c.args.iter().map(|a| ts_type_token(ctx, a)).collect();
        if let Some(tokens) = tokens {
            let entries: Vec<String> = c
                .params
                .iter()
                .zip(&tokens)
                .map(|(p, t)| format!("{}: {t}", ts_string(p)))
                .collect();
            writeln!(
                out,
                "  {}_types = {{ {} }};",
                nm.class[i],
                entries.join(", ")
            )
            .unwrap();
        }
    }
    out.push_str("}\n\n");

    let mut g = Gen {
        ctx,
        out: String::new(),
        locals: HashSet::new(),
    };
    for (i, c) in plan.classes.iter().enumerate() {
        g.class_codec(i, c);
    }
    // Opaque classes: the handle, in the typed form.
    for (h, me) in plan.handles.iter().zip(&ctx.names.handle) {
        let what = ts_string(h.name());
        writeln!(
            g.out,
            "function e_{me}(v: any, w: Writer): void {{\n  w.u64(handleOf(v, {me}, {what}));\n}}\nfunction d_{me}(r: Reader): any {{\n  return handleObj({me}, r.u64());\n}}\n"
        )
        .unwrap();
    }
    for i in 0..plan.unions.len() {
        g.union_encoder(i);
    }
    // Function types: how a host function's result and thrown value are
    // written, and a function value's arguments (all self-describing).
    for (k, sig) in ctx.fn_specs.iter().enumerate() {
        g.fn_spec(k, sig);
    }
    // Per-type codecs: every type at a function boundary (and every union
    // a decoder meets), one encoder or decoder each, shared by every use.
    // A union's member numbers follow canonical Rule 9 wire order directly.
    while let Some((name, what)) = ctx.take_pending() {
        match what {
            Codec::Enc(t) => g.type_encoder(&name, &t),
            Codec::Dec(d) => g.type_decoder(&name, &d),
        }
    }
    // Each function's call (sync and async), from its types' codecs.
    for (fi, (fqn, _, _)) in ctx.functions.iter().enumerate() {
        g.function_spec(fi, fqn);
    }
    let shapes = ts_shapes_json(plan, |fqn| {
        ctx.function_index
            .get(fqn)
            .map(|&i| ctx.functions[i].1.clone())
    });
    out.push_str(&g.out);
    writeln!(
        out,
        "const SHAPES = {};\n\nregisterCodecs({{ FUNCS, FUNC_ARITY, WHY, GENERIC, SHAPES, OK, REF_CLASSES, bindClasses }});",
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

/// Structural key matching `State.ckey()` in `native_runtime.ts`, including
/// generic class arguments (`class:<qn><arg0,arg1>`) so signature checks reject
/// libraries whose generic instantiation differs from the SDK's.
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
        NTy::Optional(inner) => format!("opt({})", ts_shape_key(inner, plan)),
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

/// JSON shape table checked against `describe` when the library loads, using
/// [`ts_shape_key`] so generic class arguments participate in compatibility checks.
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

/// `x` as identifier characters: ASCII letters, digits and single
/// underscores (`baml.errors.HostCallable` → `baml_errors_HostCallable`).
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

/// The first base of `candidates` none of whose names (`kinds`, `@` for
/// the base) is taken, else the last candidate with the first number that
/// frees them all; its names are then taken.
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

impl Names {
    /// Type `t` as identifier characters: a class, enum or handle class by
    /// its name here (one not named yet by its own short name), the rest by
    /// their structure (`list_int`, `map_string_Person`, `union_int_string`,
    /// `fn_int_to_string`).
    fn ty_ident(
        &self,
        plan: &NativePlan,
        class_index: &HashMap<(Name, Vec<NTy>), usize>,
        enum_index: &HashMap<Name, usize>,
        t: &NTy,
    ) -> String {
        let id = |t: &NTy| self.ty_ident(plan, class_index, enum_index, t);
        let ids = |ts: &mut dyn Iterator<Item = &NTy>| ts.map(&id).collect::<Vec<_>>();
        match t {
            NTy::Int => "int".into(),
            NTy::Float => "float".into(),
            NTy::Bool => "bool".into(),
            NTy::String => "string".into(),
            NTy::Bytes => "bytes".into(),
            NTy::Bigint => "bigint".into(),
            NTy::Null => "null".into(),
            NTy::Any => "unknown".into(),
            NTy::HostValue => "host_value".into(),
            NTy::BigintLit(_) | NTy::Literal(_) => ident_part(&t.key(plan)),
            NTy::Class(n, a) => match class_index.get(&(n.clone(), a.clone())) {
                Some(&i) if !self.class.get(i).is_none_or(String::is_empty) => {
                    self.class[i].clone()
                }
                _ if a.is_empty() => ident_part(n.name()),
                _ => format!("{}_{}", ident_part(n.name()), ids(&mut a.iter()).join("_")),
            },
            NTy::Enum(n) => enum_index
                .get(n)
                .and_then(|&i| self.enums.get(i))
                .cloned()
                .unwrap_or_else(|| ident_part(n.name())),
            NTy::EnumLit(n, vals) => format!(
                "{}_{}",
                id(&NTy::Enum(n.clone())),
                vals.iter()
                    .map(|v| ident_part(v))
                    .collect::<Vec<_>>()
                    .join("_")
            ),
            NTy::Handle(n) => plan
                .handles
                .iter()
                .position(|h| h == n)
                .and_then(|i| self.handle.get(i))
                .cloned()
                .unwrap_or_else(|| ident_part(n.name())),
            NTy::Optional(t) => format!("opt_{}", id(t)),
            NTy::List(t) => format!("list_{}", id(t)),
            NTy::Map(k, v) => format!("map_{}_{}", id(k), id(v)),
            NTy::Tuple(items) => format!("tuple_{}", ids(&mut items.iter()).join("_")),
            NTy::Union(i) => {
                let u = &plan.unions[*i];
                if u.json {
                    "json".into()
                } else {
                    format!("union_{}", ids(&mut u.members.iter()).join("_"))
                }
            }
            NTy::Function(f) => {
                let params = ids(&mut f.params.iter().map(|(_, t)| t));
                if params.is_empty() {
                    format!("fn_to_{}", id(&f.ret))
                } else {
                    format!("fn_{}_to_{}", params.join("_"), id(&f.ret))
                }
            }
            NTy::TypeParam(p) => ident_part(p),
            NTy::TypeVal => "type".into(),
            NTy::Future(ok, _) => format!("future_{}", id(ok)),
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
    /// The temporaries of the function being written.
    locals: HashSet<String>,
}

/// The name of a part of the value `hint` names: `item`, `key`, `value`,
/// `item_0` of the codec's whole value, else `<hint>_<part>` (`tags_item`,
/// `pair_0`).
fn child(hint: &str, part: &str) -> String {
    if hint != "v" && hint != "result" {
        format!("{hint}_{part}")
    } else if part.starts_with(|c: char| c.is_ascii_digit()) {
        format!("item_{part}")
    } else {
        part.to_string()
    }
}

/// Whether `expr` is a plain identifier (a parameter or a local), which a
/// codec can read twice without evaluating anything again.
fn is_ident(expr: &str) -> bool {
    !expr.is_empty()
        && expr
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

impl Gen<'_> {
    /// Starts a function: no temporaries yet.
    fn begin(&mut self) {
        self.locals.clear();
    }

    /// A new temporary named after what it holds: `hint` itself (a field,
    /// a parameter, `tags_item`), else `hint_`, else numbered. Never a
    /// module-level name, a keyword or global, or a fixed local.
    fn var(&mut self, hint: &str) -> String {
        let mut base = ident_part(hint);
        if base.starts_with(|c: char| c.is_ascii_digit()) {
            base.insert_str(0, "item_");
        }
        let free = |n: &str, g: &Self| {
            !g.locals.contains(n)
                && !CODEC_LOCALS.contains(&n)
                && !JS_RESERVED_AND_GLOBALS.contains(&n)
                && !g.ctx.is_global(n)
        };
        let name = [base.clone(), format!("{base}_")]
            .into_iter()
            .find(|n| free(n, self))
            .unwrap_or_else(|| {
                let mut k = 2;
                loop {
                    let n = format!("{base}_{k}");
                    if free(&n, self) {
                        break n;
                    }
                    k += 1;
                }
            });
        self.locals.insert(name.clone());
        name
    }

    /// `expr` itself when it is a plain identifier, else a new `const`
    /// holding it (read once: a getter runs once).
    fn hold(&mut self, expr: &str, hint: &str, ind: usize) -> String {
        if is_ident(expr) {
            expr.to_string()
        } else {
            let x = self.var(hint);
            self.line(ind, &format!("const {x} = {expr};"));
            x
        }
    }

    /// Runs `f` with the temporaries as they are now, and restores them
    /// after: one member of a union does not see another's.
    fn scoped(&mut self, f: impl FnOnce(&mut Self)) {
        let locals = self.locals.clone();
        f(self);
        self.locals = locals;
    }

    /// `f`'s statements at `ind + 1` inside `try`; a refusal leaving them
    /// runs `handler` (which adds where it happened to the error) and is
    /// thrown on. Nothing when `f` writes nothing.
    fn guarded(&mut self, ind: usize, handler: &str, f: impl FnOnce(&mut Self, usize)) {
        let start = self.out.len();
        self.line(ind, "try {");
        let body = self.out.len();
        f(self, ind + 1);
        if self.out.len() <= body {
            self.out.truncate(start);
        } else {
            self.line(ind, &format!("}} catch (e) {{ {handler}; throw e; }}"));
        }
    }

    fn line(&mut self, indent: usize, text: &str) {
        for _ in 0..indent {
            self.out.push_str("  ");
        }
        self.out.push_str(text);
        self.out.push('\n');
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
    fn enum_lit_write(&mut self, n: &Name, vals: &[String], expr: &str, hint: &str, ind: usize) {
        let me = self.ctx.enum_name(n).to_string();
        let what = ts_string(&n.to_string());
        let allowed = self.enum_lit_indexes(n, vals);
        let want = ts_string(&format!(
            "expected {}",
            vals.iter()
                .map(|v| format!("{}.{v}", n.name()))
                .collect::<Vec<_>>()
                .join(" or ")
        ));
        let k = self.var(&child(hint, "index"));
        self.line(
            ind,
            &format!("const {k} = variantIndex({me}_index, {expr}, {what});"),
        );
        self.line(
            ind,
            &format!("if (!{allowed}.includes({k})) throw new ArgError({want});"),
        );
        self.line(ind, &format!("w.u32({k});"));
    }

    /// A read bound to a local at once, so bytes are read in order whatever
    /// the caller does with the expression.
    fn bind(&mut self, ind: usize, hint: &str, expr: &str) -> String {
        let v = self.var(hint);
        self.line(ind, &format!("const {v} = {expr};"));
        v
    }

    fn class_codec(&mut self, i: usize, c: &NClass) {
        let me = self.ctx.names.class[i].clone();
        self.begin();
        writeln!(
            self.out,
            "function e_{me}(v: any, w: Writer): void {{ // {}",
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
                    "if (!(v instanceof {me})) onlyKeys(v, [{}], {});",
                    keys.join(", "),
                    ts_string(c.name.name())
                ),
            );
        }
        for (n, t) in &c.fields {
            let field = ts_string(n);
            let x = self.var(n);
            self.line(1, &format!("const {x} = own(v, {field});"));
            if !matches!(t, NTy::Optional(_) | NTy::Null | NTy::Literal(_) | NTy::Any) {
                self.line(1, &format!("if ({x} === undefined) missing({field});"));
            }
            self.guarded(1, &format!("atField(e, {field})"), |g, ind| {
                g.enc(t, &x, &x, ind);
            });
        }
        self.out.push_str("}\n");
        self.begin();
        writeln!(self.out, "function d_{me}(r: Reader): any {{").unwrap();
        let mut vals = Vec::new();
        for (n, t) in &c.fields {
            vals.push(self.dec(t, n, 1));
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
                &format!("const o = new {me}({{ {} }});", init.join(", ")),
            );
        } else {
            // Built without the constructor (`Object.assign(this, init)`):
            // the fields are set in declaration order on an object of the
            // class.
            self.line(1, &format!("const o = Object.create({me}.prototype);"));
            for ((n, _), v) in c.fields.iter().zip(&vals) {
                self.line(1, &format!("o[{}] = {v};", ts_string(n)));
            }
        }
        if !c.args.is_empty() {
            self.line(
                1,
                &format!("if ({me}_types !== undefined) Object.defineProperty(o, \"$types\", {{ value: {me}_types, enumerable: false, writable: true, configurable: true }});"),
            );
        }
        self.line(1, "return o;");
        self.out.push_str("}\n\n");
    }

    /// Statements writing `expr` (of shape `t`) in the typed form to `w`;
    /// temporaries are named after `hint`.
    fn enc(&mut self, t: &NTy, expr: &str, hint: &str, ind: usize) {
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
                let x = self.hold(expr, hint, ind);
                let test = bigint_lit_test(&x, vals);
                let lits: Vec<String> = vals.iter().map(|v| format!("{v}n")).collect();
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
                let x = self.hold(expr, hint, ind);
                // An int literal takes the bigint of its value too, as `int`.
                let test = match lit {
                    Literal::Int(n) => format!("{x} !== {n} && {x} !== {n}n"),
                    _ => format!("{x} !== {}", ts_literal(lit)),
                };
                let lit = ts_literal(lit);
                self.line(
                    ind,
                    &format!("if ({test}) throw new ArgError({});", ts_string(&format!("expected {lit}"))),
                );
            }
            NTy::Class(n, targs) => {
                let me = self.ctx.class_name(n, targs);
                self.line(ind, &format!("e_{me}({expr}, w);"));
            }
            NTy::Enum(n) => {
                let me = self.ctx.enum_name(n);
                let what = ts_string(&n.to_string());
                self.line(ind, &format!("w.u32(variantIndex({me}_index, {expr}, {what}));"));
            }
            NTy::EnumLit(n, vals) => self.enum_lit_write(n, vals, expr, hint, ind),
            NTy::Optional(inner) => {
                let x = self.hold(expr, hint, ind);
                self.line(
                    ind,
                    &format!("if ({x} === null || {x} === undefined) w.u8(0);"),
                );
                self.line(ind, "else {");
                self.line(ind + 1, "w.u8(1);");
                self.enc(inner, &x, &x, ind + 1);
                self.line(ind, "}");
            }
            NTy::List(inner) => {
                let l = self.hold(expr, hint, ind);
                self.line(
                    ind,
                    &format!(
                        "if (!Array.isArray({l})) throw new ArgError(\"expected an array\");"
                    ),
                );
                // A list of ints, floats or booleans: one writer method
                // (room reserved once; each element checked as alone).
                let method = match **inner {
                    NTy::Int => Some("i64List"),
                    NTy::Float => Some("f64List"),
                    NTy::Bool => Some("boolList"),
                    _ => None,
                };
                if let Some(m) = method {
                    self.line(ind, &format!("w.{m}({l});"));
                    return;
                }
                // By index: an iterator could yield another count than
                // `length` says (and would run user code).
                let count = self.var(&child(&l, "count"));
                let idx = self.var(&child(&l, "index"));
                let e = self.var(&child(&l, "item"));
                self.line(ind, &format!("const {count} = {l}.length;"));
                self.line(ind, &format!("w.u32({count});"));
                // The index outlives the loop: a refusal says which item.
                self.line(ind, &format!("let {idx} = 0;"));
                self.guarded(ind, &format!("atIndex(e, {idx})"), |g, ind| {
                    g.line(ind, &format!("for (; {idx} < {count}; {idx}++) {{"));
                    g.line(ind + 1, &format!("const {e} = {l}[{idx}];"));
                    g.enc(inner, &e, &e, ind + 1);
                    g.line(ind, "}");
                });
            }
            NTy::Map(k, v) => {
                let m = self.var(hint);
                self.line(ind, &format!("const {m} = plainObject({expr});"));
                let keys = self.var(&child(&m, "keys"));
                let kk = self.var(&child(&m, "key"));
                self.line(ind, &format!("const {keys} = Object.keys({m});"));
                self.line(ind, &format!("w.u32({keys}.length);"));
                self.line(ind, &format!("for (const {kk} of {keys}) {{"));
                // Object keys are strings; an int-keyed map converts back.
                let key_expr = match **k {
                    NTy::Int | NTy::Float => format!("Number({kk})"),
                    _ => kk.clone(),
                };
                self.guarded(ind + 1, &format!("atEntry(e, {kk}, false)"), |g, ind| {
                    g.enc(k, &key_expr, &kk, ind);
                });
                let vv = child(&m, "value");
                self.guarded(ind + 1, &format!("atEntry(e, {kk}, true)"), |g, ind| {
                    g.enc(v, &format!("{m}[{kk}]"), &vv, ind);
                });
                self.line(ind, "}");
            }
            NTy::Tuple(items) => {
                let tv = self.var(hint);
                self.line(
                    ind,
                    &format!("const {tv} = tupleOf({expr}, {});", items.len()),
                );
                for (j, it) in items.iter().enumerate() {
                    self.guarded(ind, &format!("atIndex(e, {j})"), |g, ind| {
                        g.enc(it, &format!("{tv}[{j}]"), &child(&tv, &j.to_string()), ind);
                    });
                }
            }
            NTy::Union(i) => {
                let f = &self.ctx.names.union[*i];
                self.line(ind, &format!("{f}({expr}, w);"));
            }
            NTy::Any => self.line(ind, &format!("encAny({expr}, w);")),
            NTy::Handle(n) => {
                let me = self.ctx.handle_name(n);
                self.line(
                    ind,
                    &format!("w.u64(handleOf({expr}, {me}, {}));", ts_string(n.name())),
                );
            }
            NTy::Function(sig) => {
                let f = self.ctx.fn_name(sig);
                self.line(ind, &format!("encFn({expr}, w, {f});"));
            }
            // Tag 17 and the token, in typed positions too.
            NTy::HostValue => self.line(ind, &format!("hostValueBytes({expr}, w);")),
            NTy::Future(..) => {
                self.line(
                    ind,
                    &format!("if (!({expr} instanceof FutureRef)) throw new ArgError(\"expected FutureRef\");"),
                );
                self.line(ind, &format!("w.u64({expr}._live(\"FutureRef\"));"));
            }
            NTy::TypeParam(_) | NTy::TypeVal => {
                self.line(ind, "throw new ArgError(\"unsupported native value shape\");");
            }
        }
    }

    /// A function type's writers and its `fnSpec`: a host function's result
    /// and thrown value, and a function value's arguments (all
    /// self-describing).
    fn fn_spec(&mut self, k: usize, sig: &NFn) {
        let me = self.ctx.names.func[k].clone();
        self.begin();
        writeln!(self.out, "function {me}_result(v: any, w: Writer): void {{").unwrap();
        self.sd(&sig.ret, "v", "v", 1);
        self.out.push_str("}\n");
        let throws = match &sig.throws {
            NThrows::Undeclared => "null".to_string(),
            NThrows::Never => "false".to_string(),
            NThrows::Ty(t) => {
                self.begin();
                writeln!(self.out, "function {me}_throws(v: any, w: Writer): void {{").unwrap();
                self.sd(t, "v", "v", 1);
                self.out.push_str("}\n");
                format!("{me}_throws")
            }
        };
        self.begin();
        writeln!(
            self.out,
            "function {me}_args(xs: any[], w: Writer): void {{"
        )
        .unwrap();
        self.line(1, &format!("w.u32({});", sig.params.len()));
        for (j, (n, t)) in sig.params.iter().enumerate() {
            // As the closure's own messages and the stubs name an unnamed
            // parameter: by its position.
            let pname = n.clone().unwrap_or_else(|| format!("arg{j}"));
            self.guarded(
                1,
                &format!("if (e instanceof ArgError) e.param = {}", ts_string(&pname)),
                |g, ind| g.sd(t, &format!("xs[{j}]"), &pname, ind),
            );
        }
        self.out.push_str("}\n");
        let names: Vec<String> = sig
            .params
            .iter()
            .enumerate()
            .map(|(j, (n, _))| ts_string(n.as_deref().unwrap_or(&format!("arg{j}"))))
            .collect();
        let sites: Vec<String> = self.ctx.fn_sites[k]
            .iter()
            .map(|(site, pos)| {
                let pos = pos.map_or_else(|| "-1".to_string(), |i| i.to_string());
                format!("[{}, {pos}]", ts_string(site))
            })
            .collect();
        writeln!(
            self.out,
            "const {me} = fnSpec([{}], {me}_result, {throws}, {me}_args, {}, [{}]);\n",
            names.join(", "),
            ts_string(&ts_shape_key(
                &NTy::Function(Box::new(sig.clone())),
                &self.ctx.plan
            )),
            sites.join(", "),
        )
        .unwrap();
    }

    /// Statements writing `expr` in the self-describing form, given that
    /// its value has shape `t`.
    fn sd(&mut self, t: &NTy, expr: &str, hint: &str, ind: usize) {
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
                let x = self.hold(expr, hint, ind);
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
                let x = self.hold(expr, hint, ind);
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
                let base = match lit {
                    Literal::Int(_) => NTy::Int,
                    Literal::Bigint(_) => NTy::Bigint,
                    Literal::Float(_) => NTy::Float,
                    Literal::String(_) => NTy::String,
                    Literal::Bool(_) => NTy::Bool,
                };
                self.sd(&base, &x, &x, ind);
            }
            NTy::Class(n, targs) => {
                let me = self.ctx.class_name(n, targs);
                let what = ts_string(&n.to_string());
                self.line(
                    ind,
                    &format!("w.raw(listed({me}_tag, {what})); e_{me}({expr}, w);"),
                );
            }
            NTy::Enum(n) => {
                let me = self.ctx.enum_name(n);
                let what = ts_string(&n.to_string());
                self.line(
                    ind,
                    &format!(
                        "w.raw(listed({me}_tag, {what})); w.u32(variantIndex({me}_index, {expr}, {what}));"
                    ),
                );
            }
            NTy::EnumLit(n, vals) => {
                let me = self.ctx.enum_name(n).to_string();
                let what = ts_string(&n.to_string());
                self.line(ind, &format!("w.raw(listed({me}_tag, {what}));"));
                self.enum_lit_write(n, vals, expr, hint, ind);
            }
            NTy::Optional(inner) => {
                let x = self.hold(expr, hint, ind);
                self.line(
                    ind,
                    &format!("if ({x} === null || {x} === undefined) w.u8(0);"),
                );
                self.line(ind, "else {");
                self.sd(inner, &x, &x, ind + 1);
                self.line(ind, "}");
            }
            NTy::List(inner) => {
                let l = self.hold(expr, hint, ind);
                self.line(
                    ind,
                    &format!("if (!Array.isArray({l})) throw new ArgError(\"expected an array\");"),
                );
                let count = self.var(&child(&l, "count"));
                let idx = self.var(&child(&l, "index"));
                let e = self.var(&child(&l, "item"));
                self.line(ind, &format!("const {count} = {l}.length;"));
                self.line(ind, &format!("w.u8(7); w.u32({count});"));
                self.line(ind, &format!("let {idx} = 0;"));
                self.guarded(ind, &format!("atIndex(e, {idx})"), |g, ind| {
                    g.line(ind, &format!("for (; {idx} < {count}; {idx}++) {{"));
                    g.line(ind + 1, &format!("const {e} = {l}[{idx}];"));
                    g.sd(inner, &e, &e, ind + 1);
                    g.line(ind, "}");
                });
            }
            NTy::Map(k, v) => {
                let m = self.var(hint);
                self.line(ind, &format!("const {m} = plainObject({expr});"));
                let keys = self.var(&child(&m, "keys"));
                let kk = self.var(&child(&m, "key"));
                self.line(ind, &format!("const {keys} = Object.keys({m});"));
                self.line(ind, &format!("w.u8(8); w.u32({keys}.length);"));
                self.line(ind, &format!("for (const {kk} of {keys}) {{"));
                let key_expr = match **k {
                    NTy::Int | NTy::Float => format!("Number({kk})"),
                    _ => kk.clone(),
                };
                self.guarded(ind + 1, &format!("atEntry(e, {kk}, false)"), |g, ind| {
                    g.sd(k, &key_expr, &kk, ind);
                });
                let vv = child(&m, "value");
                self.guarded(ind + 1, &format!("atEntry(e, {kk}, true)"), |g, ind| {
                    g.sd(v, &format!("{m}[{kk}]"), &vv, ind);
                });
                self.line(ind, "}");
            }
            NTy::Tuple(items) => {
                let tv = self.var(hint);
                self.line(
                    ind,
                    &format!("const {tv} = tupleOf({expr}, {});", items.len()),
                );
                self.line(ind, &format!("w.u8(9); w.u32({});", items.len()));
                for (j, it) in items.iter().enumerate() {
                    self.guarded(ind, &format!("atIndex(e, {j})"), |g, ind| {
                        g.sd(it, &format!("{tv}[{j}]"), &child(&tv, &j.to_string()), ind);
                    });
                }
            }
            NTy::Union(i) => {
                let f = &self.ctx.names.union[*i];
                self.line(ind, &format!("{f}({expr}, w);"));
            }
            NTy::Any => self.line(ind, &format!("encAny({expr}, w);")),
            NTy::Handle(n) => {
                let me = self.ctx.handle_name(n);
                let what = ts_string(n.name());
                self.line(
                    ind,
                    &format!(
                        "w.raw(listed({me}_tag, {what})); w.u64(handleOf({expr}, {me}, {what}));"
                    ),
                );
            }
            // Function types are only whole parameters and results: never
            // self-described.
            NTy::Function(_) => {
                self.line(ind, "throw new ArgError(\"a function cannot cross here\");");
            }
            NTy::HostValue => self.line(ind, &format!("hostValueBytes({expr}, w);")),
            NTy::Future(..) => {
                self.line(ind, &format!("encAny({expr}, w);"));
            }
            NTy::TypeParam(_) | NTy::TypeVal => {
                self.line(
                    ind,
                    "throw new ArgError(\"unsupported native value shape\");",
                );
            }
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
                let me = self.ctx.class_name(n, targs);
                if exact {
                    // The prototype decides, never an own `constructor`.
                    format!("{v} instanceof {me}")
                } else {
                    // A plain object literal stands for a class (as on the
                    // default back end) when it has every required field.
                    let i = self.ctx.class_index[&(n.clone(), targs.clone())];
                    let required: Vec<String> = self.ctx.plan.classes[i]
                        .fields
                        .iter()
                        .filter(|(_, t)| !matches!(t, NTy::Optional(_) | NTy::Null))
                        .map(|(f, _)| ts_string(f))
                        .collect();
                    format!(
                        "({v} instanceof {me} || hasKeys({v}, [{}]))",
                        required.join(", ")
                    )
                }
            }
            NTy::Enum(n) => format!("{}_index.has({v})", self.ctx.enum_name(n)),
            NTy::EnumLit(n, vals) => format!(
                "{}.includes({}_index.get({v}))",
                self.enum_lit_indexes(n, vals),
                self.ctx.enum_name(n)
            ),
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
            NTy::Function(_) => format!("typeof {v} === \"function\""),
            NTy::Union(_) | NTy::TypeParam(_) | NTy::TypeVal | NTy::Future(..) => {
                return None;
            }
            NTy::Any => "true".into(),
            NTy::Handle(n) => format!("{v} instanceof {}", self.ctx.handle_name(n)),
            NTy::HostValue => format!("{v} instanceof HostValue"),
        })
    }

    fn union_encoder(&mut self, i: usize) {
        let members = self.ctx.plan.unions[i].members.clone();
        let numbers = self.ctx.plan.unions[i].numbers.clone();
        let me = self.ctx.names.union[i].clone();
        self.begin();
        let keys: Vec<String> = members.iter().map(|m| m.key(&self.ctx.plan)).collect();
        writeln!(
            self.out,
            "function {me}(v: any, w: Writer): void {{ // {}",
            keys.join(" | ")
        )
        .unwrap();
        if self.ctx.plan.unions[i].json {
            // `baml.json.json`: json kinds only, string keys, no NaN or
            // infinity, as today's back end checks.
            self.line(1, "checkJson(v);");
        }
        self.line(1, "const start = w.p;");
        self.line(1, "let first: Error | null = null;");
        let lists = members.iter().filter(|m| matches!(m, NTy::List(_))).count();
        let maps = members.iter().filter(|m| matches!(m, NTy::Map(..))).count();
        // Today's JavaScript SDK lets a tuple member take an array before a
        // list member does (`bridge_encode`: JavaScript has no tuples): so
        // tuple members are tried first, and written with tag 9, which tells
        // the library it is the tuple.
        let order: Vec<(usize, &NTy)> = members
            .iter()
            .enumerate()
            .filter(|(_, m)| matches!(m, NTy::Tuple(_)))
            .chain(
                members
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| !matches!(m, NTy::Tuple(_))),
            )
            .collect();
        for exact in [true, false] {
            for &(orig_idx, m) in &order {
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
                if matches!(m, NTy::Function(_)) {
                    let num = numbers[orig_idx];
                    self.line(3, &format!("w.u8(16); w.u32({num});"));
                    self.scoped(|g| g.enc(m, "v", "value", 3));
                } else {
                    self.scoped(|g| g.sd(m, "v", "value", 3));
                }
                self.line(3, "return;");
                self.line(2, "} catch (e) {");
                self.line(3, "if (!(e instanceof ArgError)) throw e;");
                self.line(3, "w.p = start;");
                self.line(3, "if (first === null) first = e;");
                self.line(2, "}");
                self.line(1, "}");
            }
        }
        self.line(
            1,
            &format!(
                "throw new ArgError(`${{describeValue(v)}} is not a member of {}${{first === null ? \"\" : `: ${{whereText(first)}}`}}`);",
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

    /// Statements reading a value of shape `shape`; returns the expression
    /// holding it, a local named after `hint`.
    fn dec(&mut self, shape: &NTy, hint: &str, ind: usize) -> String {
        match shape {
            NTy::Null => "null".into(),
            NTy::Literal(lit) => ts_literal(lit),
            NTy::Optional(inner) => {
                let v = self.var(hint);
                self.line(ind, &format!("let {v}: any = null;"));
                self.line(ind, "if (r.u8() !== 0) {");
                let x = self.dec(inner, &child(&v, "value"), ind + 1);
                self.line(ind + 1, &format!("{v} = {x};"));
                self.line(ind, "}");
                v
            }
            NTy::List(inner) => {
                let v = self.var(hint);
                let c = self.var(&child(&v, "count"));
                let j = self.var(&child(&v, "index"));
                self.line(ind, &format!("const {c} = r.u32();"));
                self.line(ind, &format!("const {v}: any[] = new Array({c});"));
                self.line(ind, &format!("for (let {j} = 0; {j} < {c}; {j}++) {{"));
                let x = self.dec(inner, &child(&v, "item"), ind + 1);
                self.line(ind + 1, &format!("{v}[{j}] = {x};"));
                self.line(ind, "}");
                v
            }
            NTy::Map(k, val) => {
                let v = self.var(hint);
                let c = self.var(&child(&v, "count"));
                let j = self.var(&child(&v, "index"));
                self.line(ind, &format!("const {c} = r.u32();"));
                // No prototype, as today's SDK: `m["constructor"]` is undefined.
                self.line(
                    ind,
                    &format!("const {v}: Record<string, any> = Object.create(null);"),
                );
                self.line(ind, &format!("for (let {j} = 0; {j} < {c}; {j}++) {{"));
                let kv = self.dec(k, &child(&v, "key"), ind + 1);
                let vx = self.dec(val, &child(&v, "value"), ind + 1);
                self.line(ind + 1, &format!("setKey({v}, String({kv}), {vx});"));
                self.line(ind, "}");
                v
            }
            NTy::Tuple(items) => {
                let xs: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(j, t)| {
                        let h = child(hint, &j.to_string());
                        let x = self.dec(t, &h, ind);
                        // A constant item (null, a literal) needs no local.
                        if self.locals.contains(&x) {
                            x
                        } else {
                            self.bind(ind, &h, &x)
                        }
                    })
                    .collect();
                // Marked as a tuple: sent back self-described, it is one.
                format!("tupleValue([{}])", xs.join(", "))
            }
            NTy::Union(_) => {
                let read = format!("{}(r)", self.ctx.dec_of(shape));
                self.bind(ind, hint, &read)
            }
            leaf => match leaf {
                NTy::Int => self.bind(ind, hint, "r.i64()"),
                NTy::Float => self.bind(ind, hint, "r.f64()"),
                NTy::Bool => self.bind(ind, hint, "r.bool()"),
                NTy::String => self.bind(ind, hint, "r.str()"),
                NTy::Bytes => self.bind(ind, hint, "r.bytesValue()"),
                NTy::Bigint | NTy::BigintLit(_) => self.bind(ind, hint, "r.bigint()"),
                NTy::Class(n, targs) => {
                    let read = format!("d_{}(r)", self.ctx.class_name(n, targs));
                    self.bind(ind, hint, &read)
                }
                NTy::Enum(n) | NTy::EnumLit(n, _) => {
                    let read = format!("{}_variants[r.u32()]", self.ctx.enum_name(n));
                    self.bind(ind, hint, &read)
                }
                NTy::Handle(n) => {
                    let read = format!("handleObj({}, r.u64())", self.ctx.handle_name(n));
                    self.bind(ind, hint, &read)
                }
                NTy::HostValue => self.bind(ind, hint, "hostValueOf(r)"),
                NTy::Function(sig) => {
                    let read = format!("closure({}, r.u64())", self.ctx.fn_name(sig));
                    self.bind(ind, hint, &read)
                }
                _ => self.bind(ind, hint, "decAny(r)"),
            },
        }
    }

    /// `call_<function>` and `call_<function>_async`: a function's call,
    /// from its parameters' and result's codecs (see `functionSpec`).
    fn function_spec(&mut self, fi: usize, fqn: &str) {
        let f = self.ctx.plan.function(fqn).expect("supported").clone();
        let encs: Vec<String> = f.params.iter().map(|(_, t)| self.ctx.enc_of(t)).collect();
        // How an omitted argument is written: absent for a defaulted one (its
        // default applies) and a required one (the library refuses it); a
        // present null for an optional or `unknown` one, as today.
        let absent: Vec<&str> = f
            .params
            .iter()
            .zip(&f.defaults)
            .map(|((_, t), defaulted)| match t {
                _ if *defaulted => "0",
                NTy::Optional(_) | NTy::Any => "1",
                NTy::Null => "2",
                _ => "0",
            })
            .collect();
        let dec = self.ctx.dec_of(&f.ret);
        let me = &self.ctx.names.call[fi];
        let names: Vec<String> = f.params.iter().map(|(n, _)| ts_string(n)).collect();
        let args = format!(
            "{fi}, {}, [{}], [{}], [{}], {dec}",
            ts_string(fqn),
            names.join(", "),
            encs.join(", "),
            absent.join(", ")
        );
        writeln!(
            self.out,
            "export const {me} = functionSpec({args});\nexport const {me}_async = functionSpec({args}, \"async\");"
        )
        .unwrap();
    }

    /// A generated encoder of type `t`: the typed form, straight-line.
    fn type_encoder(&mut self, name: &str, t: &NTy) {
        self.begin();
        writeln!(
            self.out,
            "function {name}(v: any, w: Writer): void {{ // {}",
            t.key(&self.ctx.plan)
        )
        .unwrap();
        self.enc(t, "v", "v", 1);
        self.out.push_str("}\n");
    }

    /// A generated decoder of shape `d`; a union reads its canonical Rule 9
    /// member number and decodes that member.
    fn type_decoder(&mut self, name: &str, d: &NTy) {
        self.begin();
        writeln!(
            self.out,
            "function {name}(r: Reader): any {{ // {}",
            d.key(&self.ctx.plan)
        )
        .unwrap();
        if let NTy::Union(uid) = d {
            self.line(1, "const i = r.u32();");
            let members: Vec<(u32, NTy)> = self.ctx.plan.unions[*uid]
                .members_by_wire_order()
                .into_iter()
                .map(|(num, m)| (num, m.clone()))
                .collect();
            for (num, m) in &members {
                self.line(1, &format!("if (i === {num}) {{"));
                self.scoped(|g| {
                    let v = g.dec(m, "result", 2);
                    g.line(2, &format!("return {v};"));
                });
                self.line(1, "}");
            }
            self.line(
                1,
                "throw new Error(`union member ${i} is not one of the SDK's`);",
            );
        } else {
            let v = self.dec(d, "result", 1);
            self.line(1, &format!("return {v};"));
        }
        self.out.push_str("}\n\n");
    }
}

/// Today's type token of a type argument (`"int"`, `{ tuple: [...] }`, a
/// class), as a generic instance's `$types` holds it; `None` when there is
/// none (the instance then has no `$types`).
fn ts_type_token(ctx: &NativeCtx, t: &NTy) -> Option<String> {
    let plan = &ctx.plan;
    Some(match t {
        NTy::Int => "\"int\"".into(),
        NTy::Float => "\"float\"".into(),
        NTy::String => "\"string\"".into(),
        NTy::Bool => "\"bool\"".into(),
        NTy::Null => "\"null\"".into(),
        NTy::Bytes => "\"bytes\"".into(),
        NTy::Bigint => "BigInt".into(),
        NTy::Class(n, a) if a.is_empty() => ctx.names.class[plan.class_index(n, a)?].clone(),
        NTy::Class(n, a) => format!(
            "{{ class: {}, args: [{}] }}",
            ctx.names.class[plan
                .class_index(n, &[])
                .or_else(|| plan.class_index(n, a))?],
            a.iter()
                .map(|t| ts_type_token(ctx, t))
                .collect::<Option<Vec<_>>>()?
                .join(", ")
        ),
        NTy::List(t) => format!("{{ list: {} }}", ts_type_token(ctx, t)?),
        NTy::Map(k, v) => format!(
            "{{ map: [{}, {}] }}",
            ts_type_token(ctx, k)?,
            ts_type_token(ctx, v)?
        ),
        NTy::Optional(t) => format!("{{ optional: {} }}", ts_type_token(ctx, t)?),
        NTy::Tuple(items) => format!(
            "{{ tuple: [{}] }}",
            items
                .iter()
                .map(|t| ts_type_token(ctx, t))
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
        assert!(root.contains(
            "export const birthday = (async (p, $opts) => $c.call_birthday_async(p, $rt.controls($opts, [], \"user.birthday\"))) as (p: Person | PersonRef, $opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Promise<PersonRef>;"
        ), "{root}");
        assert!(!root.contains("birthday_sync"), "{root}");
        // Optional arguments come from the options object; undefined omits.
        assert!(root.contains("const $b = $rt.controls($opts, [\"opt\"], \"user.pick\"); return $c.call_pick_async(x, $rt.own($opts, \"opt\"), $b);"), "{root}");
        // The function's call, from its types' codecs.
        let codecs = file(&sdk, "_baml_codecs.ts");
        assert!(codecs.contains("export const call_birthday = functionSpec(0, \"user.birthday\", [\"p\"], [e_Person], [0], d_Person);\nexport const call_birthday_async = functionSpec(0, \"user.birthday\", [\"p\"], [e_Person], [0], d_Person, \"async\");"), "{codecs}");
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
            "function e_Person(v: any, w: Writer): void { // user.Person\n  objectOf(v, \"a Person\");\n  if (!(v instanceof Person)) onlyKeys(v, [\"name\", \"age\", \"nick\"], \"Person\");\n  const name = own(v, \"name\");\n  if (name === undefined) missing(\"name\");\n  try {\n    w.str(name);\n  } catch (e) { atField(e, \"name\"); throw e; }\n"
        ), "{codecs}");
        assert!(codecs.contains(
            "  const o = Object.create(Person.prototype);\n  o[\"name\"] = name;\n  o[\"age\"] = age;\n  o[\"nick\"] = nick;\n  return o;\n"
        ), "{codecs}");
        assert!(
            codecs.contains(
                "registerCodecs({ FUNCS, FUNC_ARITY, WHY, GENERIC, SHAPES, OK, REF_CLASSES, bindClasses });"
            ),
            "{codecs}"
        );
        // No numbered name a reader meets.
        for bad in ["e_c0", "d_c0", "C0", "s_u0", "M0", "S0", "f1", "v1", "o3"] {
            assert!(
                !codecs.contains(&format!("{bad} ")) && !codecs.contains(&format!("{bad}(")),
                "{bad}: {codecs}"
            );
        }
    }

    #[test]
    fn union_is_written_self_described_and_read_per_occurrence() {
        let sdk = generate(&pool());
        let codecs = file(&sdk, "_baml_codecs.ts");
        // Members in order; one whose contents do not fit is rolled back.
        assert!(codecs.contains(
            "function e_union_int_string(v: any, w: Writer): void { // int | string\n  const start = w.p;\n  let first: Error | null = null;\n  if ((typeof v === \"number\" && Number.isInteger(v))) {\n    try {\n      w.u8(2); w.i64(v);\n"
        ), "{codecs}");
        assert!(codecs.contains("      w.p = start;\n"), "{codecs}");
        // The result union has its own decoder, member numbers fixed here
        // in the order written; the runtime checks the library's order.
        assert!(codecs.contains("function d_union_int_string(r: Reader): any { // union(int|string)\n  const i = r.u32();\n  if (i === 0) {\n"), "{codecs}");
        assert!(!codecs.contains("UD["), "{codecs}");
    }

    /// A stub's parameters are the BAML names; a JavaScript reserved word
    /// takes a trailing `_`.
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
        // A static method: a class field with a body (async only, no `_sync`).
        assert!(
            root.contains("  static zero = (async ($opts) => $c.call_Counter_zero_async($rt.controls($opts, [], \"user.Counter.zero\")))"),
            "{root}"
        );
        assert!(!root.contains("zero_sync"), "{root}");
        assert!(!root.contains("bump_sync"), "{root}");
        // Async: its own call (the runtime decodes a late result of a call
        // given up too).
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
    fn handles_function_types_and_unions_have_codecs() {
        let sdk = generate(&calls_pool());
        let codecs = file(&sdk, "_baml_codecs.ts");
        // An opaque class's value is a handle owned by an object of its class.
        assert!(codecs.contains("handleObj(Tok, r.u64())"), "{codecs}");
        assert!(
            codecs.contains("registry.handleClass.set(d.id, Tok);"),
            "{codecs}"
        );
        // A callback over it: a JS function or a function value, with the
        // function type's writers (the handle is self-described: tag 10).
        assert!(
            codecs.contains("encFn(v, w, fn_Tok_int_to_int);"),
            "{codecs}"
        );
        assert!(codecs.contains("const fn_Tok_int_to_int = fnSpec([\"arg0\", \"arg1\"], fn_Tok_int_to_int_result, false, fn_Tok_int_to_int_args, \"fn(class:Tok,int)->int!null\", [[\"apply\", 0], [\"make_fn\", -1]]);"), "{codecs}");
        assert!(
            codecs.contains("closure(fn_Tok_int_to_int, r.u64())"),
            "{codecs}"
        );
        // A tuple member takes an array before a list member (today's JS rule).
        let lt = &codecs[codecs
            .find("// list(int) | tuple(int,int)")
            .expect("lt union")..];
        let tuple = lt.find("v.length === 2").expect("tuple test");
        let list = lt.find("Array.isArray(v)) {").expect("list test");
        assert!(tuple < list, "{lt}");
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
        // Static method exposes class type param `T` in `$types`.
        assert!(
            root.contains("static static_echo = defineFunction(")
                && root.contains("$types?: { T?: BamlType | BamlTypeToken }"),
            "{root}"
        );
        assert!(!root.contains("static_echo_sync"), "{root}");
        // Instance method keeps `$types` limited to its own method param `U`.
        assert!(
            root.contains("$types?: { U?: BamlType | BamlTypeToken }"),
            "{root}"
        );
        // `registry.classMethods` records generated instance methods for fallback paths.
        assert!(
            codecs.contains("\"GenericBox\": [\"inst_pair\"],"),
            "{codecs}"
        );
        // `SHAPES` includes generic arguments (`class:GenericBox<int>`).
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
                "export const birthday = ((p, $opts) => $c.call_birthday(p, $rt.controls($opts, [], \"user.birthday\"))) as (p: Person | PersonRef, $opts?: { $baml?: BamlOptions | null | undefined } | undefined) => PersonRef;"
            ),
            "{root}"
        );
        assert!(!root.contains("birthday_sync"), "{root}");
        assert!(!root.contains("call_birthday_async"), "{root}");
        assert!(exp.contains("_invokeSync"), "{exp}");
        assert!(exp.contains("=> unknown;"), "{exp}");
        assert!(!exp.contains("=> Promise<unknown>;"), "{exp}");
    }
}
