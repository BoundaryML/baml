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
//! - `_baml_codecs.py`: one encoder and one decoder per distinct type the
//!   supported functions reach (classes, enums, containers, unions as
//!   written), a self-describing encoder per union, and writers per
//!   function type. Functions name their parameters' and result's codecs;
//!   generic functions compose them at run time. Every name comes from the
//!   BAML names (see `Names`).
//! - a body for each function the library can run, in place of today's
//!   `_define_function(...)` line. Functions it cannot run (streams, methods, handle types) keep that line, which the native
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
    NFn, NThrows, NTy, Name, NativeCaps, NativePlan, SymbolPool, describe_name,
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
    /// FQNs of the methods of interface implementations (any package): the
    /// runtime gives their own reason when one cannot run.
    exported: std::collections::HashSet<String>,
    /// Every function type a supported function takes or returns whole,
    /// and every site of it (describe name, parameter index or `None` for
    /// the result).
    fn_specs: Vec<NFn>,
    fn_sites: Vec<Vec<(String, Option<usize>)>>,
    /// What the generated module calls each class, enum, handle class,
    /// union and function type.
    names: Names,
    /// The per-type codecs the generated module defines beyond classes,
    /// handles and unions: their names by type, and those still to be
    /// written. Also every module-level name taken so far.
    codecs: RefCell<TypeCodecs>,
}

/// Readable names, from the BAML names. A class `Person` of the project is
/// `Person` (the host class), `Person_tag` (its self-describing prefix),
/// `e_Person` / `d_Person` (its codecs) and `Person_fields`; an instance of
/// a generic class adds its arguments (`Box_int`); an enum `Color` is
/// `Color`, `Color_bytes`, `Color_variants`, `Color_tag`; a union encoder
/// names its members (`e_union_int_string`), a function type its signature
/// (`fn_int_to_string`). The conflict rule: a class, enum or handle class
/// of another package, or whose short name another one shares, takes its
/// qualified name (`baml_errors_HostCallable`); a name that would take one
/// already given (a fixed name of the module, a Python keyword or builtin,
/// an earlier item) moves to the next candidate, the qualified name, and a
/// number is appended only when no name is left.
#[derive(Default)]
struct Names {
    /// Per class of the plan (an instance of a generic class included).
    class: Vec<String>,
    /// Per class of the plan: the unparametrized class an instance of a
    /// generic class is checked against (`Box` for `Box_int`).
    open: Vec<Option<String>>,
    enums: Vec<String>,
    handle: Vec<String>,
    /// Per union of the plan: its self-describing encoder.
    union: Vec<String>,
    /// Per function type: the base of its `FnSpec` and writers.
    func: Vec<String>,
}

/// The names one class, enum, handle class or function type defines, `@`
/// standing for its base.
const CLASS_KINDS: &[&str] = &["@", "@_tag", "e_@", "d_@", "@_fields"];
const ENUM_KINDS: &[&str] = &["@", "@_bytes", "@_variants", "@_tag"];
const HANDLE_KINDS: &[&str] = &["@", "@_tag", "e_@", "d_@"];
const FN_KINDS: &[&str] = &["@", "@_result", "@_throws", "@_args"];

/// Python keywords and the builtins: neither a module-level name nor a
/// temporary takes one.
const PY_KEYWORDS_AND_BUILTINS: &[&str] = &[
    "False",
    "None",
    "True",
    "and",
    "as",
    "assert",
    "async",
    "await",
    "break",
    "class",
    "continue",
    "def",
    "del",
    "elif",
    "else",
    "except",
    "finally",
    "for",
    "from",
    "global",
    "if",
    "import",
    "in",
    "is",
    "lambda",
    "nonlocal",
    "not",
    "or",
    "pass",
    "raise",
    "return",
    "try",
    "while",
    "with",
    "yield",
    "match",
    "case",
    "type",
    "abs",
    "all",
    "any",
    "ascii",
    "bin",
    "bool",
    "bytearray",
    "bytes",
    "callable",
    "chr",
    "classmethod",
    "compile",
    "complex",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "filter",
    "float",
    "format",
    "frozenset",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "list",
    "locals",
    "map",
    "max",
    "memoryview",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "property",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "staticmethod",
    "str",
    "sum",
    "super",
    "tuple",
    "vars",
    "zip",
    "Exception",
    "BaseException",
    "TypeError",
    "ValueError",
    "UnicodeError",
    "AttributeError",
    "KeyError",
    "IndexError",
    "OverflowError",
];

/// The fixed parameters and locals of the generated codecs: a temporary
/// never takes one.
const CODEC_LOCALS: &[&str] = &[
    "_", "v", "w", "b", "p", "q", "n", "i", "o", "e", "xs", "first", "start", "mark", "v_", "v__",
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
    "at_field",
    "at_index",
    "at_item",
    "at_entry",
    "where_text",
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
    "SHAPES",
    "_SDK_PACKAGE",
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
            for (_, p) in &sig.params {
                nested_functions(plan, p, false, out, seen);
            }
            nested_functions(plan, &sig.ret, false, out, seen);
            if let NThrows::Ty(t) = &sig.throws {
                nested_functions(plan, t, false, out, seen);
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
        let mut ctx = Self {
            plan,
            function_index,
            functions,
            exported: exported_fqns,
            class_index,
            enum_index,
            local,
            fn_specs,
            fn_sites,
            names: Names::default(),
            codecs: RefCell::new(TypeCodecs {
                taken: CODECS_MODULE_NAMES
                    .iter()
                    .chain(PY_KEYWORDS_AND_BUILTINS)
                    .chain(CODEC_LOCALS)
                    .chain(["st", "by_name"].iter())
                    .map(|n| (*n).to_string())
                    .collect(),
                ..TypeCodecs::default()
            }),
        };
        ctx.name_items();
        // Every type at a function boundary, named once, in function order;
        // then every union a decoder meets, so that every module-level name
        // is given before a temporary is.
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

    /// Names each class, enum, handle class, union and function type (see
    /// `Names`), in that order: the earlier kinds get the plainer names.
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
            open: vec![None; plan.classes.len()],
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
        // A generic class: its unparametrized class, then each instance,
        // named by its arguments.
        let mut opens: HashMap<&Name, String> = HashMap::new();
        for (i, c) in plan.classes.iter().enumerate() {
            if !c.args.is_empty() {
                let open = opens
                    .entry(&c.name)
                    .or_insert_with(|| take(&mut taken, &candidates(&c.name), &["@"]))
                    .clone();
                names.open[i] = Some(open);
            }
        }
        for (i, c) in plan.classes.iter().enumerate() {
            if let Some(open) = names.open[i].clone() {
                let args: Vec<String> = c
                    .args
                    .iter()
                    .map(|a| names.ty_ident(plan, &self.class_index, &self.enum_index, a))
                    .collect();
                let base = format!("{open}_{}", args.join("_"));
                names.class[i] = take(&mut taken, &[base], CLASS_KINDS);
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
                let base = names.ty_ident(
                    plan,
                    &self.class_index,
                    &self.enum_index,
                    &NTy::Function(Box::new(sig.clone())),
                );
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
        self.names = names;
        self.codecs.borrow_mut().taken = taken;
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

    /// The generated module's encoder of type `t` (typed form).
    pub(crate) fn enc_of(&self, t: &NTy) -> String {
        match t {
            NTy::Int => "e_int".into(),
            NTy::Float => "e_float".into(),
            NTy::Bool => "e_bool".into(),
            NTy::String => "e_str".into(),
            NTy::Bytes => "e_bytes".into(),
            NTy::Any => "e_any".into(),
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

    /// The generated module's decoder of shape `t` (`(value, p)`).
    pub(crate) fn dec_of(&self, t: &NTy) -> String {
        match t {
            NTy::Int => "d_int".into(),
            NTy::Float => "d_float".into(),
            NTy::Bool => "d_bool".into(),
            NTy::String => "d_str".into(),
            NTy::Bytes => "d_bytes".into(),
            NTy::Bigint | NTy::BigintLit(_) => "d_bigint".into(),
            NTy::Null => "d_null".into(),
            NTy::Any => "d_any".into(),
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

    /// `(fqn, reason)` of each function the native back end leaves to a
    /// raising stub, for the generator's skip report.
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
#  (`baml build --shared`). It needs pydantic, and nothing else
#  (cffi, when installed, makes calls faster).
#
# ----------------------------------------------------------------------------

# This file was generated by BAML: please do not edit it. Instead, edit the
# BAML files and re-generate this code using `baml bridge build`

";

/// Native runtime wrapper class for `baml.media.<Kind>`, if `name` is one.
fn media_py_class(name: &Name) -> Option<&'static str> {
    match name.to_string().as_str() {
        "baml.media.Image" => Some("BamlImage"),
        "baml.media.Audio" => Some("BamlAudio"),
        "baml.media.Video" => Some("BamlVideo"),
        "baml.media.Pdf" => Some("BamlPdf"),
        _ => None,
    }
}

/// Error classes the native runtime adds to today's (`BamlError`,
/// `BamlPanic`), exported next to them from the `baml` package.
const EXTRA_ERRORS: &[&str] = &[
    "BamlCancelledError",
    "BamlTimeoutError",
    "BamlRefusedError",
    "NativeUnavailableError",
    // Not an error class: why a cancelled async call ended, on every
    // supported Python (3.10 hides it in `__context__`).
    "cancellation_reason",
];

/// The native back end's additions to the package's public names: the
/// loader in the root stub, and the error classes next to `BamlError` in the
/// `baml` package (code catching them should not import a private module).
pub(crate) fn extend_public_surface(out: &mut HashMap<std::path::PathBuf, String>) {
    use std::path::Path;
    if let Some(pyi) = out.get_mut(Path::new("__init__.pyi")) {
        if !pyi.contains("import typing") {
            pyi.push_str("\nimport typing\n");
        }
        pyi.push_str(
            "\ndef init_native(path: str | None = None, *, workers: int = 0, max_calls: int = 0, sysops: dict[str, typing.Any] | None = None) -> object:\n    \"\"\"Loads the program's library (optional: the first call loads it). `path`\n    defaults to $BAML_NATIVE_LIBRARY, else `baml_program.<so|dylib|dll>` next to\n    this package. `sysops` optionally overrides host capabilities.\"\"\"\n    ...\n",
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
    let dec = format!("_baml_c.{}", ctx.dec_of(&f.ret));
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
        "# pyright: reportOptionalCall=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportAttributeAccessIssue=false, reportRedeclaration=false, reportGeneralTypeIssues=false, reportOptionalSubscript=false, reportCallIssue=false, reportIndexIssue=false, reportReturnType=false, reportAssignmentType=false, reportOperatorIssue=false, reportOptionalIterable=false, reportPossiblyUnboundVariable=false\n\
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
    e_int, e_float, e_bool, e_str, e_bytes, at_field, at_index, at_item, at_entry, where_text,\n    _F64p, _F64u, _I64p, _I64u, _U32p, _U32u, _U64p, _U64u,\n    FnSpec, closure, enc_fn, enc_fn_sd, handle_obj, handle_of, HostValue, host_value_bytes, host_value_of,\n)\n\n\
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
        if ctx.local.get(fqn).copied().unwrap_or(false) || ctx.exported.contains(fqn) {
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
    let _ = names;

    // Host classes and enums, bound when the library loads.
    let nm = &ctx.names;
    let mut opens: Vec<&str> = Vec::new();
    for (i, c) in plan.classes.iter().enumerate() {
        let me = &nm.class[i];
        writeln!(out, "{me} = None  # {}\n{me}_tag = None", c.name).unwrap();
        if let Some(open) = &nm.open[i]
            && !opens.contains(&open.as_str())
        {
            opens.push(open);
            writeln!(out, "{open} = None").unwrap();
        }
    }
    for (i, e) in plan.enums.iter().enumerate() {
        let me = &nm.enums[i];
        writeln!(
            out,
            "{me} = None  # {}\n{me}_bytes = {{}}\n{me}_variants = ()\n{me}_tag = None",
            e.name
        )
        .unwrap();
    }
    for (i, h) in plan.handles.iter().enumerate() {
        let me = &nm.handle[i];
        writeln!(out, "{me} = None  # {h}\n{me}_tag = None").unwrap();
    }
    out.push_str("SD_CLASS = {}\nSD_ENUM = {}\n\n");

    // _bind_classes
    out.push_str("def _bind_classes(st, by_name):\n");
    let mut globals: Vec<String> = Vec::new();
    for me in &nm.class {
        globals.extend([me.clone(), format!("{me}_tag")]);
    }
    globals.extend(opens.iter().map(|o| (*o).to_string()));
    for me in &nm.enums {
        globals.extend([
            me.clone(),
            format!("{me}_bytes"),
            format!("{me}_variants"),
            format!("{me}_tag"),
        ]);
    }
    for me in &nm.handle {
        globals.extend([me.clone(), format!("{me}_tag")]);
    }
    for chunk in globals.chunks(8) {
        writeln!(out, "    global {}", chunk.join(", ")).unwrap();
    }
    out.push_str("    m = importlib.import_module\n");
    for (i, c) in plan.classes.iter().enumerate() {
        let me = &nm.class[i];
        if let Some(media_attr) = media_py_class(&c.name) {
            writeln!(out, "    {me} = _rt.{media_attr}").unwrap();
        } else if let Some((leaf, pc)) = classes.get(&c.name) {
            writeln!(
                out,
                "    {me} = getattr(m({}), {})",
                module_path_expression(leaf),
                py_string(&pc.py_name)
            )
            .unwrap();
        } else {
            continue;
        }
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
                "    if t is not None:\n        {me}_tag = b\"\\x0a\" + _U32p(t)\n        SD_CLASS[{me}] = ({me}_tag, e_{me})\n        st.class_dec[t] = d_{me}\n        st.class_qn[{me}] = {}",
                py_string(&describe_name(&c.name))
            )
            .unwrap();
        }
    }
    for (i, e) in plan.enums.iter().enumerate() {
        let Some((leaf, pe)) = enums.get(&e.name) else {
            continue;
        };
        let me = &nm.enums[i];
        writeln!(
            out,
            "    {me} = getattr(m({}), {})",
            module_path_expression(leaf),
            py_string(&pe.py_name)
        )
        .unwrap();
        // Variants in declaration order: the generated enum lists them so.
        writeln!(out, "    {me}_variants = tuple({me})").unwrap();
        writeln!(
            out,
            "    {me}_bytes = {{v: _U32p(k) for k, v in enumerate({me}_variants)}}"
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
            "    if t is not None:\n        {me}_tag = b\"\\x0b\" + _U32p(t)\n        SD_ENUM[{me}] = ({me}_tag, {me}_bytes)\n        st.enum_vals[t] = {me}_variants"
        )
        .unwrap();
        // Variants that differ: typed positions are disabled, but a value
        // through `unknown` still crosses, by its variant name.
        writeln!(
            out,
            "    else:\n        sd = st.enum_by_variant_name(by_name, {}, {me}_variants, ({}))\n        if sd is not None:\n            SD_ENUM[{me}] = sd",
            py_string(&describe_name(&e.name)),
            py_tuple_items(variants.iter().cloned())
        )
        .unwrap();
    }
    for (i, h) in plan.handles.iter().enumerate() {
        let Some((leaf, pc)) = classes.get(h) else {
            continue;
        };
        let me = &nm.handle[i];
        writeln!(
            out,
            "    {me} = getattr(m({}), {})",
            module_path_expression(leaf),
            py_string(&pc.py_name)
        )
        .unwrap();
        // Self-described (through `unknown`, a function type's arguments
        // and results, a thrown value): tag 10, its type id, then the
        // handle; decoded by type id like any class.
        writeln!(
            out,
            "    t = by_name.get({})\n    if t is not None and t.get(\"kind\") == \"opaque\":\n        {me}_tag = b\"\\x0a\" + _U32p(t[\"id\"])\n        SD_CLASS[{me}] = ({me}_tag, e_{me})\n        st.class_dec[t[\"id\"]] = d_{me}",
            py_string(&describe_name(h))
        )
        .unwrap();
    }
    // An instance of a generic class is the parametrized class
    // (`GenericBox[int]`), as today's back end returns it; bound after the
    // classes, enums and handles its arguments name.
    for (i, c) in plan.classes.iter().enumerate() {
        let Some(open) = &nm.open[i] else {
            continue;
        };
        if !classes.contains_key(&c.name) {
            continue;
        }
        let me = &nm.class[i];
        // The unparametrized class: an instance of any parametrization of it
        // (`Wrapper[List[int]]` for `Wrapper[list[int]]`) is accepted, its
        // fields checked against the arguments.
        writeln!(out, "    {open} = {me}").unwrap();
        let args: Option<Vec<String>> = c.args.iter().map(|a| py_type_expr(ctx, a)).collect();
        if let Some(args) = args {
            writeln!(
                out,
                "    try:\n        {me} = {me}[{}]\n    except TypeError:\n        pass",
                args.join(", ")
            )
            .unwrap();
        }
    }
    out.push_str("    return None\n\n");

    let mut g = Gen {
        ctx,
        classes: &classes,
        out: String::new(),
        locals: HashSet::new(),
        owned: HashSet::new(),
    };

    // Class codecs.
    for (i, c) in plan.classes.iter().enumerate() {
        g.class_codec(i, c);
    }
    // Opaque classes: the handle, in the typed form.
    for me in &ctx.names.handle {
        writeln!(
            g.out,
            "def e_{me}(v, w):\n    w += _U64p(handle_of(v, {me}))\n\ndef d_{me}(b, p):\n    return handle_obj({me}, _U64u(b, p)[0]), p + 8\n"
        )
        .unwrap();
    }
    // Union encoders (self-describing: function types' values, `unknown`).
    for i in 0..plan.unions.len() {
        g.union_encoder(i);
    }
    // Function types: how a host function's result and thrown value are
    // written, and a function value's arguments.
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

    let shapes = plan.shapes_json(|fqn| {
        ctx.function_index
            .get(fqn)
            .map(|&i| ctx.functions[i].1.clone())
    });
    out.push_str(&g.out);
    writeln!(out, "SHAPES = {}", py_string(&shapes)).unwrap();
    out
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
    /// its name here (one not named yet by its own candidate), the rest by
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

/// `a, b, ` (the items of a Python tuple, a one-item tuple included).
fn py_tuple_items(items: impl Iterator<Item = String>) -> String {
    let mut out = String::new();
    for item in items {
        out.push_str(&item);
        out.push_str(", ");
    }
    out
}

/// The host-side test that `v` is the unit value, which Python writes `None`
/// or `()`.
fn is_unit(v: &str) -> String {
    format!("{v} is None or type({v}) is tuple and not {v}")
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
    /// The temporaries of the function being written.
    locals: HashSet<String>,
    /// Locals the function owns: nothing reads them again after a check
    /// replaces their value (`x = as_int(x)`), so a write uses them in place.
    owned: HashSet<String>,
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

impl Gen<'_> {
    /// Starts a function: no temporaries yet; `v` is owned when nothing
    /// retries it.
    fn begin(&mut self, owns_v: bool) {
        self.locals.clear();
        self.owned.clear();
        if owns_v {
            self.owned.insert("v".into());
        }
    }

    /// A new temporary named after what it holds: `hint` itself (a field,
    /// a parameter, `tags_item`), else `hint_`, else numbered. Never a
    /// module-level name, a keyword or builtin, or a fixed local.
    fn var(&mut self, hint: &str) -> String {
        let mut base = ident_part(hint);
        if base.starts_with(|c: char| c.is_ascii_digit()) {
            base.insert_str(0, "item_");
        }
        let free = |n: &str, g: &Self| {
            !g.locals.contains(n)
                && !CODEC_LOCALS.contains(&n)
                && !PY_KEYWORDS_AND_BUILTINS.contains(&n)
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
        self.owned.insert(name.clone());
        name
    }

    /// `expr` itself when the function owns it, else a new temporary
    /// holding it (a check may replace the value).
    fn own(&mut self, expr: &str, hint: &str, ind: usize) -> String {
        if self.owned.contains(expr) {
            expr.to_string()
        } else {
            let x = self.var(hint);
            self.line(ind, &format!("{x} = {expr}"));
            x
        }
    }

    /// Runs `f` with the temporaries as they are now, and restores them
    /// after: one member of a union does not see another's.
    fn scoped(&mut self, f: impl FnOnce(&mut Self)) {
        let (locals, owned) = (self.locals.clone(), self.owned.clone());
        f(self);
        self.locals = locals;
        self.owned = owned;
    }

    /// `f`'s statements at `ind + 1` inside `try:`; a refusal leaving them
    /// runs `handler` (which adds where it happened to the error) and goes
    /// on. Free on the success path (Python 3.11+: a `try` costs nothing
    /// until it raises). Nothing when `f` writes nothing.
    fn guarded(&mut self, ind: usize, handler: &str, f: impl FnOnce(&mut Self, usize)) {
        let start = self.out.len();
        self.line(ind, "try:");
        let body = self.out.len();
        f(self, ind + 1);
        if self.out.len() <= body {
            self.out.truncate(start);
        } else {
            self.line(ind, &format!("except ArgError as e: {handler}; raise"));
        }
    }

    fn line(&mut self, indent: usize, text: &str) {
        for _ in 0..indent {
            self.out.push_str("    ");
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn enum_idx(&self, n: &Name) -> usize {
        self.ctx.enum_index[n]
    }

    /// The `<Enum>_bytes` values (u32 index bytes) of the variants `vals`
    /// of enum `n`, as a Python tuple of bytes literals.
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
        let is_media = media_py_class(&c.name).is_some();
        let host: Vec<String> = if is_media {
            c.fields.iter().map(|(n, _)| n.clone()).collect()
        } else {
            match self.classes.get(&c.name) {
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
            }
        };
        let me = self.ctx.names.class[i].clone();
        // Encoder.
        self.begin(false);
        writeln!(self.out, "def e_{me}(v, w):  # {}", c.name).unwrap();
        if is_media {
            self.line(
                1,
                &format!(
                    "if not isinstance(v, {me}): bad_value({}, v)",
                    py_string(c.name.name())
                ),
            );
        } else {
            // An instance (or a subclass), or a dict validated into the class,
            // as today; an unrelated object with the right attributes is not.
            match &self.ctx.names.open[i] {
                None => self.line(
                    1,
                    &format!("if type(v) is not {me}: v = class_arg({me}, v)"),
                ),
                Some(open) => self.line(
                    1,
                    &format!("if not isinstance(v, {open}): v = class_arg({me}, v)"),
                ),
            }
        }
        for ((wire, t), h) in c.fields.iter().zip(&host) {
            // A missing field is the SDK's refusal (an ArgError), as today,
            // not an AttributeError.
            let f = self.var(h);
            self.line(1, &format!("{f} = getattr(v, {}, NOFIELD)", py_string(h)));
            self.line(
                1,
                &format!("if {f} is NOFIELD: missing_field({})", py_string(wire)),
            );
            self.guarded(1, &format!("at_field(e, {})", py_string(h)), |g, ind| {
                g.enc(t, &f, &f, ind);
            });
        }
        self.out.push('\n');
        // Decoder.
        self.begin(false);
        writeln!(
            self.out,
            "{me}_fields = frozenset(({}))",
            py_tuple_items(host.iter().map(|h| py_string(h)))
        )
        .unwrap();
        writeln!(self.out, "def d_{me}(b, p):").unwrap();
        let mut vals = Vec::new();
        for ((_, t), h) in c.fields.iter().zip(&host) {
            vals.push(self.dec(t, h, 1));
        }
        self.line(1, &format!("o = _new({me})"));
        let dict: Vec<String> = host
            .iter()
            .zip(&vals)
            .map(|(h, v)| format!("{}: {v}", py_string(h)))
            .collect();
        self.line(
            1,
            &format!("_osa(o, \"__dict__\", {{{}}})", dict.join(", ")),
        );
        if !is_media {
            self.line(
                1,
                &format!(
                    "_osa(o, \"__pydantic_fields_set__\", set({me}_fields)); _osa(o, \"__pydantic_extra__\", None); _osa(o, \"__pydantic_private__\", None)"
                ),
            );
        }
        self.line(1, "return o, p");
        self.out.push('\n');
    }

    /// Statements writing `expr` (of shape `t`) in the typed form to `w`;
    /// temporaries are named after `hint`.
    fn enc(&mut self, t: &NTy, expr: &str, hint: &str, ind: usize) {
        match t {
            // Each value is checked as today's back end checks it: exact
            // types and their subclasses, except `bool` and enum members (an
            // `IntEnum` is not an int, a str-enum member is not a str); an int
            // in the i64 range; a float or an int a double holds exactly;
            // bytes or bytearray.
            NTy::Int => {
                let x = self.own(expr, hint, ind);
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
                let x = self.own(expr, hint, ind);
                self.line(
                    ind,
                    &format!("if type({x}) is not float: {x} = as_float({x})"),
                );
                self.line(ind, &format!("w += _F64p({x})"));
            }
            NTy::Bool => {
                self.line(
                    ind,
                    &format!("if type({expr}) is not bool: bad_value(\"bool\", {expr})"),
                );
                self.line(ind, &format!("w.append(1 if {expr} else 0)"));
            }
            NTy::String => {
                let x = self.own(expr, hint, ind);
                let s = self.var(&child(&x, "utf8"));
                self.line(ind, &format!("if type({x}) is not str: {x} = as_str({x})"));
                self.line(
                    ind,
                    &format!("{s} = {x}.encode(); w += _U32p(len({s})); w += {s}"),
                );
            }
            NTy::Bytes => {
                self.line(
                    ind,
                    &format!(
                        "if not isinstance({expr}, (bytes, bytearray)): bad_value(\"bytes\", {expr})"
                    ),
                );
                self.line(ind, &format!("w += _U32p(len({expr})); w += {expr}"));
            }
            NTy::Bigint => {
                let x = self.own(expr, hint, ind);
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
                    "if not ({}): raise ArgError(f\"expected None, got {{{expr}!r}}\")",
                    is_unit(expr)
                ),
            ),
            NTy::Literal(lit) => {
                let x = self.own(expr, hint, ind);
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
                let me = self.ctx.class_name(n, targs);
                self.line(ind, &format!("e_{me}({expr}, w)"));
            }
            NTy::Enum(n) => {
                let me = self.ctx.enum_name(n).to_string();
                let x = self.var(&child(hint, "index"));
                // A member of another enum (or any str-enum member) compares
                // equal to its value: the class is checked first, as today.
                self.line(
                    ind,
                    &format!(
                        "if type({expr}) is not {me} and isinstance({expr}, _Enum): bad_value({}, {expr})",
                        py_string(&format!("a {}", n.name()))
                    ),
                );
                self.line(ind, &format!("{x} = {me}_bytes.get({expr})"));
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
                let me = self.ctx.enum_name(n).to_string();
                let x = self.var(&child(hint, "index"));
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
                        "if type({expr}) is not {me} and isinstance({expr}, _Enum): bad_value({}, {expr})",
                        py_string(&format!("a {}", n.name()))
                    ),
                );
                self.line(ind, &format!("{x} = {me}_bytes.get({expr})"));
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
                let x = self.own(expr, hint, ind);
                let absent = self.is_absent(inner, &x);
                self.line(ind, &format!("if {absent}:"));
                self.line(ind + 1, "w.append(0)");
                self.line(ind, "else:");
                self.line(ind + 1, "w.append(1)");
                self.enc(inner, &x, &x, ind + 1);
            }
            NTy::List(inner) => {
                let l = self.own(expr, hint, ind);
                let e = self.var(&child(&l, "item"));
                self.list_check(&l, ind);
                self.line(ind, &format!("w += _U32p(len({l}))"));
                let start = self.out.len();
                self.guarded(ind, &format!("at_item(e, {l}, {e})"), |g, ind| {
                    g.line(ind, &format!("for {e} in {l}:"));
                    let before = g.out.len();
                    g.enc(inner, &e, &e, ind + 1);
                    if g.out.len() == before {
                        // Nothing to check per item: no loop.
                        g.out.truncate(start);
                    }
                });
            }
            NTy::Map(k, v) => {
                let m = self.own(expr, hint, ind);
                let kk = self.var(&child(&m, "key"));
                let vv = self.var(&child(&m, "value"));
                self.map_check(&m, ind);
                self.line(ind, &format!("w += _U32p(len({m}))"));
                self.line(ind, &format!("for {kk}, {vv} in {m}.items():"));
                let before = self.out.len();
                self.guarded(ind + 1, &format!("at_entry(e, {kk}, False)"), |g, ind| {
                    g.enc(k, &kk, &kk, ind);
                });
                self.guarded(ind + 1, &format!("at_entry(e, {kk}, True)"), |g, ind| {
                    g.enc(v, &vv, &vv, ind);
                });
                if self.out.len() == before {
                    self.line(ind + 1, "pass");
                }
            }
            NTy::Tuple(items) => {
                let tv = self.own(expr, hint, ind);
                self.tuple_check(&tv, items.len(), ind);
                for (j, it) in items.iter().enumerate() {
                    self.guarded(ind, &format!("at_index(e, {j})"), |g, ind| {
                        g.enc(it, &format!("{tv}[{j}]"), &child(&tv, &j.to_string()), ind);
                    });
                }
            }
            NTy::Union(i) => {
                let f = &self.ctx.names.union[*i];
                self.line(ind, &format!("{f}({expr}, w)"));
            }
            NTy::Any => self.line(ind, &format!("e_any({expr}, w)")),
            NTy::Handle(n) => {
                let me = self.ctx.handle_name(n);
                self.line(ind, &format!("w += _U64p(handle_of({expr}, {me}))"));
            }
            NTy::Function(sig) => {
                let f = self.ctx.fn_name(sig);
                self.line(ind, &format!("enc_fn({expr}, w, {f})"));
            }
            // Tag 17 and the token, in typed positions too.
            NTy::HostValue => self.line(ind, &format!("w += host_value_bytes({expr})")),
            NTy::TypeParam(_) | NTy::TypeVal | NTy::Future(..) => {
                self.line(ind, "raise ArgError(\"unsupported native value shape\")");
            }
        }
    }

    /// A function type's writers and its `FnSpec`: a host function's
    /// result and thrown value, and a function value's arguments, are
    /// self-describing.
    fn fn_spec(&mut self, k: usize, sig: &NFn) {
        let me = self.ctx.names.func[k].clone();
        self.begin(true);
        writeln!(self.out, "def {me}_result(v, w):").unwrap();
        self.sd(&sig.ret, "v", "v", 1);
        self.out.push('\n');
        let throws = match &sig.throws {
            NThrows::Undeclared => "None".to_string(),
            NThrows::Never => "False".to_string(),
            NThrows::Ty(t) => {
                self.begin(true);
                writeln!(self.out, "def {me}_throws(v, w):").unwrap();
                self.sd(t, "v", "v", 1);
                self.out.push('\n');
                format!("{me}_throws")
            }
        };
        self.begin(false);
        writeln!(self.out, "def {me}_args(xs, w):").unwrap();
        self.line(1, &format!("w += _U32p({})", sig.params.len()));
        for (j, (n, t)) in sig.params.iter().enumerate() {
            // As the closure's own messages and the stubs name an unnamed
            // parameter: by its position.
            let pname = n.clone().unwrap_or_else(|| format!("arg{j}"));
            self.guarded(1, &format!("e.param = {}", py_string(&pname)), |g, ind| {
                g.sd(t, &format!("xs[{j}]"), &pname, ind);
            });
        }
        self.out.push('\n');
        let names: Vec<String> = sig
            .params
            .iter()
            .map(|(n, _)| n.as_deref().map_or_else(|| "None".to_string(), py_string))
            .collect();
        let sites: Vec<String> = self.ctx.fn_sites[k]
            .iter()
            .map(|(site, pos)| {
                let pos = pos.map_or_else(|| "-1".to_string(), |i| i.to_string());
                format!("({}, {pos})", py_string(site))
            })
            .collect();
        let mut extra = String::new();
        let has_opt = sig.optional.iter().any(|&o| o);
        let has_fn_param = sig
            .params
            .iter()
            .any(|(_, t)| matches!(t, NTy::Function(_)));
        if has_opt || has_fn_param {
            let opt_tuple = py_tuple_items(sig.optional.iter().map(|&o| {
                if o {
                    "True".to_string()
                } else {
                    "False".to_string()
                }
            }));
            let _ = write!(extra, ", ({opt_tuple})");
        }
        if has_fn_param {
            let pspecs = py_tuple_items(sig.params.iter().map(|(_, t)| match t {
                NTy::Function(inner) => self.ctx.fn_name(inner).to_string(),
                _ => "None".to_string(),
            }));
            let _ = write!(extra, ", lambda: ({pspecs})");
        }
        writeln!(
            self.out,
            "{me} = FnSpec(({}), {me}_result, {throws}, {me}_args, {}, ({}){extra})\n",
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

    /// Statements writing `expr` in the self-describing form, given that
    /// its value has shape `t`.
    fn sd(&mut self, t: &NTy, expr: &str, hint: &str, ind: usize) {
        // The type tag, then the typed write with its checks: a value inside
        // a union member gets exactly the checks of a typed position (a
        // `null` position refuses anything but None, a bool refuses 1).
        match t {
            NTy::Null => {
                self.enc(t, expr, hint, ind);
                self.line(ind, "w.append(0)");
            }
            NTy::Bool => {
                self.line(ind, "w.append(1)");
                self.enc(t, expr, hint, ind);
            }
            NTy::Int => {
                self.line(ind, "w.append(2)");
                self.enc(t, expr, hint, ind);
            }
            NTy::Float => {
                self.line(ind, "w.append(3)");
                self.enc(t, expr, hint, ind);
            }
            NTy::String => {
                self.line(ind, "w.append(4)");
                self.enc(t, expr, hint, ind);
            }
            NTy::Bytes => {
                self.line(ind, "w.append(5)");
                self.enc(t, expr, hint, ind);
            }
            NTy::Bigint | NTy::BigintLit(_) => {
                self.line(ind, "w.append(6)");
                self.enc(t, expr, hint, ind);
            }
            NTy::Literal(lit) => {
                // The literal check writes nothing; then the value as its base.
                let x = self.own(expr, hint, ind);
                self.enc(t, &x, &x, ind);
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
                self.line(ind, &format!("w += {me}_tag; e_{me}({expr}, w)"));
            }
            NTy::Enum(n) | NTy::EnumLit(n, _) => {
                let me = self.ctx.enum_name(n).to_string();
                self.line(ind, &format!("w += {me}_tag"));
                self.enc(t, expr, hint, ind);
            }
            NTy::Optional(inner) => {
                let x = self.own(expr, hint, ind);
                let absent = self.is_absent(inner, &x);
                self.line(ind, &format!("if {absent}:"));
                self.line(ind + 1, "w.append(0)");
                self.line(ind, "else:");
                self.sd(inner, &x, &x, ind + 1);
            }
            NTy::List(inner) => {
                let l = self.own(expr, hint, ind);
                let e = self.var(&child(&l, "item"));
                self.list_check(&l, ind);
                self.line(ind, &format!("w.append(7); w += _U32p(len({l}))"));
                self.guarded(ind, &format!("at_item(e, {l}, {e})"), |g, ind| {
                    g.line(ind, &format!("for {e} in {l}:"));
                    g.sd(inner, &e, &e, ind + 1);
                });
            }
            NTy::Map(k, v) => {
                let m = self.own(expr, hint, ind);
                let kk = self.var(&child(&m, "key"));
                let vv = self.var(&child(&m, "value"));
                self.map_check(&m, ind);
                self.line(ind, &format!("w.append(8); w += _U32p(len({m}))"));
                self.line(ind, &format!("for {kk}, {vv} in {m}.items():"));
                self.guarded(ind + 1, &format!("at_entry(e, {kk}, False)"), |g, ind| {
                    g.sd(k, &kk, &kk, ind);
                });
                self.guarded(ind + 1, &format!("at_entry(e, {kk}, True)"), |g, ind| {
                    g.sd(v, &vv, &vv, ind);
                });
            }
            NTy::Tuple(items) => {
                let tv = self.own(expr, hint, ind);
                self.tuple_check(&tv, items.len(), ind);
                self.line(ind, &format!("w.append(9); w += _U32p({})", items.len()));
                for (j, it) in items.iter().enumerate() {
                    self.guarded(ind, &format!("at_index(e, {j})"), |g, ind| {
                        g.sd(it, &format!("{tv}[{j}]"), &child(&tv, &j.to_string()), ind);
                    });
                }
            }
            NTy::Union(i) => {
                let f = &self.ctx.names.union[*i];
                self.line(ind, &format!("{f}({expr}, w)"));
            }
            NTy::Any => self.line(ind, &format!("e_any({expr}, w)")),
            NTy::Handle(n) => {
                let me = self.ctx.handle_name(n);
                self.line(
                    ind,
                    &format!("w += {me}_tag; w += _U64p(handle_of({expr}, {me}))"),
                );
            }
            // Function types are only whole parameters and results: never
            // self-described.
            NTy::Function(sig) => {
                let spec = self.ctx.fn_name(sig);
                self.line(ind, &format!("enc_fn_sd({expr}, w, {spec})"));
            }
            NTy::HostValue => self.line(ind, &format!("w += host_value_bytes({expr})")),
            NTy::TypeParam(_) | NTy::TypeVal | NTy::Future(..) => {
                self.line(ind, "raise ArgError(\"unsupported native value shape\")");
            }
        }
    }

    /// The host-side test that `v` is the null of a `T?`, `inner` being `T`.
    fn is_absent(&self, inner: &NTy, v: &str) -> String {
        if self.takes_empty_tuple(inner) {
            format!("{v} is None")
        } else {
            is_unit(v)
        }
    }

    /// Whether `()` is a value of `t` itself: the empty list of a list type.
    fn takes_empty_tuple(&self, t: &NTy) -> bool {
        match t {
            NTy::List(_) | NTy::Any => true,
            NTy::Optional(inner) => self.takes_empty_tuple(inner),
            NTy::Union(i) => self.ctx.plan.unions[*i]
                .members
                .iter()
                .any(|m| self.takes_empty_tuple(m)),
            _ => false,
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
                let me = self.ctx.class_name(n, targs);
                if media_py_class(n).is_some() {
                    format!("isinstance({v}, {me})")
                } else if exact && targs.is_empty() {
                    // An instance of a generic class is of a parametrized
                    // subclass (`Box[int]`), never exactly `Box`.
                    format!("type({v}) is {me}")
                } else {
                    // A subclass, or a dict validated into the class (as today).
                    format!("(isinstance({v}, {me}) or is_mapping({v}))")
                }
            }
            NTy::Enum(n) => {
                let me = self.ctx.enum_name(n);
                if exact {
                    format!("type({v}) is {me}")
                } else {
                    format!("is_str({v}) and {v} in {me}_bytes")
                }
            }
            NTy::EnumLit(n, vals) => {
                let me = self.ctx.enum_name(n);
                let allowed = self.enum_lit_bytes(n, vals);
                if exact {
                    format!("type({v}) is {me} and {me}_bytes[{v}] in {allowed}")
                } else {
                    format!("is_str({v}) and {me}_bytes.get({v}) in {allowed}")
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
            NTy::Function(_) => format!("callable({v})"),
            NTy::Union(_) | NTy::TypeParam(_) | NTy::TypeVal | NTy::Future(..) => {
                return None;
            }
            NTy::Any => "True".into(),
            NTy::Handle(n) => format!("isinstance({v}, {})", self.ctx.handle_name(n)),
            NTy::HostValue => format!("isinstance({v}, HostValue)"),
        })
    }

    fn union_encoder(&mut self, i: usize) {
        let members = self.ctx.plan.unions[i].members.clone();
        let numbers = self.ctx.plan.unions[i].numbers.clone();
        let me = self.ctx.names.union[i].clone();
        self.begin(false);
        let keys: Vec<String> = members.iter().map(|m| m.key(&self.ctx.plan)).collect();
        writeln!(self.out, "def {me}(v, w):  # {}", keys.join(" | ")).unwrap();
        if self.ctx.plan.unions[i].json {
            // `baml.json.json`: json kinds only, string keys, no NaN or
            // infinity, as today's back end checks.
            self.line(1, "check_json(v)");
        }
        self.line(1, "start = len(w)");
        // A member that fails after registering a host function, pinning a
        // handle or sending a host value rolls back to here too.
        self.line(1, "mark = _rt._mark()");
        self.line(1, "first = None");
        let lists = members.iter().filter(|m| matches!(m, NTy::List(_))).count();
        let maps = members.iter().filter(|m| matches!(m, NTy::Map(..))).count();
        for exact in [true, false] {
            for (idx, m) in members.iter().enumerate() {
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
                // today's back end picks it. `v` is not owned: a member's
                // checks must not replace the value the next one tests.
                self.line(1, &format!("if {test}:"));
                self.line(2, "try:");
                if matches!(m, NTy::Function(_)) {
                    let num = numbers[idx];
                    self.line(3, &format!("w.append(16); w += _U32p({num})"));
                    self.scoped(|g| g.enc(m, "v", "value", 3));
                } else {
                    self.scoped(|g| g.sd(m, "v", "value", 3));
                }
                self.line(3, "return");
                self.line(2, "except MISMATCH as e:");
                self.line(3, "if isinstance(e, UnicodeError): raise");
                self.line(3, "del w[start:]");
                self.line(3, "_rt._rollback(mark)");
                self.line(3, "if first is None: first = e");
            }
        }
        let labels: Vec<String> = members.iter().map(|m| m.label(&self.ctx.plan)).collect();
        self.line(
            1,
            &format!(
                "raise ArgError(f\"{{type(v).__name__}} is not a member of {}\" + (\"\" if first is None else \": \" + where_text(first)))",
                labels
                    .join(" | ")
                    .replace('"', "'")
                    .replace('{', "{{")
                    .replace('}', "}}")
            ),
        );
        self.out.push('\n');
    }

    /// Statements reading a value of shape `shape` at `b[p:]`, advancing `p`;
    /// returns the expression holding the value, a temporary named after
    /// `hint`.
    fn dec(&mut self, shape: &NTy, hint: &str, ind: usize) -> String {
        match shape {
            NTy::Null => "None".into(),
            NTy::Literal(lit) => py_literal(lit),
            NTy::Optional(inner) => {
                self.line(ind, "if b[p]:");
                self.line(ind + 1, "p += 1");
                let x = self.dec(inner, hint, ind + 1);
                // The inner value's temporary holds the result, unless the
                // value is a constant.
                let v = if self.locals.contains(&x) {
                    x
                } else {
                    let v = self.var(hint);
                    self.line(ind + 1, &format!("{v} = {x}"));
                    v
                };
                self.line(ind, "else:");
                self.line(ind + 1, &format!("p += 1; {v} = None"));
                v
            }
            NTy::List(inner) => {
                let v = self.var(hint);
                let c = self.var(&child(&v, "count"));
                let ap = self.var(&child(&v, "append"));
                self.line(
                    ind,
                    &format!("{c} = _U32u(b, p)[0]; p += 4; {v} = []; {ap} = {v}.append"),
                );
                self.line(ind, &format!("for _ in range({c}):"));
                let x = self.dec(inner, &child(&v, "item"), ind + 1);
                self.line(ind + 1, &format!("{ap}({x})"));
                v
            }
            NTy::Map(k, val) => {
                let v = self.var(hint);
                let c = self.var(&child(&v, "count"));
                self.line(ind, &format!("{c} = _U32u(b, p)[0]; p += 4; {v} = {{}}"));
                self.line(ind, &format!("for _ in range({c}):"));
                let kx = self.dec(k, &child(&v, "key"), ind + 1);
                let vx = self.dec(val, &child(&v, "value"), ind + 1);
                self.line(ind + 1, &format!("{v}[{kx}] = {vx}"));
                v
            }
            NTy::Tuple(items) => {
                let xs: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(j, t)| self.dec(t, &child(hint, &j.to_string()), ind))
                    .collect();
                let v = self.var(hint);
                self.line(ind, &format!("{v} = ({},)", xs.join(", ")));
                v
            }
            NTy::Union(_) => {
                let f = self.ctx.dec_of(shape);
                let v = self.var(hint);
                self.line(ind, &format!("{v}, p = {f}(b, p)"));
                v
            }
            leaf => {
                let v = self.var(hint);
                let read = match leaf {
                    NTy::Int => format!("{v} = _I64u(b, p)[0]; p += 8"),
                    NTy::Float => format!("{v} = _F64u(b, p)[0]; p += 8"),
                    NTy::Bool => format!("{v} = b[p] != 0; p += 1"),
                    NTy::String => format!(
                        "n = _U32u(b, p)[0]; q = p + 4 + n; {v} = b[p + 4:q].decode(); p = q"
                    ),
                    NTy::Bytes => {
                        format!("n = _U32u(b, p)[0]; q = p + 4 + n; {v} = b[p + 4:q]; p = q")
                    }
                    NTy::Bigint | NTy::BigintLit(_) => format!("{v}, p = d_bigint(b, p)"),
                    NTy::Class(n, targs) => {
                        format!("{v}, p = d_{}(b, p)", self.ctx.class_name(n, targs))
                    }
                    NTy::Enum(n) | NTy::EnumLit(n, _) => format!(
                        "{v} = {}_variants[_U32u(b, p)[0]]; p += 4",
                        self.ctx.enum_name(n)
                    ),
                    NTy::Handle(n) => format!(
                        "{v} = handle_obj({}, _U64u(b, p)[0]); p += 8",
                        self.ctx.handle_name(n)
                    ),
                    NTy::HostValue => {
                        format!("{v} = host_value_of(_U64u(b, p + 1)[0]); p += 9")
                    }
                    NTy::Function(sig) => format!(
                        "{v} = closure({}, _U64u(b, p)[0]); p += 8",
                        self.ctx.fn_name(sig)
                    ),
                    // `unknown` and anything self-described.
                    _ => format!("{v}, p = d_any(b, p)"),
                };
                self.line(ind, &read);
                v
            }
        }
    }

    /// A generated encoder of type `t`: the typed form, straight-line.
    fn type_encoder(&mut self, name: &str, t: &NTy) {
        self.begin(true);
        writeln!(self.out, "def {name}(v, w):  # {}", t.key(&self.ctx.plan)).unwrap();
        let before = self.out.len();
        self.enc(t, "v", "v", 1);
        if self.out.len() == before {
            self.line(1, "pass");
        }
        self.out.push('\n');
    }

    /// A generated decoder of shape `d`; a union reads its canonical Rule 9
    /// member number and decodes that member.
    fn type_decoder(&mut self, name: &str, d: &NTy) {
        self.begin(false);
        writeln!(self.out, "def {name}(b, p):  # {}", d.key(&self.ctx.plan)).unwrap();
        if let NTy::Union(uid) = d {
            self.line(1, "i = _U32u(b, p)[0]; p += 4");
            let members: Vec<(u32, NTy)> = self.ctx.plan.unions[*uid]
                .members_by_wire_order()
                .into_iter()
                .map(|(num, m)| (num, m.clone()))
                .collect();
            for (num, m) in &members {
                self.line(1, &format!("if i == {num}:"));
                self.scoped(|g| {
                    let v = g.dec(m, "result", 2);
                    g.line(2, &format!("return {v}, p"));
                });
            }
            self.line(
                1,
                "raise ValueError(f\"union member {i} is not one of the SDK's\")",
            );
        } else {
            let v = self.dec(d, "result", 1);
            self.line(1, &format!("return {v}, p"));
        }
        self.out.push('\n');
    }
}

/// The Python type a type argument stands for, as the generated classes
/// are parametrized (`int`, `str`, `list[int]`, `Person` for a bound
/// class), or `None` when there is no plain one (the class then stays
/// unparametrized).
fn py_type_expr(ctx: &NativeCtx, t: &NTy) -> Option<String> {
    Some(match t {
        NTy::Int | NTy::Bigint => "int".into(),
        NTy::Float => "float".into(),
        NTy::String => "str".into(),
        NTy::Bool => "bool".into(),
        NTy::Bytes => "bytes".into(),
        NTy::Null => "type(None)".into(),
        NTy::Class(n, a) => ctx.names.class[ctx.plan.class_index(n, a)?].clone(),
        NTy::Enum(n) => ctx.names.enums[*ctx.enum_index.get(n)?].clone(),
        NTy::Handle(n) => ctx.names.handle[ctx.plan.handles.iter().position(|h| h == n)?].clone(),
        NTy::List(t) => format!("list[{}]", py_type_expr(ctx, t)?),
        NTy::Map(k, v) => format!("dict[{}, {}]", py_type_expr(ctx, k)?, py_type_expr(ctx, v)?),
        NTy::Optional(t) => format!("typing.Optional[{}]", py_type_expr(ctx, t)?),
        NTy::Tuple(items) => format!(
            "tuple[{}]",
            items
                .iter()
                .map(|t| py_type_expr(ctx, t))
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
        // The stub names its types; one runtime routine does the rest.
        assert!(!root.contains("birthday_sync"), "{root}");
        assert!(root.contains(
            "_baml_f_birthday = _baml_rt.function_spec(0, \"user.birthday\", (\"p\", ), (_baml_c.e_Person, ), (False, ), _baml_c.d_Person, \"async\")\nasync def birthday(p=_baml_UNSET, *, _baml=None, **_baml_extra):\n    if _baml_extra: _baml_rt.unknown_arguments(\"user.birthday\", _baml_extra)\n    return await _baml_f_birthday((p, ), _baml)\n"
        ), "{root}");
        // Defaulted parameters are keyword-only and omitted as UNSET.
        assert!(root.contains(
            "async def pick(x=_baml_UNSET, *, opt=_baml_UNSET, _baml=None, **_baml_extra):"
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
        // An instance or a dict, then each field checked as today does, in
        // a local named after the field.
        assert!(codecs.contains(
            "def e_Person(v, w):  # user.Person\n    if type(v) is not Person: v = class_arg(Person, v)\n    name = getattr(v, \"name\", NOFIELD)\n    if name is NOFIELD: missing_field(\"name\")\n    try:\n        if type(name) is not str: name = as_str(name)\n        name_utf8 = name.encode(); w += _U32p(len(name_utf8)); w += name_utf8\n    except ArgError as e: at_field(e, \"name\"); raise\n"
        ), "{codecs}");
        assert!(codecs.contains(
            "    age = getattr(v, \"age\", NOFIELD)\n    if age is NOFIELD: missing_field(\"age\")\n    try:\n        if type(age) is not int: age = as_int(age)\n"
        ), "{codecs}");
        // Decoding builds the model without validation.
        assert!(codecs.contains("    o = _new(Person)\n    _osa(o, \"__dict__\", {\"name\": name, \"age\": age, \"nick\": nick})\n"), "{codecs}");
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
            "def e_union_int_string(v, w):  # int | string\n    start = len(w)\n    mark = _rt._mark()\n    first = None\n    if (type(v) is int or is_int(v)):\n        try:\n            w.append(2)\n            value = v\n"
        ), "{codecs}");
        assert!(codecs.contains("        except MISMATCH as e:\n            if isinstance(e, UnicodeError): raise\n            del w[start:]\n            _rt._rollback(mark)\n"), "{codecs}");
        // The result union has its own decoder using canonical Rule 9 wire numbers.
        assert!(codecs.contains("def d_union_int_string(b, p):  # union(int|string)\n    i = _U32u(b, p)[0]; p += 4\n    if i == 0:\n"), "{codecs}");
        assert!(!codecs.contains("UD["), "{codecs}");
        assert!(!codecs.contains("SITES = "), "{codecs}");
    }

    /// A class a module name, a keyword or another class's short name
    /// conflicts with takes its qualified name; a field that would hide a
    /// codec's own local takes a suffix.
    #[test]
    fn names_come_from_baml_names_and_conflicts_qualify_them() {
        let prop = |n: &str, ty: Ty| ClassProperty {
            name: BaseName::new(n),
            docstring: None,
            ty,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
        };
        let class = |n: Name, props: Vec<ClassProperty>| {
            Symbol::Class(Class {
                name: n,
                generic_params: vec![],
                docstring: None,
                properties: props,
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(0),
            })
        };
        let mut pool = pool();
        let items = [name(&["a"], "Item"), name(&["b"], "Item")];
        for n in &items {
            pool.insert(n.clone(), class(n.clone(), vec![prop("p", Ty::Int)]));
        }
        pool.insert(
            name(&[], "FUNCS"),
            class(
                name(&[], "FUNCS"),
                vec![prop("tags", Ty::List(Box::new(Ty::String)))],
            ),
        );
        let ty = |n: &Name| Ty::Class(n.clone(), Box::new([]));
        pool.insert(
            name(&[], "both"),
            func(
                "both",
                vec![
                    arg("x", ty(&items[0]), None),
                    arg("y", ty(&items[1]), None),
                    arg("f", ty(&name(&[], "FUNCS")), None),
                ],
                Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(ty(&name(&[], "FUNCS"))),
                },
                50,
            ),
        );
        let sdk = generate(&pool);
        let codecs = file(&sdk, "_baml_codecs.py");
        assert!(codecs.contains("def e_a_Item(v, w):"), "{codecs}");
        assert!(codecs.contains("def d_b_Item(b, p):"), "{codecs}");
        assert!(codecs.contains("def e_user_FUNCS(v, w):"), "{codecs}");
        // The field `p` is not the decoder's position `p`.
        assert!(
            codecs.contains("    p_ = _I64u(b, p)[0]; p += 8\n"),
            "{codecs}"
        );
        // Container codecs and temporaries are named from what they hold.
        assert!(
            codecs.contains("def d_map_string_user_FUNCS(b, p):"),
            "{codecs}"
        );
        assert!(codecs.contains("    for tags_item in tags:\n"), "{codecs}");
        assert!(
            codecs.contains("    count = _U32u(b, p)[0]; p += 4; result = {}\n"),
            "{codecs}"
        );
        // No numbered name.
        for bad in ["e_c0", "d_c0", "C0 ", "s_u0", "f1 ", "x2 "] {
            assert!(!codecs.contains(bad), "{bad}: {codecs}");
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
        )
        );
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
        // Distinct qualified view class names for `a.Animal` and `b.Animal`.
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
        // Authored `upcast` method is renamed so `def upcast(self, interface)` is not clobbered.
        assert!(root.contains("    upcast_ = "), "{root}");
        assert!(!root.contains("upcast__sync"), "{root}");
        assert!(root.contains("    def upcast(self, interface):"), "{root}");
        // View scope allocates async names for `f` and authored `f_sync` and reserves `_baml`.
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
            "_baml_f_birthday = _baml_rt.function_spec(0, \"user.birthday\", (\"p\", ), (_baml_c.e_Person, ), (False, ), _baml_c.d_Person)\ndef birthday(p=_baml_UNSET, *, _baml=None, **_baml_extra):\n    if _baml_extra: _baml_rt.unknown_arguments(\"user.birthday\", _baml_extra)\n    return _baml_f_birthday((p, ), _baml)\n"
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
}
